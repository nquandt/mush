//! `mush ui`: the local portal. The API is in `docs/portal-api.md`.
//!
//! The server listens only on 127.0.0.1. Each start makes a new random token, and the server
//! checks `Host` and `Origin`, so other web pages and other accounts cannot use it.
use crate::{
    Place,
    browser::{self, Browser},
    owner, update,
};
use anyhow::{Context, Result, anyhow, bail};
use axum::{
    Json, Router,
    body::Body,
    extract::{
        DefaultBodyLimit, Query, Request, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use futures_util::StreamExt;
use include_dir::{Dir as Files, include_dir};
use mush_core::{Caps, Key, Kind, MachineState, Secret, release};
use mush_net::{Dialer, Endpoint, InviteToken, Node, now_ms, session::Link};
use mush_ops::{
    Down, Op, Up, What, Who,
    client::{Session, Worker, worker},
    worker::Type,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, net::TcpListener, sync::Semaphore, task::JoinSet, time::timeout};

/// The pages, from `web/dist`. `build.rs` makes an empty page if the folder is missing.
static PAGES: Files = include_dir!("$CARGO_MANIFEST_DIR/../../web/dist");

const DEFAULT_PORT: u16 = 7120;
/// Do not dial more machines than this at the same time.
const AT_ONCE: usize = 20;

struct App {
    node: Node,
    /// One endpoint for all the sessions. A new endpoint each time is slow.
    ep: Endpoint,
    token: String,
    port: u16,
    /// With `--host`: the public name and the check of the Access login, in place of the token.
    remote: Option<(String, crate::access::Access)>,
    /// A temporary folder for copies, below the folder of this device.
    work: PathBuf,
    /// Only one sign at a time, so two changes do not make a fork in the history.
    sign: tokio::sync::Mutex<()>,
    /// The portal in mushd: the browser signs with a passkey. This mushd controls nothing.
    browser: bool,
}

type Shared = Arc<App>;

/// An error for the page: a status and a text for a person.
struct Fail(StatusCode, String);

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        if self.0 == StatusCode::PRECONDITION_REQUIRED {
            // The orders that the browser must sign. See `browser`.
            let need: Value = serde_json::from_str(&self.1).unwrap_or_default();
            let body = json!({ "error": "sign the orders", "need": need });
            return (self.0, Json(body)).into_response();
        }
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<anyhow::Error> for Fail {
    fn from(e: anyhow::Error) -> Fail {
        if let Some(m) = e.downcast_ref::<browser::Missing>() {
            return Fail(
                StatusCode::PRECONDITION_REQUIRED,
                Value::from(m.0.clone()).to_string(),
            );
        }
        Fail(StatusCode::BAD_GATEWAY, format!("{e:#}"))
    }
}

type Answer<T> = Result<T, Fail>;

fn bad(text: impl Into<String>) -> Fail {
    Fail(StatusCode::BAD_REQUEST, text.into())
}

fn key(text: &str) -> Answer<Key> {
    text.parse()
        .map_err(|_| bad(format!("\"{text}\" is not a key")))
}

/// The portal behind a Cloudflare Tunnel with Access. See `mush ui --help`.
pub struct Remote {
    pub host: String,
    pub team: String,
    pub aud: String,
    pub emails: Vec<String>,
}

pub async fn run(p: &Place, port: Option<u16>, open: bool, remote: Option<Remote>) -> Result<()> {
    let remote = remote
        .map(|r| {
            if r.host.is_empty() || r.host.contains(['/', ':', ' ']) {
                bail!("--host is a name such as mush.example.com");
            }
            Ok((
                r.host.to_lowercase(),
                crate::access::Access::new(r.team, r.aud, r.emails)?,
            ))
        })
        .transpose()?;
    let node = p.node().await?;
    owner::need(&node, Caps::VIEW)?;
    node.reach(3).await;
    let work = node.start();
    let ep = node.net().bind_temporary().await?;
    node.net().use_relays(&ep, &node.roster()).await;
    let listener = match TcpListener::bind(("127.0.0.1", port.unwrap_or(DEFAULT_PORT))).await {
        Ok(l) => l,
        Err(_) if port.is_none() => TcpListener::bind(("127.0.0.1", 0)).await?,
        Err(e) => return Err(e).context("cannot use the port"),
    };
    let port = listener.local_addr()?.port();
    let token = Secret::generate().public().to_string();
    let temp = p.path(false)?.join("portal");
    let _ = std::fs::remove_dir_all(&temp);
    std::fs::create_dir_all(&temp)?;
    let app = Arc::new(App {
        node: node.clone(),
        ep,
        token: token.clone(),
        port,
        remote,
        work: temp.clone(),
        sign: Default::default(),
        browser: false,
    });
    if let Some((host, _)) = &app.remote {
        println!("The portal listens on http://127.0.0.1:{port} for https://{host}.");
        println!(
            "Send the tunnel to this address. Only requests with a good Access login get an answer."
        );
    } else {
        let url = format!("http://127.0.0.1:{port}/#token={token}");
        println!("The portal is at {url}");
        println!("Keep this window open. Push Ctrl+C to stop the portal.");
        if open {
            open_browser(&url);
        }
    }
    let server = axum::serve(listener, router(app.clone()));
    let result = tokio::select! {
        r = server.into_future() => r.map_err(anyhow::Error::from),
        r = work.run() => r,
        _ = tokio::signal::ctrl_c() => Ok(()),
    };
    app.ep.close().await;
    node.close().await;
    let _ = std::fs::remove_dir_all(&temp);
    result
}

fn open_browser(url: &str) {
    let mut c = if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    if c.spawn().is_err() {
        println!("Open the address in your browser.");
    }
}

fn router(app: Shared) -> Router {
    let api = Router::new()
        .route("/state", get(state))
        .route("/machines", get(machines))
        .route("/machines/confirm", post(confirm))
        .route("/machines/rename", post(rename))
        .route("/machines/tags", post(tags))
        .route("/machines/remove", post(remove))
        .route("/invite", post(invite))
        .route("/invites/close", post(close_invites))
        .route("/trust", get(trust))
        .route("/exec", post(exec))
        .route("/files/list", get(list))
        .route("/files/read", get(read))
        .route(
            "/files/write",
            put(write).layer(DefaultBodyLimit::disable()),
        )
        .route("/files/mkdir", post(mkdir))
        .route("/files/remove", post(remove_file))
        .route("/files/rename", post(rename_file))
        .route("/files/copy", post(copy))
        .route("/term", get(term))
        .route("/releases", get(releases))
        .route("/releases/approve", post(approve))
        .route("/term/need", get(term_need))
        .route_layer(middleware::from_fn_with_state(app.clone(), need_token));
    // Before the sign-in. Only in mushd.
    let signin = Router::new()
        .route("/hello", get(b_hello))
        .route("/request", post(b_request))
        .route("/grant/start", post(b_grant_start))
        .route("/grant/finish", post(b_grant_finish));
    let api = if app.browser {
        api.nest("/b", signin)
    } else {
        api
    };
    Router::new()
        .nest("/api", api)
        .fallback(page)
        // A layer, not a route layer, so the pages need the login too.
        .layer(middleware::from_fn_with_state(app.clone(), need_login))
        .layer(middleware::from_fn_with_state(app.clone(), check_origin))
        .with_state(app)
}

// ---- protection ----

async fn check_origin(State(app): State<Shared>, req: Request, next: Next) -> Response {
    if app.browser {
        // Any door can bring the page: a LAN name, a tunnel, a proxy. The API needs a grant in a
        // header, so other pages cannot use it. A WebSocket must come from the same host.
        let h = req.headers();
        let host = h.get(header::HOST).and_then(|v| v.to_str().ok());
        let origin = h.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        let same = match (host, origin) {
            (Some(_), None) => true,
            (Some(host), Some(o)) => o
                .split_once("://")
                .is_some_and(|(_, rest)| rest.eq_ignore_ascii_case(host)),
            (None, _) => false,
        };
        if !same {
            return Fail(StatusCode::FORBIDDEN, "wrong origin".into()).into_response();
        }
        let mut r = next.run(req).await;
        let h = r.headers_mut();
        h.insert(
            "x-content-type-options",
            HeaderValue::from_static("nosniff"),
        );
        h.insert("x-frame-options", HeaderValue::from_static("DENY"));
        h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
        return r;
    }
    let good = |v: Option<&HeaderValue>, prefix: &str| {
        v.and_then(|v| v.to_str().ok())
            .is_none_or(|v| match &app.remote {
                Some((host, _)) => {
                    let scheme = if prefix.is_empty() { "" } else { "https://" };
                    v.eq_ignore_ascii_case(&format!("{scheme}{host}"))
                }
                None => [
                    format!("{prefix}127.0.0.1:{}", app.port),
                    format!("{prefix}localhost:{}", app.port),
                ]
                .iter()
                .any(|g| g == v),
            })
    };
    let h = req.headers();
    // A request without `Host` is not from a browser. HTTP/1.1 always has it.
    if h.get(header::HOST).is_none() || !good(h.get(header::HOST), "") {
        return Fail(StatusCode::FORBIDDEN, "wrong host".into()).into_response();
    }
    if !good(h.get(header::ORIGIN), "http://") {
        return Fail(StatusCode::FORBIDDEN, "wrong origin".into()).into_response();
    }
    let mut r = next.run(req).await;
    let h = r.headers_mut();
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    r
}

/// In remote mode, all paths need the Access login, also the pages.
async fn need_login(State(app): State<Shared>, req: Request, next: Next) -> Response {
    let Some((_, access)) = &app.remote else {
        return next.run(req).await;
    };
    let h = req.headers();
    let token = h
        .get("cf-access-jwt-assertion")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            h.get_all(header::COOKIE)
                .iter()
                .filter_map(|v| v.to_str().ok())
                .flat_map(|v| v.split(';'))
                .find_map(|c| {
                    c.trim()
                        .strip_prefix("CF_Authorization=")
                        .map(str::to_owned)
                })
        });
    let Some(token) = token else {
        return Fail(
            StatusCode::UNAUTHORIZED,
            "sign in through Cloudflare Access".into(),
        )
        .into_response();
    };
    match access.check(&token, now_ms() / 1000).await {
        Ok(who) => {
            tracing::debug!("{who}: {} {}", req.method(), req.uri().path());
            next.run(req).await
        }
        Err(e) => Fail(StatusCode::UNAUTHORIZED, format!("{e:#}")).into_response(),
    }
}

