//! What an add-on keeps (browser.storage), each in a folder of its own that only you can read.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

use serde_json::{json, Map, Value};

#[derive(Default)]
pub struct Store {
    dir: PathBuf,
    /// "local", "sync" (kept here as well: there is no account it could go to) and "session",
    /// which is in memory only.
    areas: BTreeMap<String, Map<String, Value>>,
    unsaved: Vec<String>,
    /// A file that could not be read is left as it is, and nothing is saved over it.
    broken: Vec<String>,
}

pub fn dir(id: &str) -> PathBuf {
    wl_demo::data_dir().join("addon-data").join(id)
}

impl Store {
    pub fn open(dir: PathBuf) -> Store {
        let mut s = Store { dir, ..Default::default() };
        for a in ["local", "sync"] {
            match std::fs::read(s.dir.join(format!("{a}.json"))) {
                Ok(b) => match serde_json::from_slice(&b) {
                    Ok(m) => drop(s.areas.insert(a.into(), m)),
                    Err(e) => {
                        eprintln!("WolfLite: what an add-on kept can't be read, and is left alone: {e}");
                        s.broken.push(a.into());
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => s.broken.push(a.into()),
            }
        }
        s
    }

    /// The names that are asked for (None: all).
    pub fn get(&self, area: &str, names: &Value) -> Value {
        let Some(m) = self.areas.get(area) else { return json!({}) };
        match names.as_array() {
            None => Value::Object(m.clone()),
            Some(n) => Value::Object(n.iter().filter_map(Value::as_str).filter_map(|k| Some((k.to_string(), m.get(k)?.clone()))).collect()),
        }
    }

    /// Returns what is another value now: {name: {oldValue, newValue}}.
    pub fn set(&mut self, area: &str, new: &Value) -> Map<String, Value> {
        let m = self.areas.entry(area.into()).or_default();
        let mut changes = Map::new();
        for (k, v) in new.as_object().into_iter().flatten() {
            let old = m.insert(k.clone(), v.clone());
            if old.as_ref() != Some(v) {
                let mut c = json!({ "newValue": v });
                if let Some(old) = old {
                    c["oldValue"] = old;
                }
                changes.insert(k.clone(), c);
            }
        }
        self.changed(area, &changes);
        changes
    }

    /// (None: all of them.)
    pub fn remove(&mut self, area: &str, names: Option<&Value>) -> Map<String, Value> {
        let m = self.areas.entry(area.into()).or_default();
        let names: Vec<String> = match names {
            None => m.keys().cloned().collect(),
            Some(n) => n.as_array().into_iter().flatten().filter_map(|k| k.as_str().map(str::to_owned)).collect(),
        };
        let changes: Map<String, Value> = names.into_iter().filter_map(|k| m.remove(&k).map(|old| (k, json!({ "oldValue": old })))).collect();
        self.changed(area, &changes);
        changes
    }

    fn changed(&mut self, area: &str, changes: &Map<String, Value>) {
        if area != "session" && !changes.is_empty() && !self.unsaved.iter().any(|a| a == area) {
            self.unsaved.push(area.into());
        }
    }

    pub fn save(&mut self) {
        for a in std::mem::take(&mut self.unsaved) {
            if self.broken.contains(&a) {
                continue;
            }
            if let Err(e) = self.write(&a) {
                eprintln!("WolfLite: what an add-on keeps could not be saved: {e}");
                self.unsaved.push(a);
            }
        }
    }

    fn write(&self, area: &str) -> std::io::Result<()> {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.dir)?;
        let (to, new) = (self.dir.join(format!("{area}.json")), self.dir.join(format!("{area}.new")));
        let _ = std::fs::remove_file(&new);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
        f.write_all(&serde_json::to_vec(&self.areas.get(area))?)?;
        f.sync_all()?;
        std::fs::rename(new, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn what_an_add_on_keeps_is_there_again_and_only_for_you() {
        let dir = std::env::temp_dir().join(format!("wl-addon-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Store::open(dir.clone());
        assert_eq!(s.set("local", &json!({ "a": 1, "b": [2] })).len(), 2);
        assert_eq!(Value::Object(s.set("local", &json!({ "a": 1, "b": 3 }))), json!({ "b": { "oldValue": [2], "newValue": 3 } }));
        s.set("session", &json!({ "key": "secret" }));
        s.remove("local", Some(&json!(["a", "nothing"])));
        s.save();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&dir), mode(&dir.join("local.json"))), (0o700, 0o600));
        let s = Store::open(dir.clone());
        assert_eq!((s.get("local", &Value::Null), s.get("session", &Value::Null)), (json!({ "b": 3 }), json!({})));
        // A damaged file isn't written over.
        std::fs::write(dir.join("local.json"), "{").unwrap();
        let mut s = Store::open(dir.clone());
        s.set("local", &json!({ "x": 1 }));
        s.save();
        assert_eq!(std::fs::read_to_string(dir.join("local.json")).unwrap(), "{");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
