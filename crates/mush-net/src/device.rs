//! A new control device gets its rights from an old one.
//!
//! The new device shows a request with its public key, and waits. The old device dials it. Then
//! both screens show a check code. The new device fixes its random number with a hash before it
//! sees the number of the old device, so nobody can search for a key that gives the same code.
use crate::{
    DEVICE, Dir, Net, Node,
    wire::{SMALL_FRAME, endpoint_id, receive, receive_within, send},
};
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use mush_core::{
    Caps, Id, Key, Kind, MeetingKey, Statement, Store,
    keys::{check_code, hash, random},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::time::timeout;

const REQUEST: &str = "mushdev1_";
/// A person needs some time to compare the codes.
const ANSWER: Duration = Duration::from_secs(300);
const MAX_WELCOME: usize = 1 << 20;

#[derive(Serialize, Deserialize)]
enum Step {
    Hello {
        mesh: Id,
        number: [u8; 32],
    },
    Number([u8; 32]),
    Yes,
    Welcome {
        statements: Vec<Vec<u8>>,
        meeting: Vec<MeetingKey>,
    },
    Done,
}

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub key: Key,
    pub name: String,
}

impl Request {
    pub fn text(&self) -> String {
        format!(
            "{REQUEST}{}",
            B64.encode(postcard::to_stdvec(self).expect("plain data always encodes"))
        )
    }

    pub fn parse(text: &str) -> Result<Request> {
        let wrong = "this is not a device request. A request starts with `mushdev1_`";
        let body = text.trim().strip_prefix(REQUEST).context(wrong)?;
        postcard::from_bytes(&B64.decode(body).context(wrong)?).context(wrong)
    }
}

fn code(mesh: Id, old: Key, new: Key, a: &[u8; 32], b: &[u8; 32]) -> String {
    check_code(&[&mesh.0, &old.0, &new.0, a, b])
}

/// The new device: waits for the owner. `ask` shows the code, and returns true if it is correct.
pub async fn wait_for_owner(dir: &Dir, net: &Net, ask: impl AsyncFn(&str) -> bool) -> Result<()> {
    if dir.roster()?.is_some() {
        bail!("this device is already in a mesh");
    }
    let me = dir.key()?;
    let ep = net.bind(&me, &[DEVICE]).await?;
    let mut incoming = ep
        .accept()
        .await
        .context("the network endpoint is closed")?;
    let conn = loop {
        if let Ok(Ok(c)) = timeout(Duration::from_secs(10), incoming).await {
            break c;
        }
        incoming = ep
            .accept()
            .await
            .context("the network endpoint is closed")?;
    };
    let old = Key(*conn.remote_id().as_bytes());
    let (mut tx, mut rx) = conn.accept_bi().await?;
    let mine: [u8; 32] = random();
    // First the hash of our number, then the number of the other device, then our number.
    let Step::Number(_) = receive(&mut rx).await? else {
        bail!("a wrong message")
    };
    send(&mut tx, &Step::Number(hash(&mine))).await?;
    let Step::Hello { mesh, number } = receive(&mut rx).await? else {
        bail!("a wrong message")
    };
    send(&mut tx, &Step::Number(mine)).await?;
    if !ask(&code(mesh, old, me.public(), &number, &mine)).await {
        conn.close(1u32.into(), b"the codes are different");
        bail!("stopped: the codes are different");
    }
    send(&mut tx, &Step::Yes).await?;
    let welcome = receive_within(&mut rx, MAX_WELCOME, ANSWER)
        .await
        .context("no answer from the old device")?;
    let Step::Welcome {
        statements,
        meeting,
    } = welcome
    else {
        bail!("a wrong message");
    };
    let mut list = statements.iter().map(|b| Statement::parse(b));
    let genesis = list.next().context("an empty roster")??;
    if genesis.id != mesh {
        bail!("the roster belongs to a different mesh");
    }
    let mut store = Store::new(genesis)?;
    store.insert(list.filter_map(Result::ok).collect::<Vec<_>>());
    if store.roster().caps(&me.public()) == Caps::NONE {
        bail!("the old device did not give any rights");
    }
    dir.set_meeting(&meeting)?;
    dir.create_roster(&store)?;
    send(&mut tx, &Step::Done).await?;
    tx.finish()?;
    let _ = timeout(Duration::from_secs(5), conn.closed()).await;
    ep.close().await;
    Ok(())
}

/// The old device: gives rights to the new one, if `ask` returns true for the code.
pub async fn approve(
    node: &Node,
    request: &Request,
    caps: Caps,
    ask: impl AsyncFn(&str) -> bool,
) -> Result<()> {
    let id = endpoint_id(&request.key).context("the request contains a wrong key")?;
    let conn = timeout(Duration::from_secs(20), node.endpoint().connect(id, DEVICE))
        .await
        .context("the new device does not answer. Is `mush device request` still open on it?")??;
    let (mut tx, mut rx) = conn.open_bi().await?;
    let (mesh, number) = (node.roster().mesh, random());
    send(&mut tx, &Step::Number([0; 32])).await?;
    let Step::Number(promise) = receive(&mut rx).await? else {
        bail!("a wrong message")
    };
    send(&mut tx, &Step::Hello { mesh, number }).await?;
    let Step::Number(theirs) = receive(&mut rx).await? else {
        bail!("a wrong message")
    };
    if hash(&theirs) != promise {
        bail!("the new device changed its number. Do not trust it");
    }
    if !ask(&code(mesh, node.key(), request.key, &number, &theirs)).await {
        conn.close(1u32.into(), b"the codes are different");
        bail!("stopped: no rights given");
    }
    let yes = receive_within(&mut rx, SMALL_FRAME, ANSWER)
        .await
        .context("nobody confirmed the code on the new device")?;
    let Step::Yes = yes else {
        bail!("a wrong message");
    };
    node.sign(Kind::ControllerAdd {
        key: request.key,
        name: request.name.clone(),
        caps,
    })?;
    let store = node.store();
    let others = store.statements().filter(|s| s.id != store.mesh());
    let statements = std::iter::once(store.genesis())
        .chain(others)
        .map(|s| s.bytes().to_vec())
        .collect();
    let meeting = if caps.has(Caps::MANAGE) {
        node.meeting_keys()
    } else {
        node.meeting_key().into_iter().collect()
    };
    send(
        &mut tx,
        &Step::Welcome {
            statements,
            meeting,
        },
    )
    .await?;
    let Step::Done = receive(&mut rx).await? else {
        bail!("a wrong message")
    };
    conn.close(0u32.into(), b"done");
    Ok(())
}