async fn need_token(State(app): State<Shared>, req: Request, next: Next) -> Response {
    if app.browser {
        let path = req.uri().path();
        // The sign-in has no grant yet. A terminal sends its grant in the first message,
        // because a browser cannot set headers on a WebSocket.
        if path.starts_with("/api/b/")
            || path.starts_with("/b/")
            || path == "/term"
            || path == "/api/term"
        {
            return next.run(req).await;
        }
        let h = req.headers();
        let text = |n: &str| h.get(n).and_then(|v| v.to_str().ok());
        return match Browser::from_headers(
            &app.node,
            text(browser::GRANT_HEADER),
            text(browser::ORDERS_HEADER),
        ) {
            Ok(b) => browser::BROWSER.scope(Arc::new(b), next.run(req)).await,
            Err(e) => Fail(StatusCode::UNAUTHORIZED, format!("{e:#}")).into_response(),
        };
    }
    if app.remote.is_some() {
        // `need_login` checked the request.
        return next.run(req).await;
    }
    let from_header = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let from_query = req
        .uri()
        .query()
        .and_then(|q| q.split('&').find_map(|pair| pair.strip_prefix("token=")));
    let given = from_header.or(from_query).unwrap_or("");
    if !same(given.as_bytes(), app.token.as_bytes()) {
        return Fail(
            StatusCode::UNAUTHORIZED,
            "open the portal again with `mush ui`".into(),
        )
        .into_response();
    }
    next.run(req).await
}

/// Compares in constant time.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

