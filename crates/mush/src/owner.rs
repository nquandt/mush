//! The commands of the owner.
use anyhow::{Context, Result, bail};
use mush_core::{
    Caps, Key, Kind, MachineState, Root, Roster, Secret,
    keys::{MEETING_BLOCK, check_code},
};
use mush_net::{Dir, InviteToken, Meeting, Net, Node, device, now_ms, recover};
use std::{
    collections::HashMap,
    io::{BufRead, Write},
    time::Duration,
};
use tokio::{task::JoinSet, time::timeout};

/// The code that the installer and the list of machines show.
pub fn machine_code(key: &Key) -> String {
    check_code(&[b"machine", &key.0])
}

/// Asks one question. It returns an empty text if there is no more input.
pub(crate) fn ask(question: &str) -> Result<String> {
    print!("{question} ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

/// The keyboard blocks a thread, so the network needs a different one.
async fn ask_async(question: String) -> Result<String> {
    tokio::task::spawn_blocking(move || ask(&question)).await?
}

pub(crate) fn yes(answer: &str) -> bool {
    matches!(answer.to_lowercase().as_str(), "y" | "yes")
}

fn ask_words() -> Result<Root> {
    println!(
        "CAUTION: The 24 words give full control of the mesh. Type them only on a computer that you trust."
    );
    Ok(Root::from_words(&ask("Type the 24 words:")?)?)
}

pub fn init(dir: &Dir, mesh: &str, device: &str, no_check: bool) -> Result<()> {
    if dir.roster()?.is_some() {
        bail!(
            "this device is already in a mesh ({})",
            dir.path().display()
        );
    }
    let root = Root::generate();
    let words = root.words();
    let list: Vec<&str> = words.split(' ').collect();
    println!("These 24 words are the only way back if you lose all your control devices.");
    println!("Write them on paper. mush does not keep them.\n");
    for (i, row) in list.chunks(4).enumerate() {
        let row: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(j, w)| format!("{:>2}. {w:<10}", i * 4 + j + 1))
            .collect();
        println!("  {}", row.join(" "));
    }
    println!();
    if !no_check {
        for i in mush_core::keys::random::<3>().map(|b| b as usize % 24) {
            let mut tries = 3;
            while ask(&format!("Type word {}:", i + 1))?.to_lowercase() != list[i] {
                tries -= 1;
                if tries == 0 {
                    bail!("the word is not correct. mush did not make a mesh");
                }
                println!("This is not word {}.", i + 1);
            }
        }
    }
    recover::init(&root, dir, mesh, device)?;
    println!("The mesh \"{mesh}\" is ready. This device is \"{device}\".");
    println!("Next: run `mush invite` to add a machine.");
    Ok(())
}

/// Sends the new statements to some machines, and tells the truth about the result.
pub async fn share(node: &Node) {
    match node.share().await {
        0 => println!(
            "No machine is online. The change is saved here. The next mush command sends it."
        ),
        1 => println!("1 machine has the change. It tells the others."),
        n => println!("{n} machines have the change. They tell the others."),
    }
}

pub fn need(node: &Node, caps: Caps) -> Result<()> {
    if !node.roster().caps(&node.key()).has(caps) {
        bail!("this device does not have the right `{caps}`");
    }
    Ok(())
}

pub fn one_machine(r: &Roster, text: &str) -> Result<Key> {
    match r.find_machine(text).as_slice() {
        [one] => Ok(*one),
        [] => bail!("no machine has the name \"{text}\""),
        many => {
            let keys: Vec<String> = many.iter().map(Key::short).collect();
            bail!(
                "{} machines match \"{text}\". Use the start of the key: {}",
                many.len(),
                keys.join(", ")
            )
        }
    }
}

pub async fn invite(
    node: &Node,
    uses: u32,
    hours: u32,
    tags: Vec<String>,
    wait: bool,
) -> Result<()> {
    need(node, Caps::MANAGE)?;
    node.reach(3).await;
    let key = Secret::generate();
    let not_after = now_ms() + u64::from(hours) * 3_600_000;
    node.sign(Kind::InviteOpen {
        key: key.public(),
        uses,
        not_after,
        tags,
    })?;
    let shared = node.share().await;
    let r = node.roster();
    let mut members: Vec<Key> = node
        .connected()
        .into_iter()
        .filter(|k| r.is_machine(k))
        .take(2)
        .collect();
    let wait = wait || shared == 0 || members.is_empty();
    if wait {
        members.truncate(1);
        members.insert(0, node.key());
    }
    let token = InviteToken {
        mesh: r.mesh,
        seed: *key.seed(),
        members,
    };
    println!(
        "Run this on the new computer. It is good for {uses} machine(s) and {hours} hour(s):\n"
    );
    println!("  mush join {}\n", token.text());
    if !wait {
        return Ok(());
    }
    println!("This device accepts the machine. Keep this window open.");
    let work = node.start();
    let wait_for_all = async {
        let mut seen = std::collections::BTreeSet::new();
        loop {
            let r = node.roster();
            let i = r
                .invites
                .get(&key.public())
                .context("the invite is missing")?;
            for k in &i.joined {
                if seen.insert(*k) {
                    println!(
                        "In the mesh: {} ({}), check code {}",
                        r.machines[k].name,
                        k.short(),
                        machine_code(k)
                    );
                }
            }
            if seen.len() >= uses as usize {
                // The machine gets the roster from this device. Give it some time.
                tokio::time::sleep(Duration::from_secs(5)).await;
                return anyhow::Ok(());
            }
            let _ = timeout(Duration::from_secs(1), node.changed()).await;
            if now_ms() > not_after {
                bail!("the invite is too old now");
            }
        }
    };
    tokio::select! {
        r = wait_for_all => r,
        r = work.run() => r,
        _ = tokio::signal::ctrl_c() => Ok(()),
    }
}

/// Closes the invites that `select` chooses. The machines that joined stay.
pub(crate) fn close(node: &Node, select: impl Fn(&mush_core::Invite) -> bool) -> Result<usize> {
    let r = node.roster();
    let open: Vec<_> = r
        .invites
        .iter()
        .filter(|(_, i)| !i.closed && select(i))
        .collect();
    for (key, i) in &open {
        node.sign(Kind::InviteClose {
            key: **key,
            joined: i.joined.iter().copied().collect(),
        })?;
    }
    Ok(open.len())
}

pub async fn close_invites(node: &Node) -> Result<()> {
    need(node, Caps::MANAGE)?;
    node.reach(3).await;
    let n = close(node, |_| true)?;
    println!("Closed {n} invite(s).");
    if n > 0 {
        share(node).await;
    }
    Ok(())
}

pub fn ago(ms: u64) -> String {
    let s = now_ms().saturating_sub(ms) / 1000;
    match s {
        0..=119 => format!("{s} s ago"),
        120..=7199 => format!("{} min ago", s / 60),
        7200..=172_799 => format!("{} h ago", s / 3600),
        _ => format!("{} days ago", s / 86_400),
    }
}

pub async fn ls(node: &Node) -> Result<()> {
    need(node, Caps::VIEW)?;
    let found = node.reach(2).await;
    let r = node.roster();
    let machines: Vec<Key> = r
        .machines
        .iter()
        .filter(|(_, m)| m.state != MachineState::Removed)
        .map(|(k, _)| *k)
        .collect();
    // "Online" is never a guess: dial each machine, 20 at a time.
    // The value is true for a direct path, false for a path through a relay.
    let mut live: HashMap<Key, Option<bool>> = HashMap::new();
    for part in machines.chunks(20) {
        let mut dials = JoinSet::new();
        for k in part.iter().copied().filter(|k| r.is_machine(k)) {
            let node = node.clone();
            dials.spawn(async move {
                let path = node
                    .connect(&k)
                    .await
                    .ok()
                    .map(|c| mush_net::session::is_direct(&c));
                (k, path)
            });
        }
        while let Some(Ok((k, ok))) = dials.join_next().await {
            live.insert(k, ok);
        }
    }
    if machines.is_empty() {
        println!(
            "The mesh \"{}\" has no machines. Run `mush invite` to add one.",
            r.name
        );
        return Ok(());
    }
    if found == 0 {
        println!("No machine answers. This is the last list that this device has.\n");
    }
    let heard = node.heard();
    let mut rows = vec![["NAME", "STATE", "CONTACT", "SYSTEM", "VERSION", "KEY"].map(String::from)];
    let mut new = vec![];
    for k in &machines {
        let m = &r.machines[k];
        let h = heard.get(k);
        let state = match m.state {
            MachineState::New => "new",
            MachineState::Confirmed => "ok",
            MachineState::Hold => "on hold",
            MachineState::Removed => continue,
        };
        if matches!(m.state, MachineState::New | MachineState::Hold) {
            new.push(format!("  {}  {}", m.name, machine_code(k)));
        }
        let contact = match (live.get(k), h) {
            (Some(Some(true)), _) => "reachable now, direct".into(),
            (Some(Some(false)), _) => "reachable now, relay".into(),
            (_, Some(h)) => format!("last news {}", ago(h.at)),
            _ => "no news".into(),
        };
        let (os, version) = h.map_or(("-".into(), "-".into()), |h| {
            (h.presence.os.clone(), h.presence.version.clone())
        });
        rows.push([
            m.name.clone(),
            state.into(),
            contact,
            os,
            version,
            k.short(),
        ]);
    }
    rows[1..].sort();
    print_table(&rows);
    if !new.is_empty() {
        println!(
            "\nNew machines. Compare the check codes, then run `mush confirm <name>`:\n{}",
            new.join("\n")
        );
    }
    if r.machines.values().any(|m| m.state == MachineState::Hold) {
        println!(
            "\nMore machines than the limit used one invite. Confirm the correct ones and remove the others."
        );
    }
    if r.controllers
        .values()
        .filter(|c| !c.removed && c.caps.has(Caps::MANAGE))
        .count()
        == 1
    {
        println!(
            "\nOnly one device can manage this mesh. Add a second one, or keep the 24 words safe."
        );
    }
    if r.controllers.values().any(|c| c.contested) {
        println!(
            "\nWARNING: Two control devices removed each other. Run `mush recover` with the 24 words to decide."
        );
    }
    Ok(())
}

pub fn print_table<const N: usize>(rows: &[[String; N]]) {
    let width: [usize; N] =
        std::array::from_fn(|i| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0));
    for r in rows {
        let line: Vec<String> = r
            .iter()
            .zip(width)
            .map(|(c, w)| format!("{c:<w$}"))
            .collect();
        println!("{}", line.join("  ").trim_end());
    }
}

