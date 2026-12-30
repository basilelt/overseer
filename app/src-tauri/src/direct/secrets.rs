use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const NOT_ERASED: &str = "not-erased.json";

static ERASING: Mutex<()> = Mutex::new(());

fn erasing() -> std::sync::MutexGuard<'static, ()> {
    ERASING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The keystore of the phone. Desktops have none and keep private files.
pub trait Keystore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    fn set(&self, name: &str, value: &str) -> Result<(), String>;
    fn delete(&self, name: &str) -> Result<(), String>;
}

pub struct Secrets {
    dir: PathBuf,
    keystore: Option<Arc<dyn Keystore>>,
}

impl Secrets {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            keystore: platform::keystore(),
        }
    }

    #[cfg(test)]
    pub fn with_keystore(dir: impl Into<PathBuf>, keystore: Arc<dyn Keystore>) -> Self {
        Self {
            dir: dir.into(),
            keystore: Some(keystore),
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir
            .join("secrets")
            .join(name.replace(['/', '\\', ':'], "_"))
    }

    fn read_file(&self, name: &str) -> Result<Option<String>, String> {
        match std::fs::read_to_string(self.file(name)) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", self.file(name).display())),
        }
    }

    /// An unreadable keystore is an error, not a missing secret: the caller would replace a device
    /// key that still works. Files are what earlier versions wrote when the keystore refused, and
    /// leave the disk once the keystore holds the same value; one that differs may be a key in use.
    pub fn get(&self, name: &str) -> Result<Option<String>, String> {
        let Some(k) = &self.keystore else {
            return self.read_file(name);
        };
        match k.get(name) {
            Ok(Some(v)) => {
                if self.read_file(name).is_ok_and(|f| f.as_ref() == Some(&v)) {
                    let _ = std::fs::remove_file(self.file(name));
                }
                Ok(Some(v))
            }
            Ok(None) => {
                let old = self.read_file(name)?;
                if let Some(v) = &old {
                    if k.set(name, v).is_ok() && k.get(name).ok().flatten().as_ref() == Some(v) {
                        let _ = std::fs::remove_file(self.file(name));
                    }
                }
                Ok(old)
            }
            Err(e) => self.read_file(name)?.map(Some).ok_or(e),
        }
    }

    pub fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let _guard = erasing();
        // Off the list first: a later try would erase what is saved here.
        let was_listed = self.mark(name, false)?;
        let saved = match &self.keystore {
            Some(k) => k.set(name, value).inspect(|()| {
                let _ = std::fs::remove_file(self.file(name));
            }),
            None => self.write_file(name, value),
        };
        if saved.is_err() && was_listed {
            self.note(name, true);
        }
        saved
    }

    fn write_file(&self, name: &str, value: &str) -> Result<(), String> {
        let path = self.file(name);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        self.leave_backups();
        write_private(&path, value).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// These files must not reach another device through the backup of this one.
    pub fn leave_backups(&self) {
        let dir = self.dir.join("secrets");
        if cfg!(target_os = "ios") && dir.is_dir() {
            if let Err(e) = crate::backup::exclude(&dir) {
                crate::diag::warn("direct", e);
            }
        }
    }

    fn erase(&self, name: &str) -> Result<(), String> {
        let file = match std::fs::remove_file(self.file(name)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}: {e}", self.file(name).display()))
            }
            _ => Ok(()),
        };
        let Some(k) = &self.keystore else {
            return file;
        };
        match k.delete(name) {
            Err(e) if k.get(name) != Ok(None) => Err(e),
            _ => file,
        }
    }

    fn absent(&self, name: &str) -> bool {
        let stored = self.keystore.as_ref().map_or(Ok(None), |k| k.get(name));
        stored == Ok(None) && self.read_file(name) == Ok(None)
    }

    /// An entry that cannot be erased stays on a list, for `retry_erase`. It is there before the
    /// first try, which may be cut short.
    pub fn delete(&self, name: &str) -> Result<(), String> {
        let _guard = erasing();
        if self.absent(name) {
            self.note(name, false);
            return Ok(());
        }
        self.note(name, true);
        self.erase(name).inspect_err(|e| {
            crate::diag::warn("direct", format!("{name} not erased: {e}"));
        })?;
        self.note(name, false);
        Ok(())
    }

    /// Lists an entry that is about to be erased, in case the app stops before.
    pub fn leaving(&self, name: &str) {
        let _guard = erasing();
        if !self.absent(name) {
            self.note(name, true);
        }
    }

    pub fn keep(&self, name: &str) {
        let _guard = erasing();
        self.note(name, false);
    }

    /// For an entry that should not exist: a refusal says nothing about one, so it is not listed.
    pub fn forget(&self, name: &str) {
        let _guard = erasing();
        if self.erase(name).is_ok() {
            self.note(name, false);
        }
    }

    fn not_erased(&self) -> Result<Vec<String>, String> {
        let list = self.read_file(NOT_ERASED)?;
        Ok(list
            .and_then(|l| serde_json::from_str(&l).ok())
            .unwrap_or_default())
    }

    /// Whether the entry was listed before.
    fn mark(&self, name: &str, listed: bool) -> Result<bool, String> {
        let mut all = self.not_erased()?;
        let was = all.iter().any(|n| n == name);
        if was == listed {
            return Ok(was);
        }
        if listed {
            all.push(name.to_string());
        } else {
            all.retain(|n| n != name);
        }
        self.write_not_erased(&all).map(|()| was)
    }

    fn note(&self, name: &str, listed: bool) {
        if let Err(e) = self.mark(name, listed) {
            crate::diag::warn("direct", e);
        }
    }

    fn write_not_erased(&self, all: &[String]) -> Result<(), String> {
        let done = if all.is_empty() {
            std::fs::remove_file(self.file(NOT_ERASED)).map_err(|e| e.to_string())
        } else {
            self.write_file(NOT_ERASED, &serde_json::json!(all).to_string())
        };
        // Without this a power cut could bring back a list that names an entry saved since.
        #[cfg(unix)]
        if let Ok(dir) = std::fs::File::open(self.dir.join("secrets")) {
            let _ = dir.sync_all();
        }
        done.map_err(|e| format!("list of entries to erase: {e}"))
    }

    /// Tries again every entry that could not be erased, and gives the names of those still there.
    /// One that is in use again leaves the list; one that may be is left alone.
    pub fn retry_erase(&self, in_use: impl Fn(&str) -> Result<bool, String>) -> Vec<String> {
        let _guard = erasing();
        let all = self.not_erased().unwrap_or_else(|e| {
            crate::diag::warn("direct", e);
            vec![]
        });
        let left: Vec<String> = all
            .iter()
            .filter(|n| match in_use(n) {
                Ok(true) => false,
                Ok(false) => self.erase(n).is_err(),
                Err(_) => true,
            })
            .cloned()
            .collect();
        if left.len() != all.len() {
            if let Err(e) = self.write_not_erased(&left) {
                crate::diag::warn("direct", e);
            }
        }
        left
    }
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, value: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(value.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(tmp, path)
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, value: &str) -> std::io::Result<()> {
    std::fs::write(path, value)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod platform {
    pub fn keystore() -> Option<std::sync::Arc<dyn super::Keystore>> {
        None
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
mod platform {
    use keyring_core::{Entry, Error};
    use std::sync::{Arc, Mutex};

    const SERVICE: &str = "io.github.basilelt.overseer";

    struct Phone;

    pub fn keystore() -> Option<Arc<dyn super::Keystore>> {
        Some(Arc::new(Phone))
    }

    #[cfg(target_os = "ios")]
    fn open() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
        Ok(apple_native_keyring_store::protected::Store::new()?)
    }

    /// A phone restored from a backup has the encrypted entries without the key that reads them,
    /// and refuses to open them for ever: nothing can be recovered, so start an empty store.
    #[cfg(target_os = "android")]
    fn open() -> keyring_core::Result<Arc<keyring_core::CredentialStore>> {
        use android_native_keyring_store::Store;
        match Store::new() {
            Err(Error::BadStoreFormat(why)) if why.ends_with("is missing") => {
                Store::delete(&Default::default())?;
                Ok(Store::new()?)
            }
            store => Ok(store?),
        }
    }

    fn ready() -> Result<(), Error> {
        static READY: Mutex<bool> = Mutex::new(false);
        let mut ready = READY.lock().unwrap_or_else(|e| e.into_inner());
        if !*ready {
            keyring_core::set_default_store(open()?);
            *ready = true;
        }
        Ok(())
    }

    fn entry(name: &str) -> Result<Entry, Error> {
        ready()?;
        let mods = std::collections::HashMap::from([("access-policy", "after-first-unlock")]);
        if cfg!(target_os = "ios") {
            Entry::new_with_modifiers(SERVICE, name, &mods)
        } else {
            Entry::new(SERVICE, name)
        }
    }

    fn refused(e: Error) -> String {
        format!("the phone's keystore did not answer: {e}")
    }

    impl super::Keystore for Phone {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            match entry(name).and_then(|e| e.get_secret()) {
                Ok(v) => Ok(Some(String::from_utf8_lossy(&v).into_owned())),
                Err(Error::NoEntry) => Ok(None),
                Err(e) => Err(refused(e)),
            }
        }

        fn set(&self, name: &str, value: &str) -> Result<(), String> {
            entry(name)
                .and_then(|e| e.set_secret(value.as_bytes()))
                .map_err(refused)
        }

        fn delete(&self, name: &str) -> Result<(), String> {
            match entry(name).and_then(|e| e.delete_credential()) {
                Ok(()) | Err(Error::NoEntry) => Ok(()),
                Err(e) => Err(refused(e)),
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct Fake {
        pub values: Mutex<HashMap<String, String>>,
        pub broken: std::sync::atomic::AtomicBool,
        refused: Mutex<Option<String>>,
    }

    impl Fake {
        pub fn fail(&self, on: bool) {
            self.broken.store(on, std::sync::atomic::Ordering::Relaxed);
        }

        /// Refuses to write or erase this entry only.
        pub fn refuse(&self, name: Option<&str>) {
            *self.refused.lock().unwrap() = name.map(String::from);
        }

        fn check(&self) -> Result<(), String> {
            if self.broken.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("keystore locked".into());
            }
            Ok(())
        }
    }

    impl Keystore for Fake {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            self.check()?;
            Ok(self.values.lock().unwrap().get(name).cloned())
        }

        fn set(&self, name: &str, value: &str) -> Result<(), String> {
            self.check()?;
            if self.refused.lock().unwrap().as_deref() == Some(name) {
                return Err("refused".into());
            }
            self.values
                .lock()
                .unwrap()
                .insert(name.into(), value.into());
            Ok(())
        }

        fn delete(&self, name: &str) -> Result<(), String> {
            self.check()?;
            if self.refused.lock().unwrap().as_deref() == Some(name) {
                return Err("refused".into());
            }
            self.values.lock().unwrap().remove(name);
            Ok(())
        }
    }

    #[test]
    fn a_failing_keystore_is_reported_and_nothing_is_written_to_disk() {
        let dir = std::env::temp_dir().join(format!("sb-secrets-ks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Fake::default());
        let s = Secrets::with_keystore(&dir, store.clone());
        s.set("device-key", "pem").unwrap();
        store.fail(true);
        assert_eq!(s.set("password:a", "x").unwrap_err(), "keystore locked");
        assert!(!dir.exists());
        assert_eq!(s.get("device-key").unwrap_err(), "keystore locked");
        store.fail(false);
        assert_eq!(s.get("device-key").unwrap().as_deref(), Some("pem"));
        assert_eq!(s.get("other").unwrap(), None);
    }

    #[test]
    fn an_entry_that_cannot_be_erased_is_tried_again_until_it_is_gone() {
        let dir = std::env::temp_dir().join(format!("sb-secrets-er-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Fake::default());
        let s = Secrets::with_keystore(&dir, store.clone());
        s.set("password:a", "x").unwrap();
        s.set("password:b", "y").unwrap();
        store.fail(true);
        s.delete("password:a").unwrap_err();
        s.delete("password:a").unwrap_err();
        s.delete("password:b").unwrap_err();
        let again = Secrets::with_keystore(&dir, store.clone());
        assert_eq!(
            again.retry_erase(|_| Ok(false)),
            ["password:a", "password:b"]
        );
        store.fail(false);
        store.refuse(Some("password:b"));
        assert_eq!(again.retry_erase(|_| Ok(false)), ["password:b"]);
        assert_eq!(again.get("password:a").unwrap(), None);
        store.refuse(None);
        assert!(again.retry_erase(|_| Ok(false)).is_empty());
        assert_eq!(again.get("password:b").unwrap(), None);
        assert!(!dir.join("secrets/not-erased.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_password_saved_again_is_not_erased_by_a_later_try() {
        let dir = std::env::temp_dir().join(format!("sb-secrets-ag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Fake::default());
        let s = Secrets::with_keystore(&dir, store.clone());
        s.set("password:a", "x").unwrap();
        store.refuse(Some("password:a"));
        s.delete("password:a").unwrap_err();
        store.refuse(None);
        s.set("password:a", "new").unwrap();
        assert!(s.retry_erase(|_| Ok(false)).is_empty());
        assert_eq!(s.get("password:a").unwrap().as_deref(), Some("new"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_secret_is_not_saved_while_a_later_try_would_erase_it() {
        let dir = std::env::temp_dir().join(format!("sb-secrets-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Fake::default());
        let s = Secrets::with_keystore(&dir, store.clone());
        for name in ["device-key-previous-0", "password:a"] {
            s.set(name, "old").unwrap();
            store.refuse(Some(name));
            s.delete(name).unwrap_err();
        }
        store.refuse(None);
        let list = dir.join("secrets/not-erased.json");
        let full = std::fs::read(&list).unwrap();
        let tmp = list.with_extension("tmp");
        std::fs::create_dir(&tmp).unwrap();
        s.set("device-key-previous-0", "in use").unwrap_err();
        std::fs::remove_dir(&tmp).unwrap();
        std::fs::remove_file(&list).unwrap();
        std::fs::create_dir(&list).unwrap();
        s.set("device-key-previous-0", "in use").unwrap_err();
        assert!(s.retry_erase(|_| Ok(false)).is_empty());
        std::fs::remove_dir(&list).unwrap();
        std::fs::write(&list, full).unwrap();

        s.set("device-key-previous-0", "in use").unwrap();
        assert!(s.retry_erase(|_| Ok(false)).is_empty());
        let kept = s.get("device-key-previous-0").unwrap();
        assert_eq!(kept.as_deref(), Some("in use"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_erase_cut_short_is_tried_again_unless_the_entry_is_in_use() {
        let dir = std::env::temp_dir().join(format!("sb-secrets-cut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Secrets::with_keystore(&dir, Arc::new(Fake::default()));
        let has = |name: &str| s.get(name).unwrap().is_some();
        for name in ["a", "b", "c", "d"] {
            s.set(name, "x").unwrap();
            s.leaving(name);
        }
        s.leaving("never saved");
        s.keep("d");
        let left = s.retry_erase(|n| match n {
            "a" => Ok(false),
            "b" => Ok(true),
            _ => Err("cannot tell".into()),
        });
        assert_eq!(left, ["c"]);
        assert!(!has("a") && has("b") && has("c") && has("d"));
        assert!(s.retry_erase(|_| Ok(false)).is_empty());
        assert!(!has("c") && has("b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_entry_that_could_not_be_saved_again_stays_listed() {
        let dir = std::env::temp_dir().join(format!("sb-secrets-stay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Fake::default());
        let s = Secrets::with_keystore(&dir, store.clone());
        s.set("password:a", "old").unwrap();
        store.refuse(Some("password:a"));
        s.delete("password:a").unwrap_err();
        s.set("password:a", "new").unwrap_err();
        assert_eq!(s.retry_erase(|_| Ok(false)), ["password:a"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refusal_about_an_entry_that_does_not_exist_is_not_a_failure() {
        let dir = std::env::temp_dir().join(format!("sb-secrets-no-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Arc::new(Fake::default());
        let s = Secrets::with_keystore(&dir, store.clone());
        store.refuse(Some("password:a"));
        s.delete("password:a").unwrap();
        assert!(s.retry_erase(|_| Ok(false)).is_empty());
        assert!(!dir.exists());
    }

    #[test]
    fn a_file_of_an_earlier_version_moves_to_the_keystore_once_it_works() {
        let dir = std::env::temp_dir().join(format!("sb-secrets-mv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("secrets/device-key");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "pem").unwrap();
        let store = Arc::new(Fake::default());
        let s = Secrets::with_keystore(&dir, store.clone());
        store.fail(true);
        assert_eq!(s.get("device-key").unwrap().as_deref(), Some("pem"));
        assert!(file.is_file());
        store.fail(false);
        assert_eq!(s.get("device-key").unwrap().as_deref(), Some("pem"));
        assert!(!file.exists());
        assert_eq!(s.get("device-key").unwrap().as_deref(), Some("pem"));
        std::fs::write(&file, "another key").unwrap();
        assert_eq!(s.get("device-key").unwrap().as_deref(), Some("pem"));
        assert!(file.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_to_a_private_file_off_mobile() {
        let dir = std::env::temp_dir().join(format!("sb-secrets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Secrets::new(&dir);
        assert_eq!(s.get("device-key").unwrap(), None);
        s.set("device-key", "pem").unwrap();
        assert_eq!(s.get("device-key").unwrap().as_deref(), Some("pem"));
        s.set("password:a/b", "x").unwrap();
        assert!(dir.join("secrets/password_a_b").is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("secrets/device-key"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        s.delete("device-key").unwrap();
        assert_eq!(s.get("device-key").unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
