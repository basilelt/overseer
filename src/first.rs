use crate::deliver::StartupPrompt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const FILE: &str = "prompts.json";

/// The text a terminal's agent gets once it is ready, kept on disk until the agent has it: the
/// dialog it waits behind can outlive this daemon.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct First {
    pub text: String,
    pub startup: StartupPrompt,
    /// Ids of the task messages that are part of the text.
    pub messages: Vec<String>,
}

#[derive(Default)]
struct Store {
    map: HashMap<String, First>,
    dir: Option<PathBuf>,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn store<T>(f: impl FnOnce(&mut Store) -> T) -> T {
    f(STORE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Store::default))
}

impl Store {
    fn save(&self) {
        let Some(dir) = &self.dir else {
            return;
        };
        let path = dir.join(FILE);
        let r = match self.map.is_empty() {
            true => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
            false => serde_json::to_string(&self.map)
                .map_err(|e| e.to_string())
                .and_then(|s| crate::install::atomic_write(&path, &s)),
        };
        if let Err(e) = r {
            crate::dlog::line("warn", &format!("{}: {e}", path.display()));
        }
    }
}

pub fn load(dir: &Path) {
    let map = std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    store(|s| {
        *s = Store {
            map,
            dir: Some(dir.into()),
        }
    });
}

pub fn dir() -> Option<PathBuf> {
    store(|s| s.dir.clone())
}

pub fn put(term: &str, f: First) {
    store(|s| {
        s.map.insert(term.into(), f);
        s.save();
    });
}

pub fn get(term: &str) -> Option<First> {
    store(|s| s.map.get(term).cloned())
}

pub fn terms() -> Vec<String> {
    store(|s| s.map.keys().cloned().collect())
}

pub fn forget(term: &str) {
    store(|s| {
        if s.map.remove(term).is_some() {
            s.save();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_is_read_back_until_it_is_forgotten() {
        let dir = std::env::temp_dir().join(format!("sb-first-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let read = || -> HashMap<String, First> {
            std::fs::read(dir.join(FILE))
                .map(|b| serde_json::from_slice(&b).unwrap())
                .unwrap_or_default()
        };
        let f = First {
            text: "Fix the login".into(),
            startup: StartupPrompt::AnswerForUser,
            messages: vec!["m1".into()],
        };
        let mut s = Store {
            dir: Some(dir.clone()),
            ..Default::default()
        };
        s.map.insert("t1".into(), f.clone());
        s.save();
        assert_eq!(read(), HashMap::from([("t1".to_string(), f)]));
        s.map.clear();
        s.save();
        assert!(!dir.join(FILE).exists());
        s.save();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
