//! One device in the mesh: a machine, or a control device.
use crate::{
    FWD, JOIN, OP, SYNC,
    dir::Dir,
    facts::Facts,
    meeting::{MAX_IDS, Meeting},
    now_ms,
    recover::read_roster,
    session::{self, Handler},
    wire::{
        InviteToken, Msg, PATIENCE, Presence, SMALL_FRAME, endpoint_id, receive, receive_within,
        send,
    },
};
use anyhow::{Context, Result, anyhow, bail};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, Watcher,
    address_lookup::memory::MemoryLookup,
    endpoint::{Connection, RecvStream, RelayStatus, SendStream, presets},
};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use mush_core::{
    Caps, Id, Key, Kind, MachineState, MeetingKey, Refused, Roster, Secret, Statement, Store,
    statement::join,
    sync::{Message, unpack},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{Notify, OnceCell, Semaphore, mpsc},
    task::JoinSet,
    time::{interval, sleep, timeout},
};
use tracing::{debug, info, warn};

const DIAL: Duration = Duration::from_secs(10);
/// The code that a device gets when it is not a member.
pub(crate) const NOT_A_MEMBER: u32 = 1;
const DONE: u32 = 0;
/// A device that is not a member yet can send this number of bytes to show that it is one.
/// The roster of 1,000 machines is about 700 KB.
const MAX_PROOF: usize = 4 * 1024 * 1024;

/// How a device reaches others.
#[derive(Clone)]
pub enum Net {
    /// Public relays and lookup services, and mDNS on the LAN.
    Internet,
    /// Only the LAN.
    Lan,
    /// Only this computer, for tests.
    Test(MemoryLookup),
}

impl Net {
    /// For a short command: it finds devices on the LAN fast.
    pub async fn bind(&self, key: &Secret, alpns: &[&[u8]]) -> Result<Endpoint> {
        self.bind_with(key, alpns, Duration::from_millis(700)).await
    }

    /// `search` is the time between two searches on the LAN. A short time causes much multicast traffic.
    async fn bind_with(&self, key: &Secret, alpns: &[&[u8]], search: Duration) -> Result<Endpoint> {
        let secret = SecretKey::from_bytes(&key.seed());
        let b = match self {
            Net::Internet => Endpoint::builder(presets::N0),
            Net::Lan => Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled),
            Net::Test(all) => Endpoint::builder(presets::Minimal)
                .relay_mode(RelayMode::Disabled)
                .address_lookup(all.clone()),
        };
        let alpns = alpns.iter().map(|a| a.to_vec()).collect();
        let ep = b
            .secret_key(secret)
            .alpns(alpns)
            .bind()
            .await
            .context("cannot open a network port")?;
        match self {
            Net::Test(all) => all.add_endpoint_info(ep.addr()),
            _ => match MdnsAddressLookup::builder()
                .service_name("mush")
                .discovery_cadence(search)
                .build(ep.id())
            {
                Ok(mdns) => ep.address_lookup()?.add(mdns),
                Err(e) => warn!("no search on the local network: {e:#}"),
            },
        }
        Ok(ep)
    }
}

impl Net {
    /// Gives a new endpoint the relays of the settings.
    pub async fn use_relays(&self, ep: &Endpoint, roster: &mush_core::Roster) {
        if matches!(self, Net::Internet) {
            crate::relays::Plan::of(roster).apply(ep, None).await;
        }
    }

    /// An endpoint with a new key, for sessions. It does not publish its address.
    pub async fn bind_temporary(&self) -> Result<Endpoint> {
        use iroh::address_lookup::{DnsAddressLookup, PkarrResolver};
        let minimal = Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Disabled);
        let b = match self {
            Net::Internet => minimal
                .relay_mode(RelayMode::Default)
                .address_lookup(PkarrResolver::n0_dns())
                .address_lookup(DnsAddressLookup::n0_dns()),
            Net::Lan => minimal,
            Net::Test(all) => minimal.address_lookup(all.clone()),
        };
        let ep = b.bind().await.context("cannot open a network port")?;
        if !matches!(self, Net::Test(_)) {
            // It only listens: the other members do not need this address.
            match MdnsAddressLookup::builder()
                .service_name("mush")
                .advertise(false)
                .discovery_cadence(Duration::from_millis(700))
                .build(ep.id())
            {
                Ok(mdns) => ep.address_lookup()?.add(mdns),
                Err(e) => warn!("no search on the local network: {e:#}"),
            }
        }
        Ok(ep)
    }
}

/// The last facts record of one machine.
#[derive(Clone, Debug)]
pub struct HeardFacts {
    pub facts: Facts,
    /// When this device got the record, as milliseconds on its own clock.
    pub at: u64,
    bytes: Vec<u8>,
}

/// The last news from one member.
#[derive(Clone, Debug)]
pub struct Heard {
    pub presence: Presence,
    /// When the member told somebody, as milliseconds on the clock of this device.
    pub at: u64,
    bytes: Vec<u8>,
}

struct State {
    store: Store,
    meeting: Vec<MeetingKey>,
    heard: HashMap<Key, Heard>,
    facts: HashMap<Key, HeardFacts>,
    /// New facts records that are not on the disk yet.
    facts_unsaved: bool,
    conns: HashMap<usize, (Key, Connection)>,
    /// When to dial a member again after a failure.
    wait: HashMap<Key, (Instant, u32)>,
    /// The connections with sessions, and the control device of each one.
    sessions: HashMap<usize, (Key, Connection)>,
    /// What to do with a session. `None` accepts no sessions.
    handler: Option<Handler>,
    /// The connections of `mush/fwd/1` that this device dialed.
    forward: HashMap<Key, Connection>,
    /// The public TLS key that the presence record gives.
    tls: Vec<u8>,
    /// The networks that the presence record gives.
    lan: Vec<crate::wire::Lan>,
    manual: bool,
    caps: Vec<String>,
    /// The TLS key or the networks changed. The next presence record goes out soon.
    news: bool,
    /// A port of the mesh, and the local port that gets its connections.
    local_ports: HashMap<u16, u16>,
}

struct Inner {
    ep: Endpoint,
    me: Secret,
    dir: Dir,
    net: Net,
    meeting: Meeting,
    state: Mutex<State>,
    /// The meeting key changed, or the roster has a new member.
    meeting_due: Notify,
    changed: Notify,
    strangers: Semaphore,
    start: Instant,
    /// True after the first sync with a member.
    synced: AtomicBool,
    /// An endpoint with a temporary key, for sessions to this machine. iroh cannot dial its own
    /// endpoint, and the portal of this mushd also opens shells here.
    local: OnceCell<Endpoint>,
    /// The relays in use, from the settings. `None` before the first change.
    relays: Mutex<Option<crate::relays::Plan>>,
    /// The services that programs on this machine offer, and their local TCP ports.
    services: Mutex<HashMap<String, crate::fwd::Offer>>,
}

#[derive(Clone)]
pub struct Node(Arc<Inner>);

impl Node {
    /// Opens the device of this folder. The folder must be in a mesh.
    pub async fn open(dir: Dir, net: Net, meeting: Meeting) -> Result<Node> {
        Self::open_with(dir, net, meeting, Duration::from_millis(700)).await
    }

    /// For a device that stays on: it searches the LAN less often, and answers the searches of others.
    pub async fn open_daemon(dir: Dir, net: Net, meeting: Meeting) -> Result<Node> {
        Self::open_with(dir, net, meeting, Duration::from_secs(30)).await
    }

