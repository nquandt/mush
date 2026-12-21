//! The optional mailbox in a bucket with an S3 API (Cloudflare R2, AWS S3, MinIO, RustFS and
//! others). The setting `mailbox` is `<url of the bucket> [region]`, path style, for example
//! `https://<account>.r2.cloudflarestorage.com/mush auto`. The keys of the bucket are not in the
//! roster: each machine reads them from the file `mailbox.key` in its folder, as
//! `<access key id> <secret>`. A machine without the file does not use the mailbox.
use anyhow::{Context, Result, bail};
use aws_lc_rs::{digest, hmac};
use mush_net::{Node, mailbox};
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    time::Duration,
};
use tracing::{debug, warn};

pub const SETTING: &str = "mailbox";
const KEY_FILE: &str = "mailbox.key";

pub struct S3 {
    http: reqwest::Client,
    /// `https://host[:port]`
    origin: String,
    host: String,
    /// `/bucket`
    path: String,
    region: String,
    id: String,
    secret: String,
}

/// Reads the setting: the URL and the region.
pub fn parse(value: &str) -> Result<(String, String, String, String)> {
    let mut parts = value.split_whitespace();
    let url = parts.next().context("the setting is empty")?;
    let region = parts.next().unwrap_or("auto").to_string();
    if parts.next().is_some() {
        bail!("give `<url of the bucket> [region]`");
    }
    let rest = url
        .strip_prefix("https://")
        .map(|r| ("https", r))
        .or_else(|| url.strip_prefix("http://").map(|r| ("http", r)))
        .context("the URL must start with https:// or http://")?;
    let (host, path) = rest
        .1
        .split_once('/')
        .context("the URL has no bucket: give https://host/bucket")?;
    let path = path.trim_end_matches('/');
    if host.is_empty() || path.is_empty() || path.contains('/') || path.contains('?') {
        bail!("the URL must be https://host/bucket");
    }
    Ok((
        format!("{}://{host}", rest.0),
        host.to_string(),
        format!("/{path}"),
        region,
    ))
}

impl S3 {
    pub fn new(value: &str, id: &str, secret: &str) -> Result<S3> {
        let (origin, host, path, region) = parse(value)?;
        Ok(S3 {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()?,
            origin,
            host,
            path,
            region,
            id: id.into(),
            secret: secret.into(),
        })
    }

    /// One signed request (AWS Signature Version 4).
    async fn send(
        &self,
        method: &str,
        key: &str,
        query: &[(&str, &str)],
        body: Vec<u8>,
    ) -> Result<reqwest::Response> {
        let now = time::OffsetDateTime::now_utc();
        let date = format!("{:04}{:02}{:02}", now.year(), now.month() as u8, now.day());
        let stamp = format!(
            "{date}T{:02}{:02}{:02}Z",
            now.hour(),
            now.minute(),
            now.second()
        );
        let uri = if key.is_empty() {
            self.path.clone()
        } else {
            format!(
                "{}/{}",
                self.path,
                key.split('/').map(encode).collect::<Vec<_>>().join("/")
            )
        };
        let mut q: Vec<(String, String)> =
            query.iter().map(|(k, v)| (encode(k), encode(v))).collect();
        q.sort();
        let query = q
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        let hash = hex(digest::digest(&digest::SHA256, &body).as_ref());
        let canonical = format!(
            "{method}\n{uri}\n{query}\nhost:{}\nx-amz-content-sha256:{hash}\nx-amz-date:{stamp}\n\nhost;x-amz-content-sha256;x-amz-date\n{hash}",
            self.host
        );
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
            hex(digest::digest(&digest::SHA256, canonical.as_bytes()).as_ref())
        );
        let mut k = format!("AWS4{}", self.secret).into_bytes();
        for part in [date.as_str(), &self.region, "s3", "aws4_request"] {
            k = sign(&k, part.as_bytes());
        }
        let signature = hex(&sign(&k, to_sign.as_bytes()));
        let auth = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={signature}",
            self.id
        );
        let url = if query.is_empty() {
            format!("{}{uri}", self.origin)
        } else {
            format!("{}{uri}?{query}", self.origin)
        };
        let r = self
            .http
            .request(method.parse()?, url)
            .header("x-amz-date", stamp)
            .header("x-amz-content-sha256", hash)
            .header("authorization", auth)
            .body(body)
            .send()
            .await?;
        if !r.status().is_success() {
            let status = r.status();
            let text = r.text().await.unwrap_or_default();
            let code = between(&text, "<Code>", "</Code>").unwrap_or("");
            bail!("the bucket answers {status} {code}");
        }
        Ok(r)
    }
}

