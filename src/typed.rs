//! Texts that an agent got but that could not be marked as delivered, so that no daemon types
//! them again. Kept on disk: the next daemon must know them too.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const FILE: &str = "typed.json";

#[derive(Default)]
struct Store {
    ids: BTreeSet<String>,
    dir: Option<PathBuf>,
}

static STORE: Mutex<Store> = Mutex::new(Store {
    ids: BTreeSet::new(),
    dir: None,
});

fn store<T>(f: impl FnOnce(&mut Store) -> T) -> T {
    f(&mut STORE.lock().unwrap_or_else(|e| e.into_inner()))
}

impl Store {
    fn save(&self) {
        let Some(dir) = &self.dir else {
            return;
        };
        let path = dir.join(FILE);
        let r = match self.ids.is_empty() {
            true => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
            false => serde_json::to_string(&self.ids)
                .map_err(|e| e.to_string())
                .and_then(|s| crate::install::atomic_write(&path, &s)),
        };
        if let Err(e) = r {
            crate::dlog::line("warn", &format!("{}: {e}", path.display()));
        }
    }
}

pub fn load(dir: &Path) {
    let ids = std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    store(|s| {
        *s = Store {
            ids,
            dir: Some(dir.into()),
        }
    });
}

/// True when none of the ids was there before.
pub fn add(ids: &[String]) -> bool {
    store(|s| {
        let had = s.ids.len();
        s.ids.extend(ids.iter().cloned());
        let new = s.ids.len() - had;
        if new > 0 {
            s.save();
        }
        new == ids.len()
    })
}

pub fn has(id: &str) -> bool {
    store(|s| s.ids.contains(id))
}

pub fn remove(id: &str) {
    store(|s| {
        if s.ids.remove(id) {
            s.save();
        }
    });
}

pub fn remove_all(prefix: &str) {
    store(|s| {
        let had = s.ids.len();
        s.ids.retain(|i| !i.starts_with(prefix));
        if s.ids.len() < had {
            s.save();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_is_read_back_until_it_is_removed() {
        let dir = std::env::temp_dir().join(format!("sb-typed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Store {
            dir: Some(dir.clone()),
            ids: BTreeSet::from(["m1".to_string()]),
        };
        s.save();
        let raw = std::fs::read(dir.join(FILE)).unwrap();
        assert_eq!(
            serde_json::from_slice::<BTreeSet<String>>(&raw).unwrap(),
            s.ids
        );
        s.ids.clear();
        s.save();
        assert!(!dir.join(FILE).exists());
        std::fs::remove_dir_all(dir).unwrap();

        let ids = ["typed-test-1".to_string(), "typed-test-2".to_string()];
        assert!(add(&ids[..1]));
        assert!(!add(&ids) && has(&ids[1]));
        remove(&ids[0]);
        remove_all("typed-test-");
        assert!(!has(&ids[0]) && !has(&ids[1]));
    }
}
