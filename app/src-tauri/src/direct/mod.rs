pub mod client;
#[cfg(all(test, unix))]
mod docker_it;
pub mod hosts;
#[cfg(test)]
mod it;
pub mod keys;
pub mod known;
pub mod secrets;

use crate::askpass;
use crate::conn::Reporter;
use client::{Ask, Asker, Login, Passwords, Session};
use hosts::{Hosts, SavedHost};
use known::KnownHosts;
use russh::keys::PrivateKey;
use secrets::Secrets;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Manager};

pub const DEVICE_KEY: &str = "device-key";
pub const PREVIOUS_KEY: &str = "device-key-previous";
pub const CURRENT_PREFIX: &str = "device-key-current-";
pub const PREVIOUS_PREFIX: &str = "device-key-previous-";
pub const DEFAULT_KIND: &str = "mldsa44-ed25519";
const HOST_STATES: &str = "device_key_hosts.json";

static KEY_LOCK: Mutex<()> = Mutex::new(());
static STATE_LOCK: Mutex<()> = Mutex::new(());

fn key_guard() -> std::sync::MutexGuard<'static, ()> {
    KEY_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn state_guard() -> std::sync::MutexGuard<'static, ()> {
    STATE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Store {
    pub dir: PathBuf,
    #[cfg(test)]
    keystore: Option<Arc<dyn secrets::Keystore>>,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            #[cfg(test)]
            keystore: None,
        }
    }

    pub fn hosts(&self) -> Hosts {
        Hosts::new(self.dir.join("hosts.json"))
    }

    pub fn known(&self) -> KnownHosts {
        KnownHosts::new(self.dir.join("known_hosts"))
    }

    pub fn secrets(&self) -> Secrets {
        #[cfg(test)]
        if let Some(k) = &self.keystore {
            return Secrets::with_keystore(&self.dir, k.clone());
        }
        Secrets::new(&self.dir)
    }

    fn read_set(&self, prefix: &str) -> Result<Vec<PrivateKey>, String> {
        let secrets = self.secrets();
        let mut out = Vec::new();
        for i in 0..keys::MAX_KEYS {
            match secrets.get(&format!("{prefix}{i}"))? {
                Some(pems) => out.extend(keys::from_pems(&pems)?),
                None => break,
            }
        }
        Ok(out)
    }

    /// One entry for the whole set, so a keystore that refuses leaves the old set as it was.
    fn write_set(&self, prefix: &str, set: &[PrivateKey]) -> Result<(), String> {
        let secrets = self.secrets();
        if !set.is_empty() {
            let pems: Vec<_> = set.iter().map(keys::to_pem).collect::<Result<_, _>>()?;
            secrets.set(&format!("{prefix}0"), &pems.concat())?;
        }
        for i in usize::from(!set.is_empty())..keys::MAX_KEYS {
            let _ = secrets.delete(&format!("{prefix}{i}"));
        }
        Ok(())
    }

    fn load(&self) -> Result<(Vec<PrivateKey>, Vec<PrivateKey>), String> {
        let current = self.read_set(CURRENT_PREFIX)?;
        if !current.is_empty() {
            let previous = self.read_set(PREVIOUS_PREFIX).unwrap_or_default();
            return Ok((current, previous));
        }
        let secrets = self.secrets();
        let Some(pem) = secrets.get(DEVICE_KEY)? else {
            return Ok((Vec::new(), Vec::new()));
        };
        let previous = secrets
            .get(PREVIOUS_KEY)
            .ok()
            .flatten()
            .and_then(|pem| keys::from_pem(&pem).ok())
            .into_iter()
            .collect();
        Ok((vec![keys::from_pem(&pem)?], previous))
    }

    /// The keys that can still be read when `load` fails, the current ones first.
    fn salvage(&self) -> Vec<PrivateKey> {
        let secrets = self.secrets();
        let split = |prefix: &str| {
            (0..keys::MAX_KEYS)
                .map(|i| format!("{prefix}{i}"))
                .collect()
        };
        let names: [Vec<String>; 3] = [
            split(CURRENT_PREFIX),
            split(PREVIOUS_PREFIX),
            vec![DEVICE_KEY.into(), PREVIOUS_KEY.into()],
        ];
        let mut out: Vec<PrivateKey> = Vec::new();
        for name in names.concat() {
            let Ok(Some(pems)) = secrets.get(&name) else {
                continue;
            };
            for key in keys::readable(&pems) {
                if !out.iter().any(|k| k.public_key() == key.public_key()) {
                    out.push(key);
                }
            }
        }
        out.truncate(keys::MAX_KEYS);
        out
    }

    /// Why the previous key is missing from what `load` gives, when it cannot be read.
    fn previous_error(&self) -> Option<String> {
        let _guard = key_guard();
        let old = || match self.secrets().get(PREVIOUS_KEY)? {
            Some(pem) => keys::from_pem(&pem).map(|_| ()),
            None => Ok(()),
        };
        let set = self.read_set(PREVIOUS_PREFIX).map(|_| ());
        set.and_then(|_| old()).err()
    }

    pub fn device_keys(&self) -> Result<(Vec<PrivateKey>, Vec<PrivateKey>), String> {
        let _guard = key_guard();
        let (current, previous) = self.load()?;
        if !current.is_empty() {
            return Ok((current, previous));
        }
        let set = keys::generate_set(DEFAULT_KIND, &keys::comment())?;
        self.write_set(CURRENT_PREFIX, &set)?;
        Ok((set, Vec::new()))
    }

    /// `replace` goes on when the key in place cannot be read, and gives up only what is unreadable.
    pub fn new_device_key(&self, kind: &str, replace: bool) -> Result<Vec<PrivateKey>, String> {
        let set = keys::generate_set(kind, &keys::comment())?;
        let _guard = key_guard();
        let current = match self.load() {
            Ok((current, _)) => current,
            Err(_) if replace => self.salvage(),
            Err(e) => return Err(e),
        };
        if !current.is_empty() {
            self.write_set(PREVIOUS_PREFIX, &current)?;
        }
        self.write_set(CURRENT_PREFIX, &set)?;
        let secrets = self.secrets();
        let _ = secrets.delete(DEVICE_KEY);
        let _ = secrets.delete(PREVIOUS_KEY);
        self.write_states(&[])?;
        Ok(set)
    }

    pub fn forget_previous_device_key(&self) {
        let _guard = key_guard();
        let secrets = self.secrets();
        let _ = secrets.delete(PREVIOUS_KEY);
        if self
            .read_set(CURRENT_PREFIX)
            .is_ok_and(|current| !current.is_empty())
        {
            let _ = self.write_set(PREVIOUS_PREFIX, &[]);
        }
    }

    pub fn host_states(&self) -> Vec<keys::HostKeyState> {
        let _guard = state_guard();
        self.read_states()
    }

    fn read_states(&self) -> Vec<keys::HostKeyState> {
        std::fs::read(self.dir.join(HOST_STATES))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn write_states(&self, all: &[keys::HostKeyState]) -> Result<(), String> {
        let _guard = state_guard();
        self.write_states_locked(all)
    }

    fn write_states_locked(&self, all: &[keys::HostKeyState]) -> Result<(), String> {
        let path = self.dir.join(HOST_STATES);
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let body = serde_json::to_vec_pretty(all).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, body)
            .and_then(|_| std::fs::rename(&tmp, &path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn update_host_state(
        &self,
        id: &str,
        f: impl FnOnce(&mut keys::HostKeyState),
    ) -> Result<(), String> {
        let _guard = state_guard();
        let mut all = self.read_states();
        match all.iter_mut().find(|s| s.id == id) {
            Some(s) => f(s),
            None => {
                let mut s = keys::HostKeyState {
                    id: id.to_string(),
                    ..Default::default()
                };
                f(&mut s);
                all.push(s);
            }
        }
        self.write_states_locked(&all)
    }

    pub fn describe_device_key(&self) -> Result<keys::DeviceKey, String> {
        let (current, previous) = self.device_keys()?;
        let mut key = keys::describe(&current, &previous, self.host_states())?;
        key.previous_error = self.previous_error();
        Ok(key)
    }

    /// Tries again to erase what the keystore kept, then says what the owner should know of it.
    pub fn keystore_state(&self) -> KeystoreState {
        let left = self.retry_erase();
        let passwords: Vec<String> = left
            .iter()
            .filter_map(|n| n.strip_prefix(PASSWORD_PREFIX))
            .map(String::from)
            .collect();
        KeystoreState {
            old_key: passwords.len() < left.len(),
            passwords,
            previous_error: self.previous_error(),
        }
    }

    fn retry_erase(&self) -> Vec<String> {
        let hosts = self.hosts();
        self.secrets().retry_erase(|name| {
            let Some(who) = name.strip_prefix(PASSWORD_PREFIX) else {
                return Ok(false);
            };
            let used = |h: &SavedHost| h.remember_password && h.logins().iter().any(|l| l == who);
            Ok(hosts.read()?.iter().any(used))
        })
    }

    pub fn save_host(&self, host: SavedHost) -> Result<Vec<SavedHost>, String> {
        let old = self.hosts().get(&host.id);
        if let Some(old) = old.as_ref().filter(|o| {
            o.remember_password && !(host.remember_password && o.logins() == host.logins())
        }) {
            self.leaving(old);
        }
        let all = self.hosts().save(host)?;
        if let Some(old) = old {
            self.drop_passwords(&old, &all)
                .map_err(|e| format!("The host is saved, but {e}"))?;
        }
        Ok(all)
    }

    fn leaving(&self, host: &SavedHost) {
        for who in host.logins() {
            self.secrets().leaving(&password_name(&who));
        }
    }

    /// Erases the saved passwords of `old` that no host of `left` still uses.
    fn drop_passwords(&self, old: &SavedHost, left: &[SavedHost]) -> Result<(), String> {
        let secrets = self.secrets();
        let mut done = Ok(());
        for who in old.logins() {
            let kept = |h: &SavedHost| h.remember_password && h.logins().contains(&who);
            if left.iter().any(kept) {
                secrets.keep(&password_name(&who));
            } else {
                if !old.remember_password {
                    secrets.forget(&password_name(&who));
                    continue;
                }
                let erased = secrets.delete(&password_name(&who));
                done =
                    done.and(erased.map_err(|e| {
                        format!("the saved password of {who} could not be erased: {e}")
                    }));
            }
        }
        done
    }

    pub fn delete_host(&self, id: &str) -> Result<Vec<SavedHost>, String> {
        let old = self.hosts().get(id);
        if let Some(old) = old.as_ref().filter(|o| o.remember_password) {
            self.leaving(old);
        }
        let left = self.hosts().delete(id)?;
        let mut erased = Ok(());
        if let Some(old) = old {
            erased = self.drop_passwords(&old, &left);
            if let Some(typed) = TYPED.lock().unwrap().as_mut() {
                for who in old.logins() {
                    if !left.iter().any(|h| h.logins().contains(&who)) {
                        typed.remove(&who);
                    }
                }
            }
        }
        let _guard = state_guard();
        let mut all = self.read_states();
        let before = all.len();
        all.retain(|s| s.id != id);
        if all.len() != before {
            let _ = self.write_states_locked(&all);
        }
        erased.map_err(|e| format!("The host is removed, but {e}"))?;
        Ok(left)
    }

    pub fn forget_host_key(&self, id: &str) -> Result<(), String> {
        let h = self.hosts().get(id).ok_or("unknown host")?;
        self.known().forget(&h.host, h.port)
    }
}

const PASSWORD_PREFIX: &str = "password:";

pub fn password_name(who: &str) -> String {
    format!("{PASSWORD_PREFIX}{who}")
}

/// What the keystore of the phone refuses to do.
#[derive(Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KeystoreState {
    /// Saved logins whose password is still there.
    pub passwords: Vec<String>,
    /// A replaced or forgotten device key is still there.
    pub old_key: bool,
    pub previous_error: Option<String>,
}

/// A new start may find a keystore that works again.
#[cfg(mobile)]
pub fn start(app: &AppHandle) {
    let Ok(s) = store(app) else { return };
    std::thread::spawn(move || {
        s.secrets().leave_backups();
        s.retry_erase();
    });
}

struct PasswordCache {
    remember: bool,
    unsaved: Arc<AtomicBool>,
    secrets: Secrets,
}

static TYPED: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

impl Passwords for PasswordCache {
    fn known(&self, who: &str) -> Option<String> {
        if let Some(p) = TYPED
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|m| m.get(who).cloned())
        {
            return Some(p);
        }
        if self.remember {
            return self.secrets.get(&password_name(who)).ok().flatten();
        }
        None
    }

    fn accepted(&self, who: &str, password: &str) {
        TYPED
            .lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .insert(who.to_string(), password.to_string());
        if self.remember {
            if let Err(e) = self.secrets.set(&password_name(who), password) {
                crate::diag::warn("direct", format!("password of {who} not saved: {e}"));
                self.unsaved.store(true, Ordering::Relaxed);
            }
        }
    }

    fn rejected(&self, who: &str) {
        if let Some(m) = TYPED.lock().unwrap().as_mut() {
            m.remove(who);
        }
        if self.remember {
            let _ = self.secrets.delete(&password_name(who));
        } else {
            self.secrets.forget(&password_name(who));
        }
    }
}

