//! The public name of the portal, on this computer (section 10.2 of the architecture).
//!
//! The setting `portal.name` gives a name, for example `mush.example.com`, and the machines that
//! use it. On such a machine, the name goes to its own `mushd` and not to the public door.
//!
//! - `mushd` ends HTTPS on port 443 of [`ADDRESS`]. Only programs on this computer can reach it.
//!   It does this only with a certificate that is good for the name now.
//! - The helper asks that address each 3 seconds. While `mushd` answers, the hosts file has one
//!   line for the name. When `mushd` does not answer, the helper removes the line, and the name
//!   goes to the public door again.
//!
//! The hosts file and not the DNS of [`crate::dns`]: a browser reads it also when it uses its own
//! secure DNS, and it changes only one name.
use anyhow::{Context, Result, bail};
use axum::Router;
use mush_core::{Id, Key, Roster, policy};
use mush_net::Node;
use std::{
    fs,
    io::{Seek, Write},
    net::{Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinHandle,
};
use tokio_rustls::{TlsAcceptor, rustls, server::TlsStream};

/// Outside 127.64.0.0/10, so it is never the address of a machine.
pub const ADDRESS: Ipv4Addr = Ipv4Addr::new(127, 63, 255, 54);
const PORT: u16 = 443;

/// The certificate chain and its private key as PEM, in the folder of `mushd`.
const CERT: &str = "portal.crt";
const CERT_KEY: &str = "portal.key";

// ---- mushd ----

type Shared = Arc<Mutex<Arc<rustls::ServerConfig>>>;

/// The HTTPS listener that runs now.
struct Open {
    config: Shared,
    tasks: [JoinHandle<()>; 2],
}

impl Drop for Open {
    fn drop(&mut self) {
        self.tasks.iter().for_each(|t| t.abort());
    }
}

/// The task of `mushd`: it serves `pages` for the name while the setting and the certificate
/// are good.
pub async fn run(node: Node, pages: Router) {
    let mut open: Option<Open> = None;
    let mut used = None;
    let mut told = String::new();
    loop {
        let result: Result<()> = async {
            let Some(name) = policy::portal_name(&node.roster(), &node.key()) else {
                open = None;
                return Ok(());
            };
            let files = (
                name,
                node.dir().private_file(CERT)?,
                node.dir().private_file(CERT_KEY)?,
            );
            let (name, Some(cert), Some(key)) = &files else {
                open = None;
                bail!("no certificate. Put {CERT} and {CERT_KEY} in the folder of mushd");
            };
            // Each time, because a certificate ends.
            let config = match load(cert, key, name) {
                Ok(c) => Arc::new(c),
                Err(e) => {
                    open = None;
                    return Err(e);
                }
            };
            match &open {
                Some(_) if used.as_ref() == Some(&files) => {}
                Some(o) => *o.config.lock().unwrap_or_else(|e| e.into_inner()) = config,
                None => {
                    let l = TcpListener::bind((ADDRESS, PORT))
                        .await
                        .with_context(|| format!("cannot listen on {ADDRESS}:{PORT}"))?;
                    open = Some(serve(l, config, pages.clone()));
                    tracing::info!("the portal is at https://{name} on this computer");
                }
            }
            used = Some(files);
            Ok(())
        }
        .await;
        let text = result.err().map(|e| format!("{e:#}")).unwrap_or_default();
        if !text.is_empty() && text != told {
            tracing::warn!("the name of the portal: {text}");
        }
        told = text;
        tokio::select! {
            _ = node.changed() => {}
            _ = tokio::time::sleep(Duration::from_secs(10)) => {}
        }
    }
}

/// The TLS setup. It fails if the certificate is not good for `name` now.
fn load(cert: &[u8], key: &[u8], name: &str) -> Result<rustls::ServerConfig> {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
    let chain = CertificateDer::pem_slice_iter(cert)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| anyhow::anyhow!("{CERT} is not a PEM file: {e}"))?;
    let first = chain
        .first()
        .with_context(|| format!("{CERT} has no certificate"))?;
    let key = PrivateKeyDer::from_pem_slice(key)
        .map_err(|e| anyhow::anyhow!("{CERT_KEY} has no private key: {e}"))?;
    let (_, x) = x509_parser::parse_x509_certificate(first)
        .map_err(|e| anyhow::anyhow!("{CERT} is damaged: {e}"))?;
    if !x.validity().is_valid() {
        bail!(
            "the certificate is not valid now. It ends {}",
            x.validity().not_after
        );
    }
    rustls::client::verify_server_name(
        &rustls::server::ParsedCertificate::try_from(first)?,
        &ServerName::try_from(name)?,
    )
    .map_err(|_| anyhow::anyhow!("the certificate is not for {name}"))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut c = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .context("the certificate and its key do not agree")?;
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(c)
}

