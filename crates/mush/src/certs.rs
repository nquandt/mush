//! HTTPS with the mesh CA (section 10.1 of the architecture).
//!
//! The chain has three levels:
//! 1. The mesh CA. A controller keeps its key. It is valid only for the name ending.
//! 2. The CA of one machine. The controller signs it for the public TLS key that the machine
//!    gives in its presence record. It is valid only for the name of that machine.
//! 3. A short server certificate. The machine makes it itself, so no online CA is necessary.
//!
//! The settings:
//! - `ca`: the certificate of the mesh CA (base64 DER).
//! - `cert.<machine key>`: the CA certificate of that machine (base64 DER).
//! - `https.<machine name>`: a local port. That machine ends HTTPS on port 443 of the mesh
//!   and sends the requests to the local port.
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use mush_core::{Key, Roster, policy};
use mush_net::Node;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
    GeneralSubtree, IsCa, Issuer, KeyPair, KeyUsagePurpose, NameConstraints,
    PKCS_ECDSA_P256_SHA256, PublicKeyData, SubjectPublicKeyInfo,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use time::OffsetDateTime;
use tokio::net::TcpListener;
use tokio_rustls::{TlsAcceptor, rustls};

pub const CA: &str = "ca";
pub const CERT: &str = "cert.";
pub const HTTPS: &str = "https.";
/// The private key of the mesh CA, in the folder of the controller.
const CA_KEY: &str = "ca.key";
/// The private TLS key of a machine, in its folder.
const TLS_KEY: &str = "tls.key";
const HTTPS_PORT: u16 = 443;

/// The TLS setup and the local port, that the listener reads for each connection.
type Shared = Arc<Mutex<Option<(Arc<rustls::ServerConfig>, u16)>>>;

const DAY: time::Duration = time::Duration::days(1);
/// The mesh CA. The owner installs it on each machine with a browser, so it lives long.
const CA_LIFE: time::Duration = time::Duration::days(3650);
/// The CA of one machine. The controller signs a new one with `mush ca sign`.
const MACHINE_LIFE: time::Duration = time::Duration::days(397);
/// The server certificate. The machine makes a new one each day.
const SERVER_LIFE: time::Duration = time::Duration::days(7);

fn name(text: &str) -> DistinguishedName {
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, text);
    dn
}

fn new_key() -> Result<KeyPair> {
    Ok(KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?)
}

fn key_from(pem: &[u8]) -> Result<KeyPair> {
    Ok(KeyPair::from_pem(std::str::from_utf8(pem)?)?)
}

/// The mesh CA, for the name ending `suffix`.
pub fn make_ca(mesh: &str, suffix: &str, key: &KeyPair) -> Result<Vec<u8>> {
    let mut p = CertificateParams::default();
    p.distinguished_name = name(&format!("mush {mesh} CA"));
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(1));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    p.name_constraints = Some(NameConstraints {
        permitted_subtrees: vec![GeneralSubtree::DnsName(suffix.into())],
        excluded_subtrees: vec![],
    });
    let now = OffsetDateTime::now_utc();
    p.not_before = now - DAY;
    p.not_after = now + CA_LIFE;
    Ok(p.self_signed(key)?.der().to_vec())
}

/// The CA of one machine. It is valid only for `full_name`.
pub fn make_machine_ca(
    ca: &[u8],
    ca_key: &KeyPair,
    spki: &[u8],
    full_name: &str,
) -> Result<Vec<u8>> {
    let issuer = Issuer::from_ca_cert_der(&ca.to_vec().into(), ca_key)?;
    let mut p = CertificateParams::default();
    p.distinguished_name = name(&format!("mush {full_name}"));
    p.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    p.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    p.name_constraints = Some(NameConstraints {
        permitted_subtrees: vec![GeneralSubtree::DnsName(full_name.into())],
        excluded_subtrees: vec![],
    });
    p.use_authority_key_identifier_extension = true;
    let now = OffsetDateTime::now_utc();
    p.not_before = now - DAY;
    p.not_after = now + MACHINE_LIFE;
    let public =
        SubjectPublicKeyInfo::from_der(spki).context("the TLS key of the machine is wrong")?;
    Ok(p.signed_by(&public, &issuer)?.der().to_vec())
}

