//! Looks once a day whether a newer version was released. It only asks for the latest version number;
//! nothing about this PC or its mail is sent, and nothing is downloaded or installed.
use crate::{net, view::now, Hub};
use serde_json::{json, Value};
use std::sync::Arc;

const DAY: i64 = 86_400;

fn numbers(v: &str) -> Vec<u32> {
    v.trim_start_matches('v').split(['.', '-']).map_while(|p| p.parse().ok()).collect()
}
fn newer(found: &str, ours: &str) -> bool {
    let (a, b) = (numbers(found), numbers(ours));
    a.len() == 3 && a > b
}

impl Hub {
    /// What the window should offer, or null.
    pub fn update(&self) -> Value {
        let v = self.db.setting("updateFound");
        let known = v.as_str().unwrap_or_default();
        if self.checks_updates() && newer(known, env!("CARGO_PKG_VERSION")) {
            json!({"version": known.trim_start_matches('v'), "url": format!("{}/releases/latest", env!("CARGO_PKG_REPOSITORY"))})
        } else {
            Value::Null
        }
    }
    fn checks_updates(&self) -> bool {
        self.db.setting("updates").as_bool().unwrap_or(true)
    }
    /// Called now and then. A failed try waits for the next day too, so it can never become a flood.
    pub fn look_for_update(self: &Arc<Self>) {
        if cfg!(feature = "testing")
            || !self.checks_updates()
            || self.db.setting("updateChecked").as_i64().unwrap_or(0) + DAY > now()
        {
            return;
        }
        let _ = self.db.save_settings(&json!({"updateChecked": now()}));
        let hub = self.clone();
        std::thread::spawn(move || {
            let url = format!(
                "{}/releases/latest",
                env!("CARGO_PKG_REPOSITORY").replace("https://github.com/", "https://api.github.com/repos/")
            );
            let Ok((200, body)) = net::get(&url, "Accept: application/vnd.github+json\r\n") else { return };
            let v: Value = serde_json::from_slice(&body).unwrap_or_default();
            if let Some(tag) = v["tag_name"].as_str().filter(|t| numbers(t).len() == 3 && t.len() < 20) {
                let _ = hub.db.save_settings(&json!({"updateFound": tag}));
                hub.send_state();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compares_versions() {
        assert!(newer("v0.12.0", "0.11.2") && newer("0.11.10", "0.11.9") && newer("1.0.0", "0.99.9"));
        assert!(!newer("v0.11.2", "0.11.2") && !newer("0.9.0", "0.11.2") && !newer("nightly", "0.1.0") && !newer("", "0.1.0"));
    }
}