pub fn prompt_for(ask: &Ask) -> (&'static str, String, Option<String>, Option<String>) {
    match ask {
        Ask::HostKey { host, fingerprint } => (
            "hostkey",
            format!("The authenticity of host '{host}' can't be established.\nKey fingerprint is {fingerprint}.\nTrust it and connect?"),
            Some(fingerprint.clone()),
            Some(host.clone()),
        ),
        Ask::Password { who } => ("secret", format!("Password for {who}:"), None, None),
    }
}

pub fn asker(rep: Arc<Reporter>) -> Asker {
    Arc::new(move |ask| {
        let rep = rep.clone();
        Box::pin(async move {
            let (kind, text, fp, host) = prompt_for(&ask);
            let (id, p, rx) = askpass::ask_as(kind, text, fp, host);
            let _waiting = askpass::Waiting(id);
            rep.prompt(Some(p));
            let answer = rx.await.ok().flatten();
            rep.prompt(None);
            answer
        })
    })
}

fn arcs(keys: Vec<PrivateKey>) -> Vec<Arc<PrivateKey>> {
    keys.into_iter().map(Arc::new).collect()
}

fn make_session(
    store: &Store,
    host: &SavedHost,
    current: Vec<PrivateKey>,
    previous: Vec<PrivateKey>,
    ask: Asker,
    server: Option<Arc<crate::ssh::Fetch>>,
    unsaved: Arc<AtomicBool>,
) -> Session {
    Session {
        keys: arcs(current),
        previous: arcs(previous),
        known: Arc::new(store.known()),
        ask,
        passwords: Arc::new(PasswordCache {
            remember: host.remember_password,
            unsaved,
            secrets: store.secrets(),
        }),
        server,
        kex_timeout: client::KEX_TIMEOUT,
    }
}