/// The pages come directly from this process. A local port could belong to a different program.
fn serve(l: TcpListener, config: Arc<rustls::ServerConfig>, pages: Router) -> Open {
    let config: Shared = Arc::new(Mutex::new(config));
    let (tx, rx) = mpsc::channel(16);
    let accept = tokio::spawn({
        let config = config.clone();
        async move {
            loop {
                let Ok((tcp, from)) = l.accept().await else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let c = config.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let tx = tx.clone();
                // A slow TLS start must not stop the other connections.
                tokio::spawn(async move {
                    let start = TlsAcceptor::from(c).accept(tcp);
                    match tokio::time::timeout(Duration::from_secs(10), start).await {
                        Ok(Ok(tls)) => drop(tx.send((tls, from)).await),
                        Ok(Err(e)) => tracing::debug!("HTTPS from {from}: {e}"),
                        Err(_) => tracing::debug!("HTTPS from {from}: the TLS start took too long"),
                    }
                });
            }
        }
    });
    let answer = tokio::spawn(async move {
        let _ = axum::serve(Ready(rx), pages).await;
    });
    Open {
        config,
        tasks: [accept, answer],
    }
}

/// The connections that finished the TLS start.
struct Ready(mpsc::Receiver<(TlsStream<TcpStream>, SocketAddr)>);

impl axum::serve::Listener for Ready {
    type Io = TlsStream<TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        match self.0.recv().await {
            Some(c) => c,
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        Ok((ADDRESS, PORT).into())
    }
}

// ---- the helper ----

/// The end of the line that mush adds. mush changes only lines with this end.
const MARK: &str = "# mush: the portal of this computer";
/// The time between two checks.
const EACH: Duration = Duration::from_secs(3);
/// Read the roster, and the hosts file, again after this number of checks.
const REFRESH: u32 = 20;

/// The task of the helper. `roster` gives the roster that the helper checked itself.
pub async fn keep(me: Key, roster: impl Fn() -> Option<Roster> + Send + 'static) {
    let mut want: Option<(String, Id)> = None;
    let mut client: Option<(String, reqwest::Client)> = None;
    // The line that the hosts file has. `None`: not known, for example after a crash.
    let mut now: Option<Option<String>> = None;
    // Two bad checks remove the line. At the start, one is enough.
    let mut bad = 1;
    let mut told = String::new();
    for n in (0..REFRESH).cycle() {
        let refresh = n == 0;
        if refresh {
            want = roster().and_then(|r| Some((policy::portal_name(&r, &me)?, r.mesh)));
        }
        let mut good = false;
        if let Some((name, mesh)) = &want {
            if client.as_ref().is_none_or(|(n, _)| n != name) {
                client = new_client(name).ok().map(|c| (name.clone(), c));
            }
            if let Some((_, c)) = &client {
                good = answers(c, name, mesh).await;
            }
        }
        bad = if good { 0 } else { (bad + 1).min(2) };
        let line = match &want {
            Some((name, _)) if good => Some(Some(name.clone())),
            // One bad check: change nothing yet.
            Some(_) if bad < 2 => now.clone(),
            _ => Some(None),
        };
        if let Some(line) = line
            && (refresh || now.as_ref() != Some(&line))
        {
            match change(line.as_deref(), false) {
                Ok(()) => {
                    if now.as_ref() != Some(&line) {
                        match &line {
                            Some(name) => tracing::info!("{name} goes to this computer"),
                            None => tracing::info!("no name goes to the portal of this computer"),
                        }
                    }
                    now = Some(line);
                    told.clear();
                }
                Err(e) => {
                    now = None;
                    let text = format!("{e:#}");
                    if text != told {
                        tracing::warn!("cannot change the hosts file: {text}");
                        told = text;
                    }
                }
            }
        }
        tokio::time::sleep(EACH).await;
    }
}

