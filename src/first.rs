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

const HEAD: u64 = 16 << 20;

/// Whether a session's transcript holds this text. A first prompt is near its start.
pub fn said(transcript: &Path, text: &str) -> bool {
    use crate::pasted::squash;
    use std::io::Read;
    // A command is written there as the text it stands for.
    if text.starts_with('/') {
        return true;
    }
    let file = match transcript.is_dir() {
        true => transcript.join("messages.jsonl"),
        false => transcript.to_path_buf(),
    };
    let mut raw = vec![];
    let read = std::fs::File::open(file).and_then(|f| f.take(HEAD).read_to_end(&mut raw));
    if read.is_err() {
        return false;
    }
    fn holds(v: &serde_json::Value, want: &str) -> bool {
        match v {
            serde_json::Value::String(s) => squash(s).contains(want),
            serde_json::Value::Array(a) => a.iter().any(|v| holds(v, want)),
            serde_json::Value::Object(o) => o.values().any(|v| holds(v, want)),
            _ => false,
        }
    }
    let (raw, want) = (String::from_utf8_lossy(&raw), squash(text));
    let json = |s: &str| serde_json::from_str(s).is_ok_and(|v| holds(&v, &want));
    raw.lines().any(json) || json(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_found_in_a_transcript_whatever_its_layout() {
        let dir = std::env::temp_dir().join(format!("sb-said-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = "Fix the login\n\nLe bouton \"été\" ne marche pas.";
        let f = dir.join("messages.jsonl");
        assert!(!said(&f, text));
        std::fs::write(&f, "{\"type\":\"system\"}\nnot json\n").unwrap();
        assert!(!said(&f, text) && said(&f, "/review"));
        let line = serde_json::json!({"message": {"content": [{"text": format!("{text}\n")}]}});
        std::fs::write(&f, format!("{{}}\n{line}\n")).unwrap();
        assert!(said(&f, text) && said(&dir, text) && !said(&f, "Fix the logout"));
        std::fs::write(&f, serde_json::to_string_pretty(&line).unwrap()).unwrap();
        assert!(said(&f, text));
        std::fs::remove_dir_all(dir).unwrap();
    }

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