pub async fn confirm(node: &Node, names: &[String], all: bool) -> Result<()> {
    need(node, Caps::MANAGE)?;
    node.reach(3).await;
    let r = node.roster();
    let keys: Vec<Key> = if all {
        r.machines
            .iter()
            .filter(|(_, m)| m.state == MachineState::New)
            .map(|(k, _)| *k)
            .collect()
    } else {
        names
            .iter()
            .map(|n| one_machine(&r, n))
            .collect::<Result<_>>()?
    };
    if keys.is_empty() {
        bail!("no machine to confirm. Give a name, or use --all");
    }
    // One statement has a size limit of 8 KiB.
    for part in keys.chunks(200) {
        node.sign(Kind::MachineConfirm {
            keys: part.to_vec(),
        })?;
    }
    println!("Confirmed {} machine(s).", keys.len());
    share(node).await;
    Ok(())
}

pub async fn rename(node: &Node, machine: &str, new: String) -> Result<()> {
    need(node, Caps::MANAGE)?;
    node.reach(3).await;
    let r = node.roster();
    let key = one_machine(&r, machine)?;
    if r.machines
        .iter()
        .any(|(k, m)| *k != key && m.name == new && m.state != MachineState::Removed)
    {
        bail!("a different machine has the name \"{new}\"");
    }
    node.sign(Kind::MachineLabel {
        key,
        name: Some(new.clone()),
        tags: None,
    })?;
    println!("The machine \"{machine}\" is now \"{new}\".");
    share(node).await;
    Ok(())
}

