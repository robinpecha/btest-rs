//! JSON files in the app's private data directory: profiles, settings and the test history
//! (`history/<id>.json`, newest first by id). Writes go through a temporary file + rename.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::model::{AppSettings, Profile, Record, RecordHead};

pub struct Store {
    dir: PathBuf,
}

/// Keep at most this many history records; older ones are removed.
const HISTORY_LIMIT: usize = 500;

impl Store {
    pub fn new(dir: PathBuf) -> std::io::Result<Self> {
        fs::create_dir_all(dir.join("history"))?;
        Ok(Self { dir })
    }

    fn read<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        fs::read(self.dir.join(name))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn profiles(&self) -> Vec<Profile> {
        self.read("profiles.json")
    }

    pub fn save_profiles(&self, p: &[Profile]) -> Result<(), String> {
        write_json(&self.dir.join("profiles.json"), &p)
    }

    pub fn settings(&self) -> AppSettings {
        self.read("settings.json")
    }

    pub fn save_settings(&self, s: &AppSettings) -> Result<(), String> {
        write_json(&self.dir.join("settings.json"), s)
    }

    fn record_path(&self, id: &str) -> Result<PathBuf, String> {
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("invalid record id".into());
        }
        Ok(self.dir.join("history").join(format!("{id}.json")))
    }

    pub fn save_record(&self, r: &Record) -> Result<(), String> {
        write_json(&self.record_path(&r.id)?, r)?;
        // index of heads for a fast list
        let mut heads = self.history();
        heads.retain(|h| h.id != r.id);
        heads.insert(0, RecordHead::from(r));
        while heads.len() > HISTORY_LIMIT {
            if let Some(old) = heads.pop() {
                if let Ok(p) = self.record_path(&old.id) {
                    let _ = fs::remove_file(p);
                }
            }
        }
        write_json(&self.dir.join("history.json"), &heads)
    }

    pub fn history(&self) -> Vec<RecordHead> {
        self.read("history.json")
    }

    pub fn record(&self, id: &str) -> Result<Record, String> {
        let b = fs::read(self.record_path(id)?).map_err(|_| "record not found".to_string())?;
        serde_json::from_slice(&b).map_err(|e| format!("record unreadable: {e}"))
    }

    pub fn delete_record(&self, id: &str) -> Result<(), String> {
        let _ = fs::remove_file(self.record_path(id)?);
        let mut heads = self.history();
        heads.retain(|h| h.id != id);
        write_json(&self.dir.join("history.json"), &heads)
    }

    pub fn clear_history(&self) -> Result<(), String> {
        for h in self.history() {
            if let Ok(p) = self.record_path(&h.id) {
                let _ = fs::remove_file(p);
            }
        }
        write_json(&self.dir.join("history.json"), &Vec::<RecordHead>::new())
    }
}

fn write_json<T: Serialize + ?Sized>(path: &Path, v: &T) -> Result<(), String> {
    let data = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    let mut f = fs::File::create(&tmp).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    f.write_all(&data).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Mode, Summary, TestSettings};

    fn record(id: &str) -> Record {
        Record {
            id: id.into(),
            started_ms: 1,
            mode: Mode::Client,
            name: "lab".into(),
            host: "192.0.2.1".into(),
            port: 2000,
            settings: TestSettings::default(),
            samples: vec![],
            summary: Summary::default(),
            ended_by: "duration".into(),
            error: None,
        }
    }

    #[test]
    fn history_roundtrip_and_delete() {
        let dir = std::env::temp_dir().join(format!("btest-store-{}", std::process::id()));
        let s = Store::new(dir.clone()).unwrap();
        s.save_record(&record("a1")).unwrap();
        s.save_record(&record("b2")).unwrap();
        let h = s.history();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].id, "b2", "newest first");
        assert_eq!(s.record("a1").unwrap().name, "lab");
        s.delete_record("a1").unwrap();
        assert_eq!(s.history().len(), 1);
        assert!(s.record("a1").is_err());
        assert!(s.record("../x").is_err());
        s.clear_history().unwrap();
        assert!(s.history().is_empty());
        let _ = fs::remove_dir_all(dir);
    }
}