/// A server certificate for `full_name`, which the machine signs with its own CA.
pub fn make_server(machine_ca: &[u8], key: &KeyPair, full_name: &str) -> Result<Vec<u8>> {
    let issuer = Issuer::from_ca_cert_der(&machine_ca.to_vec().into(), key)?;
    let mut p = CertificateParams::new(vec![full_name.to_string()])?;
    p.distinguished_name = name(full_name);
    p.is_ca = IsCa::ExplicitNoCa;
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    p.use_authority_key_identifier_extension = true;
    let now = OffsetDateTime::now_utc();
    p.not_before = now - time::Duration::hours(1);
    p.not_after = now + SERVER_LIFE;
    Ok(p.signed_by(key, &issuer)?.der().to_vec())
}

fn setting(r: &Roster, name: &str) -> Option<Vec<u8>> {
    r.settings
        .get(name)
        .filter(|v| !v.is_empty())
        .and_then(|v| B64.decode(v.trim()).ok())
}

pub fn pem(der: &[u8]) -> String {
    let body = B64.encode(der);
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|c| std::str::from_utf8(c).expect("base64 is ASCII"))
        .collect();
    format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        lines.join("\n")
    )
}

// ---- the machine ----

/// The TLS key of this machine. The first call makes it.
fn machine_key(node: &Node) -> Result<KeyPair> {
    if let Some(pem) = node.dir().private_file(TLS_KEY)? {
        return key_from(&pem);
    }
    let key = new_key()?;
    node.dir()
        .set_private_file(TLS_KEY, key.serialize_pem().as_bytes())?;
    Ok(key)
}

/// What this machine serves now.
#[derive(PartialEq)]
struct Want {
    full_name: String,
    machine_ca: Vec<u8>,
}

/// The task of `mushd`. It gives the public TLS key when the mesh has a CA, makes the server
/// certificate, and ends HTTPS on port 443 when the setting `https.<name>` is there.
pub async fn run(node: Node) {
    let config: Shared = Arc::default();
    let mut key: Option<KeyPair> = None;
    let mut made: Option<(Want, OffsetDateTime)> = None;
    let mut listening = false;
    let mut told = String::new();
    loop {
        let result: Result<()> = async {
            let r = node.roster();
            if setting(&r, CA).is_none() {
                return Ok(());
            }
            if key.is_none() {
                let k = machine_key(&node)?;
                node.set_tls(k.subject_public_key_info());
                key = Some(k);
            }
            let k = key.as_ref().expect("set above");
            let me = node.key();
            let want = match (
                policy::full_name(&r, &me),
                setting(&r, &format!("{CERT}{me}")),
            ) {
                (Some(full_name), Some(machine_ca)) => Want {
                    full_name,
                    machine_ca,
                },
                _ => {
                    *config.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    return Ok(());
                }
            };
            let port = r
                .machines
                .get(&me)
                .and_then(|m| r.settings.get(&format!("{HTTPS}{}", m.name)))
                .and_then(|v| v.trim().parse::<u16>().ok());
            let Some(port) = port else {
                node.set_local_port(HTTPS_PORT, None);
                *config.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return Ok(());
            };
            let now = OffsetDateTime::now_utc();
            let old = made
                .as_ref()
                .is_none_or(|(w, at)| *w != want || now - *at > DAY);
            if old {
                let server = make_server(&want.machine_ca, k, &want.full_name).context(
                    "the CA certificate of this machine does not agree with its TLS key",
                )?;
                let chain = vec![server.into(), want.machine_ca.clone().into()];
                let private = rustls::pki_types::PrivatePkcs8KeyDer::from(k.serialize_der());
                let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
                let c = rustls::ServerConfig::builder_with_provider(provider)
                    .with_safe_default_protocol_versions()?
                    .with_no_client_auth()
                    .with_single_cert(chain, private.into())?;
                tracing::info!("HTTPS for {} goes to local port {port}", want.full_name);
                made = Some((want, now));
                *config.lock().unwrap_or_else(|e| e.into_inner()) = Some((Arc::new(c), port));
            } else if let Some((_, p)) = config.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                *p = port;
            }
            if !listening {
                let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
                node.set_local_port(HTTPS_PORT, Some(listener.local_addr()?.port()));
                tokio::spawn(serve(listener, config.clone()));
                listening = true;
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => told.clear(),
            Err(e) => {
                let text = format!("{e:#}");
                if text != told {
                    tracing::warn!("HTTPS: {text}");
                    told = text;
                }
            }
        }
        tokio::select! {
            _ = node.changed() => {}
            _ = tokio::time::sleep(Duration::from_secs(600)) => {}
        }
    }
}