fn new_client(name: &str) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .resolve(name, (ADDRESS, PORT).into())
        .redirect(reqwest::redirect::Policy::none())
        // A new connection each time, so the check includes the listener.
        .pool_max_idle_per_host(0)
        .timeout(Duration::from_secs(3))
        // `mushd` checked the name and the time. A private CA can be only in the store of the
        // user, so the helper cannot check the issuer. The browser does.
        .danger_accept_invalid_certs(true)
        .build()?)
}

/// Does the `mushd` of this mesh answer for the name?
async fn answers(c: &reqwest::Client, name: &str, mesh: &Id) -> bool {
    let get = async {
        let r = c.get(format!("https://{name}/api/b/hello")).send().await?;
        r.error_for_status()?.bytes().await
    };
    let Ok(body) = get.await else {
        return false;
    };
    serde_json::from_slice::<serde_json::Value>(&body)
        .is_ok_and(|v| v["mesh"]["id"] == mesh.to_string())
}

/// Removes the line when the helper stops, and at `mush uninstall`. After this call, this
/// process does not add it again.
pub fn clear() {
    if let Err(e) = change(None, true) {
        tracing::warn!("cannot change the hosts file: {e:#}");
    }
}

fn hosts_file() -> PathBuf {
    // For tests. Only an administrator can set it for the service.
    if let Some(p) = std::env::var_os("MUSH_HOSTS_FILE") {
        return p.into();
    }
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        PathBuf::from(root).join(r"System32\drivers\etc\hosts")
    } else {
        "/etc/hosts".into()
    }
}

fn change(name: Option<&str>, last: bool) -> Result<()> {
    static STOPPED: Mutex<bool> = Mutex::new(false);
    let mut stopped = STOPPED.lock().unwrap_or_else(|e| e.into_inner());
    if *stopped {
        return Ok(());
    }
    *stopped = last;
    let path = hosts_file();
    let old = match fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && name.is_none() => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    let mut new = without(&old);
    if let Some(name) = name {
        if has_name(&new, name) {
            // Someone else controls the name. Two lines for one name are not clear.
            if new != old {
                write(&path, &new)?;
            }
            bail!("a different line in {} has {name}", path.display());
        }
        new = with(&new, name);
    }
    if new != old {
        write(&path, &new)?;
    }
    Ok(())
}

/// Writes in place: a rename loses the rights of the file, and it fails in a container. The
/// file never gets empty, because the old bytes go away only after the new ones are there.
fn write(path: &PathBuf, bytes: &[u8]) -> Result<()> {
    let go = || -> std::io::Result<()> {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        f.rewind()?;
        f.write_all(bytes)?;
        f.set_len(bytes.len() as u64)?;
        f.sync_all()
    };
    go().with_context(|| format!("cannot write {}", path.display()))
}

fn ours(line: &[u8]) -> bool {
    line.trim_ascii_end().ends_with(MARK.as_bytes())
}

/// The file with no line of mush. All other bytes stay.
fn without(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for line in text.split_inclusive(|b| *b == b'\n') {
        if !ours(line) {
            out.extend_from_slice(line);
        } else if !line.ends_with(b"\n") {
            // The file had no newline at the end, so `with` added this one.
            if out.ends_with(b"\n") {
                out.pop();
            }
            if out.ends_with(b"\r") {
                out.pop();
            }
        }
    }
    out
}