pub async fn rm(node: &Node, text: &str, no_questions: bool) -> Result<()> {
    need(node, Caps::MANAGE)?;
    node.reach(3).await;
    let r = node.roster();
    let machine = match r.find_machine(text).len() {
        0 => None,
        _ => Some(one_machine(&r, text)?),
    };
    let same =
        |k: &Key, name: &str| name == text || text.len() >= 8 && k.to_string().starts_with(text);
    let device: Vec<Key> = r
        .controllers
        .iter()
        .filter(|(k, c)| !c.removed && same(k, &c.name))
        .map(|(k, _)| *k)
        .collect();
    if device.len() > 1 {
        bail!(
            "{} control devices match \"{text}\". Use the start of the key",
            device.len()
        );
    }
    let device = device.first().copied();
    if machine.is_none() && device.is_none() {
        bail!("no machine or control device has the name \"{text}\"");
    }
    if device == Some(node.key()) {
        bail!(
            "this is the device that you use now. Remove it with a different control device, or with `mush recover`"
        );
    }
    match (machine, device) {
        (Some(_), Some(_)) => {
            println!("\"{text}\" is a machine and also a control device. mush removes both keys.")
        }
        (Some(_), None) => println!("\"{text}\" is a machine."),
        _ => println!("\"{text}\" is a control device."),
    }
    if !no_questions
        && !yes(&ask_async("It can never return with the same key. Remove it? (y/n)".into()).await?)
    {
        bail!("stopped. Nothing changed");
    }

    let mut caps = Caps::NONE;
    if let Some(key) = device {
        caps = r.caps(&key);
        let last_good = last_good(node, &key, no_questions).await?;
        let store = node.store();
        // Only if the owner trusts the newest statement. If not, a thief can have made both ends.
        let trusted = last_good == store.last_of(&key).map(|s| s.id);
        let (again, lost) = match trusted {
            true => store.rescue(&key, last_good),
            false if caps.has(Caps::MANAGE) => (
                vec![],
                store.outside(&key, store.last_of(&key).map(|s| s.id)),
            ),
            false => (vec![], vec![]),
        };
        // The right of this device can come from a statement that the removal cancels.
        let mut test = store.clone();
        for kind in again.iter().cloned() {
            test.sign(node.secret(), kind)?;
        }
        test.sign(node.secret(), Kind::ControllerRemove { key, last_good })?;
        if !test.roster().caps(&node.key()).has(Caps::MANAGE) {
            bail!(
                "this removal also takes the rights of the device that you use now. Nothing changed. Use a different control device, or `mush recover` with the 24 words"
            );
        }
        for kind in again {
            node.sign(kind)?;
        }
        node.sign(Kind::ControllerRemove { key, last_good })?;
        if !lost.is_empty() {
            println!(
                "CAUTION: The device made different changes at the same time, for example after a restore of a backup. These changes have no effect now. Make them again if you need them:"
            );
            for s in lost {
                println!("  - {}", describe(&s.kind, &r));
            }
        }
    }
    // A thief can have an open invite on the disk.
    let used = |i: &mush_core::Invite| {
        device == Some(i.by) || machine.is_some_and(|m| i.joined.contains(&m))
    };
    let invites = close(node, used)?;
    if let Some(key) = machine {
        node.sign(Kind::MachineRemove { key })?;
    }
    println!("Removed \"{text}\". Closed {invites} invite(s).");
    // Do not wait for the 24 words: the machines must hear about the removal now.
    share(node).await;
    match next_meeting_key(node, caps.has(Caps::MANAGE), no_questions).await {
        Ok(()) => _ = node.share().await,
        Err(e) => {
            println!("CAUTION: The meeting key did not change: {e:#}");
            println!(
                "The removed device cannot connect. But it can block the record that `mush recover` needs."
            );
        }
    }
    Ok(())
}