/// Ends HTTPS from the mesh, and sends the bytes to the local port.
async fn serve(listener: TcpListener, config: Shared) {
    loop {
        let Ok((tcp, _)) = listener.accept().await else {
            continue;
        };
        let Some((c, port)) = config.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            continue;
        };
        tokio::spawn(async move {
            let result: Result<()> = async {
                let mut tls =
                    tokio::time::timeout(Duration::from_secs(10), TlsAcceptor::from(c).accept(tcp))
                        .await
                        .context("the TLS start took too long")??;
                let mut local = tokio::net::TcpStream::connect(("127.0.0.1", port))
                    .await
                    .with_context(|| format!("nothing listens on port {port}"))?;
                tokio::io::copy_bidirectional(&mut tls, &mut local).await?;
                Ok(())
            }
            .await;
            if let Err(e) = result {
                tracing::debug!("HTTPS connection: {e:#}");
            }
        });
    }
}

// ---- the owner ----

/// `mush ca init`: makes the mesh CA. The key stays on this control device.
pub async fn init(node: &Node) -> Result<()> {
    crate::owner::need(node, mush_core::Caps::MANAGE)?;
    node.reach(3).await;
    let r = node.roster();
    let suffix =
        policy::suffix(&r).context("set the name ending first: mush set names home.internal")?;
    if setting(&r, CA).is_some() {
        bail!("the mesh has a CA. Use `mush ca sign` for the machines");
    }
    if node.dir().private_file(CA_KEY)?.is_some() {
        bail!("this device has a CA key, but the mesh has no CA. Remove {CA_KEY} by hand first");
    }
    let key = new_key()?;
    let ca = make_ca(&r.name, &suffix, &key)?;
    node.dir()
        .set_private_file(CA_KEY, key.serialize_pem().as_bytes())?;
    crate::owner::set(node, CA, &B64.encode(&ca)).await?;
    println!("The mesh CA is for *.{suffix}. Its key is only on this device.");
    println!("Next: `mush ca sign` signs a certificate for each machine.");
    Ok(())
}

/// `mush ca sign`: signs a CA certificate for each machine that gave its TLS key.
pub async fn sign(node: &Node, only: &[String]) -> Result<()> {
    crate::owner::need(node, mush_core::Caps::MANAGE)?;
    node.reach(3).await;
    let r = node.roster();
    let ca = setting(&r, CA).context("the mesh has no CA. Make one with `mush ca init`")?;
    let key = key_from(
        &node
            .dir()
            .private_file(CA_KEY)?
            .context("the key of the mesh CA is on a different control device")?,
    )?;
    let heard = node.heard();
    let mut done = 0;
    for (k, m) in r.machines.iter().filter(|(k, _)| r.is_machine(k)) {
        if !only.is_empty() && !only.contains(&m.name) {
            continue;
        }
        let Some(full_name) = policy::full_name(&r, k) else {
            continue;
        };
        let Some(spki) = heard
            .get(k)
            .map(|h| h.presence.tls.clone())
            .filter(|t| !t.is_empty())
        else {
            println!(
                "{}: no TLS key yet. The machine must be on, with mush 0.2 or later.",
                m.name
            );
            continue;
        };
        if have(&r, k, &spki, &full_name) {
            println!("{}: the certificate is current.", m.name);
            continue;
        }
        let cert = make_machine_ca(&ca, &key, &spki, &full_name)?;
        node.sign(mush_core::Kind::Setting {
            name: format!("{CERT}{k}"),
            value: B64.encode(&cert),
        })?;
        println!("{}: signed for {full_name}.", m.name);
        done += 1;
    }
    if done > 0 {
        crate::owner::share(node).await;
    }
    Ok(())
}

