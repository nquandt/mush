//! Find a mesh with only the 24 words, and make a new control device.
use crate::{
    Dir, Meeting, Net, SYNC,
    wire::{Msg, endpoint_id, receive, send},
};
use anyhow::{Context, Result, bail};
use iroh::endpoint::Connection;
use mush_core::{
    Caps, Key, Kind, MeetingKey, Root, Statement, Store,
    keys::MEETING_BLOCK,
    sync::{Message, unpack},
};
use std::{collections::BTreeSet, time::Duration};
use tokio::{
    task::JoinSet,
    time::{Instant, timeout, timeout_at},
};

/// mush reads the records of this number of blocks.
const BLOCKS: u32 = 4;

/// The meeting keys of one block.
pub fn block(root: &Root, number: u32) -> Vec<MeetingKey> {
    (0..MEETING_BLOCK)
        .map(|i| root.meeting_key(number * MEETING_BLOCK + i))
        .collect()
}

/// Finds the mesh of these words, and gets its roster from all members that answer.
pub async fn find(root: &Root, net: &Net, meeting: &Meeting, extra: &[Key]) -> Result<Store> {
    let mut ids: BTreeSet<Key> = extra.iter().copied().collect();
    let mut errors = 0;
    for b in 0..BLOCKS {
        let mut reads = JoinSet::new();
        for k in block(root, b) {
            let m = meeting.clone();
            reads.spawn(async move { m.read(&k).await });
        }
        while let Some(r) = reads.join_next().await {
            match r? {
                Ok(Some(f)) => ids.extend(f.ids),
                Ok(None) => {}
                Err(_) => errors += 1,
            }
        }
    }
    if ids.is_empty() {
        if errors > 0 {
            bail!("cannot read the public services. Is this computer online?");
        }
        bail!(
            "no member of this mesh wrote a record. Start one machine of the mesh, wait a minute, and try again"
        );
    }
    // The root key is the identity, so each member accepts this device.
    let key = root.secret();
    let ep = net.bind(&key, &[]).await?;
    let mut dials = JoinSet::new();
    for id in ids.iter().filter_map(endpoint_id) {
        let ep = ep.clone();
        dials.spawn(async move {
            let conn = timeout(Duration::from_secs(15), ep.connect(id, SYNC))
                .await
                .context("no answer")??;
            let r = timeout(Duration::from_secs(60), read_roster(&conn))
                .await
                .context("no answer")?;
            conn.close(0u32.into(), b"done");
            r
        });
    }
    let mut store: Option<Store> = None;
    // After the first answer, do not wait long for members that are off.
    let mut end = Instant::now() + Duration::from_secs(90);
    while let Ok(Some(r)) = timeout_at(end, dials.join_next()).await {
        let Ok(Ok(list)) = r else { continue };
        let mut list = list.into_iter();
        // A false member cannot sign a genesis with the root key.
        let Some(genesis) = list.next().filter(|g| g.signer == key.public()) else {
            continue;
        };
        match &mut store {
            Some(s) if s.mesh() == genesis.id => _ = s.insert(list),
            Some(_) => {}
            None => {
                let mut s = Store::new(genesis)?;
                s.insert(list);
                store = Some(s);
                end = Instant::now() + Duration::from_secs(5);
            }
        }
    }
    ep.close().await;
    store.with_context(|| format!("found {} members, but none of them answers now", ids.len()))
}

/// The genesis, and then all other statements.
pub async fn read_roster(conn: &Connection) -> Result<Vec<Statement>> {
    let (mut tx, mut rx) = conn.open_bi().await?;
    send(&mut tx, &Msg::AskGenesis).await?;
    let Msg::Genesis(bytes) = receive(&mut rx).await? else {
        bail!("a wrong answer")
    };
    let genesis = Statement::parse(&bytes)?;
    let empty = Store::new(genesis.clone())?;

    let (mut tx, mut rx) = conn.open_bi().await?;
    send(&mut tx, &Msg::Sync(Message::Top(empty.top_hash()))).await?;
    let mut out = vec![genesis];
    let Msg::Sync(Message::Parts(theirs)) = receive(&mut rx).await? else {
        return Ok(out);
    };
    let (parts, ids) = empty.have(&theirs).context("a wrong answer")?;
    send(&mut tx, &Msg::Sync(Message::Have { parts, ids })).await?;
    loop {
        let Msg::Sync(Message::Statements { list, more }) = receive(&mut rx).await? else {
            bail!("a wrong answer")
        };
        out.extend(unpack(&list));
        if !more {
            break;
        }
    }
    let Msg::Sync(Message::Want(_)) = receive(&mut rx).await? else {
        bail!("a wrong answer")
    };
    send(
        &mut tx,
        &Msg::Sync(Message::Statements {
            list: vec![],
            more: false,
        }),
    )
    .await?;
    Ok(out)
}

/// Makes this device a control device with all rights, and removes the devices in `remove`.
pub fn take_control(
    root: &Root,
    dir: &Dir,
    mut store: Store,
    name: &str,
    remove: &[Key],
) -> Result<()> {
    if dir.roster()?.is_some() {
        bail!("this device is already in a mesh");
    }
    let me = dir.key()?;
    let key = root.secret();
    store.sign(
        &key,
        Kind::ControllerAdd {
            key: me.public(),
            name: name.into(),
            caps: Caps::ALL,
        },
    )?;
    let number = store.roster().meeting.map_or(0, |m| m.0);
    for k in remove {
        let last_good = store.last_of(k).map(|s| s.id);
        for kind in store.rescue(k, last_good).0 {
            store.sign(&key, kind)?;
        }
        store.sign(&key, Kind::ControllerRemove { key: *k, last_good })?;
    }
    // A removed device can know all keys of the block in use, so start the next block.
    let mut in_block = number / MEETING_BLOCK;
    if !remove.is_empty() {
        in_block += 1;
        next_meeting(&mut store, root, in_block * MEETING_BLOCK)?;
    }
    dir.set_meeting(&block(root, in_block))?;
    dir.create_roster(&store)
}

fn next_meeting(store: &mut Store, root: &Root, number: u32) -> Result<()> {
    let check = root.meeting_key(number).check();
    store.sign(&root.secret(), Kind::MeetingNext { number, check })?;
    Ok(())
}

/// Makes a new mesh. The device of this folder gets all rights.
pub fn init(root: &Root, dir: &Dir, mesh: &str, device: &str) -> Result<()> {
    let key = root.secret();
    let me = dir.key()?;
    let mut store = Store::new(Statement::genesis(&key, mesh)?)?;
    store.sign(
        &key,
        Kind::ControllerAdd {
            key: me.public(),
            name: device.into(),
            caps: Caps::ALL,
        },
    )?;
    next_meeting(&mut store, root, 0)?;
    dir.set_meeting(&block(root, 0))?;
    dir.create_roster(&store)
}