async fn page(State(app): State<Shared>, req: Request) -> Response {
    let path = req.uri().path().trim_start_matches('/');
    let (file, cache) = match PAGES.get_file(path) {
        Some(f) if !path.is_empty() => (f, path.starts_with("assets/")),
        _ => match PAGES.get_file("index.html") {
            Some(f) => (f, false),
            None => return StatusCode::NOT_FOUND.into_response(),
        },
    };
    let kind = match file.path().extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    };
    let mut r = Response::new(Body::from(file.contents()));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if cache {
            "public, max-age=31536000, immutable"
        } else {
            "no-store"
        }),
    );
    let sockets = match &app.remote {
        Some((host, _)) => format!("wss://{host}"),
        None if app.browser => {
            let host = req
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .filter(|h| {
                    h.chars()
                        .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
                })
                .unwrap_or("localhost");
            format!("wss://{host} ws://{host}")
        }
        None => "ws://127.0.0.1:* ws://localhost:*".into(),
    };
    if let Ok(v) = HeaderValue::from_str(&format!(
        "default-src 'self'; connect-src 'self' {sockets}; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data:; frame-ancestors 'none'"
    )) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    r
}

// ---- the sign-in of a browser, in mushd ----

/// The domain of the page, for the passkey: the `Host` without the port.
fn rp_of(h: &axum::http::HeaderMap) -> Answer<String> {
    let host = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| bad("no host"))?;
    let rp = match host.rsplit_once(':') {
        Some((name, port)) if !name.ends_with(']') && port.chars().all(|c| c.is_ascii_digit()) => {
            name
        }
        _ => host,
    };
    Ok(rp.to_ascii_lowercase())
}

async fn b_hello(State(app): State<Shared>, headers: axum::http::HeaderMap) -> Answer<Json<Value>> {
    Ok(Json(browser::hello(&app.node, &rp_of(&headers)?)))
}

async fn b_request(
    State(app): State<Shared>,
    headers: axum::http::HeaderMap,
    Json(b): Json<browser::RequestBody>,
) -> Answer<Json<Value>> {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| bad("no origin"))?;
    let v = browser::request(&app.node, &rp_of(&headers)?, origin, &b)
        .map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(v))
}

#[derive(Deserialize)]
struct GrantStart {
    session: String,
}

async fn b_grant_start(
    State(app): State<Shared>,
    Json(b): Json<GrantStart>,
) -> Answer<Json<Value>> {
    Ok(Json(
        browser::grant_start(&app.node, &b.session).map_err(|e| bad(format!("{e:#}")))?,
    ))
}

async fn b_grant_finish(
    State(app): State<Shared>,
    Json(b): Json<browser::GrantBody>,
) -> Answer<Json<Value>> {
    let v = browser::grant_finish(&app.node, &b)
        .map_err(|e| Fail(StatusCode::UNAUTHORIZED, format!("{e:#}")))?;
    Ok(Json(v))
}

/// The portal in mushd. It listens on `127.0.0.1:7120`, or on the address in the setting
/// `portal.listen`. The value `off` stops it. The environment variable `MUSH_PORTAL_LISTEN`
/// changes it for one machine.
pub async fn serve_daemon(node: Node) {
    let listen = std::env::var("MUSH_PORTAL_LISTEN")
        .ok()
        .or_else(|| node.roster().settings.get("portal.listen").cloned())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| format!("127.0.0.1:{DEFAULT_PORT}"));
    if listen == "off" {
        return;
    }
    let work = std::env::temp_dir().join(format!("mush-portal-{}", node.key().short()));
    let _ = std::fs::remove_dir_all(&work);
    if let Err(e) = std::fs::create_dir_all(&work) {
        tracing::info!("the portal has no temporary folder: {e}");
        return;
    }
    let app = Arc::new(App {
        ep: node.endpoint().clone(),
        node: node.clone(),
        token: String::new(),
        // Only `mush ui` compares the port.
        port: DEFAULT_PORT,
        remote: None,
        work,
        sign: Default::default(),
        browser: true,
    });
    let pages = router(app);
    #[cfg(feature = "names")]
    tokio::spawn(crate::door::run(node, pages.clone()));
    let listener = match TcpListener::bind(listen.as_str()).await {
        Ok(l) => l,
        Err(e) => {
            tracing::info!("the portal cannot use {listen}: {e}");
            return;
        }
    };
    tracing::info!("the portal listens on {listen}");
    if let Err(e) = axum::serve(listener, pages).await {
        tracing::info!("the portal stopped: {e}");
    }
}

// ---- the mesh ----

pub fn cap_names(c: Caps) -> Vec<&'static str> {
    [
        (Caps::VIEW, "view"),
        (Caps::USER, "user"),
        (Caps::ROOT, "root"),
        (Caps::MANAGE, "manage"),
    ]
    .into_iter()
    .filter(|(x, _)| c.has(*x))
    .map(|(_, n)| n)
    .collect()
}

async fn state(State(app): State<Shared>) -> Json<Value> {
    let r = app.node.roster();
    if let Some(b) = browser::current() {
        let p = r.passkeys.get(&b.grant.grant.passkey);
        let name = p.map(|p| p.name.clone());
        // `root` is never a right of the session: the passkey signs each root order itself.
        let caps = if r.passkey_caps(&b.grant.grant.passkey).has(Caps::ROOT) {
            b.caps.with(Caps::ROOT)
        } else {
            b.caps
        };
        let here = r.machines.get(&app.node.key()).map(|m| m.name.clone());
        return Json(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "mesh": { "name": r.name, "id": r.mesh.to_string() },
            "me": { "key": null, "name": name, "caps": cap_names(caps), "passkey": true },
            "served_by": here,
            "until": b.grant.grant.not_after,
        }));
    }
    let me = app.node.key();
    let name = r.controllers.get(&me).map(|c| c.name.clone());
    Json(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "mesh": { "name": r.name, "id": r.mesh.to_string() },
        "me": { "key": me.to_string(), "name": name, "caps": cap_names(r.caps(&me)) },
    }))
}