/// The machine has a certificate for this key and this name, that is valid for 30 days more.
fn have(r: &Roster, k: &Key, spki: &[u8], full_name: &str) -> bool {
    let Some(der) = setting(r, &format!("{CERT}{k}")) else {
        return false;
    };
    let Ok((_, c)) = x509_parser::parse_x509_certificate(&der) else {
        return false;
    };
    let names_ok = c
        .name_constraints()
        .ok()
        .flatten()
        .and_then(|n| n.value.permitted_subtrees.as_ref())
        .is_some_and(|s| {
            s.iter().any(|t| matches!(t.base, x509_parser::extensions::GeneralName::DNSName(d) if d == full_name))
        });
    let left = c.validity().not_after.timestamp() - OffsetDateTime::now_utc().unix_timestamp();
    c.public_key().raw == spki && names_ok && left > 30 * 86400
}

/// `mush ca show`: the mesh CA as PEM, to install on a machine with a browser.
pub async fn show(node: &Node) -> Result<()> {
    let r = node.roster();
    let ca = setting(&r, CA).context("the mesh has no CA. Make one with `mush ca init`")?;
    print!("{}", pem(&ca));
    Ok(())
}

/// `mush ca trust`: installs the mesh CA in the trust store of this computer, after a question.
/// Firefox, Java and containers can have their own list. Then install `mush ca show` there.
pub async fn trust(node: &Node, remove: bool) -> Result<()> {
    let r = node.roster();
    let ca = setting(&r, CA).context("the mesh has no CA. Make one with `mush ca init`")?;
    let suffix = policy::suffix(&r).unwrap_or_default();
    let file = std::env::temp_dir().join(format!("mush-{}-ca.crt", r.mesh));
    std::fs::write(&file, pem(&ca))?;
    let question = if remove {
        format!(
            "Remove the CA of mesh \"{}\" from the trust store of this computer? [y/N]",
            r.name
        )
    } else {
        format!(
            "Trust the CA of mesh \"{}\" on this computer? It can sign certificates only for *.{suffix}. [y/N]",
            r.name
        )
    };
    let answer = tokio::task::spawn_blocking(move || crate::owner::ask(&question)).await??;
    if !crate::owner::yes(&answer) {
        let _ = std::fs::remove_file(&file);
        bail!("nothing changed");
    }
    let result = store::change(&r.name, &file, remove);
    let _ = std::fs::remove_file(&file);
    result?;
    println!(
        "{}",
        if remove {
            "Removed."
        } else {
            "Done. Start the browser again to use it."
        }
    );
    Ok(())
}

mod store {
    use super::*;
    use crate::install::run;
    use std::path::Path;

    /// The name of the certificate in the store of the system.
    #[cfg(any(windows, target_os = "macos"))]
    fn label(mesh: &str) -> String {
        format!("mush {mesh} CA")
    }

