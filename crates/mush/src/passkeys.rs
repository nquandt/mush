//! `mush passkey`: the passkeys of browsers that are controllers. See section 9.1 of the architecture.
use crate::owner::{compare, need, print_table, share};
use anyhow::{Context, Result, bail};
use mush_core::{Caps, Kind, passkey::Request};
use mush_net::Node;

pub fn list(node: &Node) -> Result<()> {
    need(node, Caps::VIEW)?;
    let r = node.roster();
    let mut rows = vec![["NAME", "RIGHTS", "SITE", "ID", ""].map(String::from)];
    for (id, p) in &r.passkeys {
        let note = if p.removed { "removed" } else { "" };
        rows.push([
            p.name.clone(),
            p.caps.to_string(),
            p.rp.clone(),
            hex(&id[..id.len().min(6)]),
            note.into(),
        ]);
    }
    if rows.len() == 1 {
        println!("No passkeys. In the portal, select \"Add this browser\".");
        return Ok(());
    }
    print_table(&rows);
    Ok(())
}

pub async fn approve(node: &Node, request: &str, rights: &str) -> Result<()> {
    need(node, Caps::MANAGE)?;
    let request = Request::from_text(request).context("this is not a passkey request")?;
    let caps = Caps::parse(rights)
        .filter(|c| *c != Caps::NONE)
        .context("the rights are: view, user, root, manage")?;
    if !node.roster().caps(&node.key()).has(caps) {
        bail!("this device can give only rights that it has");
    }
    if node.roster().passkeys.contains_key(&request.id) {
        bail!("this passkey is already in the roster");
    }
    node.reach(3).await;
    println!(
        "The browser is \"{}\" at {}. Its passkey gets these rights: {caps}.",
        request.name, request.origin
    );
    if !compare(&request.code(node.roster().mesh)).await {
        bail!("the codes are not the same, so this device did nothing");
    }
    node.sign(Kind::PasskeyAdd {
        id: request.id,
        public: request.public,
        rp: request.rp,
        origins: vec![request.origin],
        name: request.name.clone(),
        caps,
    })?;
    println!(
        "The passkey \"{}\" is ready. The browser can sign in now.",
        request.name
    );
    share(node).await;
    Ok(())
}

pub async fn remove(node: &Node, name: &str) -> Result<()> {
    need(node, Caps::MANAGE)?;
    node.reach(3).await;
    let r = node.roster();
    let found: Vec<_> = r
        .passkeys
        .iter()
        .filter(|(id, p)| !p.removed && (p.name == name || hex(id).starts_with(name)))
        .map(|(id, p)| (id.clone(), p.name.clone()))
        .collect();
    let (id, name) = match found.as_slice() {
        [one] => one.clone(),
        [] => bail!("no passkey has the name or ID \"{name}\""),
        _ => bail!(
            "more than one passkey has the name \"{name}\": use the ID from `mush passkey ls`"
        ),
    };
    node.sign(Kind::PasskeyRemove { id })?;
    println!("Removed the passkey \"{name}\". Each machine refuses it when it gets the news.");
    share(node).await;
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