/// The last statement of a lost control device that the owner trusts.
async fn last_good(node: &Node, key: &Key, no_questions: bool) -> Result<Option<mush_core::Id>> {
    let store = node.store();
    let mut chain = vec![];
    let mut at = store.last_of(key);
    while let Some(s) = at {
        chain.push(s);
        at = store.get(&s.prev).filter(|_| s.seq > 0);
    }
    if chain.is_empty() || no_questions {
        return Ok(chain.first().map(|s| s.id));
    }
    println!("The device signed these statements. The newest one is first:");
    for (i, s) in chain.iter().take(20).enumerate() {
        println!("  {:>2}. {}", i + 1, describe(&s.kind, &node.roster()));
    }
    println!(
        "Did somebody else use the device? Type the number of the newest statement that is yours."
    );
    let answer = ask_async("Type 0 if none is yours. Press Enter if all are yours:".into()).await?;
    let n: usize = if answer.is_empty() {
        1
    } else {
        answer.parse().context("this is not a number")?
    };
    if n > chain.len() {
        bail!("the list has only {} statements", chain.len());
    }
    Ok(n.checked_sub(1).map(|i| chain[i].id))
}

fn describe(k: &Kind, r: &Roster) -> String {
    let machine = |k: &Key| {
        r.machines
            .get(k)
            .map_or_else(|| k.short(), |m| m.name.clone())
    };
    match k {
        Kind::Genesis { name, .. } => format!("made the mesh \"{name}\""),
        Kind::ControllerAdd { name, caps, .. } => {
            format!("added the control device \"{name}\" with {caps}")
        }
        Kind::ControllerRemove { key, .. } => format!("removed the control device {}", key.short()),
        Kind::InviteOpen { uses, .. } => format!("opened an invite for {uses} machine(s)"),
        Kind::InviteClose { .. } => "closed an invite".into(),
        Kind::MachineJoin { name, .. } => format!("the machine \"{name}\" joined"),
        Kind::MachineConfirm { keys } => {
            format!(
                "confirmed {}",
                keys.iter().map(machine).collect::<Vec<_>>().join(", ")
            )
        }
        Kind::MachineRemove { key } => format!("removed the machine \"{}\"", machine(key)),
        Kind::MachineLabel { key, name, tags } => {
            let name = name
                .as_ref()
                .map(|n| format!(" to the name \"{n}\""))
                .unwrap_or_default();
            let tags = tags
                .as_ref()
                .map(|t| format!(" to the tags {}", t.join(", ")))
                .unwrap_or_default();
            format!("changed {}{name}{tags}", key.short())
        }
        Kind::Setting { name, value } => format!("set {name} to {value}"),
        Kind::ReleaseApprove { version, .. } => format!("approved mush {version}"),
        Kind::MeetingNext { number, .. } => format!("changed to meeting key {number}"),
        Kind::PasskeyAdd { name, caps, rp, .. } => {
            format!("added the passkey \"{name}\" for {rp} with {caps}")
        }
        Kind::PasskeyRemove { id } => format!("removed a passkey ({} bytes of ID)", id.len()),
        Kind::Unknown { code, .. } => format!("statement kind {code}, from a newer mush"),
    }
}

