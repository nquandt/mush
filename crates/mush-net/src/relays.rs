//! Own relays from the settings of the mesh.
//!
//! - `relay.<label>` = `<url>` or `<url> <token>`: a relay of the owner. The token goes to the
//!   relay in the header `Authorization: Bearer`, for an `iroh-relay` with `shared_token` access.
//! - `relay.public` = `off`: do not use the public relays of n0.
//!
//! Each member can read the settings, so each member knows the token. Change the token
//! when you remove a machine that you do not trust.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use iroh::{Endpoint, RelayConfig, RelayMode, RelayUrl};
use mush_core::Roster;
use tracing::{debug, warn};

/// The relays that the settings ask for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub own: Vec<RelayConfig>,
    pub public: bool,
}

impl Plan {
    pub fn of(r: &Roster) -> Plan {
        Plan::from_settings(&r.settings)
    }

    pub fn from_settings(settings: &BTreeMap<String, String>) -> Plan {
        let mut own = Vec::new();
        for (name, value) in settings.range("relay.".to_string()..) {
            let Some(label) = name.strip_prefix("relay.") else {
                break;
            };
            if label == "public" || value.trim().is_empty() {
                continue;
            }
            match parse(value) {
                Ok(c) => own.push(c),
                Err(e) => warn!("the setting {name} is not used: {e}"),
            }
        }
        let public = settings.get("relay.public").map(|v| v.trim()) != Some("off");
        Plan { own, public }
    }

    /// The URLs of the public relays that the plan uses.
    pub fn public_urls(&self) -> Vec<RelayUrl> {
        if self.public {
            RelayMode::Default.relay_map().urls()
        } else {
            Vec::new()
        }
    }

    fn own_urls(&self) -> BTreeSet<RelayUrl> {
        self.own.iter().map(|c| c.url.clone()).collect()
    }

    /// Changes the relays of `ep` from the plan `old` to this plan.
    /// `old` is `None` for an endpoint that has the public relays and no own relay.
    pub async fn apply(&self, ep: &Endpoint, old: Option<&Plan>) {
        let before = old.map(Plan::own_urls).unwrap_or_default();
        let now = self.own_urls();
        for url in before.difference(&now) {
            ep.remove_relay(url).await;
            debug!("relay removed: {url}");
        }
        for c in &self.own {
            if old.is_none_or(|o| !o.own.contains(c)) {
                if before.contains(&c.url) {
                    // A new token: a removal closes the connection with the old one.
                    ep.remove_relay(&c.url).await;
                }
                ep.insert_relay(c.url.clone(), Arc::new(c.clone())).await;
                debug!("own relay: {}", c.url);
            }
        }
        let had_public = old.is_none_or(|o| o.public);
        if had_public && !self.public {
            for url in RelayMode::Default.relay_map().urls::<Vec<_>>() {
                if !now.contains(&url) {
                    ep.remove_relay(&url).await;
                }
            }
            debug!("no public relays");
        } else if !had_public && self.public {
            for r in RelayMode::Default.relay_map().relays::<Vec<_>>() {
                ep.insert_relay(r.url.clone(), r).await;
            }
            debug!("the public relays are in use again");
        }
    }
}

/// Reads `<url>` or `<url> <token>`.
pub fn parse(value: &str) -> Result<RelayConfig, String> {
    let mut parts = value.split_whitespace();
    let url = parts.next().ok_or("no URL")?;
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("the URL must start with https://".into());
    }
    let url: RelayUrl = url.parse().map_err(|e| format!("bad URL: {e}"))?;
    let mut c = RelayConfig::from(url);
    if let Some(token) = parts.next() {
        c = c.with_auth_token(token);
    }
    if parts.next().is_some() {
        return Err("use `<url>` or `<url> <token>`".into());
    }
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_settings() {
        let mut s = BTreeMap::new();
        s.insert("names".to_string(), "s2.internal".to_string());
        s.insert("relay.home".into(), "https://relay.example.com".into());
        s.insert("relay.work".into(), "https://r2.example.com tok3n".into());
        s.insert("relay.bad".into(), "ftp://x".into());
        s.insert("relaz".into(), "https://no.example.com".into());
        let p = Plan::from_settings(&s);
        assert!(p.public);
        assert_eq!(p.own.len(), 2);
        assert_eq!(p.own[0].url.as_str(), "https://relay.example.com/");
        assert_eq!(p.own[0].auth_token, None);
        assert_eq!(p.own[1].auth_token.as_deref(), Some("tok3n"));
        s.insert("relay.public".into(), "off".into());
        let p = Plan::from_settings(&s);
        assert!(!p.public && p.public_urls().is_empty());
        assert!(parse("https://a.example.com t extra").is_err());
    }
}
