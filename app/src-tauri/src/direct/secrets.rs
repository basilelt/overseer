use std::path::PathBuf;
use std::sync::Arc;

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
        if let Some(k) = &self.keystore {
            k.set(name, value)?;
            let _ = std::fs::remove_file(self.file(name));
            return Ok(());
        }
        let path = self.file(name);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        write_private(&path, value).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let _ = std::fs::remove_file(self.file(name));
        let Some(k) = &self.keystore else {
            return Ok(());
        };
        k.delete(name).inspect_err(|e| {
            crate::diag::warn("direct", format!("{name} not erased: {e}"));
        })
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

        /// Refuses to write this entry only.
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