/// A removed device knows the meeting key in use, so the mesh changes to the next one.
pub(crate) async fn next_meeting_key(
    node: &Node,
    lost_block: bool,
    no_questions: bool,
) -> Result<()> {
    let number = node.roster().meeting.map_or(0, |m| m.0);
    let next = node
        .meeting_keys()
        .into_iter()
        .find(|k| k.number == number + 1);
    if let Some(k) =
        next.filter(|k| !lost_block && k.number / MEETING_BLOCK == number / MEETING_BLOCK)
    {
        node.sign(Kind::MeetingNext {
            number: k.number,
            check: k.check(),
        })?;
        return Ok(());
    }
    println!("\nThe next block of meeting keys is necessary. mush makes it from the 24 words.");
    if no_questions {
        bail!("no words, because of --yes");
    }
    let root = tokio::task::spawn_blocking(ask_words).await??;
    if root.secret().public() != node.roster().root {
        bail!("these words belong to a different mesh");
    }
    let keys = recover::block(&root, number / MEETING_BLOCK + 1);
    node.add_meeting_keys(&keys)?;
    node.sign_as(
        &root.secret(),
        Kind::MeetingNext {
            number: keys[0].number,
            check: keys[0].check(),
        },
    )?;
    Ok(())
}

pub fn devices(node: &Node) -> Result<()> {
    need(node, Caps::VIEW)?;
    let r = node.roster();
    let mut rows = vec![["NAME", "RIGHTS", "KEY", ""].map(String::from)];
    for (k, c) in &r.controllers {
        let note = match (c.contested, c.removed, *k == node.key()) {
            (true, ..) => "removed by a device that it also removed: the 24 words must decide",
            (_, true, _) => "removed",
            (.., true) => "this device",
            _ => "",
        };
        rows.push([c.name.clone(), c.caps.to_string(), k.short(), note.into()]);
    }
    print_table(&rows);
    Ok(())
}

