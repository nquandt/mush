//! Checks the login token of Cloudflare Access, for `mush ui --host`.
//!
//! Cloudflare puts a signed token (a JWT) in the header `Cf-Access-Jwt-Assertion` of each request
//! that went through the login. The portal checks the RS256 signature with the public keys of the
//! team, the audience tag of the Access application, the issuer and the time. A request without
//! a good token gets nothing, also when it comes from this computer.
use anyhow::{Context, Result, anyhow, bail};
use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use serde::Deserialize;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

/// Get the keys again after this time. Cloudflare changes them about each six weeks.
const KEEP_KEYS: Duration = Duration::from_secs(3600);

/// kid → (n, e) of the RSA keys.
type Keys = HashMap<String, (Vec<u8>, Vec<u8>)>;

pub struct Access {
    /// The team name, as in `<team>.cloudflareaccess.com`.
    team: String,
    /// The "Application Audience (AUD) Tag" of the Access application.
    aud: String,
    /// If not empty, only these people. Access also checks its own policy.
    emails: Vec<String>,
    /// kid → (n, e), and the time of the download.
    keys: Mutex<(Option<Instant>, Keys)>,
}

#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Jwk {
    kid: String,
    #[serde(default)]
    kty: String,
    n: String,
    e: String,
}

#[derive(Deserialize)]
struct Head {
    alg: String,
    kid: String,
}

#[derive(Deserialize)]
struct Claims {
    #[serde(default)]
    aud: Audience,
    iss: String,
    exp: u64,
    #[serde(default)]
    nbf: Option<u64>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
    #[default]
    None,
}

impl Audience {
    fn has(&self, aud: &str) -> bool {
        match self {
            Audience::One(a) => a == aud,
            Audience::Many(list) => list.iter().any(|a| a == aud),
            Audience::None => false,
        }
    }
}

/// Base64 for URLs, without padding (RFC 4648, section 5).
pub fn base64url(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut n) = (0u32, 0);
    for c in text.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

impl Access {
    pub fn new(team: String, aud: String, emails: Vec<String>) -> Result<Access> {
        let good =
            |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !good(&team) {
            bail!("the Access team is the first part of <team>.cloudflareaccess.com");
        }
        if !good(&aud) {
            bail!("the Access AUD tag is the long hexadecimal text of the Access application");
        }
        Ok(Access {
            team,
            aud,
            emails: emails.into_iter().map(|e| e.to_lowercase()).collect(),
            keys: Mutex::new((None, HashMap::new())),
        })
    }

    fn issuer(&self) -> String {
        format!("https://{}.cloudflareaccess.com", self.team)
    }