async fn load_keys(dir: &Path) -> Result<(Vec<PrivateKey>, Vec<PrivateKey>), String> {
    let store = Store::new(dir);
    tokio::task::spawn_blocking(move || store.device_keys())
        .await
        .map_err(|e| e.to_string())?
}

pub async fn connect(
    dir: &Path,
    cache: Option<&Path>,
    id: &str,
    rep: Arc<Reporter>,
    replace: bool,
    on_step: &(dyn Fn(&'static str, Option<String>) + Send + Sync),
) -> Result<(crate::ssh::Tunnel, String), String> {
    let store = Store::new(dir);
    let host = store
        .hosts()
        .get(id)
        .ok_or_else(|| format!("no saved host {id}"))?;
    let (current, previous) = match load_keys(dir).await {
        Err(e) if host.auth == hosts::Auth::Password => {
            crate::diag::warn("direct", format!("no device key: {e}"));
            Default::default()
        }
        keys => keys?,
    };
    let unsaved = Arc::new(AtomicBool::new(false));
    let session = make_session(
        &store,
        &host,
        current,
        previous,
        asker(rep.clone()),
        cache.map(|c| crate::server_fetch::source(c.to_path_buf())),
        unsaved.clone(),
    );
    let described = host.describe();
    let t = match client::connect(&host, &session, replace, on_step).await {
        Ok(t) => t,
        Err(e) => {
            let e = tokio::task::spawn_blocking(move || blame_previous_key(&store, e))
                .await
                .map_err(|e| e.to_string())?;
            return Err(format!("{e}\n({described})"));
        }
    };
    rep.remember_unsaved_password(unsaved.load(Ordering::Relaxed));
    Ok((t, described))
}

/// A server that only knows the previous key refuses the new one: say when the old one was not tried.
fn blame_previous_key(store: &Store, err: String) -> String {
    if !err.contains(client::KEY_REFUSED) {
        return err;
    }
    match store.previous_error() {
        Some(why) => format!("{err}\nThe previous device key could not be tried: {why}"),
        None => err,
    }
}

#[derive(Default)]
struct Refusal {
    host_key: Mutex<Option<String>>,
    password: Mutex<Option<String>>,
}

impl Refusal {
    fn asker(self: &Arc<Self>) -> Asker {
        let me = self.clone();
        Arc::new(move |ask| {
            match ask {
                Ask::HostKey { host, .. } => *me.host_key.lock().unwrap() = Some(host),
                Ask::Password { who } => *me.password.lock().unwrap() = Some(who),
            }
            Box::pin(async { None })
        })
    }

    fn explain(&self, err: String) -> String {
        if let Some(host) = self.host_key.lock().unwrap().as_ref() {
            return format!("{host} is not paired yet: connect to it once from this phone first");
        }
        if let Some(who) = self.password.lock().unwrap().as_ref() {
            return format!(
                "cannot sign in to {who} without a prompt: connect to it once, then send the key"
            );
        }
        err
    }
}

struct Prepared {
    store: Store,
    host: SavedHost,
    current: Vec<PrivateKey>,
    session: Session,
    refusal: Arc<Refusal>,
}

async fn prepare(dir: &Path, id: &str) -> Result<(Prepared, Vec<PrivateKey>), String> {
    let store = Store::new(dir);
    let host = store
        .hosts()
        .get(id)
        .ok_or_else(|| format!("no saved host {id}"))?;
    let (current, previous) = load_keys(dir).await?;
    let refusal = Arc::new(Refusal::default());
    let session = make_session(
        &store,
        &host,
        current.clone(),
        previous.clone(),
        refusal.asker(),
        None,
        Arc::default(),
    );
    Ok((
        Prepared {
            store,
            host,
            current,
            session,
            refusal,
        },
        previous,
    ))
}

fn lines_of(keys: &[PrivateKey]) -> Vec<String> {
    keys.iter()
        .map(|k| keys::public_line(k.public_key()))
        .collect()
}

async fn run_script(
    handle: &russh::client::Handle<client::Checker>,
    script: &str,
    who: &str,
    fail: impl Fn(&str, &str) -> String,
) -> Result<(), String> {
    let out = client::exec(handle, script)
        .await
        .map_err(|e| fail(who, &e))?;
    if out.ok() {
        Ok(())
    } else {
        Err(fail(who, &out.detail()))
    }
}

async fn on_each(
    conn: &client::Conn,
    host: &SavedHost,
    script: &str,
    fail: impl Fn(&str, &str) -> String + Copy,
) -> Result<(), String> {
    if let (Some(j), Some(ep)) = (&conn.jump, &host.jump) {
        run_script(j, script, &hosts::describe(ep), fail).await?;
    }
    run_script(&conn.main, script, &host.describe(), fail).await
}

pub async fn send_key(dir: &Path, id: &str) -> Result<keys::DeviceKey, String> {
    let (p, _) = prepare(dir, id).await?;
    let script = keys::install_exec(&lines_of(&p.current))?;
    let who = p.host.describe();
    let conn = client::open(&p.host, &p.session, &Login::Any)
        .await
        .map_err(|e| p.refusal.explain(e))?;
    on_each(&conn, &p.host, &script, |who, d| {
        format!("could not add the key on {who}: {d}")
    })
    .await?;
    drop(conn);
    let mut accepted = Vec::new();
    for key in &p.session.keys {
        let one = std::slice::from_ref(key);
        if client::open(&p.host, &p.session, &Login::Keys(one))
            .await
            .is_ok()
        {
            accepted.push(keys::kind_of(key.public_key()));
        }
    }
    if accepted.is_empty() {
        return Err(format!(
            "{who} did not accept the new key after it was added to ~/.ssh/authorized_keys"
        ));
    }
    let id = id.to_string();
    let store = p.store;
    tokio::task::spawn_blocking(move || {
        store.update_host_state(&id, |s| {
            s.sent = true;
            s.accepted = accepted;
        })?;
        store.describe_device_key()
    })
    .await
    .map_err(|e| e.to_string())?
}

pub async fn remove_old_key(dir: &Path, id: &str) -> Result<keys::DeviceKey, String> {
    let (p, previous) = prepare(dir, id).await?;
    if previous.is_empty() {
        return Err("no previous key to remove".into());
    }
    let who = p.host.describe();
    let conn = client::open(&p.host, &p.session, &Login::Keys(&p.session.keys))
        .await
        .map_err(|e| {
            let explained = p.refusal.explain(e.clone());
            if explained == e {
                format!("the new key does not work on {who} yet: send it first")
            } else {
                explained
            }
        })?;
    let script = keys::remove_exec(&lines_of(&previous), &lines_of(&p.current))?;
    on_each(&conn, &p.host, &script, |who, d| {
        format!("could not remove the old key on {who}: {d}")
    })
    .await?;
    drop(conn);
    let id = id.to_string();
    let store = p.store;
    tokio::task::spawn_blocking(move || {
        store.update_host_state(&id, |s| s.old_removed = true)?;
        store.describe_device_key()
    })
    .await
    .map_err(|e| e.to_string())?
}

fn store(app: &AppHandle) -> Result<Store, String> {
    app.path()
        .app_data_dir()
        .map(Store::new)
        .map_err(|e| format!("no app data folder: {e}"))
}

#[derive(Serialize)]
pub struct PlatformInfo {
    os: &'static str,
    mobile: bool,
}

#[tauri::command]
pub fn app_platform() -> PlatformInfo {
    PlatformInfo {
        os: std::env::consts::OS,
        mobile: cfg!(any(target_os = "android", target_os = "ios")),
    }
}

#[tauri::command]
pub async fn direct_keystore_state(app: AppHandle) -> Result<KeystoreState, String> {
    let s = store(&app)?;
    tokio::task::spawn_blocking(move || s.keystore_state())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn direct_device_key(app: AppHandle) -> Result<keys::DeviceKey, String> {
    let s = store(&app)?;
    tokio::task::spawn_blocking(move || s.describe_device_key())
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn direct_device_key_new(
    app: AppHandle,
    kind: String,
    replace: bool,
) -> Result<keys::DeviceKey, String> {
    let s = store(&app)?;
    tokio::task::spawn_blocking(move || {
        s.new_device_key(&kind, replace)?;
        s.describe_device_key()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn direct_device_key_forget_previous(app: AppHandle) -> Result<keys::DeviceKey, String> {
    let s = store(&app)?;
    tokio::task::spawn_blocking(move || {
        s.forget_previous_device_key();
        s.describe_device_key()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn direct_device_key_send(app: AppHandle, id: String) -> Result<keys::DeviceKey, String> {
    let dir = store(&app)?.dir;
    send_key(&dir, &id).await
}

#[tauri::command]
pub async fn direct_device_key_remove_old(
    app: AppHandle,
    id: String,
) -> Result<keys::DeviceKey, String> {
    let dir = store(&app)?.dir;
    remove_old_key(&dir, &id).await
}

#[tauri::command]
pub fn direct_hosts(app: AppHandle) -> Result<Vec<SavedHost>, String> {
    Ok(store(&app)?.hosts().list())
}

#[tauri::command]
pub fn direct_host_save(app: AppHandle, host: SavedHost) -> Result<Vec<SavedHost>, String> {
    store(&app)?.save_host(host)
}

#[tauri::command]
pub fn direct_host_delete(app: AppHandle, id: String) -> Result<Vec<SavedHost>, String> {
    store(&app)?.delete_host(&id)
}

#[tauri::command]
pub fn direct_host_forget_key(app: AppHandle, id: String) -> Result<(), String> {
    store(&app)?.forget_host_key(&id)
}

#[cfg(mobile)]
#[tauri::command]
pub fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("only http(s) links open outside the app".into());
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sb-direct-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn kinds(keys: &[PrivateKey]) -> Vec<String> {
        keys.iter().map(|k| keys::kind_of(k.public_key())).collect()
    }

    fn lines(keys: &[PrivateKey]) -> Vec<String> {
        lines_of(keys)
    }

    #[test]
    fn device_key_is_created_once_and_reused() {
        let dir = tmp("once");
        let s = Store::new(&dir);
        let (a, _) = s.device_keys().unwrap();
        let (b, _) = Store::new(&dir).device_keys().unwrap();
        assert_eq!(lines(&a), lines(&b));
        let hosts = s
            .hosts()
            .save(SavedHost {
                host: "box".into(),
                user: "u".into(),
                port: 22,
                ..Default::default()
            })
            .unwrap();
        s.known().trust("box", 22, a[0].public_key()).unwrap();
        s.forget_host_key(&hosts[0].id).unwrap();
        assert_eq!(
            s.known().check("box", 22, a[0].public_key()),
            known::Verdict::Unknown
        );
        assert!(s.delete_host(&hosts[0].id).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn remembering(host: &str, jump: Option<&str>) -> SavedHost {
        let jump = jump.map(|j| hosts::Endpoint {
            host: j.into(),
            port: 22,
            user: "u".into(),
        });
        SavedHost {
            host: host.into(),
            user: "u".into(),
            port: 22,
            auth: hosts::Auth::Password,
            remember_password: true,
            jump,
            ..Default::default()
        }
    }

    #[test]
    fn a_saved_password_goes_with_the_last_host_that_uses_it() {
        let dir = tmp("logins");
        let s = Store::new(&dir);
        let has = |who: &str| s.secrets().get(&password_name(who)).unwrap().is_some();
        s.save_host(remembering("a", Some("gate"))).unwrap();
        let all = s.save_host(remembering("b", Some("gate"))).unwrap();
        for who in ["u@a:22", "u@b:22", "u@gate:22"] {
            s.secrets().set(&password_name(who), "pw").unwrap();
        }
        s.save_host(SavedHost {
            label: "renamed".into(),
            ..all[0].clone()
        })
        .unwrap();
        assert!(has("u@a:22") && has("u@gate:22"));
        s.delete_host(&all[0].id).unwrap();
        assert!(!has("u@a:22"));
        assert!(has("u@b:22") && has("u@gate:22"));
        s.save_host(SavedHost {
            jump: None,
            ..all[1].clone()
        })
        .unwrap();
        assert!(has("u@b:22") && !has("u@gate:22"));
        s.save_host(SavedHost {
            remember_password: false,
            jump: None,
            ..all[1].clone()
        })
        .unwrap();
        assert!(!has("u@b:22"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_password_the_keystore_refuses_is_reported() {
        let store = Arc::new(secrets::tests::Fake::default());
        let typed = std::process::id().to_string();
        let unsaved = Arc::new(AtomicBool::new(false));
        let cache = PasswordCache {
            remember: true,
            unsaved: unsaved.clone(),
            secrets: Secrets::with_keystore(tmp("refused"), store.clone()),
        };
        cache.accepted("u@fine:22", &typed);
        assert!(!unsaved.load(Ordering::Relaxed));
        store.fail(true);
        cache.accepted("u@refused:22", &typed);
        assert!(unsaved.load(Ordering::Relaxed));
        assert_eq!(cache.known("u@refused:22").as_deref(), Some(typed.as_str()));
    }

    fn on_keystore(name: &str) -> (Store, Arc<secrets::tests::Fake>) {
        let fake = Arc::new(secrets::tests::Fake::default());
        let store = Store {
            keystore: Some(fake.clone()),
            ..Store::new(tmp(name))
        };
        (store, fake)
    }

    #[test]
    fn a_refused_rotation_keeps_the_key_in_use_however_often_it_is_retried() {
        let (s, fake) = on_keystore("refused-rotation");
        let used = s.new_device_key("mldsa44-ed25519", false).unwrap();
        fake.refuse(Some("device-key-current-0"));
        for _ in 0..3 {
            assert_eq!(s.new_device_key("ed25519", false).unwrap_err(), "refused");
            assert_eq!(lines(&s.device_keys().unwrap().0), lines(&used));
        }
        fake.refuse(None);
        let new = s.new_device_key("ed25519", false).unwrap();
        let (current, previous) = s.device_keys().unwrap();
        assert_eq!(lines(&current), lines(&new));
        assert_eq!(lines(&previous), lines(&used));
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn a_first_key_set_is_saved_whole_or_not_at_all() {
        let (s, fake) = on_keystore("first-set");
        fake.refuse(Some("device-key-current-0"));
        assert_eq!(s.device_keys().unwrap_err(), "refused");
        assert!(fake.values.lock().unwrap().is_empty());
        fake.refuse(None);
        assert_eq!(s.device_keys().unwrap().0.len(), 2);
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn a_set_saved_one_key_per_entry_is_still_read() {
        let (s, _) = on_keystore("split-set");
        let set = [
            keys::generate("ed25519", "a").unwrap(),
            keys::generate("ecdsa-p384", "b").unwrap(),
        ];
        for (i, k) in set.iter().enumerate() {
            let pem = keys::to_pem(k).unwrap();
            s.secrets()
                .set(&format!("{CURRENT_PREFIX}{i}"), &pem)
                .unwrap();
        }
        assert_eq!(lines(&s.device_keys().unwrap().0), lines(&set));
        s.new_device_key("ed25519", false).unwrap();
        let (current, previous) = s.device_keys().unwrap();
        assert_eq!(current.len(), 1);
        assert_eq!(lines(&previous), lines(&set));
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn an_unreadable_key_is_only_replaced_when_asked() {
        let (s, fake) = on_keystore("unreadable");
        let old = s.new_device_key("ed25519", false).unwrap();
        s.new_device_key("ed25519", false).unwrap();
        let broken = "not a key".to_string();
        let name = format!("{CURRENT_PREFIX}0");
        fake.values.lock().unwrap().insert(name.clone(), broken);
        assert!(s.device_keys().is_err());
        assert!(s.new_device_key("ed25519", false).is_err());
        assert_eq!(fake.values.lock().unwrap()[&name], "not a key");
        let new = s.new_device_key("ed25519", true).unwrap();
        let (current, previous) = s.device_keys().unwrap();
        assert_eq!(lines(&current), lines(&new));
        assert_eq!(lines(&previous), lines(&old));
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn replacing_an_unreadable_key_keeps_every_key_that_can_be_read() {
        let key = |kind: &str| keys::generate(kind, "k").unwrap();
        let (a, b) = (key("ed25519"), key("ecdsa-p384"));
        let current = [format!("{CURRENT_PREFIX}0"), format!("{CURRENT_PREFIX}1")];
        let previous = format!("{PREVIOUS_PREFIX}0");
        let cases = [
            [&current[0], &current[1], &previous],
            [
                &PREVIOUS_KEY.to_string(),
                &DEVICE_KEY.to_string(),
                &previous,
            ],
        ];
        for (i, [first, broken, second]) in cases.into_iter().enumerate() {
            let (s, fake) = on_keystore(&format!("salvage-{i}"));
            for (name, value) in [
                (first, keys::to_pem(&a).unwrap()),
                (broken, "not a key".into()),
                (second, keys::to_pem(&b).unwrap()),
            ] {
                fake.values.lock().unwrap().insert(name.clone(), value);
            }
            assert!(s.device_keys().is_err());
            let new = s.new_device_key("ed25519", true).unwrap();
            let (now, kept) = s.device_keys().unwrap();
            assert_eq!(lines(&now), lines(&new));
            let mut kept = lines(&kept);
            let mut readable = lines(&[a.clone(), b.clone()]);
            kept.sort();
            readable.sort();
            assert_eq!(kept, readable);
            let _ = std::fs::remove_dir_all(&s.dir);
        }
    }

    #[test]
    fn a_password_that_stays_in_the_keystore_is_reported() {
        let (s, fake) = on_keystore("stays");
        let all = s.save_host(remembering("a", None)).unwrap();
        fake.fail(true);
        let err = s.delete_host(&all[0].id).unwrap_err();
        assert!(err.starts_with("The host is removed, but"), "{err}");
        assert!(err.contains("u@a:22") && err.contains("keystore locked"));
        assert!(s.hosts().list().is_empty());
        let key_only = SavedHost {
            remember_password: false,
            ..remembering("b", None)
        };
        let all = s.save_host(key_only).unwrap();
        s.save_host(all[0].clone()).unwrap();
        s.delete_host(&all[0].id).unwrap();
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn a_password_the_keystore_kept_is_shown_until_a_later_try_erases_it() {
        let (s, fake) = on_keystore("kept");
        let mut host = s.save_host(remembering("a", None)).unwrap().remove(0);
        let name = password_name("u@a:22");
        s.secrets().set(&name, "x").unwrap();
        assert_eq!(s.keystore_state(), KeystoreState::default());
        fake.refuse(Some(&name));
        host.remember_password = false;
        let err = s.save_host(host.clone()).unwrap_err();
        assert!(err.contains("could not be erased"), "{err}");
        for _ in 0..2 {
            assert_eq!(s.keystore_state().passwords, ["u@a:22"]);
        }
        fake.refuse(None);
        assert_eq!(s.keystore_state(), KeystoreState::default());
        assert!(!fake.values.lock().unwrap().contains_key(&name));
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn a_password_that_a_host_remembers_again_is_not_erased_by_a_later_try() {
        let (s, fake) = on_keystore("again");
        let mut host = s.save_host(remembering("a", None)).unwrap().remove(0);
        let name = password_name("u@a:22");
        s.secrets().set(&name, "x").unwrap();
        fake.refuse(Some(&name));
        host.remember_password = false;
        s.save_host(host.clone()).unwrap_err();
        fake.refuse(None);
        host.remember_password = true;
        s.save_host(host.clone()).unwrap();
        assert_eq!(s.keystore_state(), KeystoreState::default());
        assert!(s.secrets().get(&name).unwrap().is_some());

        s.secrets().leaving(&name);
        let file = std::fs::read(&s.hosts().path).unwrap();
        std::fs::write(&s.hosts().path, "{").unwrap();
        assert_eq!(s.keystore_state().passwords, ["u@a:22"]);
        std::fs::write(&s.hosts().path, file).unwrap();
        assert_eq!(s.keystore_state(), KeystoreState::default());
        assert!(s.secrets().get(&name).unwrap().is_some());

        s.secrets().leaving(&name);
        s.hosts().delete(&host.id).unwrap();
        assert_eq!(s.keystore_state(), KeystoreState::default());
        assert!(s.secrets().get(&name).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn a_kept_password_stays_listed_when_its_host_cannot_be_saved_again() {
        let (s, fake) = on_keystore("unsaved");
        let host = s.save_host(remembering("a", None)).unwrap().remove(0);
        let name = password_name("u@a:22");
        s.secrets().set(&name, "x").unwrap();
        fake.refuse(Some(&name));
        s.delete_host(&host.id).unwrap_err();
        let tmp = s.hosts().path.with_extension("tmp");
        std::fs::create_dir(&tmp).unwrap();
        s.save_host(remembering("a", None)).unwrap_err();
        assert_eq!(s.keystore_state().passwords, ["u@a:22"]);
        fake.refuse(None);
        assert_eq!(s.keystore_state(), KeystoreState::default());
        assert!(s.secrets().get(&name).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn an_old_key_the_keystore_kept_is_shown_until_it_is_gone() {
        let (s, fake) = on_keystore("kept-key");
        s.new_device_key("ed25519", false).unwrap();
        s.new_device_key("ed25519", false).unwrap();
        let name = format!("{PREVIOUS_PREFIX}0");
        fake.refuse(Some(&name));
        s.forget_previous_device_key();
        assert!(s.keystore_state().old_key);
        fake.refuse(None);
        assert_eq!(s.keystore_state(), KeystoreState::default());
        assert!(s.device_keys().unwrap().1.is_empty());
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn an_unreadable_previous_key_is_described_before_any_server_refuses() {
        let (s, fake) = on_keystore("early");
        s.new_device_key("ed25519", false).unwrap();
        assert_eq!(s.describe_device_key().unwrap().previous_error, None);
        s.new_device_key("ed25519", false).unwrap();
        let name = format!("{PREVIOUS_PREFIX}0");
        fake.values.lock().unwrap().insert(name, "not a key".into());
        let key = s.describe_device_key().unwrap();
        assert!(key.previous.is_empty());
        assert!(key.previous_error.is_some());
        assert_eq!(s.keystore_state().previous_error, key.previous_error);
        s.forget_previous_device_key();
        assert_eq!(s.describe_device_key().unwrap().previous_error, None);
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn a_refused_key_mentions_a_previous_key_that_cannot_be_read() {
        let (s, fake) = on_keystore("blame");
        s.new_device_key("ed25519", false).unwrap();
        s.new_device_key("ed25519", false).unwrap();
        let refused = client::auth_failed("u@a:22");
        assert_eq!(blame_previous_key(&s, refused.clone()), refused);
        let name = format!("{PREVIOUS_PREFIX}0");
        fake.values.lock().unwrap().insert(name, "not a key".into());
        assert_eq!(s.device_keys().unwrap().0.len(), 1);
        assert_eq!(blame_previous_key(&s, "reset".into()), "reset");
        let err = blame_previous_key(&s, refused);
        assert!(err.contains("previous device key could not be tried"));
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn a_damaged_key_does_not_cost_the_others_of_its_set() {
        let (s, fake) = on_keystore("damaged");
        let set = s.new_device_key("mldsa44-ed25519", false).unwrap();
        let name = format!("{CURRENT_PREFIX}0");
        let pem = keys::to_pem(&set[0]).unwrap();
        let cut = "-----BEGIN OPENSSH PRIVATE KEY-----\nAA\n";
        for damaged in [format!("{pem}{cut}"), format!("{cut}{pem}")] {
            fake.values.lock().unwrap().insert(name.clone(), damaged);
            assert!(s.device_keys().is_err());
            s.new_device_key("ed25519", true).unwrap();
            assert_eq!(lines(&s.device_keys().unwrap().1), lines(&set[..1]));
        }
        let _ = std::fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn a_new_install_gets_an_mldsa_key_with_an_rsa_3072_compat_key() {
        let dir = tmp("fresh");
        let d = Store::new(&dir).describe_device_key().unwrap();
        assert_eq!(d.kind, "mldsa44-ed25519");
        assert!(!d.weak);
        let kinds: Vec<_> = d.keys.iter().map(|k| k.kind.as_str()).collect();
        assert_eq!(kinds, ["mldsa44-ed25519", "rsa-3072"]);
        assert!(d.previous.is_empty() && d.hosts.is_empty());
        assert!(d.install_command.contains(&d.keys[1].public_key));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_legacy_single_key_is_read_as_is_and_never_rewritten_on_read() {
        let dir = tmp("legacy");
        let secrets = Secrets::new(&dir);
        let old = keys::generate("ed25519", "legacy").unwrap();
        let prev = keys::generate("ecdsa-p384", "legacy-prev").unwrap();
        let (old_pem, prev_pem) = (keys::to_pem(&old).unwrap(), keys::to_pem(&prev).unwrap());
        secrets.set(DEVICE_KEY, &old_pem).unwrap();
        secrets.set(PREVIOUS_KEY, &prev_pem).unwrap();
        let before = std::fs::read(dir.join("secrets/device-key")).unwrap();
        let d = Store::new(&dir).describe_device_key().unwrap();
        assert_eq!(d.kind, "ed25519");
        assert!(d.weak);
        assert_eq!(d.keys.len(), 1);
        assert_eq!(d.keys[0].public_key, keys::public_line(old.public_key()));
        assert_eq!(d.previous.len(), 1);
        assert_eq!(d.previous[0].kind, "ecdsa-p384");
        assert_eq!(
            std::fs::read(dir.join("secrets/device-key")).unwrap(),
            before
        );
        assert!(!dir.join("secrets/device-key-current-0").exists());

        Store::new(&dir).new_device_key("rsa-3072", false).unwrap();
        let (cur, prev) = Store::new(&dir).device_keys().unwrap();
        assert_eq!(kinds(&cur), ["rsa-3072"]);
        assert_eq!(lines(&prev), lines(std::slice::from_ref(&old)));
        assert!(!dir.join("secrets/device-key").exists());
        assert!(!dir.join("secrets/device-key-previous").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_key_moves_the_current_ones_to_previous_and_survives_a_restart() {
        let dir = tmp("rotate");
        let s = Store::new(&dir);
        s.new_device_key("ed25519", false).unwrap();
        let first = s.device_keys().unwrap().0;
        assert!(s.describe_device_key().unwrap().previous.is_empty());
        let second = s.new_device_key("mldsa44-ed25519", false).unwrap();
        let d = Store::new(&dir).describe_device_key().unwrap();
        assert_eq!(d.kind, "mldsa44-ed25519");
        assert_eq!(d.keys.len(), 2);
        assert_eq!(d.previous.len(), 1);
        assert_eq!(
            (
                d.previous[0].kind.as_str(),
                d.previous[0].public_key.clone()
            ),
            ("ed25519", lines(&first)[0].clone())
        );
        let third = s.new_device_key("ed25519", false).unwrap();
        let (cur, prev) = Store::new(&dir).device_keys().unwrap();
        assert_eq!(lines(&cur), lines(&third));
        assert_eq!(lines(&prev), lines(&second));
        assert_eq!(kinds(&prev), ["mldsa44-ed25519", "rsa-3072"]);
        assert!(!dir.join("secrets/device-key-current-1").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_kind_changes_nothing() {
        let dir = tmp("unknown");
        let s = Store::new(&dir);
        let a = s.new_device_key("ed25519", false).unwrap();
        assert_eq!(
            s.new_device_key("dsa", false).unwrap_err(),
            "unknown key type: dsa"
        );
        let (cur, prev) = s.device_keys().unwrap();
        assert_eq!(lines(&cur), lines(&a));
        assert!(prev.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_the_previous_keys_keeps_the_current_ones() {
        let dir = tmp("forget");
        let s = Store::new(&dir);
        s.new_device_key("ed25519", false).unwrap();
        let b = s.new_device_key("mldsa44-ed25519", false).unwrap();
        assert_eq!(s.describe_device_key().unwrap().previous.len(), 1);
        s.forget_previous_device_key();
        s.forget_previous_device_key();
        let d = s.describe_device_key().unwrap();
        assert!(d.previous.is_empty());
        assert_eq!(d.public_key, lines(&b)[0]);
        assert_eq!(d.keys.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forgetting_a_legacy_previous_key_removes_it() {
        let dir = tmp("forget-legacy");
        let secrets = Secrets::new(&dir);
        secrets
            .set(
                DEVICE_KEY,
                &keys::to_pem(&keys::generate("ed25519", "a").unwrap()).unwrap(),
            )
            .unwrap();
        secrets
            .set(
                PREVIOUS_KEY,
                &keys::to_pem(&keys::generate("ed25519", "b").unwrap()).unwrap(),
            )
            .unwrap();
        let s = Store::new(&dir);
        s.forget_previous_device_key();
        assert!(s.describe_device_key().unwrap().previous.is_empty());
        assert!(dir.join("secrets/device-key").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_first_calls_create_a_single_key() {
        let dir = tmp("race");
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let d = dir.clone();
                std::thread::spawn(move || lines(&Store::new(d).device_keys().unwrap().0))
            })
            .collect();
        let all: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(all.iter().all(|l| *l == all[0]), "{all:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_states_persist_reset_on_a_new_key_and_follow_host_deletion() {
        let dir = tmp("states");
        let s = Store::new(&dir);
        let h = s
            .hosts()
            .save(SavedHost {
                host: "box".into(),
                user: "u".into(),
                port: 22,
                ..Default::default()
            })
            .unwrap();
        let id = h[0].id.clone();
        s.update_host_state(&id, |st| {
            st.sent = true;
            st.accepted = vec!["rsa-3072".into()];
        })
        .unwrap();
        s.update_host_state(&id, |st| st.old_removed = true)
            .unwrap();
        let d = Store::new(&dir).describe_device_key().unwrap();
        assert_eq!(
            d.hosts,
            vec![keys::HostKeyState {
                id: id.clone(),
                sent: true,
                accepted: vec!["rsa-3072".into()],
                old_removed: true
            }]
        );
        s.new_device_key("ed25519", false).unwrap();
        assert!(s.describe_device_key().unwrap().hosts.is_empty());
        s.update_host_state(&id, |st| st.sent = true).unwrap();
        s.update_host_state("other", |st| st.sent = true).unwrap();
        s.delete_host(&id).unwrap();
        let left = s.host_states();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, "other");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prompts_reuse_the_askpass_kinds() {
        let (kind, text, fp, host) = prompt_for(&Ask::HostKey {
            host: "[box]:2222".into(),
            fingerprint: "SHA256:abc".into(),
        });
        assert_eq!(
            (kind, fp.as_deref(), host.as_deref()),
            ("hostkey", Some("SHA256:abc"), Some("[box]:2222"))
        );
        assert_eq!(askpass::classify(&text, "").0, "hostkey");
        assert_eq!(
            prompt_for(&Ask::Password {
                who: "u@box:22".into()
            })
            .0,
            "secret"
        );
    }

    #[test]
    fn typed_passwords_are_kept_for_reconnects_and_dropped_when_refused() {
        let dir = std::env::temp_dir().join(format!("sb-direct-pw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let c = PasswordCache {
            remember: false,
            unsaved: Default::default(),
            secrets: Secrets::new(&dir),
        };
        assert_eq!(c.known("t@x:22"), None);
        c.accepted("t@x:22", "pw");
        assert_eq!(c.known("t@x:22").as_deref(), Some("pw"));
        assert!(!dir.join("secrets").exists());
        c.rejected("t@x:22");
        assert_eq!(c.known("t@x:22"), None);
        let r = PasswordCache {
            remember: true,
            unsaved: Default::default(),
            secrets: Secrets::new(&dir),
        };
        r.accepted("r@x:22", "pw2");
        TYPED.lock().unwrap().as_mut().unwrap().clear();
        assert_eq!(r.known("r@x:22").as_deref(), Some("pw2"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