fn need(app: &App, caps: Caps) -> Answer<()> {
    if app.browser {
        let have = browser::current().map_or(Caps::NONE, |b| b.caps);
        if have.has(caps) {
            return Ok(());
        }
        let why = if caps.has(Caps::MANAGE) {
            "a passkey session cannot change the roster: use `mush ui` or a command on a control device"
        } else {
            "the passkey does not have this right"
        };
        return Err(Fail(StatusCode::FORBIDDEN, why.into()));
    }
    owner::need(&app.node, caps).map_err(|e| Fail(StatusCode::FORBIDDEN, format!("{e:#}")))
}

#[derive(Serialize)]
struct MachineView {
    key: String,
    short: String,
    name: String,
    tags: Vec<String>,
    state: &'static str,
    code: String,
    reachable: bool,
    path: Option<&'static str>,
    heard: Option<u64>,
    os: Option<String>,
    version: Option<String>,
    /// `path` and `reachable` come from a dial now. If false, they are a guess from the last news.
    checked: bool,
    /// The last facts record: the hardware and the system. None before version 0.1.3.
    facts: Option<serde_json::Value>,
    /// What the machine can do. Empty before version 0.1.3.
    caps: Vec<String>,
}

/// The facts record for the page. The mesh and the key are elsewhere in the view.
fn facts_view(f: &mush_net::facts::Facts) -> serde_json::Value {
    serde_json::json!({
        "at": f.number,
        "host": f.host,
        "system": f.system,
        "kernel": f.kernel,
        "arch": f.arch,
        "cpu": f.cpu,
        "cores": f.cores,
        "threads": f.threads,
        "memory": f.memory,
        "memory_used": f.memory_used,
        "swap": f.swap,
        "swap_used": f.swap_used,
        "disks": f.disks,
        "boot": f.boot,
        "load": f.load,
        "more": f.more,
    })
}

#[derive(Deserialize, Default)]
struct MachinesQuery {
    /// Do not dial: answer at once from the roster and the presence records.
    #[serde(default)]
    quick: bool,
}

/// A machine that sent news in this time is probably on.
const RECENT_MS: u64 = 3 * 60 * 1000;
/// A machine that sent no news in this time is off. The quick answer does not wait for a dial.
const OFF_MS: u64 = 10 * 60 * 1000;