    async fn download_keys(&self) -> Result<Keys> {
        let url = format!("{}/cdn-cgi/access/certs", self.issuer());
        let jwks: Jwks = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()?
            .get(&url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .with_context(|| format!("cannot get the keys from {url}"))?
            .bytes()
            .await
            .map_err(anyhow::Error::from)
            .and_then(|b| serde_json::from_slice(&b).map_err(anyhow::Error::from))
            .context("the Access keys are not correct JSON")?;
        Ok(jwks
            .keys
            .into_iter()
            .filter(|k| k.kty.is_empty() || k.kty == "RSA")
            .filter_map(|k| Some((k.kid, (base64url(&k.n)?, base64url(&k.e)?))))
            .collect())
    }

    /// The public key `kid`. It gets the keys again if they are old or if `kid` is new.
    async fn key(&self, kid: &str) -> Result<(Vec<u8>, Vec<u8>)> {
        let mut keys = self.keys.lock().await;
        let old = keys.0.is_none_or(|at| at.elapsed() > KEEP_KEYS);
        // Ask again for a new kid, but not more than once each minute.
        let may_ask = keys
            .0
            .is_none_or(|at| at.elapsed() > Duration::from_secs(60));
        if old || (!keys.1.contains_key(kid) && may_ask) {
            match self.download_keys().await {
                Ok(k) => *keys = (Some(Instant::now()), k),
                Err(e) if keys.1.is_empty() => return Err(e),
                Err(e) => tracing::warn!("{e:#}"),
            }
        }
        keys.1
            .get(kid)
            .cloned()
            .ok_or_else(|| anyhow!("the token has an unknown key"))
    }

    /// Checks a token. Returns the email of the person.
    pub async fn check(&self, token: &str, now_secs: u64) -> Result<String> {
        let mut parts = token.split('.');
        let (Some(h), Some(p), Some(s), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            bail!("the token has a wrong format");
        };
        let head: Head = serde_json::from_slice(&base64url(h).context("wrong base64")?)?;
        if head.alg != "RS256" {
            bail!("the token uses {}, not RS256", head.alg);
        }
        let (n, e) = self.key(&head.kid).await?;
        let signature = base64url(s).context("wrong base64")?;
        let message = &token[..h.len() + 1 + p.len()];
        RsaPublicKeyComponents { n: &n, e: &e }
            .verify(&RSA_PKCS1_2048_8192_SHA256, message.as_bytes(), &signature)
            .map_err(|_| anyhow!("the signature of the token is wrong"))?;
        let c: Claims = serde_json::from_slice(&base64url(p).context("wrong base64")?)?;
        self.claims(&c, now_secs)
    }

    fn claims(&self, c: &Claims, now: u64) -> Result<String> {
        if !c.aud.has(&self.aud) {
            bail!("the token is for a different Access application");
        }
        if c.iss != self.issuer() {
            bail!("the token is from a different team");
        }
        // One minute for a clock that is not exact.
        if c.exp + 60 < now || c.nbf.is_some_and(|nbf| nbf > now + 60) {
            bail!("the token is too old. Sign in again");
        }
        let email = c.email.clone().unwrap_or_default().to_lowercase();
        if !self.emails.is_empty() && !self.emails.contains(&email) {
            bail!("{email} is not in the list of --allow-email");
        }
        Ok(email)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access() -> Access {
        Access::new(
            "team".into(),
            "abc123".into(),
            vec!["Me@Example.com".into()],
        )
        .unwrap()
    }

    fn claims(aud: &str, iss: &str, exp: u64, email: &str) -> Claims {
        Claims {
            aud: Audience::Many(vec![aud.into()]),
            iss: iss.into(),
            exp,
            nbf: None,
            email: Some(email.into()),
        }
    }

    #[test]
    fn base64url_decodes() {
        assert_eq!(base64url("aGVsbG8").unwrap(), b"hello");
        assert_eq!(base64url("_-8").unwrap(), [0xff, 0xef]);
        assert!(base64url("a b").is_none());
    }

    #[test]
    fn the_claims_must_match() {
        let a = access();
        let iss = "https://team.cloudflareaccess.com";
        assert_eq!(
            a.claims(&claims("abc123", iss, 1000, "me@example.com"), 999)
                .unwrap(),
            "me@example.com"
        );
        assert!(
            a.claims(&claims("other", iss, 1000, "me@example.com"), 999)
                .is_err()
        );
        assert!(
            a.claims(
                &claims(
                    "abc123",
                    "https://evil.cloudflareaccess.com",
                    1000,
                    "me@example.com"
                ),
                999
            )
            .is_err()
        );
        assert!(
            a.claims(&claims("abc123", iss, 1000, "me@example.com"), 2000)
                .is_err()
        );
        assert!(
            a.claims(&claims("abc123", iss, 1000, "you@example.com"), 999)
                .is_err()
        );
    }

    #[test]
    fn a_bad_team_is_refused() {
        assert!(Access::new("a.b/c".into(), "x".into(), vec![]).is_err());
    }

    #[tokio::test]
    async fn a_token_with_a_wrong_format_is_refused() {
        let a = access();
        assert!(a.check("abc", 0).await.is_err());
        // alg "none"
        assert!(
            a.check("eyJhbGciOiJub25lIiwia2lkIjoieCJ9.e30.", 0)
                .await
                .is_err()
        );
    }
}