impl mailbox::Bucket for S3 {
    async fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        let mut next: Option<String> = None;
        loop {
            let mut q = vec![("list-type", "2"), ("prefix", prefix)];
            if let Some(t) = &next {
                q.push(("continuation-token", t));
            }
            let text = self.send("GET", "", &q, Vec::new()).await?.text().await?;
            let mut rest = text.as_str();
            while let Some(i) = rest.find("<Key>") {
                rest = &rest[i + 5..];
                let end = rest.find("</Key>").context("a broken list")?;
                out.push(rest[..end].to_string());
                rest = &rest[end..];
            }
            match between(&text, "<NextContinuationToken>", "</NextContinuationToken>") {
                Some(t) if between(&text, "<IsTruncated>", "</IsTruncated>") == Some("true") => {
                    next = Some(t.to_string())
                }
                _ => return Ok(out),
            }
        }
    }

    async fn get(&self, name: &str) -> Result<Vec<u8>> {
        Ok(self
            .send("GET", name, &[], Vec::new())
            .await?
            .bytes()
            .await?
            .to_vec())
    }

    async fn put(&self, name: &str, body: Vec<u8>) -> Result<()> {
        self.send("PUT", name, &[], body).await?;
        Ok(())
    }
}

fn sign(key: &[u8], data: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data)
        .as_ref()
        .to_vec()
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    s
}

/// RFC 3986: all bytes except the unreserved ones.
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn between<'a>(text: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let i = text.find(a)? + a.len();
    let j = text[i..].find(b)? + i;
    Some(&text[i..j])
}

/// The bucket of this machine, if the mesh has a mailbox and this machine has the keys.
fn bucket(node: &Node, dir: &Path) -> Result<Option<S3>> {
    let Some(value) = node
        .roster()
        .settings
        .get(SETTING)
        .filter(|v| !v.is_empty())
        .cloned()
    else {
        return Ok(None);
    };
    let Ok(text) = std::fs::read_to_string(dir.join(KEY_FILE)) else {
        return Ok(None);
    };
    let mut parts = text.split_whitespace();
    let (Some(id), Some(secret)) = (parts.next(), parts.next()) else {
        bail!("{KEY_FILE} must have `<access key id> <secret>`");
    };
    Ok(Some(S3::new(&value, id, secret)?))
}

/// The task of `mushd`. A round each 30 minutes, and soon after the roster changes. A machine
/// reads the objects only when it has no neighbor.
pub async fn run(node: Node, dir: PathBuf) {
    loop {
        let changed = node.changed();
        match bucket(&node, &dir) {
            Ok(Some(b)) => {
                if let Err(e) = mailbox::round(&node, &b, node.alone()).await {
                    warn!("mailbox: {e:#}");
                }
            }
            Ok(None) => debug!("no mailbox"),
            Err(e) => warn!("mailbox: {e:#}"),
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1800)) => {}
            _ = changed => tokio::time::sleep(Duration::from_secs(5)).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_setting() {
        let (o, h, p, r) = parse("https://abc.r2.cloudflarestorage.com/mush").unwrap();
        assert_eq!(
            (o.as_str(), h.as_str(), p.as_str(), r.as_str()),
            (
                "https://abc.r2.cloudflarestorage.com",
                "abc.r2.cloudflarestorage.com",
                "/mush",
                "auto"
            )
        );
        assert_eq!(
            parse("http://127.0.0.1:9000/b us-east-1").unwrap().3,
            "us-east-1"
        );
        assert!(parse("https://host").is_err());
        assert!(parse("https://host/a/b").is_err());
        assert!(parse("ftp://host/b").is_err());
    }

    /// The example of the AWS documentation for the signing key.
    #[test]
    fn the_signing_key() {
        let mut k = b"AWS4wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_vec();
        for part in ["20120215", "us-east-1", "iam", "aws4_request"] {
            k = sign(&k, part.as_bytes());
        }
        assert_eq!(
            hex(&k),
            "f4780e2d9f65fa895f9c67b32ce1baf0b0d8a43505a000a1a9e090d414db404d"
        );
    }
}

/// A live test with a bucket: `MUSH_TEST_S3="<url> [region]|<id>|<secret>"`. It makes the bucket.
#[cfg(test)]
mod live {
    use super::*;
    use mush_net::mailbox::Bucket;

    #[tokio::test]
    #[ignore]
    async fn a_real_bucket() {
        let v = std::env::var("MUSH_TEST_S3").expect("MUSH_TEST_S3");
        let p: Vec<&str> = v.split('|').collect();
        let s3 = S3::new(p[0], p[1], p[2]).unwrap();
        let _ = s3.send("PUT", "", &[], Vec::new()).await;
        // More than the 1000 names of one page.
        for i in 0..1005 {
            s3.put(&format!("mush/t/{i:04}-x"), vec![i as u8; 3])
                .await
                .unwrap();
        }
        let all = s3.list("mush/t").await.unwrap();
        assert_eq!(all.len(), 1005);
        assert_eq!(
            s3.get("mush/t/1004-x").await.unwrap(),
            vec![(1004 % 256) as u8; 3]
        );
        assert!(s3.get("mush/t/nothing").await.is_err());
        assert!(s3.list("mush/other").await.unwrap().is_empty());
        let bad = S3::new(p[0], p[1], "wrong").unwrap();
        assert!(format!("{:#}", bad.list("mush/t").await.unwrap_err()).contains("403"));
    }
}