async fn machines(
    State(app): State<Shared>,
    Query(q): Query<MachinesQuery>,
) -> Answer<Json<Vec<MachineView>>> {
    need(&app, Caps::VIEW)?;
    let r = app.node.roster();
    let keys: Vec<Key> = r
        .machines
        .iter()
        .filter(|(k, m)| m.state != MachineState::Removed && r.is_machine(k))
        .map(|(k, _)| *k)
        .collect();
    let limit = Arc::new(Semaphore::new(AT_ONCE));
    let mut dials = JoinSet::new();
    let here = app.node.key();
    // An open connection gives the path at once: no dial for these machines.
    let open = app.node.open_paths();
    // This machine needs no dial: the page shows it as "This machine".
    for k in keys
        .iter()
        .copied()
        .filter(|k| !q.quick && *k != here && !open.contains_key(k))
    {
        let (node, limit) = (app.node.clone(), limit.clone());
        dials.spawn(async move {
            let _place = limit.acquire().await;
            let path = match timeout(Duration::from_secs(6), node.connect(&k)).await {
                Ok(Ok(conn)) => Some(if mush_net::session::is_direct(&conn) {
                    "direct"
                } else {
                    "relay"
                }),
                _ => None,
            };
            (k, path)
        });
    }
    let mut paths: HashMap<Key, Option<&'static str>> = open
        .iter()
        .map(|(k, direct)| (*k, Some(if *direct { "direct" } else { "relay" })))
        .collect();
    while let Some(Ok((k, p))) = dials.join_next().await {
        paths.insert(k, p);
    }
    // The dials can bring news.
    let r = app.node.roster();
    let heard = app.node.heard();
    let facts = app.node.facts();
    let mut out: Vec<MachineView> = keys
        .iter()
        .filter_map(|k| {
            let m = r.machines.get(k)?;
            let h = heard.get(k);
            let path = paths.get(k).copied().flatten();
            let age = h.map(|h| now_ms().saturating_sub(h.at));
            let recent = age.is_some_and(|a| a < RECENT_MS);
            // Known without a dial: an open connection, or no news for a long time.
            let known = *k == here || open.contains_key(k) || age.is_none_or(|a| a >= OFF_MS);
            Some(MachineView {
                key: k.to_string(),
                short: k.short(),
                name: m.name.clone(),
                tags: m.tags.clone(),
                state: match m.state {
                    MachineState::New => "new",
                    MachineState::Confirmed => "ok",
                    MachineState::Hold => "hold",
                    MachineState::Removed => return None,
                },
                code: owner::machine_code(k),
                reachable: *k == here || path.is_some() || (q.quick && !known && recent),
                path,
                heard: h.map(|h| h.at),
                os: h.map(|h| h.presence.os.clone()),
                version: h.map(|h| h.presence.version.clone()),
                checked: !q.quick || known,
                facts: facts.get(k).map(|h| facts_view(&h.facts)),
                caps: h.map(|h| h.presence.caps.clone()).unwrap_or_default(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(out))
}

/// Signs, and sends the change to the mesh.
async fn sign(app: &App, kinds: Vec<Kind>) -> Answer<()> {
    let _one = app.sign.lock().await;
    for k in kinds {
        app.node.sign(k)?;
    }
    app.node.share().await;
    Ok(())
}

#[derive(Deserialize)]
struct Keys {
    keys: Vec<String>,
}

async fn confirm(State(app): State<Shared>, Json(b): Json<Keys>) -> Answer<Json<Value>> {
    need(&app, Caps::MANAGE)?;
    let keys: Vec<Key> = b.keys.iter().map(|k| key(k)).collect::<Answer<_>>()?;
    if keys.is_empty() {
        return Err(bad("select a machine"));
    }
    let n = keys.len();
    sign(
        &app,
        keys.chunks(200)
            .map(|p| Kind::MachineConfirm { keys: p.to_vec() })
            .collect(),
    )
    .await?;
    Ok(Json(json!({ "confirmed": n })))
}

#[derive(Deserialize)]
struct Rename {
    key: String,
    name: String,
}

async fn rename(State(app): State<Shared>, Json(b): Json<Rename>) -> Answer<Json<Value>> {
    need(&app, Caps::MANAGE)?;
    let k = key(&b.key)?;
    if !mush_core::statement::good_name(&b.name) {
        return Err(bad("use 1 to 63 letters, digits and -"));
    }
    let r = app.node.roster();
    if r.machines
        .iter()
        .any(|(o, m)| *o != k && m.name == b.name && m.state != MachineState::Removed)
    {
        return Err(bad(format!(
            "a different machine has the name \"{}\"",
            b.name
        )));
    }
    sign(
        &app,
        vec![Kind::MachineLabel {
            key: k,
            name: Some(b.name),
            tags: None,
        }],
    )
    .await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Tags {
    key: String,
    tags: Vec<String>,
}

async fn tags(State(app): State<Shared>, Json(b): Json<Tags>) -> Answer<Json<Value>> {
    need(&app, Caps::MANAGE)?;
    let k = key(&b.key)?;
    if let Some(t) = b.tags.iter().find(|t| !mush_core::statement::good_name(t)) {
        return Err(bad(format!(
            "\"{t}\" is not a good tag: use letters, digits and -"
        )));
    }
    sign(
        &app,
        vec![Kind::MachineLabel {
            key: k,
            name: None,
            tags: Some(b.tags),
        }],
    )
    .await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct OneKey {
    key: String,
}

async fn remove(State(app): State<Shared>, Json(b): Json<OneKey>) -> Answer<Json<Value>> {
    need(&app, Caps::MANAGE)?;
    let k = key(&b.key)?;
    if !app.node.roster().machines.contains_key(&k) {
        return Err(bad("no machine has this key"));
    }
    {
        let _one = app.sign.lock().await;
        // A thief can have an open invite on the disk.
        owner::close(&app.node, |i| i.joined.contains(&k))?;
        app.node.sign(Kind::MachineRemove { key: k })?;
        app.node.share().await;
    }
    // The removed machine knows the meeting key. A new key keeps it out of the meeting place.
    let warning = match owner::next_meeting_key(&app.node, false, true).await {
        Ok(()) => {
            app.node.share().await;
            None
        }
        Err(e) => Some(format!("the meeting key did not change: {e:#}")),
    };
    Ok(Json(json!({ "warning": warning })))
}

#[derive(Deserialize)]
struct NewInvite {
    #[serde(default = "one")]
    uses: u32,
    #[serde(default = "one")]
    hours: u32,
    #[serde(default)]
    tags: Vec<String>,
}

fn one() -> u32 {
    1
}

async fn invite(State(app): State<Shared>, Json(b): Json<NewInvite>) -> Answer<Json<Value>> {
    need(&app, Caps::MANAGE)?;
    if b.uses == 0 || b.uses > 1000 || b.hours == 0 || b.hours > 24 * 30 {
        return Err(bad("use 1 to 1000 machines and 1 to 720 hours"));
    }
    let secret = Secret::generate();
    let not_after = now_ms() + u64::from(b.hours) * 3_600_000;
    sign(
        &app,
        vec![Kind::InviteOpen {
            key: secret.public(),
            uses: b.uses,
            not_after,
            tags: b.tags,
        }],
    )
    .await?;
    let r = app.node.roster();
    // This device runs while the portal is open, so it can accept the machine too.
    let mut members = vec![app.node.key()];
    members.extend(
        app.node
            .connected()
            .into_iter()
            .filter(|k| r.is_machine(k))
            .take(2),
    );
    let text = InviteToken {
        mesh: r.mesh,
        seed: *secret.seed(),
        members,
    }
    .text();
    let site = update::SCRIPTS;
    Ok(Json(json!({
        "invite": text,
        "linux": format!("curl -fsSL {site}/install.sh | sh -s -- {text}"),
        "windows": format!("& ([scriptblock]::Create((irm {site}/install.ps1))) {text}"),
        "expires": not_after,
    })))
}

async fn close_invites(State(app): State<Shared>) -> Answer<Json<Value>> {
    need(&app, Caps::MANAGE)?;
    let n = {
        let _one = app.sign.lock().await;
        let n = owner::close(&app.node, |_| true)?;
        app.node.share().await;
        n
    };
    Ok(Json(json!({ "closed": n })))
}

async fn trust(State(app): State<Shared>) -> Answer<Json<Value>> {
    need(&app, Caps::VIEW)?;
    let r = app.node.roster();
    let me = app.node.key();
    let controllers: Vec<Value> = r
        .controllers
        .iter()
        .map(|(k, c)| {
            json!({
                "key": k.to_string(), "name": c.name, "caps": cap_names(c.caps),
                "removed": c.removed, "me": *k == me,
            })
        })
        .collect();
    let invites: Vec<Value> = r
        .invites
        .iter()
        .map(|(k, i)| {
            json!({
                "key": k.to_string(), "uses": i.uses, "used": i.joined.len(),
                "expires": i.not_after, "tags": i.tags, "closed": i.closed,
            })
        })
        .collect();
    Ok(Json(json!({
        "root": r.root.to_string(),
        "controllers": controllers,
        "invites": invites,
    })))
}

// ---- sessions ----

#[derive(Deserialize, Default, Clone)]
struct WhoJson {
    #[serde(default)]
    root: bool,
    #[serde(default)]
    user: Option<String>,
}

impl WhoJson {
    fn who(&self) -> Who {
        match &self.user {
            Some(u) if !u.is_empty() => Who::Named(u.clone()),
            _ if self.root => Who::Root,
            _ => Who::Default,
        }
    }
}

/// A session, and the connection that it uses. The connection must stay open.
struct Open {
    _link: Link,
    session: Session,
}

/// Opens a session. If the machine does not know this device yet, it syncs and tries again.
async fn open(app: &App, k: Key, op: &Op) -> Result<Open> {
    if app.browser {
        let b = browser::current().context("sign in with a passkey")?;
        let order = b.take(&app.node, &k, op)?;
        let link = app.node.open_session(&k).await?;
        let start = async {
            let (rx, tx) = link.stream().await?;
            Session::open_order(Box::new(rx), Box::new(tx), &order, op).await
        };
        let session = match timeout(Duration::from_secs(30), start).await {
            Ok(Ok(s)) => s,
            Ok(Err(e)) if link.refused() => {
                return Err(e.context(
                    "the machine refuses orders from a browser: it can have a version of mush before 0.2",
                ));
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => bail!("the machine does not start the session"),
        };
        return Ok(Open {
            _link: link,
            session,
        });
    }
    let mut last = anyhow!("no answer");
    for attempt in 0..2 {
        let d = Dialer::from_node(&app.node, app.ep.clone());
        let link = match d.connect(&k).await {
            Ok(l) => l,
            Err(e) => return Err(e),
        };
        let start = async {
            let (rx, tx) = link.stream().await?;
            Session::open(
                Box::new(rx),
                Box::new(tx),
                d.secret(),
                d.roster().mesh,
                &k,
                op,
            )
            .await
        };
        match timeout(Duration::from_secs(30), start).await {
            Ok(Ok(session)) => {
                return Ok(Open {
                    _link: link,
                    session,
                });
            }
            Ok(Err(e)) if link.refused() && attempt == 0 => {
                last = e;
                let _ = app.node.connect(&k).await;
            }
            Ok(Err(e)) if link.refused() => {
                return Err(e.context("the machine does not accept this device"));
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => bail!("the machine does not start the session"),
        }
    }
    Err(last)
}

fn is_windows(app: &App, k: &Key) -> bool {
    app.node
        .heard()
        .get(k)
        .is_some_and(|h| h.presence.os.starts_with("windows"))
}

#[derive(Deserialize)]
struct ExecBody {
    keys: Vec<String>,
    command: String,
    #[serde(default)]
    who: WhoJson,
    timeout: Option<u64>,
}

async fn exec(State(app): State<Shared>, Json(b): Json<ExecBody>) -> Answer<Json<Vec<Value>>> {
    let keys: Vec<Key> = b.keys.iter().map(|k| key(k)).collect::<Answer<_>>()?;
    if keys.is_empty() || b.command.trim().is_empty() {
        return Err(bad("select a machine and write a command"));
    }
    let wait = Duration::from_secs(b.timeout.unwrap_or(60).clamp(1, 600));
    let who = b.who.who();
    let limit = Arc::new(Semaphore::new(AT_ONCE));
    let mut tasks = JoinSet::new();
    let ops: Vec<(Key, Op)> = keys
        .into_iter()
        .map(|k| {
            let command = if is_windows(&app, &k) {
                vec!["cmd".into(), "/c".into(), b.command.clone()]
            } else {
                vec!["sh".into(), "-c".into(), b.command.clone()]
            };
            let what = What::Run {
                command,
                dir: None,
                window: None,
                term: None,
            };
            (
                k,
                Op {
                    who: who.clone(),
                    what,
                },
            )
        })
        .collect();
    // A browser signs all the orders first, so that no machine runs the command two times.
    let signer = browser::current();
    if let Some(s) = &signer {
        let list: Vec<(Key, &Op)> = ops.iter().map(|(k, op)| (*k, op)).collect();
        s.ready(&app.node, &list)?;
    }
    for (k, op) in ops {
        let (app, limit, signer) = (app.clone(), limit.clone(), signer.clone());
        let task = async move {
            let _place = limit.acquire().await;
            let started = Instant::now();
            let work = async {
                let o = open(&app, k, &op).await?;
                o.session.collect().await
            };
            let result = timeout(wait, work)
                .await
                .unwrap_or_else(|_| Err(anyhow!("no end after {} s", wait.as_secs())));
            let ms = started.elapsed().as_millis() as u64;
            match result {
                Ok((code, out, err)) => json!({
                    "key": k.to_string(), "code": code, "ms": ms, "error": null,
                    "stdout": String::from_utf8_lossy(&out), "stderr": String::from_utf8_lossy(&err),
                }),
                Err(e) => json!({
                    "key": k.to_string(), "code": null, "ms": ms, "error": format!("{e:#}"),
                    "stdout": "", "stderr": "",
                }),
            }
        };
        match signer {
            Some(s) => tasks.spawn(browser::BROWSER.scope(s, task)),
            None => tasks.spawn(task),
        };
    }
    let mut out = vec![];
    while let Some(r) = tasks.join_next().await {
        out.push(r.map_err(|e| anyhow!(e))?);
    }
    Ok(Json(out))
}

async fn open_worker(app: &App, k: Key, who: &WhoJson) -> Result<(Worker, Link)> {
    let o = open(app, k, &worker(who.who())).await?;
    Ok((Worker::from(o.session), o._link))
}

#[derive(Deserialize)]
struct PathQuery {
    key: String,
    path: String,
    who: Option<String>,
}

impl PathQuery {
    fn who(&self) -> Answer<WhoJson> {
        match &self.who {
            Some(w) if !w.is_empty() => {
                serde_json::from_str(w).map_err(|_| bad("`who` is not correct JSON"))
            }
            _ => Ok(WhoJson::default()),
        }
    }
}

fn kind_name(t: Type) -> &'static str {
    match t {
        Type::File => "file",
        Type::Folder => "folder",
        Type::Link => "link",
        Type::Other => "other",
    }
}

async fn list(State(app): State<Shared>, Query(q): Query<PathQuery>) -> Answer<Json<Value>> {
    let (k, who) = (key(&q.key)?, q.who()?);
    let (mut w, mut _link) = open_worker(&app, k, &who).await?;
    let full = match w.expand(&q.path).await {
        Ok(p) => p,
        // A machine that accepts orders from a browser knows `Expand`.
        Err(e) if app.browser => return Err(e.into()),
        Err(_) => {
            // A worker of mush 0.1.0 does not know `Expand`, and it stops.
            (w, _link) = open_worker(&app, k, &who).await?;
            q.path.clone()
        }
    };
    let mut entries = w.list(&full).await?;
    entries.sort_by(|a, b| {
        (a.kind != Type::Folder, a.name.to_lowercase())
            .cmp(&(b.kind != Type::Folder, b.name.to_lowercase()))
    });
    let entries: Vec<Value> = entries
        .iter()
        .map(|e| {
            json!({
                "name": e.name, "kind": kind_name(e.kind), "size": e.size,
                "changed": e.changed * 1000,
            })
        })
        .collect();
    Ok(Json(json!({ "path": full, "entries": entries })))
}

/// A new empty folder for one copy. It goes away with the value.
struct Temp(PathBuf);

impl Temp {
    fn new(app: &App) -> Result<Temp> {
        let p = app.work.join(Secret::generate().public().short());
        std::fs::create_dir_all(&p)?;
        Ok(Temp(p))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn last_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// A file name that is safe on this computer.
fn safe_name(name: &str) -> Answer<&str> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', ':', '\0']) {
        return Err(bad(format!("\"{name}\" is not a file name")));
    }
    Ok(name)
}

async fn read(State(app): State<Shared>, Query(q): Query<PathQuery>) -> Answer<Response> {
    let (mut w, _link) = open_worker(&app, key(&q.key)?, &q.who()?).await?;
    let name = safe_name(last_name(&q.path))?.to_owned();
    let temp = Temp::new(&app)?;
    let file = w.download(&q.path, &temp.0, |_, _| {}).await?;
    let f = tokio::fs::File::open(&file)
        .await
        .context("cannot read the copy")?;
    let size = f.metadata().await.context("cannot read the copy")?.len();
    // The stream keeps the temporary folder until the page has all the bytes.
    let stream = tokio_util::io::ReaderStream::new(f).map(move |piece| {
        let _keep = &temp;
        piece
    });
    let mut r = Response::new(Body::from_stream(stream));
    let h = r.headers_mut();
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    let ascii: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && c != '"' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{ascii}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(r)
}

fn parent(path: &str) -> &str {
    let t = path.trim_end_matches(['/', '\\']);
    match t.rfind(['/', '\\']) {
        Some(0) => &t[..1],
        Some(i) => &t[..i],
        None => ".",
    }
}

async fn write(
    State(app): State<Shared>,
    Query(q): Query<PathQuery>,
    body: Body,
) -> Answer<Json<Value>> {
    let k = key(&q.key)?;
    let name = safe_name(last_name(&q.path))?.to_owned();
    let temp = Temp::new(&app)?;
    let local = temp.0.join(&name);
    let mut f = tokio::fs::File::create(&local)
        .await
        .context("cannot save the upload")?;
    let mut pieces = body.into_data_stream();
    while let Some(piece) = pieces.next().await {
        let piece = piece.map_err(|e| bad(format!("the upload stopped: {e}")))?;
        f.write_all(&piece)
            .await
            .context("cannot save the upload")?;
    }
    f.flush().await.context("cannot save the upload")?;
    drop(f);
    let (mut w, _link) = open_worker(&app, k, &q.who()?).await?;
    let wrote = w.upload(&local, parent(&q.path), |_, _| {}).await?;
    Ok(Json(json!({ "path": wrote })))
}

#[derive(Deserialize)]
struct FileBody {
    key: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    all: bool,
    #[serde(default)]
    from: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    who: WhoJson,
}

async fn mkdir(State(app): State<Shared>, Json(b): Json<FileBody>) -> Answer<Json<Value>> {
    let (mut w, _link) = open_worker(&app, key(&b.key)?, &b.who).await?;
    w.make_dir(&b.path).await?;
    Ok(Json(json!({})))
}

async fn remove_file(State(app): State<Shared>, Json(b): Json<FileBody>) -> Answer<Json<Value>> {
    let (mut w, _link) = open_worker(&app, key(&b.key)?, &b.who).await?;
    w.remove(&b.path, b.all).await?;
    Ok(Json(json!({})))
}

async fn rename_file(State(app): State<Shared>, Json(b): Json<FileBody>) -> Answer<Json<Value>> {
    let (mut w, _link) = open_worker(&app, key(&b.key)?, &b.who).await?;
    w.rename(&b.from, &b.to).await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Side {
    key: String,
    path: String,
}

#[derive(Deserialize)]
struct CopyBody {
    from: Side,
    to: Side,
    #[serde(default)]
    who: WhoJson,
    /// The account on the target machine. Without it, `who` is used on both machines.
    #[serde(default)]
    to_who: Option<WhoJson>,
}

/// Copies through this computer. A direct copy between the two machines is for later.
async fn copy(State(app): State<Shared>, Json(b): Json<CopyBody>) -> Answer<Json<Value>> {
    let (from, to) = (key(&b.from.key)?, key(&b.to.key)?);
    let to_who = b.to_who.clone().unwrap_or_else(|| b.who.clone());
    if let Some(s) = browser::current() {
        let (op_from, op_to) = (worker(b.who.who()), worker(to_who.who()));
        s.ready(&app.node, &[(from, &op_from), (to, &op_to)])?;
    }
    let temp = Temp::new(&app)?;
    let file = {
        let (mut w, _link) = open_worker(&app, from, &b.who).await?;
        if w.stat(&b.from.path).await?.kind != Type::File {
            return Err(bad("the portal copies one file at a time"));
        }
        w.download(&b.from.path, &temp.0, |_, _| {}).await?
    };
    let (mut w, _link) = open_worker(&app, to, &to_who).await?;
    let wrote = w.upload(&file, &b.to.path, |_, _| {}).await?;
    Ok(Json(json!({ "path": wrote })))
}

#[derive(Deserialize)]
struct TermQuery {
    key: String,
    cols: Option<u16>,
    rows: Option<u16>,
    #[serde(default)]
    root: bool,
    user: Option<String>,
}

impl TermQuery {
    fn op(&self) -> Op {
        let who = WhoJson {
            root: self.root,
            user: self.user.clone(),
        };
        let window = (
            self.cols.unwrap_or(80).max(10),
            self.rows.unwrap_or(24).max(4),
        );
        Op {
            who: who.who(),
            what: What::Run {
                command: vec![],
                dir: None,
                window: Some(window),
                term: Some("xterm-256color".into()),
            },
        }
    }
}

/// For a browser: the order of a terminal, to sign before it opens the WebSocket.
async fn term_need(State(app): State<Shared>, Query(q): Query<TermQuery>) -> Answer<Json<Value>> {
    let k = key(&q.key)?;
    let s = browser::current().ok_or_else(|| bad("only for a passkey session"))?;
    match s.ready(&app.node, &[(k, &q.op())]) {
        Ok(()) => Ok(Json(json!({ "need": [] }))),
        Err(e) => match e.downcast::<browser::Missing>() {
            Ok(m) => Ok(Json(json!({ "need": m.0 }))),
            Err(e) => Err(e.into()),
        },
    }
}

/// The first message of a terminal from a browser: the grant and the signed order.
#[derive(Deserialize)]
struct TermStart {
    grant: String,
    orders: String,
}

async fn term(
    State(app): State<Shared>,
    Query(q): Query<TermQuery>,
    ws: WebSocketUpgrade,
) -> Answer<Response> {
    let k = key(&q.key)?;
    let op = q.op();
    Ok(ws.on_upgrade(move |mut socket| async move {
        if app.browser {
            let end = |e: String| Message::Text(json!({ "error": e }).to_string().into());
            let first = match timeout(Duration::from_secs(30), socket.recv()).await {
                Ok(Some(Ok(Message::Text(t)))) => serde_json::from_str::<TermStart>(&t).ok(),
                _ => None,
            };
            let Some(first) = first else {
                let _ = socket.send(end("the page did not sign in".into())).await;
                return;
            };
            let b = match Browser::from_headers(&app.node, Some(&first.grant), Some(&first.orders))
            {
                Ok(b) => Arc::new(b),
                Err(e) => {
                    let _ = socket.send(end(format!("{e:#}"))).await;
                    return;
                }
            };
            let work = terminal(&app, k, &op, socket);
            if let Err(e) = browser::BROWSER.scope(b, work).await {
                tracing::debug!("terminal: {e:#}");
            }
            return;
        }
        if let Err(e) = terminal(&app, k, &op, socket).await {
            tracing::debug!("terminal: {e:#}");
        }
    }))
}

#[derive(Deserialize)]
struct Resize {
    cols: u16,
    rows: u16,
}

async fn terminal(app: &App, k: Key, op: &Op, mut ws: WebSocket) -> Result<()> {
    let end = |v: Value| Message::Text(v.to_string().into());
    let o = match open(app, k, op).await {
        Ok(o) => o,
        Err(e) => {
            let _ = ws.send(end(json!({ "error": format!("{e:#}") }))).await;
            return Ok(());
        }
    };
    let (mut tx, mut rx) = o.session.into_parts();
    let result: Result<Option<i32>> = async {
        loop {
            tokio::select! {
                m = ws.recv() => match m {
                    Some(Ok(Message::Binary(b))) => tx.send(&Up::Input(b.to_vec())).await?,
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(r) = serde_json::from_str::<Resize>(&t) {
                            tx.send(&Up::Window(r.cols, r.rows)).await?;
                        }
                    }
                    Some(Ok(_)) => {}
                    // The page closed: stop the session.
                    _ => return Ok(None),
                },
                d = rx.receive::<Down>() => match d? {
                    Down::Output(b) | Down::Errors(b) => {
                        ws.send(Message::Binary(b.into())).await?;
                    }
                    Down::Exit(code) => return Ok(Some(code)),
                    Down::Failed(why) => bail!("{why}"),
                    Down::Started | Down::Alive => {}
                },
            }
        }
    }
    .await;
    match result {
        Ok(Some(code)) => {
            let _ = tx.send(&Up::Bye).await;
            let _ = ws.send(end(json!({ "exit": code }))).await;
        }
        Ok(None) => {}
        Err(e) => {
            let _ = ws.send(end(json!({ "error": format!("{e:#}") }))).await;
        }
    }
    let _ = ws.send(Message::Close(None)).await;
    Ok(())
}

// ---- releases ----

async fn releases(State(app): State<Shared>) -> Answer<Json<Value>> {
    need(&app, Caps::VIEW)?;
    let r = app.node.roster();
    let approved = release::newest(&r.releases, "0.0.0").map(|(v, _)| v.clone());
    let heard = app.node.heard();
    let machines: Vec<Value> = r
        .machines
        .iter()
        .filter(|(_, m)| m.state != MachineState::Removed)
        .map(|(k, m)| {
            json!({
                "key": k.to_string(), "name": m.name,
                "version": heard.get(k).map(|h| h.presence.version.clone()),
            })
        })
        .collect();
    Ok(Json(json!({ "approved": approved, "machines": machines })))
}

#[derive(Deserialize)]
struct Approve {
    version: Option<String>,
}

async fn approve(State(app): State<Shared>, Json(b): Json<Approve>) -> Answer<Json<Value>> {
    need(&app, Caps::MANAGE)?;
    let (version, hash) = update::check_release(&app.node, b.version).await?;
    let r = app.node.roster();
    if !r.releases.iter().any(|(v, h)| *v == version && *h == hash) {
        sign(
            &app,
            vec![Kind::ReleaseApprove {
                version: version.clone(),
                hash,
            }],
        )
        .await?;
    }
    Ok(Json(json!({ "version": version })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parent_of_a_path() {
        assert_eq!(parent("/a/b/c.txt"), "/a/b");
        assert_eq!(parent("/c.txt"), "/");
        assert_eq!(parent(r"C:\x\y.txt"), r"C:\x");
        assert_eq!(parent("~/y.txt"), "~");
        assert_eq!(parent("y.txt"), ".");
    }

    #[test]
    fn a_name_cannot_go_up() {
        assert!(safe_name("..").is_err());
        assert!(safe_name("a/b").is_err());
        assert!(safe_name("C:x").is_err());
        assert_eq!(safe_name("a.txt").ok(), Some("a.txt"));
        assert_eq!(last_name("/x/y/z.bin"), "z.bin");
        assert_eq!(last_name(r"C:\x\z.bin"), "z.bin");
    }

    #[test]
    fn same_compares_all() {
        assert!(same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd"));
        assert!(!same(b"abc", b"ab"));
    }
}
