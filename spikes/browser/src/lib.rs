//! Spike 5: a browser dials a native iroh endpoint by its ID only.
use iroh::{Endpoint, EndpointId, endpoint::presets};
use wasm_bindgen::prelude::*;

fn err(e: impl std::fmt::Display) -> JsError {
    JsError::new(&format!("{e:#}"))
}

#[wasm_bindgen]
pub async fn dial(id: String, bytes: u32) -> Result<String, JsError> {
    let now = js_sys::Date::now;
    let t = now();
    let ep = Endpoint::bind(presets::N0).await.map_err(err)?;
    ep.online().await;
    let ready = now() - t;
    let t = now();
    let id: EndpointId = id.parse().map_err(err)?;
    let c = ep.connect(id, b"mush-spike/dial/0").await.map_err(err)?;
    let connected = now() - t;
    let mut small = vec![];
    for i in 0..11 {
        let n = if i == 10 { bytes } else { 1 };
        let t = now();
        let (mut tx, mut rx) = c.open_bi().await.map_err(err)?;
        tx.write_all(&n.to_be_bytes()).await.map_err(err)?;
        tx.finish().map_err(err)?;
        let got = rx.read_to_end(n as usize).await.map_err(err)?;
        if got.len() != n as usize {
            return Err(JsError::new("short answer"));
        }
        small.push(now() - t);
    }
    let big = small.pop().unwrap_or_default();
    small.sort_by(f64::total_cmp);
    let relay = c.paths().iter().all(|p| p.is_relay());
    c.close(0u32.into(), b"done");
    ep.close().await;
    Ok(format!(
        "ready {ready:.0} ms; connected {connected:.0} ms; small request {:.0} ms; {bytes} bytes in {big:.0} ms; relay only: {relay}",
        small[5]
    ))
}