    #[cfg(windows)]
    pub fn change(mesh: &str, file: &Path, remove: bool) -> Result<()> {
        // The store of the user. Windows asks the user again in its own window.
        let f = file.to_string_lossy();
        if remove {
            run("certutil", &["-user", "-delstore", "Root", &label(mesh)])?;
        } else {
            run("certutil", &["-user", "-addstore", "Root", &f])?;
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn change(mesh: &str, file: &Path, remove: bool) -> Result<()> {
        let home = std::env::var("HOME").context("no HOME")?;
        let chain = format!("{home}/Library/Keychains/login.keychain-db");
        let f = file.to_string_lossy();
        if remove {
            run(
                "security",
                &["delete-certificate", "-c", &label(mesh), &chain],
            )?;
        } else {
            // macOS asks for the password of the user.
            run(
                "security",
                &["add-trusted-cert", "-r", "trustRoot", "-k", &chain, &f],
            )?;
        }
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn change(mesh: &str, file: &Path, remove: bool) -> Result<()> {
        // Debian and Ubuntu, then Fedora and Arch.
        let (dir, update) = if Path::new("/usr/sbin/update-ca-certificates").exists()
            || Path::new("/usr/bin/update-ca-certificates").exists()
        {
            ("/usr/local/share/ca-certificates", "update-ca-certificates")
        } else if Path::new("/etc/pki/ca-trust/source/anchors").exists() {
            ("/etc/pki/ca-trust/source/anchors", "update-ca-trust")
        } else {
            bail!(
                "this system has no known trust store. Install the file of `mush ca show` by hand"
            );
        };
        let name: String = mesh
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let target = format!("{dir}/mush-{name}.crt");
        if remove {
            std::fs::remove_file(&target)
                .with_context(|| format!("cannot remove {target}. Use sudo"))?;
        } else {
            std::fs::copy(file, &target)
                .with_context(|| format!("cannot write {target}. Use sudo"))?;
        }
        run(update, &[])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::client::danger::ServerCertVerifier;
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};

    fn check(ca: &[u8], chain: &[Vec<u8>], name: &str) -> Result<(), rustls::Error> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(CertificateDer::from(ca.to_vec())).unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let v =
            rustls::client::WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
                .build()
                .unwrap();
        let end = CertificateDer::from(chain[0].clone());
        let middle: Vec<_> = chain[1..]
            .iter()
            .map(|c| CertificateDer::from(c.clone()))
            .collect();
        v.verify_server_cert(
            &end,
            &middle,
            &ServerName::try_from(name.to_string()).unwrap(),
            &[],
            UnixTime::now(),
        )
        .map(|_| ())
    }

    #[test]
    fn chain_and_name_limits() {
        let ca_key = new_key().unwrap();
        let ca = make_ca("s2", "s2.internal", &ca_key).unwrap();
        let machine = new_key().unwrap();
        let machine_ca = make_machine_ca(
            &ca,
            &ca_key,
            &machine.subject_public_key_info(),
            "lin1.s2.internal",
        )
        .unwrap();
        let server = make_server(&machine_ca, &machine, "lin1.s2.internal").unwrap();
        check(
            &ca,
            &[server.clone(), machine_ca.clone()],
            "lin1.s2.internal",
        )
        .unwrap();
        // The certificate is not valid for a different name.
        assert!(check(&ca, &[server, machine_ca.clone()], "win1.s2.internal").is_err());
        // A stolen machine key cannot make a certificate for a different machine.
        let other = make_server(&machine_ca, &machine, "win1.s2.internal").unwrap();
        assert!(check(&ca, &[other, machine_ca.clone()], "win1.s2.internal").is_err());
        // A stolen CA key cannot make a valid certificate outside the name ending.
        let outside = make_machine_ca(
            &ca,
            &ca_key,
            &machine.subject_public_key_info(),
            "bank.example.com",
        )
        .unwrap();
        let fake = make_server(&outside, &machine, "bank.example.com").unwrap();
        assert!(check(&ca, &[fake, outside], "bank.example.com").is_err());
        // The machine CA must be from this key.
        assert!(
            make_server(&machine_ca, &new_key().unwrap(), "lin1.s2.internal").is_ok_and(|s| check(
                &ca,
                &[s, machine_ca.clone()],
                "lin1.s2.internal"
            )
            .is_err())
        );
        assert!(pem(&ca).starts_with("-----BEGIN CERTIFICATE-----\n"));
    }
}