    async fn open_with(dir: Dir, net: Net, meeting: Meeting, search: Duration) -> Result<Node> {
        let me = dir.key()?;
        let store = dir.roster()?.context("this device is not in a mesh yet")?;
        let mesh = store.mesh();
        let heard = dir
            .presence()
            .into_iter()
            .filter_map(|(bytes, at)| {
                let presence = Presence::parse(&bytes, mesh)?;
                Some((
                    presence.key,
                    Heard {
                        presence,
                        at,
                        bytes,
                    },
                ))
            })
            .collect();
        let facts = dir
            .facts()
            .into_iter()
            .filter_map(|(bytes, at)| {
                let facts = Facts::parse(&bytes, mesh)?;
                Some((facts.key, HeardFacts { facts, at, bytes }))
            })
            .collect();
        let state = State {
            store,
            meeting: dir.meeting()?,
            heard,
            facts,
            facts_unsaved: false,
            conns: HashMap::new(),
            wait: HashMap::new(),
            sessions: HashMap::new(),
            handler: None,
            forward: HashMap::new(),
            tls: Vec::new(),
            lan: Vec::new(),
            manual: false,
            caps: vec![crate::wire::caps::FACTS.into()],
            news: false,
            local_ports: HashMap::new(),
        };
        let ep = net.bind_with(&me, &[JOIN, SYNC, OP, FWD], search).await?;
        let node = Node(Arc::new(Inner {
            ep,
            me,
            dir,
            net,
            meeting,
            state: Mutex::new(state),
            meeting_due: Notify::new(),
            changed: Notify::new(),
            // At most this number of unknown devices at the same time.
            strangers: Semaphore::new(16),
            start: Instant::now(),
            synced: AtomicBool::new(false),
            local: OnceCell::new(),
            relays: Mutex::new(None),
            services: Mutex::new(HashMap::new()),
        }));
        node.sync_relays().await;
        Ok(node)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn key(&self) -> Key {
        self.0.me.public()
    }

    pub fn secret(&self) -> &Secret {
        &self.0.me
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.0.ep
    }

    pub fn net(&self) -> &Net {
        &self.0.net
    }

    pub fn roster(&self) -> Roster {
        self.state().store.roster().clone()
    }

    pub fn store(&self) -> Store {
        self.state().store.clone()
    }

    pub fn dir(&self) -> &Dir {
        &self.0.dir
    }

    /// Sends the connections for port `mesh` of this machine to the local port `to`. `None` stops it.
    pub fn set_local_port(&self, mesh: u16, to: Option<u16>) {
        let mut st = self.state();
        match to {
            Some(to) => st.local_ports.insert(mesh, to),
            None => st.local_ports.remove(&mesh),
        };
    }

    pub fn local_port(&self, mesh: u16) -> Option<u16> {
        self.state().local_ports.get(&mesh).copied()
    }

    /// Sets the public TLS key for the next presence records.
    pub fn set_tls(&self, spki: Vec<u8>) {
        let mut st = self.state();
        if st.tls != spki {
            st.tls = spki;
            st.news = true;
        }
    }

    /// Sets the networks of this machine for the next presence records.
    pub fn set_lan(&self, lan: Vec<crate::wire::Lan>) {
        let mut st = self.state();
        if st.lan != lan {
            st.lan = lan;
            st.news = true;
        }
    }

    /// Tells the other machines that this mushd does not update itself.
    pub fn set_manual(&self, manual: bool) {
        let mut st = self.state();
        if st.manual != manual {
            st.manual = manual;
            st.news = true;
        }
    }

    /// Tells the other machines what this mushd can do ([`crate::wire::caps`]).
    pub fn set_caps(&self, mut caps: Vec<String>) {
        caps.sort();
        caps.dedup();
        let mut st = self.state();
        if st.caps != caps {
            st.caps = caps;
            st.news = true;
        }
    }

    /// True if the member says that it can do `cap`.
    pub fn can(&self, key: &Key, cap: &str) -> bool {
        self.state()
            .heard
            .get(key)
            .is_some_and(|h| h.presence.caps.iter().any(|c| c == cap))
    }

    pub fn heard(&self) -> HashMap<Key, Heard> {
        self.state().heard.clone()
    }

    /// The members that have an open connection to this device.
    pub fn connected(&self) -> Vec<Key> {
        let keys: HashSet<Key> = self.state().conns.values().map(|(k, _)| *k).collect();
        keys.into_iter().collect()
    }

    /// The members with an open connection, and true if its path is direct (not a relay).
    pub fn open_paths(&self) -> HashMap<Key, bool> {
        let mut out: HashMap<Key, bool> = HashMap::new();
        for (k, c) in self.state().conns.values() {
            let direct = crate::session::is_direct(c);
            let e = out.entry(*k).or_insert(false);
            *e = *e || direct;
        }
        out
    }

    /// A program on this machine offers `name` on a local TCP port. Only one program can offer
    /// a name. False if a different program has it.
    pub fn offer_service(&self, name: &str, port: u16) -> bool {
        self.offer(name, crate::fwd::Offer::Port(port))
    }

    /// As [`Self::offer_service`], but the program takes each stream itself, with the key of the
    /// caller. No other program on this machine can connect to the service.
    pub fn offer_private(&self, name: &str) -> Option<mpsc::Receiver<crate::fwd::Call>> {
        let (tx, rx) = mpsc::channel(64);
        self.offer(name, crate::fwd::Offer::Private(tx))
            .then_some(rx)
    }

    fn offer(&self, name: &str, offer: crate::fwd::Offer) -> bool {
        let mut s = self.0.services.lock().unwrap_or_else(|e| e.into_inner());
        if s.contains_key(name) {
            return false;
        }
        s.insert(name.to_string(), offer);
        true
    }

    pub fn withdraw_service(&self, name: &str) {
        self.0
            .services
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(name);
    }

    /// How to reach an offered service.
    pub fn service(&self, name: &str) -> Option<crate::fwd::Offer> {
        self.0
            .services
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned()
    }

    /// The offered services, by name.
    pub fn services(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .0
            .services
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        v.sort();
        v
    }

    /// Waits for a change of the roster.
    pub async fn changed(&self) {
        self.0.changed.notified().await;
    }

    /// Waits until `test` is true for the roster. It sees each change.
    pub async fn until(&self, test: impl Fn(&Roster) -> bool) {
        loop {
            let change = self.0.changed.notified();
            tokio::pin!(change);
            // Register first. If not, a change between the test and the wait is lost.
            change.as_mut().enable();
            if test(self.state().store.roster()) {
                return;
            }
            change.await;
        }
    }

    // ---- statements ----

    /// Signs a statement with the key of this device.
    pub fn sign(&self, kind: Kind) -> Result<Statement> {
        self.sign_as(&self.0.me, kind)
    }

    pub fn sign_as(&self, secret: &Secret, kind: Kind) -> Result<Statement> {
        let mut st = self.state();
        // Write first. If not, a power failure can make a second statement with the same number.
        let mut copy = st.store.clone();
        let s = copy.sign(secret, kind)?;
        self.0.dir.append([&s])?;
        st.store = copy;
        drop(st);
        self.after_change();
        Ok(s)
    }

    /// Adds statements from the mailbox. Returns the number of new ones.
    pub fn merge(&self, list: Vec<Statement>) -> Result<usize> {
        Ok(self.insert(list)?.0.len())
    }

    /// True if this device has a connection to no member now.
    pub fn alone(&self) -> bool {
        self.state().conns.is_empty()
    }

    /// Adds statements from a different device. Returns the new ones, and if some were refused.
    fn insert(&self, list: Vec<Statement>) -> Result<(Vec<Id>, bool)> {
        let mut st = self.state();
        let (new, refused) = st.store.insert(list);
        if !new.is_empty() {
            self.0
                .dir
                .append(new.iter().filter_map(|id| st.store.get(id)))
                .context("cannot save the roster")?;
            info!("{} new statements", new.len());
        }
        drop(st);
        if !new.is_empty() {
            self.after_change();
        }
        Ok((new, !refused.is_empty()))
    }

    /// Closes the connections of devices that are not members now.
    fn after_change(&self) {
        let mut st = self.state();
        let State {
            store,
            conns,
            sessions,
            forward,
            ..
        } = &mut *st;
        let roster = store.roster();
        // The connections that this device made. `fwd::serve` closes the other ones.
        forward.retain(|key, conn| {
            let keep = roster.is_machine(key);
            if !keep {
                conn.close(NOT_A_MEMBER.into(), b"not a machine");
            }
            keep
        });
        sessions.retain(|_, (key, conn)| {
            let keep = may_work(roster, key);
            if !keep {
                info!("{} has no right for sessions now", key.short());
                conn.close(session::NO_TICKET.into(), b"no rights");
            }
            keep
        });
        conns.retain(|_, (key, conn)| {
            let keep = welcome(roster, key);
            if !keep {
                info!("{} is not a member now", key.short());
                conn.close(NOT_A_MEMBER.into(), b"not a member");
            }
            keep
        });
        drop(st);
        self.0.changed.notify_waiters();
    }

    // ---- meeting keys ----

    /// The meeting key in use, if this device has it.
    pub fn meeting_key(&self) -> Option<MeetingKey> {
        let st = self.state();
        let (number, check) = st.store.roster().meeting?;
        st.meeting
            .iter()
            .find(|k| k.number == number && k.check() == check)
            .cloned()
    }

    pub fn meeting_keys(&self) -> Vec<MeetingKey> {
        self.state().meeting.clone()
    }

    /// Keeps these meeting keys, in addition to the ones that this device has.
    pub fn add_meeting_keys(&self, keys: &[MeetingKey]) -> Result<()> {
        let mut st = self.state();
        for k in keys {
            if !st.meeting.contains(k) {
                st.meeting.push(k.clone());
            }
        }
        self.0.dir.set_meeting(&st.meeting)?;
        drop(st);
        self.0.meeting_due.notify_one();
        Ok(())
    }

    /// Asks a member for the meeting key in use, if it is necessary.
    async fn get_meeting_key(&self, conn: &Connection) -> Result<()> {
        let Some(wanted) = self.state().store.roster().meeting else {
            return Ok(());
        };
        if self.meeting_key().is_some() {
            return Ok(());
        }
        let (mut tx, mut rx) = conn.open_bi().await?;
        send(&mut tx, &Msg::AskMeeting).await?;
        if let Msg::Meeting(Some(k)) = receive(&mut rx).await?
            && (k.number, k.check()) == wanted
        {
            debug!("got meeting key {}", k.number);
            let manage = self.roster().caps(&self.key()).has(Caps::MANAGE);
            if manage {
                self.add_meeting_keys(&[k])?;
            } else {
                // A normal member holds only the key in use.
                self.0.dir.set_meeting(std::slice::from_ref(&k))?;
                self.state().meeting = vec![k];
                self.0.meeting_due.notify_one();
            }
        }
        Ok(())
    }

    // ---- presence ----

    fn add_presence(&self, list: Vec<(Vec<u8>, u64)>) -> Vec<(Vec<u8>, u64)> {
        let now = now_ms();
        let mut st = self.state();
        let State { store, heard, .. } = &mut *st;
        let mut new = Vec::new();
        for (bytes, age) in list {
            let Some(presence) = Presence::parse(&bytes, store.mesh()) else {
                continue;
            };
            let known = heard
                .get(&presence.key)
                .is_some_and(|h| h.presence.number >= presence.number);
            if known || !store.roster().is_member(&presence.key) {
                continue;
            }
            let at = now.saturating_sub(age.saturating_mul(1000));
            heard.insert(
                presence.key,
                Heard {
                    presence,
                    at,
                    bytes: bytes.clone(),
                },
            );
            new.push((bytes, age));
        }
        new
    }

    fn all_presence(&self) -> Vec<(Vec<u8>, u64)> {
        let now = now_ms();
        let st = self.state();
        let member = |k: &Key| st.store.roster().is_member(k);
        st.heard
            .iter()
            .filter(|(k, _)| member(k))
            .map(|(_, h)| (h.bytes.clone(), now.saturating_sub(h.at) / 1000))
            .collect()
    }

    fn new_presence(&self) -> Result<Vec<u8>> {
        let key = self.key();
        let mut st = self.state();
        let last = st.heard.get(&key).map_or(0, |h| h.presence.number);
        let presence = Presence {
            mesh: st.store.mesh(),
            key,
            number: now_ms().max(last + 1),
            version: env!("CARGO_PKG_VERSION").into(),
            os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            addrs: self.0.ep.addr().addrs.into_iter().take(8).collect(),
            tls: st.tls.clone(),
            lan: st.lan.clone(),
            manual: st.manual,
            caps: st.caps.clone(),
        };
        let bytes = presence.sign(&self.0.me)?;
        st.heard.insert(
            key,
            Heard {
                presence,
                at: now_ms(),
                bytes: bytes.clone(),
            },
        );
        Ok(bytes)
    }

    pub fn save_presence(&self) -> Result<()> {
        let mut st = self.state();
        let list: Vec<_> = st.heard.values().map(|h| (h.bytes.clone(), h.at)).collect();
        self.0.dir.set_presence(&list)?;
        if std::mem::take(&mut st.facts_unsaved) {
            let list: Vec<_> = st.facts.values().map(|h| (h.bytes.clone(), h.at)).collect();
            self.0.dir.set_facts(&list)?;
        }
        Ok(())
    }

    // ---- facts ----

    /// The last facts record of each machine that is still in the mesh.
    pub fn facts(&self) -> HashMap<Key, HeardFacts> {
        let st = self.state();
        let roster = st.store.roster();
        st.facts
            .iter()
            .filter(|(k, _)| roster.is_member(k))
            .map(|(k, h)| (*k, h.clone()))
            .collect()
    }

    /// Signs the facts of this machine and sends them to the neighbors.
    /// The mesh, the key and the number come from this device.
    pub fn publish_facts(&self, mut facts: Facts) -> Result<()> {
        let key = self.key();
        let bytes = {
            let mut st = self.state();
            let last = st.facts.get(&key).map_or(0, |h| h.facts.number);
            facts.mesh = st.store.mesh();
            facts.key = key;
            facts.number = now_ms().max(last + 1);
            let bytes = facts.sign(&self.0.me)?;
            st.facts.insert(
                key,
                HeardFacts {
                    facts,
                    at: now_ms(),
                    bytes: bytes.clone(),
                },
            );
            st.facts_unsaved = true;
            bytes
        };
        self.push_facts(vec![(bytes, 0)], None);
        Ok(())
    }

    fn add_facts(&self, list: Vec<(Vec<u8>, u64)>) -> Vec<(Vec<u8>, u64)> {
        let now = now_ms();
        let mut st = self.state();
        let State {
            store,
            facts,
            facts_unsaved,
            ..
        } = &mut *st;
        let mut new = Vec::new();
        for (bytes, age) in list {
            let Some(f) = Facts::parse(&bytes, store.mesh()) else {
                continue;
            };
            let known = facts
                .get(&f.key)
                .is_some_and(|h| h.facts.number >= f.number);
            if known || !store.roster().is_member(&f.key) {
                continue;
            }
            let at = now.saturating_sub(age.saturating_mul(1000));
            facts.insert(
                f.key,
                HeardFacts {
                    facts: f,
                    at,
                    bytes: bytes.clone(),
                },
            );
            *facts_unsaved = true;
            new.push((bytes, age));
        }
        new
    }

    fn all_facts(&self) -> Vec<(Vec<u8>, u64)> {
        let now = now_ms();
        let st = self.state();
        let roster = st.store.roster();
        st.facts
            .iter()
            .filter(|(k, _)| roster.is_member(k))
            .map(|(_, h)| (h.bytes.clone(), now.saturating_sub(h.at) / 1000))
            .collect()
    }

    /// True if the member on this connection reads facts messages.
    fn reads_facts(&self, key: &Key) -> bool {
        self.can(key, crate::wire::caps::FACTS)
    }

    fn push_facts(&self, list: Vec<(Vec<u8>, u64)>, not_to: Option<usize>) {
        let conns: Vec<(usize, Key, Connection)> = self
            .state()
            .conns
            .iter()
            .map(|(id, (k, c))| (*id, *k, c.clone()))
            .collect();
        let m = Arc::new(Msg::Facts(list));
        for (id, key, conn) in conns {
            if Some(id) == not_to || !self.reads_facts(&key) {
                continue;
            }
            let m = m.clone();
            tokio::spawn(async move {
                let (mut tx, _rx) = conn.open_bi().await?;
                send(&mut tx, &*m).await?;
                tx.finish()?;
                let _ = timeout(PATIENCE, tx.stopped()).await;
                anyhow::Ok(())
            });
        }
    }

    /// Gives the own facts record to a new neighbor, and gets the records that it knows.
    async fn trade_facts(&self, conn: &Connection) -> Result<()> {
        let own = self.state().facts.get(&self.key()).map(|h| h.bytes.clone());
        if let Some(bytes) = own {
            let (mut tx, _rx) = conn.open_bi().await?;
            send(&mut tx, &Msg::Facts(vec![(bytes, 0)])).await?;
            tx.finish()?;
        }
        self.ask_facts(conn).await
    }

    /// Gets the facts records that a member knows.
    async fn ask_facts(&self, conn: &Connection) -> Result<()> {
        let (mut tx, mut rx) = conn.open_bi().await?;
        send(&mut tx, &Msg::AskFacts).await?;
        tx.finish()?;
        while let Ok(Msg::Facts(list)) = receive::<Msg>(&mut rx).await {
            self.add_facts(list);
        }
        Ok(())
    }

    // ---- the side that dials ----

    fn addr(&self, key: &Key) -> Result<EndpointAddr> {
        let known = self.state().heard.get(key).and_then(|h| h.presence.addr());
        match known {
            // The lookup services add newer addresses.
            Some(a) => Ok(a),
            None => Ok(endpoint_id(key).context("the key is not a dial ID")?.into()),
        }
    }

    /// Connects to a member and syncs, or uses the open connection.
    /// After this, it is sure that the member accepts this device.
    pub async fn connect(&self, key: &Key) -> Result<Connection> {
        let open = self
            .state()
            .conns
            .values()
            .find(|(k, c)| k == key && c.close_reason().is_none())
            .cloned();
        if let Some((_, conn)) = open {
            return Ok(conn);
        }
        let conn = timeout(DIAL, self.0.ep.connect(self.addr(key)?, SYNC))
            .await
            .context("no answer")??;
        self.keep(*key, conn.clone());
        if let Err(e) = self.sync(&conn).await {
            conn.close(DONE.into(), b"no sync");
            return Err(e);
        }
        Ok(conn)
    }

    /// A connection of `mush/op/1` from this machine, for orders from a browser that the portal
    /// of this mushd forwards. The target accepts it from a member machine, but its helper runs
    /// only what a control device or a passkey signed.
    pub async fn open_session(&self, key: &Key) -> Result<session::Link> {
        let (ep, addr) = if *key == self.key() {
            // This machine: a temporary endpoint dials the local addresses of the main one.
            let ep = self
                .0
                .local
                .get_or_try_init(|| self.0.net.bind_temporary())
                .await?;
            (ep, self.0.ep.addr())
        } else {
            (&self.0.ep, self.addr(key)?)
        };
        let conn = timeout(DIAL, ep.connect(addr, OP))
            .await
            .context("no answer")??;
        let mesh = self.state().store.mesh();
        let temporary = Key(*ep.id().as_bytes());
        session::send_ticket(&conn, &self.0.me, mesh, key, &temporary).await?;
        Ok(session::Link(conn))
    }

    /// A connection of `mush/fwd/1` to a machine. It uses the open one if there is one.
    pub async fn connect_forward(&self, key: &Key) -> Result<Connection> {
        let open = self.state().forward.get(key).cloned();
        if let Some(c) = open.filter(|c| c.close_reason().is_none()) {
            return Ok(c);
        }
        let conn = timeout(DIAL, self.0.ep.connect(self.addr(key)?, FWD))
            .await
            .context("no answer")??;
        self.state().forward.insert(*key, conn.clone());
        Ok(conn)
    }

    /// Remembers a connection, and answers the requests that arrive on it.
    fn keep(&self, key: Key, conn: Connection) {
        self.state()
            .conns
            .insert(conn.stable_id(), (key, conn.clone()));
        let node = self.clone();
        tokio::spawn(async move {
            node.serve(key, &conn).await;
            node.state().conns.remove(&conn.stable_id());
        });
    }

    /// Makes both rosters equal. Returns true if this device got something new.
    pub async fn sync(&self, conn: &Connection) -> Result<bool> {
        let mut got_new = false;
        for _ in 0..2 {
            let (new, again) = self.sync_once(conn).await?;
            got_new |= new;
            if !again {
                self.0.synced.store(true, Ordering::Relaxed);
                self.get_meeting_key(conn).await?;
                return Ok(got_new);
            }
        }
        bail!("the member does not accept this device")
    }

    /// Returns if this device got something new, and if the member wants a second sync.
    async fn sync_once(&self, conn: &Connection) -> Result<(bool, bool)> {
        let (mut tx, mut rx) = conn.open_bi().await?;
        let top = self.state().store.top_hash();
        send(&mut tx, &Msg::Sync(Message::Top(top))).await?;
        match receive(&mut rx).await? {
            Msg::Sync(Message::Same) => {}
            Msg::Sync(Message::Parts(theirs)) => {
                let (parts, ids) = self
                    .state()
                    .store
                    .have(&theirs)
                    .context("a wrong sync message")?;
                send(&mut tx, &Msg::Sync(Message::Have { parts, ids })).await?;
                let (new, refused) = self.insert(receive_statements(&mut rx, usize::MAX).await?)?;
                if refused {
                    debug!("the other device has statements with an unknown signer");
                }
                let got_new = !new.is_empty();
                let Msg::Sync(Message::Want(want)) = receive(&mut rx).await? else {
                    bail!("a wrong sync message")
                };
                // Only a member gets the statements of this device.
                let messages = {
                    let st = self.state();
                    if !welcome(st.store.roster(), &Key(*conn.remote_id().as_bytes())) {
                        bail!("the other device is not a member");
                    }
                    st.store.pack(&want)
                };
                for m in messages {
                    send(&mut tx, &Msg::Sync(m)).await?;
                }
                // The other device answers when the statements are on its disk.
                let again = match receive(&mut rx).await? {
                    Msg::Sync(Message::Same) => false,
                    Msg::Again => true,
                    _ => bail!("a wrong sync message"),
                };
                if got_new {
                    self.push(&new, Some(conn.stable_id()));
                }
                return Ok((got_new, again));
            }
            Msg::Refused(why) => bail!("{why}"),
            _ => bail!("a wrong sync message"),
        }
        Ok((false, false))
    }

    /// Sends new statements to all connected members, and does not wait.
    fn push(&self, ids: &[Id], not_to: Option<usize>) {
        for (id, conn) in self.conns() {
            if Some(id) != not_to {
                let (node, ids) = (self.clone(), ids.to_vec());
                tokio::spawn(async move {
                    if let Err(e) = node.push_to(&conn, &ids).await {
                        debug!("push: {e:#}");
                    }
                });
            }
        }
    }

    async fn push_to(&self, conn: &Connection, ids: &[Id]) -> Result<()> {
        let (top, messages) = {
            let st = self.state();
            (st.store.top_hash(), st.store.pack(ids))
        };
        for m in messages {
            let Message::Statements { list, .. } = m else {
                continue;
            };
            let (mut tx, mut rx) = conn.open_bi().await?;
            send(&mut tx, &Msg::Push { top, list }).await?;
            receive::<Msg>(&mut rx).await?;
        }
        Ok(())
    }

    /// Gives the new statements of this device to the connected members.
    /// Returns the number of members that have them on their disk.
    pub async fn share(&self) -> usize {
        let mut all = JoinSet::new();
        for (_, conn) in self.conns() {
            let node = self.clone();
            all.spawn(async move { node.sync(&conn).await.is_ok().then(|| conn.remote_id()) });
        }
        let mut done = HashSet::new();
        while let Some(r) = all.join_next().await {
            done.extend(r.ok().flatten());
        }
        done.len()
    }

    fn conns(&self) -> Vec<(usize, Connection)> {
        self.state()
            .conns
            .iter()
            .map(|(id, (_, c))| (*id, c.clone()))
            .collect()
    }

    /// Gets the presence records that a member knows.
    pub async fn ask_presence(&self, conn: &Connection) -> Result<()> {
        let (mut tx, mut rx) = conn.open_bi().await?;
        send(&mut tx, &Msg::AskPresence).await?;
        if let Msg::Presence(list) = receive(&mut rx).await? {
            self.add_presence(list);
        }
        Ok(())
    }

    /// The other members. Those that sent news most recently are first.
    fn candidates(&self) -> Vec<Key> {
        let st = self.state();
        let r = st.store.roster();
        // A control device is often off, so use it only after recent news.
        let recent = now_ms().saturating_sub(10 * 60 * 1000);
        let online = |k: &&Key| r.is_member(k) && st.heard.get(*k).is_some_and(|h| h.at > recent);
        let mut list: Vec<Key> = r
            .machines
            .keys()
            .filter(|k| r.is_machine(k))
            .copied()
            .collect();
        list.extend(r.controllers.keys().filter(online).copied());
        list.retain(|k| *k != self.0.me.public());
        // Random numbers decide between members with no news.
        let salt: [u8; 8] = mush_core::keys::random();
        list.sort_by_cached_key(|k| {
            let at = st.heard.get(k).map_or(0, |h| h.at);
            (
                std::cmp::Reverse(at),
                k.0.iter()
                    .zip(salt.iter().cycle())
                    .map(|(a, b)| a ^ b)
                    .collect::<Vec<_>>(),
            )
        });
        list
    }

    /// Finds members for a short task, and syncs with them. Returns the number of members.
    pub async fn reach(&self, wanted: usize) -> usize {
        let mut list = self.candidates();
        let mut tried: HashSet<Key> = HashSet::new();
        let mut good = 0;
        for round in 0..2 {
            let mut tasks = JoinSet::new();
            let mut next = list
                .iter()
                .copied()
                .filter(|k| tried.insert(*k))
                .collect::<Vec<_>>()
                .into_iter();
            for k in next.by_ref().take(8) {
                tasks.spawn(self.clone().greet(k));
            }
            while let Some(r) = tasks.join_next().await {
                good += usize::from(matches!(r, Ok(true)));
                if good >= wanted {
                    return good;
                }
                if let Some(k) = next.next() {
                    tasks.spawn(self.clone().greet(k));
                }
            }
            if good > 0 || round > 0 {
                break;
            }
            // Nobody answers at the known addresses.
            list = self.read_meeting().await;
        }
        good
    }

    async fn greet(self, key: Key) -> bool {
        let r = async {
            let conn = self.connect(&key).await?;
            self.sync(&conn).await?;
            self.ask_presence(&conn).await?;
            if self.reads_facts(&key)
                && let Err(e) = self.trade_facts(&conn).await
            {
                debug!("facts of {}: {e:#}", key.short());
            }
            anyhow::Ok(())
        };
        match r.await {
            Ok(()) => true,
            Err(e) => {
                debug!("{}: {e:#}", key.short());
                false
            }
        }
    }

    async fn read_meeting(&self) -> Vec<Key> {
        let Some(key) = self.meeting_key() else {
            return vec![];
        };
        match self.0.meeting.read(&key).await {
            Ok(Some(f)) => f.ids.into_iter().filter(|k| *k != self.key()).collect(),
            Ok(None) => vec![],
            Err(e) => {
                debug!("{e:#}");
                vec![]
            }
        }
    }

    // ---- the side that answers ----

    async fn accept(self) {
        while let Some(incoming) = self.0.ep.accept().await {
            let node = self.clone();
            tokio::spawn(async move {
                let Ok(Ok(conn)) = timeout(DIAL, incoming).await else {
                    return;
                };
                let key = Key(*conn.remote_id().as_bytes());
                if conn.alpn() == OP {
                    if let Err(e) = node.accept_session(&conn).await {
                        debug!("session: {e:#}");
                        conn.close(session::NO_TICKET.into(), b"no rights");
                    }
                } else if conn.alpn() == FWD {
                    // Only machines. The target checks the policy for each port.
                    let r = node.state().store.roster().clone();
                    if r.is_machine(&key) && r.is_machine(&node.key()) {
                        crate::fwd::serve(node, key, conn).await;
                    } else {
                        conn.close(NOT_A_MEMBER.into(), b"not a machine");
                    }
                } else if conn.alpn() == JOIN {
                    let Ok(_place) = node.0.strangers.try_acquire() else {
                        return conn.close(NOT_A_MEMBER.into(), b"too many");
                    };
                    if let Err(e) = timeout(PATIENCE, node.answer_join(&conn))
                        .await
                        .map_err(|e| anyhow!(e))
                        .flatten()
                    {
                        debug!("join of {}: {e:#}", key.short());
                    }
                } else if welcome(node.state().store.roster(), &key) {
                    node.keep(key, conn);
                } else {
                    let Ok(_place) = node.0.strangers.try_acquire() else {
                        return conn.close(NOT_A_MEMBER.into(), b"too many");
                    };
                    match timeout(2 * PATIENCE, node.admit(key, &conn))
                        .await
                        .map_err(|e| anyhow!(e))
                        .flatten()
                    {
                        Ok(()) => {
                            node.keep(key, conn.clone());
                            if let Err(e) = node.get_meeting_key(&conn).await {
                                debug!("{}: {e:#}", key.short());
                            }
                        }
                        Err(e) => {
                            debug!("refused {}: {e:#}", key.short());
                            conn.close(NOT_A_MEMBER.into(), b"not a member");
                        }
                    }
                }
            });
        }
    }

    /// Accepts the sessions of control devices from now.
    /// True after the first exchange of statements with a member.
    pub fn is_synced(&self) -> bool {
        self.0.synced.load(Ordering::Relaxed)
    }

    pub fn set_handler(&self, handler: Handler) {
        self.state().handler = Some(handler);
    }

    async fn accept_session(&self, conn: &Connection) -> Result<()> {
        let mesh = self.state().store.mesh();
        let who = {
            let _place = self.0.strangers.try_acquire().context("too many")?;
            session::read_ticket(conn, mesh, &self.key()).await?
        };
        // The owner could remove the device while this machine was off. So wait for the first sync,
        // but not long: the owner must be able to repair a machine that reaches nobody.
        while !self.0.synced.load(Ordering::Relaxed)
            && self.0.start.elapsed() < Duration::from_secs(8)
        {
            sleep(Duration::from_millis(100)).await;
        }
        let handler = {
            let mut st = self.state();
            // A member machine forwards orders from a browser. See `open_session`.
            let r = st.store.roster();
            if !may_work(r, &who) && !(r.is_machine(&who) && r.is_machine(&self.key())) {
                bail!("{} has no right for sessions", who.short());
            }
            let handler = st
                .handler
                .clone()
                .context("this device accepts no sessions")?;
            st.sessions.insert(conn.stable_id(), (who, conn.clone()));
            handler
        };
        session::serve(conn, &handler).await;
        self.state().sessions.remove(&conn.stable_id());
        Ok(())
    }

    /// This device does not know the key. It can be a member that joined at a different member.
    /// The other device gives its statements, but it gets none until they show that it is a member.
    async fn admit(&self, key: Key, conn: &Connection) -> Result<()> {
        let (mut tx, mut rx) = conn.accept_bi().await?;
        let Msg::Sync(Message::Top(top)) = receive(&mut rx).await? else {
            bail!("not a member")
        };
        let parts = self.state().store.answer_top(top);
        if parts == Message::Same {
            bail!("not a member in the same roster");
        }
        send(&mut tx, &Msg::Sync(parts)).await?;
        let Msg::Sync(Message::Have { parts, ids }) = receive(&mut rx).await? else {
            bail!("a wrong sync message")
        };
        let want = self.state().store.compare(&parts, &ids).1;
        send(
            &mut tx,
            &Msg::Sync(Message::Statements {
                list: vec![],
                more: false,
            }),
        )
        .await?;
        send(&mut tx, &Msg::Sync(Message::Want(want))).await?;
        let list = receive_statements(&mut rx, MAX_PROOF).await?;
        let mut copy = self.state().store.clone();
        copy.insert(list.iter().cloned());
        if !welcome(copy.roster(), &key) {
            bail!("the statements do not make it a member");
        }
        let (new, _) = self.insert(list)?;
        info!("{} showed that it is a member", key.short());
        self.push(&new, None);
        send(&mut tx, &Msg::Again).await?;
        tx.finish()?;
        Ok(())
    }

    async fn serve(&self, key: Key, conn: &Connection) {
        while let Ok((tx, rx)) = conn.accept_bi().await {
            let (node, conn) = (self.clone(), conn.clone());
            tokio::spawn(async move {
                if let Err(e) = node.answer(key, &conn, tx, rx).await {
                    debug!("{}: {e:#}", key.short());
                }
            });
        }
    }

    async fn answer(
        &self,
        key: Key,
        conn: &Connection,
        mut tx: SendStream,
        mut rx: RecvStream,
    ) -> Result<()> {
        let m = receive(&mut rx).await?;
        // The roster can change while the connection is open.
        if !welcome(self.state().store.roster(), &key) {
            conn.close(NOT_A_MEMBER.into(), b"not a member");
            return Ok(());
        }
        match m {
            Msg::Sync(Message::Top(top)) => {
                let answer = self.state().store.answer_top(top);
                let same = answer == Message::Same;
                send(&mut tx, &Msg::Sync(answer)).await?;
                if !same {
                    let Msg::Sync(Message::Have { parts, ids }) = receive(&mut rx).await? else {
                        bail!("a wrong sync message");
                    };
                    let (messages, want) = {
                        let st = self.state();
                        let (give, want) = st.store.compare(&parts, &ids);
                        (st.store.pack(&give), want)
                    };
                    for m in messages {
                        send(&mut tx, &Msg::Sync(m)).await?;
                    }
                    send(&mut tx, &Msg::Sync(Message::Want(want))).await?;
                    let (new, _) = self.insert(receive_statements(&mut rx, usize::MAX).await?)?;
                    if !new.is_empty() {
                        self.push(&new, Some(conn.stable_id()));
                        self.get_meeting_key(conn).await?;
                    }
                    send(&mut tx, &Msg::Sync(Message::Same)).await?;
                }
            }
            Msg::Push { top, list } => {
                let (new, _) = self.insert(unpack(&list).collect())?;
                if !new.is_empty() {
                    self.push(&new, Some(conn.stable_id()));
                    self.get_meeting_key(conn).await?;
                }
                send(&mut tx, &Msg::Sync(Message::Same)).await?;
                // One of the two devices misses something more.
                if !new.is_empty() && self.state().store.top_hash() != top {
                    self.sync(conn).await?;
                }
            }
            Msg::Presence(list) => {
                let new = self.add_presence(list);
                if !new.is_empty() {
                    self.push_presence(new, Some(conn.stable_id()));
                }
            }
            Msg::AskPresence => send(&mut tx, &Msg::Presence(self.all_presence())).await?,
            Msg::Facts(list) => {
                let new = self.add_facts(list);
                if !new.is_empty() {
                    self.push_facts(new, Some(conn.stable_id()));
                }
            }
            Msg::AskFacts => {
                for part in self.all_facts().chunks(crate::facts::PER_MESSAGE) {
                    send(&mut tx, &Msg::Facts(part.to_vec())).await?;
                }
            }
            Msg::AskMeeting => send(&mut tx, &Msg::Meeting(self.meeting_key())).await?,
            Msg::AskGenesis => {
                let genesis = self.state().store.genesis().bytes().to_vec();
                send(&mut tx, &Msg::Genesis(genesis)).await?;
            }
            _ => bail!("a wrong request"),
        }
        tx.finish()?;
        Ok(())
    }

    fn push_presence(&self, list: Vec<(Vec<u8>, u64)>, not_to: Option<usize>) {
        let m = Arc::new(Msg::Presence(list));
        for (id, conn) in self.conns() {
            if Some(id) != not_to {
                let m = m.clone();
                tokio::spawn(async move {
                    let (mut tx, _rx) = conn.open_bi().await?;
                    send(&mut tx, &*m).await?;
                    tx.finish()?;
                    // Wait until the other side has the data, because `drop` can stop the stream.
                    let _ = timeout(PATIENCE, tx.stopped()).await;
                    anyhow::Ok(())
                });
            }
        }
    }

    async fn answer_join(&self, conn: &Connection) -> Result<()> {
        let key = Key(*conn.remote_id().as_bytes());
        let (mut tx, mut rx) = conn.accept_bi().await?;
        let Msg::Join(bytes) = receive_within(&mut rx, SMALL_FRAME, PATIENCE).await? else {
            bail!("a wrong request")
        };
        let answer = match self.check_join(key, &bytes) {
            Ok(JoinAnswer::Insert(s)) => {
                let name = s.id;
                self.insert(vec![*s])?;
                info!("machine {} joined", key.short());
                self.push(&[name], None);
                Msg::Joined(self.state().store.genesis().bytes().to_vec())
            }
            Ok(JoinAnswer::Known) => Msg::Joined(self.state().store.genesis().bytes().to_vec()),
            Ok(JoinAnswer::Name(n)) => Msg::NameTaken(n),
            Err(e) => Msg::Refused(e.to_string()),
        };
        send(&mut tx, &answer).await?;
        tx.finish()?;
        // The caller closes the connection after it reads the answer.
        conn.closed().await;
        Ok(())
    }

    fn check_join(&self, key: Key, bytes: &[u8]) -> Result<JoinAnswer> {
        let s = Statement::parse(bytes)?;
        let st = self.state();
        let Kind::MachineJoin { invite, name, .. } = &s.kind else {
            bail!("a wrong request")
        };
        if s.mesh != st.store.mesh() || s.signer != key {
            bail!("the invite belongs to a different mesh");
        }
        let r = st.store.roster();
        // A control device gets its key in a different way.
        if r.controllers.contains_key(&key) || key == r.root {
            bail!("this key belongs to a control device");
        }
        match r.machines.get(&key).map(|m| m.state) {
            Some(MachineState::Removed) => bail!("the owner removed this machine"),
            Some(_) => return Ok(JoinAnswer::Known),
            None => {}
        }
        let i = r
            .invites
            .get(invite)
            .context("this member does not know the invite")?;
        let used = i
            .joined
            .iter()
            .filter(|k| r.machines[*k].state != MachineState::Removed)
            .count();
        if i.closed || now_ms() > i.not_after || used >= i.uses as usize {
            bail!("the invite is closed, too old, or used");
        }
        let taken = |n: &str| {
            r.machines
                .values()
                .any(|m| m.state != MachineState::Removed && m.name == n)
        };
        if taken(name) {
            let short = &name[..name.len().min(58)];
            let free = (2..)
                .map(|i| format!("{short}-{i}"))
                .find(|n| !taken(n))
                .expect("a free name exists");
            return Ok(JoinAnswer::Name(free));
        }
        drop(st);
        Ok(JoinAnswer::Insert(Box::new(s)))
    }

    // ---- the daemon ----

    /// Answers other devices until the returned guard goes away.
    pub fn start_accept(&self) -> Tasks {
        let mut t = JoinSet::new();
        t.spawn(self.clone().accept());
        Tasks(t)
    }

    /// All the work of `mushd`.
    pub fn start(&self) -> Tasks {
        let mut t = self.start_accept();
        t.0.spawn(self.clone().keep_neighbors());
        t.0.spawn(self.clone().check_each_minute());
        t.0.spawn(self.clone().tell_presence());
        t.0.spawn(self.clone().keep_meeting());
        t.0.spawn(self.clone().quiet_relays());
        // `Tasks::run` stops when a task ends. With no relays, this task has no work.
        if matches!(self.0.net, Net::Internet) {
            t.0.spawn(self.clone().keep_relays());
        }
        t
    }

    /// Uses the relays of the settings, and changes them when the settings change.
    async fn keep_relays(self) {
        loop {
            let changed = self.changed();
            self.sync_relays().await;
            changed.await;
        }
    }

    /// Gives the endpoint the relays of the settings now.
    async fn sync_relays(&self) {
        if !matches!(self.0.net, Net::Internet) {
            return;
        }
        let plan = crate::relays::Plan::of(&self.roster());
        let old = self
            .0
            .relays
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if old.as_ref() != Some(&plan) {
            plan.apply(&self.0.ep, old.as_ref()).await;
            *self.0.relays.lock().unwrap_or_else(|e| e.into_inner()) = Some(plan);
        }
    }

    fn public_relays(&self) -> bool {
        self.0
            .relays
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_none_or(|p| p.public)
    }

    /// The number of machines in the mesh, at least 1.
    fn size(&self) -> usize {
        let st = self.state();
        let r = st.store.roster();
        r.machines.keys().filter(|k| r.is_machine(k)).count().max(1)
    }

    async fn keep_neighbors(self) {
        // Neighbors that this device dialed. Others dial this device too.
        let mut mine: HashMap<Key, Connection> = HashMap::new();
        let mut replace = Instant::now() + jitter(Duration::from_secs(3600));
        let mut tick = interval(Duration::from_secs(5));
        loop {
            tick.tick().await;
            mine.retain(|_, c| c.close_reason().is_none());
            if Instant::now() > replace {
                // One random neighbor each hour, so no group of machines stays separate.
                replace = Instant::now() + jitter(Duration::from_secs(3600));
                let one = mine.keys().next().copied();
                if let Some(c) = one.and_then(|k| mine.remove(&k))
                    && self.state().conns.len() > 1
                {
                    c.close(DONE.into(), b"a new neighbor");
                }
            }
            let wanted = if self.size() > 100 { 4 } else { 3 };
            if mine.len() >= wanted {
                continue;
            }
            let connected: HashSet<Key> = self.connected().into_iter().collect();
            let now = Instant::now();
            let mut free = self.candidates();
            free.retain(|k| !connected.contains(k));
            {
                let st = self.state();
                free.retain(|k| st.wait.get(k).is_none_or(|(at, _)| *at < now));
            }
            // Not always the members with the newest news: a random choice mixes the mesh.
            if free.len() > 1 && u8::from_ne_bytes(mush_core::keys::random()) % 2 == 0 {
                let i = u32::from_ne_bytes(mush_core::keys::random()) as usize % free.len();
                free.swap(0, i);
            }
            let mut tasks = JoinSet::new();
            for k in free.into_iter().take(wanted - mine.len()) {
                let node = self.clone();
                tasks.spawn(async move { (k, node.clone().greet(k).await) });
            }
            while let Some(Ok((k, good))) = tasks.join_next().await {
                let mut st = self.state();
                if good {
                    st.wait.remove(&k);
                    if let Some((_, c)) = st.conns.values().find(|(x, _)| *x == k) {
                        mine.insert(k, c.clone());
                    }
                } else {
                    let n = st.wait.get(&k).map_or(0, |w| w.1) + 1;
                    let pause = Duration::from_secs(5 << n.min(7)).min(Duration::from_secs(600));
                    st.wait.insert(k, (Instant::now() + jitter(pause), n));
                }
            }
        }
    }

    async fn check_each_minute(self) {
        loop {
            sleep(jitter(Duration::from_secs(60))).await;
            let conns = self.conns();
            if conns.is_empty() {
                continue;
            }
            let i = u32::from_ne_bytes(mush_core::keys::random()) as usize % conns.len();
            if let Err(e) = self.sync(&conns[i].1).await {
                debug!("check: {e:#}");
            }
        }
    }

    async fn tell_presence(self) {
        let mut addrs = self.0.ep.addr();
        let mut next = Instant::now() + Duration::from_secs(3);
        let mut seen = HashSet::new();
        let mut tick = interval(Duration::from_secs(2));
        loop {
            tick.tick().await;
            let now_addrs = self.0.ep.addr();
            if now_addrs != addrs {
                // Wait some seconds, because addresses often change together.
                addrs = now_addrs;
                next = next.min(Instant::now() + Duration::from_secs(5));
            }
            // A new neighbor gets our news immediately.
            let conns: HashSet<usize> = self.conns().iter().map(|(id, _)| *id).collect();
            if !conns.is_subset(&seen) {
                next = next.min(Instant::now() + Duration::from_secs(2));
            }
            seen = conns;
            if std::mem::take(&mut self.state().news) {
                next = next.min(Instant::now());
            }
            if Instant::now() < next {
                continue;
            }
            match self.new_presence() {
                Ok(bytes) => self.push_presence(vec![(bytes, 0)], None),
                Err(e) => warn!("presence: {e:#}"),
            }
            if let Err(e) = self.save_presence() {
                warn!("cannot save the presence records: {e:#}");
            }
            next = Instant::now() + jitter(presence_period(self.size()));
        }
    }

    /// iroh 1.7 makes a new connection to each relay in its list every 20 to 26 seconds (iroh issue 4715).
    /// So the list contains only the home relay while that relay works. Other relays stay reachable.
    async fn quiet_relays(self) {
        if !matches!(self.0.net, Net::Internet) {
            return std::future::pending().await;
        }
        let ep = &self.0.ep;
        let all = RelayMode::Default.relay_map();
        let mut status = ep.home_relay_status();
        let home = |list: Vec<RelayStatus>| {
            list.iter()
                .find(|s| s.is_connected())
                .map(|s| s.url().clone())
        };
        let mut tick = interval(Duration::from_secs(10));
        let (mut quiet_since, mut good, mut bad) = (None::<Instant>, 0, 0);
        loop {
            tick.tick().await;
            if !self.public_relays() {
                (quiet_since, good, bad) = (None, 0, 0);
                continue;
            }
            let now = home(status.get());
            (good, bad) = if now.is_some() {
                (good + 1, 0)
            } else {
                (0, bad + 1)
            };
            match (quiet_since, now) {
                (None, Some(home)) if good >= 6 => {
                    for url in all.urls::<Vec<_>>().iter().filter(|u| **u != home) {
                        ep.remove_relay(url).await;
                    }
                    debug!("only the home relay stays in the list: {home}");
                    quiet_since = Some(Instant::now());
                }
                // The home relay fails, or it is time to look for a nearer one.
                (Some(t), _) if bad >= 3 || t.elapsed() > Duration::from_secs(6 * 3600) => {
                    for r in all.relays::<Vec<_>>() {
                        ep.insert_relay(r.url.clone(), r).await;
                    }
                    debug!("all relays are in the list again");
                    (quiet_since, good) = (None, 0);
                }
                _ => {}
            }
        }
    }

    async fn keep_meeting(self) {
        // Give the neighbors some time first.
        let mut pause = jitter(Duration::from_secs(10));
        loop {
            tokio::select! {
                _ = sleep(pause) => {}
                _ = self.0.meeting_due.notified() => sleep(jitter(Duration::from_secs(3))).await,
            }
            let alone = self.state().conns.is_empty();
            pause = match self.meeting_once(alone).await {
                Ok(()) if !alone || self.size() == 1 => {
                    jitter(Duration::from_secs(45 * 60)) * (self.size() as u32 / 10).max(1)
                }
                Ok(()) => jitter(Duration::from_secs(120)),
                Err(e) => {
                    debug!("meeting record: {e:#}");
                    jitter(Duration::from_secs(120))
                }
            };
        }
    }

    /// Reads the meeting record. Writes it if it is old, or if it does not exist.
    async fn meeting_once(&self, alone: bool) -> Result<()> {
        let Some(key) = self.meeting_key() else {
            return Ok(());
        };
        let found = self.0.meeting.read(&key).await?;
        if let Some(f) = &found
            && alone
        {
            let mut tasks = JoinSet::new();
            for k in f.ids.iter().filter(|k| **k != self.key()) {
                tasks.spawn(self.clone().greet(*k));
            }
            while tasks.join_next().await.is_some() {}
        }
        let connected = self.connected();
        let fresh = found.is_some_and(|f| {
            f.age < Duration::from_secs(40 * 60)
                && f.ids
                    .iter()
                    .any(|k| *k == self.key() || connected.contains(k))
        });
        if fresh {
            return Ok(());
        }
        let ids = self.online();
        self.0.meeting.write(&key, &ids).await?;
        info!(
            "wrote meeting record {} with {} members",
            key.number,
            ids.len()
        );
        Ok(())
    }

    /// This device, its neighbors, and other members with recent news.
    pub fn online(&self) -> Vec<Key> {
        let recent = now_ms().saturating_sub(2 * presence_period(self.size()).as_millis() as u64);
        let mut ids = vec![self.key()];
        ids.extend(self.connected());
        let st = self.state();
        let others = st
            .heard
            .iter()
            .filter(|(k, h)| h.at > recent && st.store.roster().is_machine(k));
        ids.extend(others.map(|(k, _)| *k));
        let mut seen = HashSet::new();
        ids.retain(|k| seen.insert(*k));
        ids.truncate(MAX_IDS);
        ids
    }

    /// Closes the endpoint. Other devices then know at once that this device is gone.
    pub async fn close(&self) {
        if let Err(e) = self.save_presence() {
            debug!("cannot save the presence records: {e:#}");
        }
        if let Some(ep) = self.0.local.get() {
            ep.close().await;
        }
        self.0.ep.close().await;
    }
}

enum JoinAnswer {
    Insert(Box<Statement>),
    Known,
    Name(String),
}

/// The background work of a node. It stops when this value goes away.
pub struct Tasks(JoinSet<()>);

impl Tasks {
    /// Waits forever, or until one task has a fault.
    pub async fn run(mut self) -> Result<()> {
        match self.0.join_next().await {
            Some(Err(e)) => Err(e.into()),
            _ => bail!("the network endpoint is closed"),
        }
    }
}

/// Reads statements until the last part, but at most `max` bytes.
async fn receive_statements(rx: &mut RecvStream, max: usize) -> Result<Vec<Statement>> {
    let (mut list, mut size) = (Vec::new(), 0);
    loop {
        let Msg::Sync(Message::Statements { list: part, more }) = receive(rx).await? else {
            bail!("a wrong sync message");
        };
        size += part.iter().map(Vec::len).sum::<usize>();
        // An endless row of empty parts is also a fault.
        if size > max || more && part.is_empty() {
            bail!("too many statements");
        }
        list.extend(unpack(&part));
        if !more {
            return Ok(list);
        }
    }
}

/// Can this key use `mush/sync/1`?
fn welcome(roster: &Roster, key: &Key) -> bool {
    roster.is_member(key) || *key == roster.root
}

/// Can this key use `mush/op/1`? The helper checks the exact right for each request.
fn may_work(roster: &Roster, key: &Key) -> bool {
    let caps = roster.caps(key);
    caps.has(Caps::USER) || caps.has(Caps::ROOT)
}

/// Above 100 machines, the time grows with the size, so the traffic does not.
fn presence_period(machines: usize) -> Duration {
    Duration::from_secs(300) * (machines as u32).max(100) / 100
}

/// A time between 75% and 125%, so machines do not act at the same moment.
fn jitter(d: Duration) -> Duration {
    d.mul_f64(0.75 + f64::from(u8::from_ne_bytes(mush_core::keys::random())) / 510.0)
}

/// Adds this device to a mesh with an invite. It tries each member one time.
pub async fn join_mesh(dir: &Dir, net: &Net, token: &InviteToken, name: &str) -> Result<()> {
    if dir.roster()?.is_some() {
        bail!("this device is already in a mesh");
    }
    let me = dir.key()?;
    let invite = Secret::from_seed(&token.seed);
    let ep = net.bind(&me, &[]).await?;
    let mut last = anyhow!("the invite contains no member");
    for m in &token.members {
        let Some(id) = endpoint_id(m) else { continue };
        match ask_join(&ep, id, &invite, &me, token.mesh, name).await {
            // Without the roster, the daemon of this machine knows no other member.
            Ok(genesis) => match first_roster(&ep, id, genesis).await {
                Ok((store, key)) => {
                    dir.set_meeting(key.as_slice())?;
                    dir.create_roster(&store)?;
                    ep.close().await;
                    return Ok(());
                }
                Err(e) => last = e.context(format!("member {}", m.short())),
            },
            Err(e) => last = e.context(format!("member {}", m.short())),
        }
    }
    ep.close().await;
    Err(last)
}

/// The full roster and the meeting key, from the member that accepted this machine.
async fn first_roster(
    ep: &Endpoint,
    from: EndpointId,
    genesis: Statement,
) -> Result<(Store, Option<MeetingKey>)> {
    let conn = timeout(DIAL, ep.connect(from, SYNC))
        .await
        .context("no answer")??;
    let mut store = Store::new(genesis).map_err(|e: Refused| anyhow!(e))?;
    store.insert(read_roster(&conn).await?);
    let (mut tx, mut rx) = conn.open_bi().await?;
    send(&mut tx, &Msg::AskMeeting).await?;
    let Msg::Meeting(key) = receive(&mut rx).await? else {
        bail!("a wrong answer")
    };
    conn.close(DONE.into(), b"done");
    let key = key.filter(|k| store.roster().meeting == Some((k.number, k.check())));
    Ok((store, key))
}

async fn ask_join(
    ep: &Endpoint,
    to: EndpointId,
    invite: &Secret,
    me: &Secret,
    mesh: Id,
    name: &str,
) -> Result<Statement> {
    let mut name = name.to_owned();
    for _ in 0..3 {
        let conn = timeout(DIAL, ep.connect(to, JOIN))
            .await
            .context("no answer")??;
        let (mut tx, mut rx) = conn.open_bi().await?;
        send(
            &mut tx,
            &Msg::Join(join(invite, me, mesh, &name)?.bytes().to_vec()),
        )
        .await?;
        let answer = receive(&mut rx).await;
        conn.close(DONE.into(), b"done");
        match answer? {
            Msg::Joined(bytes) => {
                let genesis = Statement::parse(&bytes)?;
                // The hash of the genesis is in the invite, so a false member cannot change it.
                if genesis.id != mesh {
                    bail!("the member answered for a different mesh");
                }
                return Ok(genesis);
            }
            Msg::NameTaken(n) => name = n,
            Msg::Refused(why) => bail!("refused: {why}"),
            _ => bail!("a wrong answer"),
        }
    }
    bail!("no free name")
}