pub async fn compare(code: &str) -> bool {
    let q = format!("Check code: {code}\nIs the code on the other device the same? (y/n)");
    ask_async(q).await.is_ok_and(|a| yes(&a))
}

pub async fn request(dir: Dir, net: &Net, name: &str) -> Result<()> {
    let request = device::Request {
        key: dir.key()?.public(),
        name: name.into(),
    };
    println!(
        "Run this on a control device that you have:\n\n  mush device approve {}\n",
        request.text()
    );
    println!("Keep this window open.");
    device::wait_for_owner(&dir, net, async |c: &str| compare(c).await).await?;
    println!("This device can now control the mesh.");
    Ok(())
}

pub async fn approve(node: &Node, request: &str, rights: &str) -> Result<()> {
    need(node, Caps::MANAGE)?;
    let request = device::Request::parse(request)?;
    let caps = Caps::parse(rights)
        .filter(|c| *c != Caps::NONE)
        .context("the rights are: view, user, root, manage")?;
    if !node.roster().caps(&node.key()).has(caps) {
        bail!("this device can give only rights that it has");
    }
    node.reach(3).await;
    println!(
        "The new device is \"{}\". It gets these rights: {caps}.",
        request.name
    );
    device::approve(node, &request, caps, async |c: &str| compare(c).await).await?;
    println!("The device \"{}\" is ready.", request.name);
    share(node).await;
    Ok(())
}

pub async fn recover(
    dir: Dir,
    net: &Net,
    meeting: &Meeting,
    name: &str,
    members: &[String],
) -> Result<()> {
    if dir.roster()?.is_some() {
        bail!(
            "this device is already in a mesh ({})",
            dir.path().display()
        );
    }
    let extra = members
        .iter()
        .map(|m| Ok(m.parse::<Key>()?))
        .collect::<Result<Vec<_>>>()?;
    let root = tokio::task::spawn_blocking(ask_words).await??;
    println!("Looking for the mesh...");
    let store = recover::find(&root, net, meeting, &extra).await?;
    let r = store.roster().clone();
    let count = r.machines.keys().filter(|k| r.is_machine(k)).count();
    println!("Found the mesh \"{}\" with {count} machine(s).", r.name);
    let mut remove = vec![];
    for (k, c) in r
        .controllers
        .iter()
        .filter(|(_, c)| !c.removed || c.contested)
    {
        let q = format!(
            "Control device \"{}\" ({}, {}). Do you still have it? (y/n)",
            c.name,
            c.caps,
            k.short()
        );
        if !yes(&ask_async(q).await?) {
            remove.push(*k);
        }
    }
    recover::take_control(&root, &dir, store, name, &remove)?;
    println!(
        "This device \"{name}\" has all rights now. Removed {} old control device(s).",
        remove.len()
    );
    drop(root);
    let node = Node::open(dir, net.clone(), meeting.clone()).await?;
    node.reach(5).await;
    share(&node).await;
    node.close().await;
    Ok(())
}

