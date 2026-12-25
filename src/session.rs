//! A session file: cookies and local storage, so an agent stays signed in between runs.

use crate::js::Storage;
use crate::net::{Net, create_private};
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;

pub struct Session {
    pub path: String,
    saved: String,
}

impl Session {
    /// Load `path` if it exists; it is created on the first save.
    pub fn open(path: &str, net: &Net, storage: &Storage) -> Result<Self, String> {
        let mut saved = String::new();
        if Path::new(path).exists() {
            saved = std::fs::read_to_string(path).map_err(|e| format!("cannot read session {path}: {e}"))?;
            let v: Value = serde_json::from_str(&saved).map_err(|e| format!("{path} is not a Netrai session: {e}"))?;
            if v["netrai_session"] != 1 {
                return Err(format!("{path} is not a Netrai session"));
            }
            net.restore_cookies(&v["cookies"])?;
            for (origin, items) in v["local"].as_object().into_iter().flatten() {
                let items = items.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())));
                storage.borrow_mut().insert(("local".into(), origin.clone()), items.collect());
            }
        }
        Ok(Session { path: path.into(), saved })
    }

    /// Write the file if anything changed. A crash midway leaves the old one whole.
    pub fn save(&mut self, net: &Net, storage: &Storage) -> Result<(), String> {
        let local: serde_json::Map<String, Value> = storage.borrow().iter().filter(|((kind, _), m)| kind == "local" && !m.is_empty()).map(|((_, origin), m)| (origin.clone(), json!(m))).collect();
        let now = json!({"netrai_session": 1, "cookies": net.cookies(), "local": local}).to_string();
        if now == self.saved {
            return Ok(());
        }
        let part = format!("{}.part", self.path);
        let write = || {
            create_private(&part)?.write_all(now.as_bytes())?;
            std::fs::rename(&part, &self.path)
        };
        write().map_err(|e| format!("cannot save session {}: {e}", self.path))?;
        self.saved = now;
        Ok(())
    }
}