/// The file with the line of mush at the end.
fn with(text: &[u8], name: &str) -> Vec<u8> {
    let windows = text.windows(2).any(|w| w == b"\r\n") || (text.is_empty() && cfg!(windows));
    let newline = if windows { "\r\n" } else { "\n" };
    let line = format!("{ADDRESS} {name} {MARK}");
    let mut out = text.to_vec();
    if text.is_empty() || text.ends_with(b"\n") {
        out.extend_from_slice(format!("{line}{newline}").as_bytes());
    } else {
        out.extend_from_slice(format!("{newline}{line}").as_bytes());
    }
    out
}

/// Does a line that is not a comment give this name?
fn has_name(text: &[u8], name: &str) -> bool {
    String::from_utf8_lossy(text).lines().any(|l| {
        l.split('#')
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .skip(1)
            .any(|n| n.eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{CertificateParams, KeyPair};

    #[test]
    fn the_hosts_file_comes_back_the_same() {
        for text in [
            "",
            "127.0.0.1 localhost\n",
            "127.0.0.1 localhost",
            "\u{feff}# a comment\r\n127.0.0.1 x\r\n",
            "\u{feff}# a comment\r\n127.0.0.1 x",
            "a\n\n\n",
        ] {
            let on = with(text.as_bytes(), "mush.example.com");
            assert_eq!(
                on.windows(MARK.len())
                    .filter(|w| *w == MARK.as_bytes())
                    .count(),
                1
            );
            assert!(has_name(&on, "MUSH.example.com"), "{text:?}");
            assert_eq!(without(&on), text.as_bytes(), "{text:?}");
        }
        // Bytes that are not UTF-8 stay too.
        let odd = b"# caf\xe9\r\n1.2.3.4 b\r\n";
        assert_eq!(without(&with(odd, "a.b")), odd);
    }

    #[test]
    fn a_line_after_ours_stays() {
        let mut on = with(b"1.2.3.4 a\n", "mush.example.com");
        on.extend_from_slice(b"5.6.7.8 b\n");
        assert_eq!(without(&on), b"1.2.3.4 a\n5.6.7.8 b\n");
    }

    #[test]
    fn a_different_line_with_the_name() {
        assert!(has_name(
            b"1.2.3.4 a mush.example.com # x\n",
            "mush.example.com"
        ));
        assert!(!has_name(
            b"# 1.2.3.4 mush.example.com\n",
            "mush.example.com"
        ));
        assert!(!has_name(
            b"1.2.3.4 not-mush.example.com\n",
            "mush.example.com"
        ));
    }

    fn cert(names: &[&str], days: i64) -> (String, String) {
        let key = KeyPair::generate().unwrap();
        let mut p = CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
            .unwrap();
        let now = time::OffsetDateTime::now_utc();
        p.not_before = now - time::Duration::days(10);
        p.not_after = now + time::Duration::days(days);
        (p.self_signed(&key).unwrap().pem(), key.serialize_pem())
    }

    #[test]
    fn only_a_good_certificate() {
        let ok = |c: &str, k: &str, n: &str| load(c.as_bytes(), k.as_bytes(), n).is_ok();
        let (c, k) = cert(&["mush.example.com"], 5);
        assert!(ok(&c, &k, "mush.example.com"));
        assert!(!ok(&c, &k, "other.example.com"));
        assert!(!ok("", &k, "mush.example.com"));
        assert!(!ok(&c, "", "mush.example.com"));
        let (c2, k2) = cert(&["*.example.com"], 5);
        assert!(ok(&c2, &k2, "mush.example.com"));
        assert!(
            !ok(&c, &k2, "mush.example.com"),
            "a key of a different certificate"
        );
        let (old, k) = cert(&["mush.example.com"], -1);
        assert!(!ok(&old, &k, "mush.example.com"));
    }
}