/// `mush set NAME VALUE`: signs a setting of the mesh. An empty value removes it.
pub async fn set(node: &Node, name: &str, value: &str) -> Result<()> {
    need(node, Caps::MANAGE)?;
    use mush_core::policy;
    if name == policy::NAMES && !value.is_empty() && !policy::good_suffix(value.trim_matches('.')) {
        bail!("the name ending has two parts or more, such as home.internal or mesh.example.com");
    }
    if name == policy::PORTAL_NAME && !value.is_empty() {
        policy::parse_portal_name(value).map_err(|e| anyhow::anyhow!(e))?;
    }
    if let Some(label) = name.strip_prefix(policy::ALLOW) {
        if !mush_core::statement::good_name(label) {
            bail!("the label of a rule has only a-z, 0-9 and -, for example allow.web");
        }
        if !value.is_empty() {
            policy::Rule::parse(value).map_err(|e| anyhow::anyhow!(e))?;
        }
    }
    #[cfg(feature = "mailbox")]
    if name == crate::mailbox::SETTING && !value.is_empty() {
        crate::mailbox::parse(value)?;
    }
    let mut shown = value.to_string();
    if let Some(label) = name.strip_prefix("relay.") {
        if label == "public" {
            if !matches!(value, "" | "on" | "off") {
                bail!("relay.public is on or off");
            }
        } else if !mush_core::statement::good_name(label) {
            bail!("the label of a relay has only a-z, 0-9 and -, for example relay.home");
        } else if !value.is_empty() {
            let c = mush_net::relays::parse(value).map_err(|e| anyhow::anyhow!(e))?;
            if c.auth_token.is_some() {
                shown = format!("{} with a token", c.url);
            }
        }
    }
    node.reach(3).await;
    node.sign(Kind::Setting {
        name: name.into(),
        value: value.into(),
    })?;
    if value.is_empty() {
        println!("Removed {name}.");
    } else {
        match shown.char_indices().nth(60) {
            Some((end, _)) => println!(
                "Set {name} to {}... ({} characters).",
                &shown[..end],
                shown.len()
            ),
            None => println!("Set {name} to {shown}."),
        }
    }
    share(node).await;
    Ok(())
}

/// `mush names`: the name, the local address and the allowed ports of each machine.
pub async fn names(node: &Node) -> Result<()> {
    use mush_core::policy;
    node.reach(3).await;
    let r = node.roster();
    let suffix = policy::suffix(&r);
    println!(
        "Name ending: {}",
        suffix
            .as_deref()
            .unwrap_or("none. Set it with `mush set names home.internal`")
    );
    if let Some(v) = r
        .settings
        .get(policy::PORTAL_NAME)
        .filter(|v| !v.is_empty())
    {
        println!("Name of the portal and its machines: {v}");
    }
    let rules = policy::rules(&r);
    if rules.is_empty() {
        println!("Rules: none. No machine can open a port on a different machine.");
    }
    for (k, v) in r
        .settings
        .iter()
        .filter(|(k, v)| k.starts_with(policy::ALLOW) && !v.is_empty())
    {
        let good = if policy::Rule::parse(v).is_ok() {
            ""
        } else {
            "  (wrong, no effect)"
        };
        println!("{k}: {v}{good}");
    }
    let addresses = policy::local_addresses(&r);
    println!();
    println!("{:<30} {:<16} PORTS OPEN TO IT", "NAME", "ADDRESS");
    for (key, ip) in &addresses {
        let name = policy::full_name(&r, key).unwrap_or_else(|| r.machines[key].name.clone());
        let mut ranges: Vec<(u16, u16)> = addresses
            .keys()
            .filter_map(|from| policy::reachable(&r, from).remove(key))
            .flatten()
            .collect();
        ranges.sort_unstable();
        ranges.dedup();
        let ports: Vec<String> = ranges
            .iter()
            .map(|(a, b)| {
                if a == b {
                    a.to_string()
                } else {
                    format!("{a}-{b}")
                }
            })
            .collect();
        println!(
            "{name:<30} {ip:<16} {}",
            if ports.is_empty() {
                "-".into()
            } else {
                ports.join(",")
            }
        );
    }
    Ok(())
}
