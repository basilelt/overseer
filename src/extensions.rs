use crate::http::{err, res, Request};
use crate::{extlog, Ctx};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const API: u32 = 1;
pub const MANIFEST: &str = "overseer-extension.json";
pub const LINES_READ: &str = "lines.read";
pub const EVENTS_READ: &str = "events.read";
pub const CAPABILITIES: [&str; 4] = ["notify", LINES_READ, EVENTS_READ, "net"];
const IDLE: Duration = Duration::from_secs(120);
const INIT_TIMEOUT: Duration = Duration::from_secs(10);
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_LINE: usize = 1 << 20;
const QUEUE: usize = 256;
const ANSWERS_MAX: usize = 4 << 20;
const WAKE: &str = "\n";
const MAX_STRIKES: u32 = 3;
const NOTIFY_BURST: f64 = 10.0;
const NOTIFY_PER_SEC: f64 = 10.0 / 60.0;
const LINES_BURST: f64 = 5.0;
const LINES_PER_SEC: f64 = 1.0;
const IDLE_STRETCH: u32 = 15;
const MAX_ITEMS: usize = 64;
const MAX_UI_DEPTH: usize = 12;
const MAX_UI_NODES: usize = 2000;
const MAX_UI_TEXT: usize = 10_000;
const WASM_MEMORY: u64 = 256 * 1024 * 1024;
const WASM_MEMORIES: u32 = 4;
const ORIGINS: &str = "extension-origins.json";
const WASM_TABLES: u32 = 16;
const WASM_TABLE_ELEMENTS: u32 = 1_000_000;
const DATA_MIB: u64 = 1024;
const DATA_FILES: usize = 100_000;
const STEADY: Duration = Duration::from_secs(10);
const DATA_CHECK: Duration = Duration::from_secs(30);
const UI_TYPES: [&str; 12] = [
    "stack", "row", "heading", "text", "code", "badge", "list", "table", "button", "input",
    "progress", "link",
];

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ToolDef {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, rename = "inputSchema")]
    pub input_schema: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default = "native")]
    pub runtime: String,
    pub entry: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub commands: Vec<Item>,
    #[serde(default)]
    pub panels: Vec<Item>,
    #[serde(default)]
    pub tools: Vec<ToolDef>,
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub include: Vec<String>,
}

fn native() -> String {
    "native".into()
}

pub fn extensions_dir() -> PathBuf {
    crate::paths::overseer_home().join("extensions")
}

fn enabled_file(state: &Path) -> PathBuf {
    state.join("extensions.json")
}

fn data_dir(state: &Path, id: &str) -> PathBuf {
    state.join("extension-data").join(id)
}

fn log_file(state: &Path, id: &str) -> PathBuf {
    state.join("extension-logs").join(format!("{id}.log"))
}

fn valid_ident(s: &str, lower_underscore: bool) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(f) if f.is_ascii_lowercase() || (!lower_underscore && f.is_ascii_digit()))
        && s.len() <= 40
        && c.all(|c| {
            c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || if lower_underscore { c == '_' } else { c == '-' }
        })
}

pub fn valid_id(s: &str) -> bool {
    valid_ident(s, false) && s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
}

fn valid_event(p: &str) -> bool {
    let body = p.strip_suffix('*').unwrap_or(p);
    !p.is_empty()
        && p.len() <= 64
        && body
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '.' || c == '_')
}

pub fn event_matches(patterns: &[String], kind: &str) -> bool {
    patterns.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => kind.starts_with(prefix),
        None => p == kind,
    })
}

fn event_caps(pattern: &str) -> impl Iterator<Item = &'static str> {
    const LINES: &str = "line.";
    let only_lines = pattern.starts_with(LINES);
    let lines = only_lines
        || pattern
            .strip_suffix('*')
            .is_some_and(|prefix| LINES.starts_with(prefix));
    [(lines, LINES_READ), (!only_lines, EVENTS_READ)]
        .into_iter()
        .filter_map(|(needed, cap)| needed.then_some(cap))
}

pub fn entry_name(dir: &Path, entry: &str, windows: bool) -> String {
    let p = Path::new(entry);
    if windows
        && p.extension().is_none()
        && !dir.join(p).exists()
        && dir.join(format!("{entry}.exe")).exists()
    {
        return format!("{entry}.exe");
    }
    entry.to_string()
}

fn entry_path(dir: &Path, entry: &str, windows: bool) -> Result<PathBuf, String> {
    let entry = &entry_name(dir, entry, windows);
    let p = Path::new(entry);
    if entry.is_empty()
        || p.is_absolute()
        || p.components().any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("entry must be a relative path inside the extension folder".into());
    }
    let full = dir.join(p);
    let real = full
        .canonicalize()
        .map_err(|_| format!("entry {entry} does not exist"))?;
    let root = dir.canonicalize().map_err(|e| e.to_string())?;
    if !real.starts_with(&root) || !real.is_file() {
        return Err("entry must be a file inside the extension folder".into());
    }
    Ok(real)
}

fn entry_inside(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let p = Path::new(rel);
    if rel.is_empty()
        || p.is_absolute()
        || p.components().any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("must be a relative path inside the extension folder".into());
    }
    let real = dir
        .join(p)
        .canonicalize()
        .map_err(|_| "does not exist".to_string())?;
    let root = dir.canonicalize().map_err(|e| e.to_string())?;
    if !real.starts_with(&root) {
        return Err("must stay inside the extension folder".into());
    }
    Ok(real)
}

fn unique<'a>(ids: impl Iterator<Item = &'a str>, what: &str) -> Result<(), String> {
    let mut seen = HashSet::new();
    for i in ids {
        if !seen.insert(i) {
            return Err(format!("duplicate {what} {i}"));
        }
    }
    Ok(())
}

impl Manifest {
    pub fn validate(&self, dir: &Path) -> Result<(), String> {
        self.validate_for(dir, cfg!(windows))
    }

    pub fn validate_for(&self, dir: &Path, windows: bool) -> Result<(), String> {
        if !valid_id(&self.id) {
            return Err("id must be 1-40 chars of a-z, 0-9 and -, starting with a letter".into());
        }
        if matches!(self.id.as_str(), "tools" | "install") {
            return Err(format!("{} is a reserved id", self.id));
        }
        if self.name.trim().is_empty() || self.name.len() > 60 {
            return Err("name must be 1-60 characters".into());
        }
        if self.version.trim().is_empty() || self.version.len() > 32 {
            return Err("version must be 1-32 characters".into());
        }
        if self.description.len() > 300 {
            return Err("description is longer than 300 characters".into());
        }
        if self.api == 0 || self.api > API {
            return Err(format!(
                "needs extension API {}, this Overseer supports {API}",
                self.api
            ));
        }
        if !matches!(self.runtime.as_str(), "native" | "wasi") {
            return Err("runtime must be native or wasi".into());
        }
        if self.runtime == "wasi" && !self.entry.ends_with(".wasm") {
            return Err("a wasi entry must be a .wasm module".into());
        }
        let mut seen = HashSet::new();
        for c in &self.capabilities {
            if !CAPABILITIES.contains(&c.as_str()) {
                return Err(format!("unknown capability {c}"));
            }
            if c == "net" && self.runtime != "wasi" {
                return Err("net is only a limit for wasi extensions; a native extension has the network anyway".into());
            }
            if !seen.insert(c) {
                return Err(format!("duplicate capability {c}"));
            }
        }
        for (what, list) in [("command", &self.commands), ("panel", &self.panels)] {
            if list.len() > MAX_ITEMS {
                return Err(format!("more than {MAX_ITEMS} {what}s"));
            }
            for i in list {
                if !valid_id(&i.id) {
                    return Err(format!("{what} id {:?} is not a-z, 0-9 and -", i.id));
                }
                if i.title.trim().is_empty() || i.title.len() > 80 {
                    return Err(format!("{what} {} needs a title of 1-80 characters", i.id));
                }
            }
            unique(list.iter().map(|i| i.id.as_str()), what)?;
        }
        if self.tools.len() > MAX_ITEMS {
            return Err(format!("more than {MAX_ITEMS} tools"));
        }
        for t in &self.tools {
            if !valid_ident(&t.name, true)
                || !t
                    .name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_lowercase())
            {
                return Err(format!("tool name {:?} is not a-z, 0-9 and _", t.name));
            }
            if t.description.len() > 1000 {
                return Err(format!(
                    "tool {} has a description over 1000 characters",
                    t.name
                ));
            }
            if qualified(&self.id, &t.name).len() > 64 {
                return Err(format!("tool {} makes a name over 64 characters", t.name));
            }
            if t.input_schema.as_ref().is_some_and(|s| !s.is_object()) {
                return Err(format!("tool {} inputSchema must be an object", t.name));
            }
        }
        unique(self.tools.iter().map(|t| t.name.as_str()), "tool")?;
        if self.events.len() > 16 {
            return Err("more than 16 event patterns".into());
        }
        if let Some(e) = self.events.iter().find(|e| !valid_event(e)) {
            return Err(format!(
                "event pattern {e:?} is not a-z, . and _ with an optional trailing *"
            ));
        }
        if self.include.len() > 32 {
            return Err("more than 32 include paths".into());
        }
        for i in &self.include {
            entry_inside(dir, i).map_err(|e| format!("include {i}: {e}"))?;
        }
        entry_path(dir, &self.entry, windows).map(|_| ())
    }

    fn add_event_caps(&mut self) {
        for cap in self.events.iter().flat_map(|e| event_caps(e)) {
            if !self.capabilities.iter().any(|c| c == cap) {
                self.capabilities.push(cap.into());
            }
        }
    }

    fn can(&self, cap: &str) -> bool {
        self.capabilities.iter().any(|c| c == cap)
    }

    fn sorted_caps(&self) -> Vec<String> {
        let mut c = self.capabilities.clone();
        c.sort();
        c
    }
}

pub fn qualified(id: &str, tool: &str) -> String {
    format!("ext_{id}_{tool}")
}

pub fn split_qualified(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("ext_")?;
    let (id, tool) = rest.split_once('_')?;
    (valid_id(id) && !tool.is_empty()).then_some((id, tool))
}

pub struct Found {
    pub dir: PathBuf,
    pub manifest: Result<Manifest, String>,
    pub name: String,
}

pub fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    read_manifest_for(dir, cfg!(windows))
}

pub fn read_manifest_for(dir: &Path, windows: bool) -> Result<Manifest, String> {
    let path = dir.join(MANIFEST);
    let meta = std::fs::metadata(&path).map_err(|e| format!("cannot read {MANIFEST}: {e}"))?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return Err(format!("{MANIFEST} must be a file of at most 256 KiB"));
    }
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("cannot read {MANIFEST}: {e}"))?;
    let mut m: Manifest =
        serde_json::from_str(&text).map_err(|e| format!("invalid {MANIFEST}: {e}"))?;
    m.validate_for(dir, windows)?;
    m.add_event_caps();
    Ok(m)
}

pub fn discover_in(root: &Path) -> Vec<Found> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return vec![];
    };
    let mut out: Vec<Found> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let dir = e.path();
            let manifest = read_manifest(&dir).and_then(|m| {
                if m.id == name {
                    Ok(m)
                } else {
                    Err(format!("folder {name} does not match the id {}", m.id))
                }
            });
            Some(Found {
                dir,
                manifest,
                name,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn discover() -> Vec<Found> {
    discover_in(&extensions_dir())
}

fn read_enabled(state: &Path) -> HashMap<String, Vec<String>> {
    let v: Value = std::fs::read_to_string(enabled_file(state))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    v["enabled"]
        .as_object()
        .map(|o| {
            o.iter()
                .map(|(k, v)| {
                    let caps = strings(&v["capabilities"]).unwrap_or_default();
                    (k.clone(), caps)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

fn write_enabled(state: &Path, m: &HashMap<String, Vec<String>>) -> Result<(), String> {
    let enabled: serde_json::Map<String, Value> = m
        .iter()
        .map(|(k, v)| (k.clone(), json!({ "capabilities": v })))
        .collect();
    write_atomic(
        &enabled_file(state),
        &json!({ "enabled": enabled }).to_string(),
    )
}

pub fn is_enabled(state: &Path, m: &Manifest) -> bool {
    read_enabled(state)
        .get(&m.id)
        .is_some_and(|granted| *granted == m.sorted_caps())
}

fn strings(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| {
        a.iter()
            .filter_map(|c| c.as_str().map(String::from))
            .collect()
    })
}

fn new_access(granted: &[String], m: &Manifest) -> Vec<String> {
    m.sorted_caps()
        .into_iter()
        .filter(|c| !granted.contains(c))
        .collect()
}

fn not_enabled(state: &Path, m: &Manifest) -> String {
    let id = &m.id;
    let Some(granted) = read_enabled(state).remove(id) else {
        return format!("extension {id} is not enabled");
    };
    let more = new_access(&granted, m);
    let mut what = if more.is_empty() {
        "the access it asks for changed".into()
    } else {
        format!("it now also asks for {}", more.join(", "))
    };
    if more
        .iter()
        .any(|c| m.events.iter().flat_map(|e| event_caps(e)).any(|n| n == c))
    {
        what.push_str(&format!(
            " because it receives events ({})",
            m.events.join(", ")
        ));
    }
    format!("extension {id} is not enabled: {what}; approve it under Extensions in the app or with `overseer ext enable {id}`")
}

pub fn enabled_manifests(state: &Path) -> Vec<(Manifest, PathBuf)> {
    let on = read_enabled(state);
    if on.is_empty() {
        return vec![];
    }
    discover()
        .into_iter()
        .filter_map(|f| f.manifest.ok().map(|m| (m, f.dir)))
        .filter(|(m, _)| on.get(&m.id).is_some_and(|g| *g == m.sorted_caps()))
        .collect()
}

fn find_enabled(state: &Path, id: &str) -> Result<(Manifest, PathBuf), (u16, String)> {
    if !valid_id(id) {
        return Err((400, format!("invalid extension id {id}")));
    }
    let f = discover()
        .into_iter()
        .find(|f| f.name == id)
        .ok_or_else(|| (404, format!("no extension {id}")))?;
    let m = f
        .manifest
        .map_err(|e| (409, format!("extension {id} is invalid: {e}")))?;
    if !is_enabled(state, &m) {
        return Err((409, not_enabled(state, &m)));
    }
    Ok((m, f.dir))
}

type Reply = Result<Value, (i64, String)>;

/// What the extension asked for and has not read yet, sent before its queue.
#[derive(Default)]
struct Answers {
    lines: VecDeque<String>,
    bytes: usize,
}

impl Answers {
    fn push(&mut self, line: String) -> bool {
        if !self.lines.is_empty() && self.bytes + line.len() > ANSWERS_MAX {
            return false;
        }
        self.bytes += line.len();
        self.lines.push_back(line);
        true
    }

    fn pop(&mut self) -> Option<String> {
        let line = self.lines.pop_front()?;
        self.bytes -= line.len();
        Some(line)
    }
}

struct Proc {
    id: String,
    manifest: Manifest,
    tx: SyncSender<String>,
    answers: Arc<Mutex<Answers>>,
    log: PathBuf,
    removed: Arc<Mutex<bool>>,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Reply>>>,
    last: Mutex<Instant>,
    full_since: Mutex<Option<Instant>>,
    dead: AtomicBool,
    strikes: Mutex<u32>,
    born: Instant,
    served: AtomicBool,
    crashed_after: OnceLock<Duration>,
    child: Mutex<Child>,
    stdin_open: Arc<AtomicBool>,
    stop: Condvar,
    stop_lock: Mutex<()>,
    buckets: Arc<Mutex<HashMap<&'static str, Bucket>>>,
    cadence: Arc<Mutex<Cadence>>,
    pidfile: PathBuf,
    pid: u32,
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

#[derive(Default)]
struct Cadence {
    last: Option<Instant>,
    gap: Option<Duration>,
}

impl Cadence {
    fn note(&mut self, now: Instant) {
        if let Some(prev) = self.last {
            let g = now.duration_since(prev);
            self.gap = Some(match self.gap {
                Some(old) => (old + g) / 2,
                None => g,
            });
        }
        self.last = Some(now);
    }

    fn idle(&self, base: Duration) -> Duration {
        match self.gap {
            Some(g) if g * 2 <= base * IDLE_STRETCH => (g * 2).max(base),
            Some(_) => base,
            None => base,
        }
    }
}

struct Slot {
    proc: Mutex<Option<Arc<Proc>>>,
    failures: Mutex<Failures>,
    cadence: Arc<Mutex<Cadence>>,
    buckets: Arc<Mutex<HashMap<&'static str, Bucket>>>,
    told: AtomicBool,
    removed: Mutex<Arc<Mutex<bool>>>,
}

#[derive(Default)]
struct Failures {
    count: u32,
    until: Option<Instant>,
    why: String,
    start_failed: bool,
}

impl Slot {
    /// The first failure is tried again at once, the next ones after 4 s, 8 s, up to 64 s.
    fn failed(&self, why: &str, start_failed: bool) {
        let mut fails = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        fails.count += 1;
        fails.until = (fails.count > 1)
            .then(|| Instant::now() + Duration::from_secs(1u64 << fails.count.min(6)));
        fails.why = why.to_string();
        fails.start_failed = start_failed;
    }

    /// Why a start has to wait. One that starts, then dies on an event still serves what somebody asks of it.
    fn waits(&self, event: bool) -> Option<String> {
        let fails = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let waiting = fails.until.is_some_and(|t| Instant::now() < t);
        (waiting && (event || fails.start_failed)).then(|| fails.why.clone())
    }

    fn ended(&self, crashed_early: bool) {
        if crashed_early {
            self.failed("it stopped right after it started", false);
        } else {
            *self.failures.lock().unwrap_or_else(|e| e.into_inner()) = Default::default();
        }
    }
}

static SLOTS: Mutex<Option<HashMap<String, Arc<Slot>>>> = Mutex::new(None);
static WORKERS: Mutex<Option<HashMap<String, Arc<Worker>>>> = Mutex::new(None);

struct Worker {
    stop: AtomicBool,
    known: Mutex<Known>,
    renewed: AtomicU64,
}

/// The name and the events of an extension, `None` while its manifest can't be read.
type Known = Option<(String, Vec<String>)>;

fn slot(id: &str) -> Arc<Slot> {
    let mut g = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashMap::new)
        .entry(id.to_string())
        .or_insert_with(|| {
            Arc::new(Slot {
                proc: Mutex::new(None),
                failures: Mutex::default(),
                cadence: Arc::new(Mutex::new(Cadence::default())),
                buckets: Arc::new(Mutex::new(HashMap::new())),
                told: AtomicBool::new(false),
                removed: Mutex::default(),
            })
        })
        .clone()
}

pub fn running(id: &str) -> bool {
    let s = {
        let g = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref().and_then(|m| m.get(id).cloned())
    };
    s.is_some_and(|s| match s.proc.try_lock() {
        Ok(g) => g.as_ref().is_some_and(|p| !p.dead.load(Ordering::SeqCst)),
        Err(_) => false,
    })
}

pub fn wasi_argv(m: &Manifest, entry: &Path, data: &Path) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "run".into(),
        "-W".into(),
        format!(
            "max-memory-size={WASM_MEMORY},max-memories={WASM_MEMORIES},max-table-elements={WASM_TABLE_ELEMENTS},max-tables={WASM_TABLES}"
        ),
        "--dir".into(),
        format!("{}::/data", data.display()),
        "--env".into(),
        format!("OVERSEER_EXT_ID={}", m.id),
        "--env".into(),
        "OVERSEER_EXT_DATA=/data".into(),
        "--env".into(),
        format!("OVERSEER_EXT_API={API}"),
    ];
    if m.can("net") {
        a.push("-S".into());
        a.push("inherit-network".into());
    }
    a.push(entry.display().to_string());
    a
}

fn data_mib(state: &Path) -> u64 {
    std::fs::read_to_string(state.join("config.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["extensionDataMib"].as_u64())
        .filter(|n| *n > 0)
        .unwrap_or(DATA_MIB)
}

fn over_limit(dir: &Path, max_mib: u64, max_files: usize) -> Option<String> {
    let (mut bytes, mut files, mut dirs) = (0u64, 0usize, vec![dir.to_path_buf()]);
    while let Some(d) = dirs.pop() {
        let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
        let entries = match std::fs::read_dir(d) {
            Ok(r) => r,
            Err(e) if gone(&e) => continue,
            Err(_) => return Some("folders that cannot be read".into()),
        };
        for e in entries {
            files += 1;
            let meta = match e.and_then(|e| Ok((e.path(), e.metadata()?))) {
                Ok(m) => m,
                Err(e) if gone(&e) => continue,
                Err(_) => return Some("files that cannot be read".into()),
            };
            let (path, meta) = meta;
            if meta.is_dir() {
                dirs.push(path);
            } else {
                bytes += meta.len();
            }
            if bytes > max_mib.saturating_mul(1 << 20) {
                return Some(format!("more than {max_mib} MiB"));
            }
            if files > max_files {
                return Some(format!("more than {max_files} files"));
            }
        }
    }
    None
}

fn over_message(id: &str, over: &str, dir: &Path) -> String {
    let raise = if over.ends_with(" MiB") {
        ", or raise extensionDataMib in config.json"
    } else {
        ""
    };
    format!(
        "extension {id} is stopped: it keeps {over} in {}; delete what it no longer needs there{raise}",
        dir.display()
    )
}

fn check_data(state: &Path, m: &Manifest) -> Result<(), String> {
    if m.runtime != "wasi" {
        return Ok(());
    }
    let dir = data_dir(state, &m.id);
    match over_limit(&dir, data_mib(state), DATA_FILES) {
        Some(over) => Err(over_message(&m.id, &over, &dir)),
        None => Ok(()),
    }
}

fn command_for(m: &Manifest, dir: &Path, state: &Path) -> Result<Command, String> {
    let data = data_dir(state, &m.id);
    std::fs::create_dir_all(&data).map_err(|e| format!("cannot create the data folder: {e}"))?;
    let entry = entry_path(dir, &m.entry, cfg!(windows))?;
    let mut c = if m.runtime == "wasi" {
        let mut c = Command::new("wasmtime");
        c.args(wasi_argv(m, &entry, &data));
        c
    } else {
        Command::new(&entry)
    };
    c.env_clear();
    for k in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "LANG",
        "TMPDIR",
        "SYSTEMROOT",
    ] {
        if let Some(v) = std::env::var_os(k) {
            c.env(k, v);
        }
    }
    if m.runtime != "wasi" {
        c.env("OVERSEER_EXT_ID", &m.id)
            .env("OVERSEER_EXT_DATA", &data)
            .env("OVERSEER_EXT_API", API.to_string());
    }
    c.current_dir(dir);
    Ok(c)
}

type Job = (Command, Sender<std::io::Result<Child>>);

static SPAWNER: Mutex<Option<Sender<Job>>> = Mutex::new(None);

fn spawn_child(cmd: Command) -> std::io::Result<Child> {
    spawn_child_sig(cmd, 9)
}

pub(crate) fn spawn_child_sig(cmd: Command, death_sig: i32) -> std::io::Result<Child> {
    let _ = death_sig;
    #[cfg(unix)]
    let mut cmd = cmd;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
        #[cfg(target_os = "linux")]
        {
            let parent = unsafe { libc::getpid() };
            unsafe {
                cmd.pre_exec(move || {
                    libc::prctl(libc::PR_SET_PDEATHSIG, death_sig as libc::c_ulong);
                    if libc::getppid() != parent {
                        libc::_exit(1);
                    }
                    Ok(())
                });
            }
        }
    }
    let tx = {
        let mut g = SPAWNER.lock().unwrap_or_else(|e| e.into_inner());
        if g.is_none() {
            let (tx, rx) = channel::<Job>();
            std::thread::Builder::new()
                .name("ovx-spawn".into())
                .spawn(move || {
                    while let Ok((mut c, reply)) = rx.recv() {
                        let _ = reply.send(c.spawn());
                    }
                })?;
            *g = Some(tx);
        }
        g.clone()
            .ok_or_else(|| std::io::Error::other("no spawner"))?
    };
    let (rtx, rrx) = channel();
    tx.send((cmd, rtx))
        .map_err(|_| std::io::Error::other("spawner stopped"))?;
    rrx.recv()
        .map_err(|_| std::io::Error::other("spawner stopped"))?
}

fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    unsafe {
        libc::killpg(child.id() as i32, libc::SIGKILL);
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn pid_dir(state: &Path) -> PathBuf {
    state.join("extension-pids")
}

#[cfg(unix)]
fn ps(field: &str, pid: u32) -> String {
    Command::new("ps")
        .args(["-o", field, "-p", &pid.to_string()])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn write_pidfile(state: &Path, id: &str, pid: u32, entry: &str, dir: &Path) -> PathBuf {
    write_pidfile_in(&pid_dir(state), id, pid, entry, dir)
}

pub(crate) fn write_pidfile_in(
    pids: &Path,
    id: &str,
    pid: u32,
    entry: &str,
    dir: &Path,
) -> PathBuf {
    let path = pids.join(id);
    let _ = std::fs::create_dir_all(pids);
    #[cfg(unix)]
    let stamp = ps("lstart=", pid);
    #[cfg(not(unix))]
    let stamp = String::new();
    let _ = std::fs::write(&path, format!("{pid}\t{stamp}\t{entry}\t{}", dir.display()));
    path
}

pub(crate) fn remove_pidfile(path: &Path, pid: u32) {
    let mine = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| t.split('\t').next().and_then(|p| p.parse::<u32>().ok()))
        == Some(pid);
    if mine {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(target_os = "linux")]
fn group_members_in(pgid: u32, dir: &Path) -> Vec<i32> {
    let Ok(dir) = dir.canonicalize() else {
        return vec![];
    };
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return vec![];
    };
    rd.flatten()
        .filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            let rest = stat.rsplit_once(") ")?.1;
            let pgrp: u32 = rest.split_whitespace().nth(2)?.parse().ok()?;
            let cwd = std::fs::read_link(e.path().join("cwd")).ok()?;
            (pgrp == pgid && cwd.starts_with(&dir)).then_some(pid)
        })
        .collect()
}

pub fn reap_orphans(state: &Path) {
    reap_orphans_in(&pid_dir(state));
}

pub(crate) fn reap_orphans_in(pids: &Path) {
    let Ok(rd) = std::fs::read_dir(pids) else {
        return;
    };
    for e in rd.flatten() {
        #[cfg(unix)]
        {
            let text = std::fs::read_to_string(e.path()).unwrap_or_default();
            let mut f = text.split('\t');
            let pid = f.next().and_then(|p| p.parse::<u32>().ok());
            let (stamp, entry, dir) = (f.next(), f.next(), f.next());
            if let (Some(pid), Some(stamp), Some(entry), Some(dir)) = (pid, stamp, entry, dir) {
                let name = Path::new(entry)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let same = pid > 1
                    && !stamp.is_empty()
                    && !name.is_empty()
                    && ps("lstart=", pid) == stamp
                    && ps("args=", pid).contains(&name);
                if same {
                    unsafe {
                        libc::killpg(pid as i32, libc::SIGKILL);
                        libc::kill(pid as i32, libc::SIGKILL);
                    }
                }
                #[cfg(target_os = "linux")]
                if pid > 1 && (same || unsafe { libc::kill(pid as i32, 0) } != 0) {
                    for m in group_members_in(pid, Path::new(dir)) {
                        unsafe { libc::kill(m, libc::SIGKILL) };
                    }
                }
                #[cfg(not(target_os = "linux"))]
                let _ = dir;
            }
        }
        let _ = std::fs::remove_file(e.path());
    }
}

fn pump_log(state: &Path, id: &str, err: impl Read + Send + 'static) {
    let path = log_file(state, id);
    let removed = slot(id)
        .removed
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let _ = std::thread::Builder::new()
        .name(format!("ext-log-{id}"))
        .spawn(move || extlog::copy(&path, err, extlog::RETRY, &removed));
}

fn read_capped(r: &mut impl BufRead, buf: &mut Vec<u8>) -> std::io::Result<bool> {
    buf.clear();
    let n = r
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(false);
    }
    if buf.len() > MAX_LINE {
        return Err(std::io::Error::other("message too large"));
    }
    Ok(true)
}

impl Proc {
    fn send_line(&self, v: &Value) -> Result<(), (u16, String)> {
        if self.dead.load(Ordering::SeqCst) {
            return Err((503, format!("extension {} is not running", self.id)));
        }
        self.tx
            .try_send(format!("{v}\n"))
            .map_err(|_| (503, format!("extension {} is busy", self.id)))
    }

    /// Never waits, so that the reader goes on reading. False when the extension left too many answers unread.
    fn answer(&self, v: &Value) -> bool {
        let mut answers = self.answers.lock().unwrap_or_else(|e| e.into_inner());
        let idle = answers.lines.is_empty();
        let kept = answers.push(format!("{v}\n"));
        drop(answers);
        if idle {
            // The writer sends every answer each time it takes a line, so a full queue wakes it too.
            let _ = self.tx.try_send(WAKE.into());
        }
        kept
    }

    fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, (u16, String)> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        if let Err(e) =
            self.send_line(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
        {
            self.pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            return Err(e);
        }
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        let out = rx.recv_timeout(timeout);
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        match out {
            Ok(Ok(v)) => {
                if method != "initialize" {
                    self.served.store(true, Ordering::SeqCst);
                }
                *self.strikes.lock().unwrap_or_else(|e| e.into_inner()) = 0;
                Ok(v)
            }
            Ok(Err((code, msg))) => Err((if code == -32601 { 501 } else { 502 }, msg)),
            Err(RecvTimeoutError::Timeout) => {
                self.pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                let strikes = {
                    let mut s = self.strikes.lock().unwrap_or_else(|e| e.into_inner());
                    *s += 1;
                    *s
                };
                if strikes >= MAX_STRIKES {
                    self.shutdown();
                }
                Err((
                    504,
                    format!("extension {} did not answer {method} in time", self.id),
                ))
            }
            Err(RecvTimeoutError::Disconnected) => Err((
                502,
                format!("extension {} stopped before answering", self.id),
            )),
        }
    }

    fn notify(&self, method: &str, params: Value) {
        let sent = self.send_line(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
        let mut full = self.full_since.lock().unwrap_or_else(|e| e.into_inner());
        if sent.is_ok() {
            *full = None;
            *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            return;
        }
        // A call in progress has its own time limit, and may keep the extension from reading its events.
        if self.busy() {
            *full = None;
            return;
        }
        let since = *full.get_or_insert_with(Instant::now);
        if since.elapsed() >= call_timeout() && !self.dead.load(Ordering::SeqCst) {
            drop(full);
            crate::dlog::line(
                "warn",
                &format!("extension {} takes no more events; stopping it", self.id),
            );
            self.shutdown();
        }
    }

    fn busy(&self) -> bool {
        !self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

    fn crashed_early(&self) -> bool {
        !self.served.load(Ordering::SeqCst)
            && self
                .crashed_after
                .get()
                .is_some_and(|lived| *lived < STEADY)
    }

    fn fail_pending(&self, why: &str) {
        let drained: Vec<_> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .collect();
        for (_, tx) in drained {
            let _ = tx.send(Err((-32000, why.to_string())));
        }
    }

    fn shutdown(&self) {
        if self.begin_stop() {
            self.finish_stop(Instant::now() + Duration::from_millis(1500));
        }
    }

    fn begin_stop(&self) -> bool {
        if self.dead.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.stdin_open.store(false, Ordering::SeqCst);
        let _ = self.tx.try_send(
            json!({"jsonrpc": "2.0", "method": "shutdown", "params": {}}).to_string() + "\n",
        );
        self.stop.notify_all();
        self.fail_pending("extension stopped");
        true
    }

    fn finish_stop(&self, until: Instant) {
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
                _ => break,
            }
        }
        kill_tree(&mut child);
        remove_pidfile(&self.pidfile, self.pid);
    }

    fn take(&self, what: &'static str, burst: f64, per_sec: f64) -> Result<(), (i64, String)> {
        let mut g = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let b = g.entry(what).or_insert(Bucket {
            tokens: burst,
            at: now,
        });
        b.tokens = (b.tokens + now.duration_since(b.at).as_secs_f64() * per_sec).min(burst);
        b.at = now;
        if b.tokens < 1.0 {
            let wait = ((1.0 - b.tokens) / per_sec).ceil() as u64;
            return Err((
                -32002,
                format!("rate limit: {what} allows {burst} calls in a burst, then one every {:.0}s; retry in {wait}s", 1.0 / per_sec),
            ));
        }
        b.tokens -= 1.0;
        Ok(())
    }

    fn host_call(&self, method: &str, params: &Value) -> Reply {
        match method {
            "host/notify" => {
                if !self.manifest.can("notify") {
                    return Err((-32001, "capability notify was not granted".into()));
                }
                self.take("host/notify", NOTIFY_BURST, NOTIFY_PER_SEC)?;
                let title = params["title"].as_str().unwrap_or("").trim();
                if title.is_empty() || title.len() > 200 {
                    return Err((-32602, "title must be 1-200 characters".into()));
                }
                let body = params["body"].as_str().unwrap_or("");
                if body.len() > 2000 {
                    return Err((-32602, "body is longer than 2000 characters".into()));
                }
                crate::board::publish(
                    "extension.notice",
                    json!({"extension": self.id, "name": self.manifest.name, "title": title, "body": body}),
                );
                Ok(json!({}))
            }
            "host/lines" => {
                if !self.manifest.can(LINES_READ) {
                    return Err((-32001, "capability lines.read was not granted".into()));
                }
                self.take("host/lines", LINES_BURST, LINES_PER_SEC)?;
                let ctx = Ctx::from_env(&crate::procs::System);
                crate::current_lines(&ctx)
                    .map(|l| Value::Array(l.iter().map(|l| l.to_json()).collect()))
                    .map_err(|e| (-32000, e))
            }
            _ => Err((-32601, format!("unknown host method {method}"))),
        }
    }
}

fn reader(p: Arc<Proc>, out: impl Read) {
    let mut r = BufReader::new(out);
    let mut buf = Vec::new();
    let mut why = "extension stopped";
    loop {
        match read_capped(&mut r, &mut buf) {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => {
                crate::dlog::line("warn", &format!("extension {}: {e}; stopping it", p.id));
                break;
            }
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&buf) else {
            continue;
        };
        match (msg["id"].as_u64(), msg["method"].as_str()) {
            (Some(id), None) => {
                let reply = match msg.get("error") {
                    Some(e) if !e.is_null() => Err((
                        e["code"].as_i64().unwrap_or(-32000),
                        e["message"]
                            .as_str()
                            .unwrap_or("extension error")
                            .to_string(),
                    )),
                    _ => Ok(msg["result"].clone()),
                };
                let tx = p
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                if let Some(tx) = tx {
                    let _ = tx.send(reply);
                }
            }
            (id, Some(method)) => {
                let r = p.host_call(method, &msg["params"]);
                if let Some(id) = id {
                    let v = match r {
                        Ok(v) => json!({"jsonrpc": "2.0", "id": id, "result": v}),
                        Err((c, m)) => {
                            json!({"jsonrpc": "2.0", "id": id, "error": {"code": c, "message": m}})
                        }
                    };
                    if !p.answer(&v) {
                        why = "it does not read the answers to its requests";
                        let line = format!("extension {}: {why}; stopping it", p.id);
                        crate::dlog::line("warn", &line);
                        let line = format!("overseer: {why}; stopping it\n");
                        extlog::copy(&p.log, line.as_bytes(), extlog::RETRY, &p.removed);
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    if !p.dead.load(Ordering::SeqCst) {
        let _ = p.crashed_after.set(p.born.elapsed());
    }
    p.dead.store(true, Ordering::SeqCst);
    p.stdin_open.store(false, Ordering::SeqCst);
    let _ = p.tx.try_send(String::new());
    p.stop.notify_all();
    p.fail_pending(why);
    let mut c = p.child.lock().unwrap_or_else(|e| e.into_inner());
    kill_tree(&mut c);
    remove_pidfile(&p.pidfile, p.pid);
}

fn writer(
    open: Arc<AtomicBool>,
    mut stdin: ChildStdin,
    rx: std::sync::mpsc::Receiver<String>,
    answers: Arc<Mutex<Answers>>,
) {
    let mut send = |line: &str| {
        loop {
            let next = answers.lock().unwrap_or_else(|e| e.into_inner()).pop();
            let Some(answer) = next else { break };
            stdin.write_all(answer.as_bytes())?;
        }
        if line != WAKE {
            stdin.write_all(line.as_bytes())?;
        }
        stdin.flush()
    };
    while let Ok(line) = rx.recv() {
        if line.is_empty() || send(&line).is_err() {
            break;
        }
        if !open.load(Ordering::SeqCst) {
            while let Ok(l) = rx.try_recv() {
                if l.is_empty() || send(&l).is_err() {
                    break;
                }
            }
            break;
        }
    }
}

fn tell_over(id: &str, name: &str, why: &str) {
    if slot(id).told.swap(true, Ordering::SeqCst) {
        return;
    }
    crate::dlog::line("warn", why);
    crate::board::publish(
        "extension.notice",
        json!({"extension": id, "name": name, "title": format!("{name} was stopped"), "body": why}),
    );
}

fn reaper(p: Arc<Proc>, base: Duration, state: PathBuf) {
    let mut checked = Instant::now();
    let mut every = data_check();
    let limited = p.manifest.runtime == "wasi";
    let mut g = p.stop_lock.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if p.dead.load(Ordering::SeqCst) {
            return;
        }
        let since = p.last.lock().unwrap_or_else(|e| e.into_inner()).elapsed();
        let idle = if p.manifest.events.is_empty() {
            base
        } else {
            p.cadence
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .idle(base)
        };
        if since >= idle && !p.busy() {
            drop(g);
            p.shutdown();
            return;
        }
        if limited && checked.elapsed() >= every {
            let began = Instant::now();
            if let Err(e) = check_data(&state, &p.manifest) {
                drop(g);
                p.shutdown();
                tell_over(&p.id, &p.manifest.name, &e);
                return;
            }
            checked = Instant::now();
            every = data_check().max(began.elapsed() * 50);
        }
        let wait = if since >= idle { idle } else { idle - since };
        let wait = if limited {
            wait.min(every.saturating_sub(checked.elapsed()))
        } else {
            wait
        };
        g = p
            .stop
            .wait_timeout(g, wait)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

fn call_timeout() -> Duration {
    std::env::var("OVERSEER_EXT_CALL_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(CALL_TIMEOUT)
}

fn data_check() -> Duration {
    std::env::var("OVERSEER_EXT_DATA_CHECK_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(DATA_CHECK)
}

fn idle_for() -> Duration {
    std::env::var("OVERSEER_EXT_IDLE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(IDLE)
}

fn start(
    state: &Path,
    m: &Manifest,
    dir: &Path,
    shared: &Slot,
) -> Result<Arc<Proc>, (u16, String)> {
    check_data(state, m).map_err(|e| (507, e))?;
    let mut cmd = command_for(m, dir, state).map_err(|e| (500, e))?;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_child(cmd).map_err(|e| {
        let what = if m.runtime == "wasi" {
            "wasmtime (needed for wasi extensions) could not be started"
        } else {
            "the extension could not be started"
        };
        (500, format!("{what}: {e}"))
    })?;
    if let Some(e) = child.stderr.take() {
        pump_log(state, &m.id, e);
    }
    let (stdin, stdout) = match (child.stdin.take(), child.stdout.take()) {
        (Some(i), Some(o)) => (i, o),
        _ => {
            let _ = child.kill();
            return Err((500, "extension pipes are unavailable".into()));
        }
    };
    let child_pid = child.id();
    let pidfile = write_pidfile(state, &m.id, child_pid, &m.entry, dir);
    let (tx, rx) = sync_channel(QUEUE);
    let answers = Arc::new(Mutex::new(Answers::default()));
    let p = Arc::new(Proc {
        id: m.id.clone(),
        manifest: m.clone(),
        tx,
        answers: answers.clone(),
        log: log_file(state, &m.id),
        removed: shared
            .removed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
        next: AtomicU64::new(1),
        pending: Mutex::new(HashMap::new()),
        last: Mutex::new(Instant::now()),
        full_since: Mutex::new(None),
        dead: AtomicBool::new(false),
        strikes: Mutex::new(0),
        born: Instant::now(),
        served: AtomicBool::new(false),
        crashed_after: OnceLock::new(),
        child: Mutex::new(child),
        stdin_open: Arc::new(AtomicBool::new(true)),
        stop: Condvar::new(),
        stop_lock: Mutex::new(()),
        buckets: shared.buckets.clone(),
        cadence: shared.cadence.clone(),
        pidfile,
        pid: child_pid,
    });
    let (a, open, c) = (p.clone(), p.stdin_open.clone(), p.clone());
    let spawn = |name: &str, f: Box<dyn FnOnce() + Send>| {
        std::thread::Builder::new()
            .name(format!("ext-{name}-{}", m.id))
            .spawn(f)
            .map_err(|e| (500, e.to_string()))
    };
    spawn("out", Box::new(move || reader(a, stdout)))?;
    spawn("in", Box::new(move || writer(open, stdin, rx, answers)))?;
    let init = p.request(
        "initialize",
        json!({"api": API, "id": m.id, "capabilities": m.capabilities, "dataDir": data_dir(state, &m.id)}),
        INIT_TIMEOUT,
    );
    match init {
        Ok(v)
            if v["api"]
                .as_u64()
                .is_none_or(|a| u32::try_from(a).is_ok_and(|a| a <= API)) => {}
        Ok(v) => {
            p.shutdown();
            return Err((
                502,
                format!(
                    "extension speaks API {}, this Overseer supports {API}",
                    v["api"]
                ),
            ));
        }
        Err(e) => {
            p.shutdown();
            return Err(e);
        }
    }
    let idle = idle_for();
    let state = state.to_path_buf();
    spawn("idle", Box::new(move || reaper(c, idle, state)))?;
    Ok(p)
}

fn with_proc(
    state: &Path,
    id: &str,
    event: bool,
    f: impl FnOnce(&Arc<Proc>) -> Result<Value, (u16, String)>,
) -> Result<Value, (u16, String)> {
    let upgrading = || (503, "daemon is upgrading".to_string());
    if STOPPING.load(Ordering::SeqCst) {
        return Err(upgrading());
    }
    let s = slot(id);
    let p = {
        let mut g = s.proc.lock().unwrap_or_else(|e| e.into_inner());
        let (m, dir) = find_enabled(state, id)?;
        if STOPPING.load(Ordering::SeqCst) {
            return Err(upgrading());
        }
        match g.as_ref().filter(|p| !p.dead.load(Ordering::SeqCst)) {
            Some(p) => p.clone(),
            None => {
                if let Some(old) = g.take() {
                    s.ended(old.crashed_early());
                }
                if let Some(why) = s.waits(event) {
                    let why = format!("extension {id} failed to start ({why}); retrying shortly");
                    return Err((503, why));
                }
                match start(state, &m, &dir, &s) {
                    Ok(p) => {
                        if STOPPING.load(Ordering::SeqCst) {
                            drop(g);
                            p.shutdown();
                            return Err(upgrading());
                        }
                        s.told.store(false, Ordering::SeqCst);
                        *g = Some(p.clone());
                        p
                    }
                    Err(e) if e.0 == 507 => return Err(e),
                    Err(e) => {
                        s.failed(&e.1, true);
                        return Err(e);
                    }
                }
            }
        }
    };
    f(&p)
}

pub fn stop(id: &str) {
    let s = {
        let g = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref().and_then(|m| m.get(id).cloned())
    };
    if let Some(s) = s {
        s.told.store(false, Ordering::SeqCst);
        let p = {
            let mut g = s.proc.lock().unwrap_or_else(|e| e.into_inner());
            s.ended(false);
            g.take()
        };
        if let Some(p) = p {
            p.shutdown();
        }
    }
    stop_worker(id);
}

pub fn stop_all(grace: Duration) {
    let until = Instant::now() + grace;
    STOPPING.store(true, Ordering::SeqCst);
    let workers: Vec<Arc<Worker>> = {
        let mut g = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        g.as_mut()
            .map(|m| m.drain().map(|(_, w)| w).collect())
            .unwrap_or_default()
    };
    for w in workers {
        w.stop.store(true, Ordering::SeqCst);
    }
    let slots: Vec<Arc<Slot>> = {
        let g = SLOTS.lock().unwrap_or_else(|e| e.into_inner());
        g.as_ref()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    };
    let mut pending = slots;
    let mut procs = vec![];
    while !pending.is_empty() {
        pending.retain(|s| match s.proc.try_lock() {
            Ok(mut g) => {
                if let Some(p) = g.take() {
                    if p.begin_stop() {
                        procs.push(p);
                    }
                }
                false
            }
            Err(std::sync::TryLockError::Poisoned(e)) => {
                if let Some(p) = e.into_inner().take() {
                    if p.begin_stop() {
                        procs.push(p);
                    }
                }
                false
            }
            Err(std::sync::TryLockError::WouldBlock) => true,
        });
        if Instant::now() >= until {
            break;
        }
        if !pending.is_empty() {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    for p in &procs {
        p.finish_stop(until);
    }
}

pub fn validate_ui(v: &Value) -> Result<(), String> {
    fn walk(v: &Value, depth: usize, nodes: &mut usize) -> Result<(), String> {
        if depth > MAX_UI_DEPTH {
            return Err(format!(
                "the panel is nested deeper than {MAX_UI_DEPTH} levels"
            ));
        }
        *nodes += 1;
        if *nodes > MAX_UI_NODES {
            return Err(format!("the panel has more than {MAX_UI_NODES} elements"));
        }
        let o = v
            .as_object()
            .ok_or("every panel element must be an object")?;
        let t = o.get("type").and_then(Value::as_str).unwrap_or("");
        if !UI_TYPES.contains(&t) {
            return Err(format!("unknown panel element type {t:?}"));
        }
        for (k, val) in o {
            if let Some(s) = val.as_str() {
                if s.len() > MAX_UI_TEXT {
                    return Err(format!("{k} is longer than {MAX_UI_TEXT} characters"));
                }
            }
        }
        if t == "link" {
            let url = o.get("url").and_then(Value::as_str).unwrap_or("");
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err("a link must use http or https".into());
            }
        }
        if t == "table" {
            let rows = o.get("rows").and_then(Value::as_array);
            let cols = o.get("columns").and_then(Value::as_array);
            let (Some(rows), Some(cols)) = (rows, cols) else {
                return Err("a table needs columns and rows".into());
            };
            if cols.iter().any(|c| !c.is_string())
                || rows.iter().any(|r| {
                    r.as_array()
                        .is_none_or(|r| r.len() > cols.len() || r.iter().any(|c| !c.is_string()))
                })
            {
                return Err("table cells must be strings".into());
            }
            *nodes += rows.len() * cols.len();
            if *nodes > MAX_UI_NODES {
                return Err(format!("the panel has more than {MAX_UI_NODES} elements"));
            }
        }
        if t == "list" {
            let items = o.get("items").and_then(Value::as_array);
            if items.is_none_or(|i| i.iter().any(|c| !c.is_string())) {
                return Err("a list needs an items array of strings".into());
            }
            *nodes += items.map_or(0, Vec::len);
        }
        if let Some(c) = o.get("children") {
            let arr = c.as_array().ok_or("children must be an array")?;
            for child in arr {
                walk(child, depth + 1, nodes)?;
            }
        }
        Ok(())
    }
    walk(v, 0, &mut 0)
}

fn render(
    id: &str,
    panel: &str,
    state: &Path,
    method: &str,
    params: Value,
) -> Result<Value, (u16, String)> {
    let (m, _) = find_enabled(state, id)?;
    if !m.panels.iter().any(|p| p.id == panel) {
        return Err((404, format!("extension {id} has no panel {panel}")));
    }
    let v = with_proc(state, id, false, |p| {
        p.request(method, params, call_timeout())
    })?;
    if v.is_null() && method == "panel/action" {
        return Ok(json!({"ui": null}));
    }
    validate_ui(&v).map_err(|e| (502, format!("extension {id}: {e}")))?;
    Ok(json!({"ui": v}))
}

pub fn tool_list(state: &Path) -> Value {
    let mut out = vec![];
    for (m, _) in enabled_manifests(state) {
        for t in &m.tools {
            out.push(json!({
                "name": qualified(&m.id, &t.name),
                "extension": m.id,
                "description": format!("[{}] {}", m.name, t.description),
                "inputSchema": t.input_schema.clone().unwrap_or_else(|| json!({"type": "object", "properties": {}})),
            }));
        }
    }
    Value::Array(out)
}

fn summary(f: &Found, state: &Path, on: &HashMap<String, Vec<String>>) -> Value {
    match &f.manifest {
        Ok(m) => json!({
            "id": m.id, "name": m.name, "version": m.version, "description": m.description,
            "runtime": m.runtime, "capabilities": m.capabilities,
            "commands": m.commands.iter().map(|c| json!({"id": c.id, "title": c.title})).collect::<Vec<_>>(),
            "panels": m.panels.iter().map(|c| json!({"id": c.id, "title": c.title})).collect::<Vec<_>>(),
            "tools": m.tools.iter().map(|t| json!({"name": t.name, "description": t.description})).collect::<Vec<_>>(),
            "events": m.events,
            "enabled": on.get(&m.id).is_some_and(|g| *g == m.sorted_caps()),
            "needsApproval": on.get(&m.id).is_some_and(|g| *g != m.sorted_caps()),
            "newAccess": on.get(&m.id).map(|g| new_access(g, m)).unwrap_or_default(),
            "running": running(&m.id),
            "log": log_file(state, &m.id).exists(),
        }),
        Err(e) => {
            json!({"id": f.name, "name": f.name, "enabled": false, "running": false, "error": e})
        }
    }
}

pub fn list(state: &Path) -> Value {
    let on = read_enabled(state);
    Value::Array(discover().iter().map(|f| summary(f, state, &on)).collect())
}

fn changed(id: &str) {
    crate::board::publish("extensions.changed", json!({"extension": id}));
}

fn copy_tree(from: &Path, to: &Path, depth: usize) -> Result<(), String> {
    if depth > 16 {
        return Err("the extension folder is nested too deeply".into());
    }
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for e in std::fs::read_dir(from)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let ty = e.file_type().map_err(|e| e.to_string())?;
        let dest = to.join(e.file_name());
        if ty.is_dir() {
            copy_tree(&e.path(), &dest, depth + 1)?;
        } else if ty.is_file() {
            std::fs::copy(e.path(), &dest).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn copy_rel(from: &Path, to: &Path, rel: &str) -> Result<(), String> {
    let real = entry_inside(from, rel)?;
    let dest = to.join(rel);
    if let Some(p) = dest.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    if real.is_dir() {
        copy_tree(&real, &dest, 0)
    } else if real.is_file() {
        std::fs::copy(&real, &dest)
            .map(|_| ())
            .map_err(|e| e.to_string())
    } else {
        Err(format!("{rel} is not a file or a folder"))
    }
}

static INSTALLING: Mutex<()> = Mutex::new(());

/// Held while an extension changes on disk, by one thread of one process: without a daemon the CLI
/// installs by itself, and a daemon may start meanwhile.
type Exclusive = (std::sync::MutexGuard<'static, ()>, Option<std::fs::File>);

fn lock_file(state: &Path) -> Option<std::fs::File> {
    let _ = crate::mkdir_private(state);
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state.join("extensions.lock"))
        .ok()
}

fn exclusive(state: &Path) -> Exclusive {
    let one = INSTALLING.lock().unwrap_or_else(|e| e.into_inner());
    let file = lock_file(state).filter(|f| f.lock().is_ok());
    (one, file)
}

/// `exclusive`, with the extension as the last install that ended left it.
fn exclusive_for(state: &Path, id: &str) -> Result<Exclusive, (u16, String)> {
    let one = exclusive(state);
    settle(state, id).map_err(|e| (500, e))?;
    Ok(one)
}

fn origins(state: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(state.join(ORIGINS))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn set_origin(state: &Path, id: &str, from: Option<&Path>) -> Result<(), String> {
    let mut all = origins(state);
    match from {
        Some(p) => all.insert(id.into(), json!(p.to_string_lossy())),
        None => all.shift_remove(id),
    };
    write_atomic(&state.join(ORIGINS), &Value::Object(all).to_string())
}

fn has_data(state: &Path, id: &str) -> bool {
    std::fs::read_dir(data_dir(state, id)).is_ok_and(|mut d| d.next().is_some())
}

/// What an install would replace: `None` when the id is free.
/// The data stays by default only when the new version comes from where the installed one did.
fn replaced(state: &Path, m: &Manifest, src: &Path) -> Option<Value> {
    let dir = extensions_dir().join(&m.id);
    let data = has_data(state, &m.id);
    if !dir.exists() && !data {
        return None;
    }
    let old = read_manifest(&dir).ok();
    let from = origins(state)
        .get(&m.id)
        .and_then(|p| p.as_str().map(String::from));
    let same = match &from {
        Some(p) => Path::new(p) == src,
        None => old.as_ref().is_some_and(|o| o.name == m.name),
    };
    Some(json!({
        "id": m.id, "name": m.name, "version": m.version, "path": src.to_string_lossy(),
        "installed": old.map(|o| json!({"name": o.name, "version": o.version, "path": from})),
        "data": data, "keepData": same,
    }))
}

pub fn install_route(state: &Path, body: &Value) -> (u16, Value) {
    let Some(p) = body["path"].as_str().filter(|p| !p.is_empty()) else {
        return err(400, "path is required");
    };
    let src = match Path::new(p).canonicalize() {
        Ok(src) => src,
        Err(_) => return err(404, format!("{p} does not exist")),
    };
    let m = match read_manifest(&src) {
        Ok(m) => m,
        Err(e) => return err(400, e),
    };
    let _one = match exclusive_for(state, &m.id) {
        Ok(one) => one,
        Err((code, e)) => return err(code, e),
    };
    // The folder can change while another install has the lock.
    let m = match read_manifest(&src) {
        Ok(now) if now.id == m.id => now,
        Ok(_) => return err(409, format!("{p} changed meanwhile, try again")),
        Err(e) => return err(400, e),
    };
    let tmp = match staged(&extensions_dir(), &src, &m) {
        Ok(tmp) => tmp,
        Err((code, e)) => return err(code, e),
    };
    let id = &m.id;
    let agreed = body["replace"] == true && body["id"].as_str().is_none_or(|shown| shown == id);
    let seen = body["shown"].as_str().filter(|_| agreed);
    let there = replaced(state, &m, &src);
    if let Some(other) = body["id"].as_str().filter(|o| there.is_none() && o != id) {
        let _ = remove_all(&tmp);
        return err(
            409,
            format!("{p} now holds the extension {id}, not {other}; install it again"),
        );
    }
    if let Some(mut old) = there.filter(|_| !agreed || seen.is_some()) {
        let now = shown(&old, &m, &tmp);
        if seen != Some(now.as_str()) {
            let _ = remove_all(&tmp);
            old["shown"] = json!(now);
            let what = if seen.is_some() {
                format!("the extension {id} or its folder changed since it was shown")
            } else if old["installed"].is_null() && old["data"] == true {
                format!("the data of an earlier extension {id} is still there")
            } else {
                format!("an extension with the id {id} is already installed")
            };
            let (code, mut v) = err(
                409,
                format!("{what}; confirm to replace it (`overseer ext install --replace`)"),
            );
            v["replaces"] = old;
            return (code, v);
        }
    }
    res(
        201,
        install(state, &src, &m, &tmp, body["keepData"].as_bool()),
    )
}

/// Copies what an install takes. The caller holds the lock of `exclusive_for`.
fn staged(root: &Path, src: &Path, m: &Manifest) -> Result<PathBuf, (u16, String)> {
    let dest = root.join(&m.id);
    if src == dest.canonicalize().unwrap_or(dest) {
        return Err((409, format!("{} is already installed", m.id)));
    }
    std::fs::create_dir_all(root).map_err(|e| (500, e.to_string()))?;
    let tmp = root.join(format!(".installing-{}", m.id));
    remove_all(&tmp).map_err(|e| (500, e))?;
    let copied = std::fs::create_dir_all(&tmp)
        .map_err(|e| e.to_string())
        .and_then(|_| {
            // Not a copy: its time is the time of the install, see `shown`.
            std::fs::read(src.join(MANIFEST))
                .and_then(|text| std::fs::write(tmp.join(MANIFEST), text))
                .map_err(|e| e.to_string())?;
            files_of(src, m)
                .iter()
                .try_for_each(|f| copy_rel(src, &tmp, f))
        });
    let failed = match copied {
        Err(e) => (500, e),
        Ok(()) if read_manifest(&tmp).as_ref() == Ok(m) => return Ok(tmp),
        Ok(()) => {
            let src = src.display();
            (409, format!("{src} changed meanwhile, try again"))
        }
    };
    let _ = remove_all(&tmp);
    Err(failed)
}

fn files_of(dir: &Path, m: &Manifest) -> Vec<String> {
    let mut all = vec![entry_name(dir, &m.entry, cfg!(windows))];
    all.extend(m.include.iter().cloned());
    all
}

/// Stands for all that a question to replace an extension is about: what it says, the files of the
/// new version and the install it replaces. Not the files of that one: it may write in its folder.
fn shown(question: &Value, new: &Manifest, tmp: &Path) -> String {
    let mut h = Sha256::new();
    h.update(question.to_string());
    digest(&mut h, &tmp.join(MANIFEST), 0);
    for f in files_of(tmp, new) {
        digest(&mut h, &tmp.join(f), 0);
    }
    let old = extensions_dir().join(&new.id).join(MANIFEST);
    digest(&mut h, &old, 0);
    let at = std::fs::metadata(&old).and_then(|m| m.modified()).ok();
    h.update(format!("{at:?}"));
    crate::upgrade::hex(&h.finalize())
}

fn digest(h: &mut Sha256, path: &Path, depth: usize) {
    let name = path.file_name().unwrap_or_default().as_encoded_bytes();
    h.update(name.len().to_be_bytes());
    h.update(name);
    if let Ok(dir) = std::fs::read_dir(path) {
        let mut all: Vec<PathBuf> = dir
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| !t.is_symlink()))
            .map(|e| e.path())
            .collect();
        all.sort();
        h.update(b"d");
        h.update(all.len().to_be_bytes());
        for p in all.iter().filter(|_| depth <= 16) {
            digest(h, p, depth + 1);
        }
        return;
    }
    let mut content = Sha256::new();
    let mut b = vec![0u8; 64 << 10];
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file());
    h.update(format!("{:?}", meta.as_ref().map(|m| m.permissions())));
    let mut file = meta
        .ok_or(())
        .and_then(|_| std::fs::File::open(path).map_err(|_| ()));
    while let Ok(n @ 1..) = file.as_mut().map_or(Ok(0), |f| f.read(&mut b)) {
        content.update(&b[..n]);
    }
    h.update([if file.is_ok() { b'f' } else { b'-' }]);
    h.update(content.finalize());
}

/// Puts what `staged` copied in place. The caller holds the lock of `exclusive_for`.
fn install(
    state: &Path,
    src: &Path,
    m: &Manifest,
    tmp: &Path,
    keep_data: Option<bool>,
) -> Result<Value, (u16, String)> {
    let before = replaced(state, m, src);
    let same = |r: &Value| keep_data.unwrap_or(r["keepData"] == true);
    let keep_log = before.as_ref().is_some_and(same);
    let keep = before.as_ref().is_none_or(same);
    let root = extensions_dir();
    let dest = root.join(&m.id);
    let (old, old_data) = aside(state, &m.id);
    let mut on = read_enabled(state);
    let data = data_dir(state, &m.id);
    let swapped = note_undo(state, &m.id, on.get(&m.id))
        .and_then(|_| match on.remove(&m.id) {
            Some(_) => write_enabled(state, &on),
            None => Ok(()),
        })
        .and_then(|_| {
            stop(&m.id);
            move_over(&dest, &old.join(VERSION))
        })
        .and_then(|_| {
            if keep {
                Ok(())
            } else {
                move_over(&data, &old_data)
            }
        })
        .and_then(|_| std::fs::rename(tmp, &dest).map_err(|e| e.to_string()))
        .and_then(|_| set_origin(state, &m.id, Some(src)))
        // Without this name nothing is undone any more: the install is final.
        .and_then(|_| std::fs::rename(&old, tmp).map_err(|e| e.to_string()));
    if let Err(e) = swapped {
        let undone = undo(state, &m.id);
        let _ = remove_all(tmp);
        if undone.is_ok() {
            if let Ok((before, _)) = find_enabled(state, &m.id) {
                ensure_worker(state, &before);
            }
        }
        changed(&m.id);
        let more = undone.err().map_or(String::new(), |u| format!("; {u}"));
        return Err((500, format!("{} was not replaced: {e}{more}", m.id)));
    }
    let _ = remove_all(tmp);
    if !keep {
        let _ = remove_all(&old_data);
    }
    end_logs(&m.id);
    if !keep_log {
        let _ = std::fs::remove_file(log_file(state, &m.id));
    }
    changed(&m.id);
    let found = discover_in(&root).into_iter().find(|f| f.name == m.id);
    found
        .map(|f| summary(&f, state, &on))
        .ok_or((500, "installed extension vanished".into()))
}

const VERSION: &str = "version";
const UNDO: &str = "undo.json";

/// Where an install keeps the version it replaces, with what is needed to undo it, and its data.
fn aside(state: &Path, id: &str) -> (PathBuf, PathBuf) {
    let name = format!(".replaced-{id}");
    (
        extensions_dir().join(&name),
        state.join("extension-data").join(name),
    )
}

fn move_over(from: &Path, to: &Path) -> Result<(), String> {
    match std::fs::rename(from, to) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {e}", from.display()))
        }
        _ => Ok(()),
    }
}

/// Installed again, it starts with a log of its own.
fn end_logs(id: &str) {
    let old = std::mem::take(&mut *slot(id).removed.lock().unwrap_or_else(|e| e.into_inner()));
    *old.lock().unwrap_or_else(|e| e.into_inner()) = true;
}

/// Folders without write permission (the Go module cache makes some) are opened up first.
fn remove_all(path: &Path) -> Result<(), String> {
    let gone = |r: std::io::Result<()>| match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    if gone(std::fs::remove_dir_all(path)).is_ok() {
        return Ok(());
    }
    open_up(path);
    gone(std::fs::remove_dir_all(path)).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(unix)]
fn open_up(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            open_up(&e.path());
        }
    }
}

#[cfg(not(unix))]
fn open_up(_: &Path) {}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Written before an install moves anything.
fn note_undo(state: &Path, id: &str, enabled: Option<&Vec<String>>) -> Result<(), String> {
    let (old, _) = aside(state, id);
    std::fs::create_dir(&old).map_err(|e| format!("{}: {e}", old.display()))?;
    let note = json!({
        "had": exists(&extensions_dir().join(id)),
        "origin": origins(state).get(id),
        "enabled": enabled,
    });
    write_atomic(&old.join(UNDO), &note.to_string())?;
    let _ = std::fs::File::open(old.join(UNDO)).and_then(|f| f.sync_all());
    crate::sync::sync_dir(&old);
    Ok(())
}

/// Brings back what an install changed. Each step can be repeated, and the note goes last, so an
/// undo that is cut short is done again.
fn undo(state: &Path, id: &str) -> Result<(), String> {
    let (old, old_data) = aside(state, id);
    let version = old.join(VERSION);
    let dest = extensions_dir().join(id);
    let note = match std::fs::read(old.join(UNDO)) {
        Ok(b) => serde_json::from_slice::<Value>(&b).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", old.join(UNDO).display())),
    };
    let note = match note {
        // An earlier Overseer moved the version itself here.
        _ if exists(&old.join(MANIFEST)) && !exists(&dest) => return move_over(&old, &dest),
        _ if exists(&old.join(MANIFEST)) => {
            // Under this name a removal that is cut short is not taken for something to undo.
            let gone = old.with_file_name(format!(".installing-{id}"));
            remove_all(&gone)?;
            move_over(&old, &gone)?;
            return remove_all(&gone);
        }
        Some(n) if n.is_object() => n,
        // The version is moved before the data, so without one there was none.
        // Saved, so that an undo that is cut short goes on the same way.
        _ if exists(&version) || exists(&old_data) => {
            let note = json!({"had": exists(&version)});
            write_atomic(&old.join(UNDO), &note.to_string())?;
            note
        }
        _ => return remove_all(&old),
    };
    if !exists(&version) && note["had"] != true {
        remove_all(&dest)?;
    }
    if exists(&old_data) {
        let data = data_dir(state, id);
        remove_all(&data)?;
        move_over(&old_data, &data)?;
    }
    if exists(&version) {
        remove_all(&dest)?;
        move_over(&version, &dest)?;
    }
    let from = note["origin"].as_str();
    if origins(state).get(id).and_then(Value::as_str) != from {
        set_origin(state, id, from.map(Path::new))?;
    }
    let caps = serde_json::from_value::<Vec<String>>(note["enabled"].clone()).ok();
    let mut on = read_enabled(state);
    if on.get(id) != caps.as_ref() {
        match caps {
            Some(c) => on.insert(id.into(), c),
            None => on.remove(id),
        };
        write_enabled(state, &on)?;
    }
    match std::fs::remove_file(old.join(UNDO)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {e}", old.display()))
        }
        _ => remove_all(&old),
    }
}

/// Ends an install that was cut short: the earlier version comes back, or what is left of it goes.
fn settle(state: &Path, id: &str) -> Result<(), String> {
    let (old, old_data) = aside(state, id);
    if exists(&old) {
        undo(state, id)?;
        if let Ok((m, _)) = find_enabled(state, id) {
            ensure_worker(state, &m);
        }
        changed(id);
    }
    remove_all(&old_data)
}

fn settle_all(state: &Path) {
    let one = INSTALLING.lock().unwrap_or_else(|e| e.into_inner());
    let file = lock_file(state);
    if let Some(Err(std::fs::TryLockError::WouldBlock)) = file.as_ref().map(|f| f.try_lock()) {
        drop(one);
        let state = state.to_path_buf();
        std::thread::spawn(move || {
            let _one = exclusive(&state);
            settle_each(&state);
        });
        return;
    }
    settle_each(state);
}

fn settle_each(state: &Path) {
    let dirs = [
        extensions_dir(),
        state.join("extension-data"),
        state.to_path_buf(),
    ];
    for e in dirs
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
    {
        let name = e.file_name().to_string_lossy().into_owned();
        let done = if let Some(id) = name.strip_prefix(".replaced-").filter(|i| valid_id(i)) {
            settle(state, id)
        } else if name.starts_with(".installing-") {
            remove_all(&e.path())
        } else if name.starts_with("extensions.tmp") || name.starts_with("extension-origins.tmp") {
            std::fs::remove_file(e.path()).map_err(|e| e.to_string())
        } else {
            continue;
        };
        if let Err(e) = done {
            crate::dlog::line("warn", &format!("overseer daemon: extension {name}: {e}"));
        }
    }
}

fn clear_data(state: &Path, id: &str) -> Result<(), String> {
    let _ = std::fs::remove_file(log_file(state, id));
    remove_all(&data_dir(state, id))
}

pub fn uninstall(state: &Path, id: &str) -> Result<Value, (u16, String)> {
    if !valid_id(id) {
        return Err((400, format!("invalid extension id {id}")));
    }
    let _one = exclusive_for(state, id)?;
    let dir = extensions_dir().join(id);
    if !dir.is_dir() {
        return Err((404, format!("no extension {id}")));
    }
    let mut on = read_enabled(state);
    if on.remove(id).is_some() {
        write_enabled(state, &on).map_err(|e| (500, e))?;
    }
    stop(id);
    remove_all(&dir).map_err(|e| (500, e))?;
    end_logs(id);
    if let Err(e) = clear_data(state, id) {
        crate::complain!("overseer: extension {id}: {e}");
    }
    let _ = set_origin(state, id, None);
    changed(id);
    Ok(json!({"id": id, "removed": true}))
}

pub fn set_enabled(
    state: &Path,
    id: &str,
    enable: bool,
    shown: Option<Vec<String>>,
) -> Result<Value, (u16, String)> {
    if !valid_id(id) {
        return Err((400, format!("invalid extension id {id}")));
    }
    let _one = exclusive_for(state, id)?;
    let f = discover()
        .into_iter()
        .find(|f| f.name == id)
        .ok_or_else(|| (404, format!("no extension {id}")))?;
    let mut restart = !enable;
    let mut on = read_enabled(state);
    if enable {
        let m = f
            .manifest
            .as_ref()
            .map_err(|e| (409, format!("extension {id} is invalid: {e}")))?;
        if shown.is_some_and(|mut s| {
            s.sort();
            s != m.sorted_caps()
        }) {
            return Err((
                409,
                format!("the access extension {id} asks for has changed; review it again"),
            ));
        }
        restart = on.insert(id.to_string(), m.sorted_caps()) != Some(m.sorted_caps());
    } else {
        on.remove(id);
    }
    write_enabled(state, &on).map_err(|e| (500, e))?;
    if restart {
        stop(id);
    }
    if enable {
        if let Ok(m) = &f.manifest {
            ensure_worker(state, m);
        }
    }
    changed(id);
    Ok(summary(&f, state, &on))
}

fn tail(path: &Path, n: usize) -> String {
    use std::io::{Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(64 * 1024);
    let mut bytes = Vec::new();
    if f.seek(SeekFrom::Start(from)).is_err() || f.take(64 * 1024).read_to_end(&mut bytes).is_err()
    {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<String> = text
        .lines()
        .skip(usize::from(from > 0))
        .map(|l| l.chars().take(2000).collect())
        .collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn stop_worker(id: &str) {
    let mut g = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(flag) = g.as_mut().and_then(|m| m.remove(id)) {
        flag.stop.store(true, Ordering::SeqCst);
    }
}

fn frame_kind(frame: &str) -> Option<&str> {
    frame.lines().nth(1)?.strip_prefix("event: ")
}

fn frame_data(frame: &str) -> Option<Value> {
    let env: Value = serde_json::from_str(frame.lines().nth(2)?.strip_prefix("data: ")?).ok()?;
    Some(env["data"].clone())
}

/// Ends the worker of an extension that wants no more events, unless it was enabled again since `seen`.
fn retire(id: &str, worker: &Arc<Worker>, seen: u64) -> bool {
    #[cfg(test)]
    tests::before_retiring(id);
    let mut g = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
    if worker.renewed.load(Ordering::SeqCst) != seen {
        return false;
    }
    if let Some(m) = g.as_mut() {
        if m.get(id).is_some_and(|w| Arc::ptr_eq(w, worker)) {
            m.remove(id);
        }
    }
    true
}

fn ensure_worker(state: &Path, m: &Manifest) {
    if m.events.is_empty() {
        return stop_worker(&m.id);
    }
    watch(state, &m.id, Some((m.name.clone(), m.events.clone())));
}

const REREAD: Duration = Duration::from_secs(2);

fn watch(state: &Path, id: &str, known: Known) {
    let worker = {
        let mut g = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
        let map = g.get_or_insert_with(HashMap::new);
        if let Some(w) = map.get(id) {
            w.renewed.fetch_add(1, Ordering::SeqCst);
            if known.is_some() {
                *w.known.lock().unwrap_or_else(|e| e.into_inner()) = known;
            }
            return;
        }
        let w = Arc::new(Worker {
            stop: AtomicBool::new(false),
            known: Mutex::new(known),
            renewed: AtomicU64::new(0),
        });
        map.insert(id.to_string(), w.clone());
        w
    };
    let (rx, _) = crate::board::subscribe(None);
    let (owned, state) = (id.to_string(), state.to_path_buf());
    let spawned = std::thread::Builder::new()
        .name(format!("ext-events-{id}"))
        .spawn(move || {
            let id = owned;
            let mut full_until: Option<Instant> = None;
            let mut gone: Option<Instant> = None;
            let mut read: Option<Instant> = None;
            while let Ok(frame) = rx.recv() {
                if worker.stop.load(Ordering::SeqCst) {
                    return;
                }
                let Some(kind) = frame_kind(&frame) else {
                    continue;
                };
                if kind.starts_with("extension") {
                    continue;
                }
                let seen = worker.renewed.load(Ordering::SeqCst);
                let mut known = worker
                    .known
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if known.is_none() && read.is_none_or(|t| t.elapsed() >= REREAD) {
                    read = Some(Instant::now());
                    let found = find_enabled(&state, &id);
                    let none = match &found {
                        Ok((m, _)) => m.events.is_empty(),
                        Err((code, _)) => *code == 404,
                    };
                    if none {
                        if retire(&id, &worker, seen) {
                            return;
                        }
                        read = None;
                        continue;
                    }
                    if let Ok((m, _)) = found {
                        let mut now = worker.known.lock().unwrap_or_else(|e| e.into_inner());
                        known = Some(now.get_or_insert((m.name, m.events)).clone());
                    }
                }
                let Some((name, patterns)) = &known else {
                    continue;
                };
                if !event_matches(patterns, kind) {
                    continue;
                }
                slot(&id)
                    .cadence
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .note(Instant::now());
                if full_until.is_some_and(|t| Instant::now() < t) && !running(&id) {
                    continue;
                }
                let data = frame_data(&frame).unwrap_or(Value::Null);
                let kind = kind.to_string();
                let began = Instant::now();
                let r = with_proc(&state, &id, true, |p| {
                    p.notify("event", json!({"type": kind, "data": data}));
                    Ok(Value::Null)
                });
                full_until = None;
                // An update swaps the folder in a moment; one that stays away was deleted by hand.
                if matches!(r, Err((404, _))) {
                    if gone.get_or_insert_with(Instant::now).elapsed() >= call_timeout() {
                        if retire(&id, &worker, seen) {
                            return;
                        }
                        gone = None;
                    }
                } else {
                    gone = None;
                }
                if let Err((507, why)) = r {
                    tell_over(&id, name, &why);
                    full_until = Some(Instant::now() + data_check().max(began.elapsed() * 50));
                }
            }
            retire(&id, &worker, worker.renewed.load(Ordering::SeqCst));
        });
    if spawned.is_err() {
        stop_worker(id);
    }
}

static STATE: Mutex<Option<PathBuf>> = Mutex::new(None);
static STOPPING: AtomicBool = AtomicBool::new(false);

pub fn resume_workers() {
    STOPPING.store(false, Ordering::SeqCst);
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(state) = state {
        start_workers(&state);
    }
}

pub fn on_daemon_start(state: &Path) {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(state.to_path_buf());
    reap_orphans(state);
    settle_all(state);
    start_workers(state);
}

fn start_workers(state: &Path) {
    let on = read_enabled(state);
    if on.is_empty() {
        return;
    }
    let warn = |why: &str| crate::dlog::line("warn", &format!("overseer daemon: {why}"));
    for f in discover() {
        let Some(granted) = on.get(&f.name) else {
            continue;
        };
        match f.manifest {
            Ok(m) if *granted == m.sorted_caps() => ensure_worker(state, &m),
            Ok(m) => warn(&not_enabled(state, &m)),
            Err(e) => {
                warn(&format!("extension {} is invalid: {e}", f.name));
                watch(state, &f.name, None);
            }
        }
    }
}

fn run_command(state: &Path, id: &str, cmd: &str, body: &Value) -> Result<Value, (u16, String)> {
    let (m, _) = find_enabled(state, id)?;
    if !m.commands.iter().any(|c| c.id == cmd) {
        return Err((404, format!("extension {id} has no command {cmd}")));
    }
    let v = with_proc(state, id, false, |p| {
        p.request(
            "command/run",
            json!({"id": cmd, "args": body["args"]}),
            call_timeout(),
        )
    })?;
    Ok(json!({"result": v}))
}

pub fn call_tool(state: &Path, id: &str, tool: &str, args: &Value) -> Result<Value, (u16, String)> {
    let (m, _) = find_enabled(state, id)?;
    if !m.tools.iter().any(|t| t.name == tool) {
        return Err((404, format!("extension {id} has no tool {tool}")));
    }
    with_proc(state, id, false, |p| {
        p.request(
            "tool/call",
            json!({"name": tool, "arguments": args}),
            call_timeout() * 4,
        )
    })
}

pub fn routes(ctx: &Ctx, r: &Request, segs: &[&str], body: &Value) -> Option<(u16, Value)> {
    let state = ctx.state_dir.as_path();
    let ext = |id: &str, rest: &[&str]| -> Option<(u16, Value)> {
        Some(match (r.method.as_str(), rest) {
            ("POST", ["enable"]) => res(
                200,
                set_enabled(state, id, true, strings(&body["capabilities"])),
            ),
            ("POST", ["disable"]) => res(200, set_enabled(state, id, false, None)),
            ("DELETE", []) => res(200, uninstall(state, id)),
            ("GET", ["log"]) => {
                if !valid_id(id) {
                    return Some(err(400, format!("invalid extension id {id}")));
                }
                (200, json!({"log": tail(&log_file(state, id), 200)}))
            }
            ("POST", ["commands", c]) => res(200, run_command(state, id, c, body)),
            ("POST", ["panels", p, "render"]) => res(
                200,
                render(
                    id,
                    p,
                    state,
                    "panel/render",
                    json!({"panel": p, "params": body["params"]}),
                ),
            ),
            ("POST", ["panels", p, "action"]) => {
                let Some(action) = body["action"].as_str() else {
                    return Some(err(400, "action is required"));
                };
                res(
                    200,
                    render(
                        id,
                        p,
                        state,
                        "panel/action",
                        json!({"panel": p, "action": action, "value": body["value"], "inputs": body["inputs"]}),
                    ),
                )
            }
            ("POST", ["tools", t]) => res(200, call_tool(state, id, t, &body["arguments"])),
            _ => return None,
        })
    };
    Some(match (r.method.as_str(), segs) {
        ("GET", ["v1", "extensions"]) => (200, list(state)),
        ("GET", ["v1", "extensions", "tools"]) => (200, tool_list(state)),
        ("POST", ["v1", "extensions", "install"]) => install_route(state, body),
        (_, ["v1", "extensions", id, rest @ ..]) if *id != "tools" && *id != "install" => {
            return ext(id, rest)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: Value) -> Manifest {
        let mut v = json!({"id": "hello", "name": "Hello", "version": "0.1.0", "api": 1, "entry": "bin/run"});
        for (k, val) in extra.as_object().cloned().unwrap_or_default() {
            v[k] = val;
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_folder_that_changes_while_it_is_copied_is_not_installed() {
        let d = dir();
        let (src, root) = (d.join("src"), d.join("root"));
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join("bin/run"), "x").unwrap();
        let text =
            r#"{"id": "hello", "name": "Hello", "version": "0.1.0", "api": 1, "entry": "bin/run"}"#;
        std::fs::write(src.join(MANIFEST), text).unwrap();
        let read = read_manifest(&src).unwrap();
        let tmp = staged(&root, &src, &read).unwrap();
        assert!(tmp.join("bin/run").is_file());
        std::fs::write(src.join(MANIFEST), text.replace("0.1.0", "0.2.0")).unwrap();
        let (code, e) = staged(&root, &src, &read).unwrap_err();
        assert!(code == 409 && e.contains("changed meanwhile"), "{code} {e}");
        assert!(!tmp.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_data_limit_counts_every_folder_and_follows_no_link() {
        let d = dir();
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/b/f"), vec![1u8; 1 << 20]).unwrap();
        assert_eq!(over_limit(&d, 2, 100), None);
        assert_eq!(over_limit(&d, u64::MAX, 100), None);
        std::fs::write(d.join("g"), vec![1u8; 1 << 20]).unwrap();
        assert_eq!(over_limit(&d, 1, 100), Some("more than 1 MiB".into()));
        assert_eq!(over_limit(&d, 100, 3), Some("more than 3 files".into()));
        assert_eq!(over_limit(&d.join("missing"), 1, 1), None);
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/", d.join("root")).unwrap();
            assert_eq!(over_limit(&d, 3, 100), None);
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[test]
    fn folders_nested_past_what_can_be_read_are_over_the_data_limit() {
        let d = dir();
        let name = "n".repeat(200);
        for round in 0..6 {
            let top = d.join(format!("t{round}"));
            let leaf = (0..3).fold(top.clone(), |p, _| p.join(&name));
            std::fs::create_dir_all(&leaf).unwrap();
            if round > 0 {
                std::fs::rename(d.join(format!("t{}", round - 1)), leaf.join(&name)).unwrap();
            }
        }
        assert_eq!(
            over_limit(&d, 100, 1000),
            Some("folders that cannot be read".into())
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn only_the_size_limit_is_said_to_be_adjustable() {
        let text = |over: &str| over_message("hello", over, Path::new("/d"));
        assert!(text("more than 1 MiB")
            .contains("/d; delete what it no longer needs there, or raise extensionDataMib"));
        assert!(text("more than 100000 files").ends_with("there"));
    }

    fn dir() -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "ov-ext-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(d.join("bin")).unwrap();
        std::fs::write(d.join("bin/run"), "x").unwrap();
        d
    }

    #[test]
    fn the_idle_time_stretches_to_the_rhythm_of_the_events() {
        let base = Duration::from_secs(10);
        let mut c = Cadence::default();
        assert_eq!(c.idle(base), base);
        let t = Instant::now();
        c.note(t);
        assert_eq!(c.idle(base), base);
        c.note(t + Duration::from_secs(60));
        assert_eq!(c.idle(base), Duration::from_secs(120));
        c.note(t + Duration::from_secs(60 * 60 * 10));
        assert_eq!(c.idle(base), base);
        let mut quick = Cadence::default();
        quick.note(t);
        quick.note(t + Duration::from_secs(1));
        assert_eq!(quick.idle(base), base);
    }

    fn proc_with(tx: SyncSender<String>) -> Proc {
        Proc {
            id: "x".into(),
            manifest: manifest(json!({})),
            tx,
            answers: Arc::default(),
            log: PathBuf::new(),
            removed: Arc::default(),
            next: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            last: Mutex::new(Instant::now()),
            full_since: Mutex::new(None),
            dead: AtomicBool::new(false),
            strikes: Mutex::new(0),
            born: Instant::now(),
            served: AtomicBool::new(false),
            crashed_after: OnceLock::new(),
            child: Mutex::new(Command::new("true").spawn().unwrap()),
            stdin_open: Arc::new(AtomicBool::new(true)),
            stop: Condvar::new(),
            stop_lock: Mutex::new(()),
            buckets: Arc::new(Mutex::new(HashMap::new())),
            cadence: Arc::new(Mutex::new(Cadence::default())),
            pidfile: PathBuf::new(),
            pid: 0,
        }
    }

    #[test]
    fn a_long_call_is_not_cut_short_by_events_that_find_no_room() {
        let (tx, rx) = sync_channel(1);
        let p = proc_with(tx);
        let refused_for_long =
            || *p.full_since.lock().unwrap() = Some(Instant::now() - call_timeout() * 2);
        let event = || p.notify("event", json!({}));
        std::thread::scope(|s| {
            let call = s.spawn(|| p.request("tool/call", json!({}), Duration::from_secs(60)));
            let sent = rx.recv().unwrap();
            assert!(sent.contains("tool/call"), "{sent}");
            event();
            refused_for_long();
            event();
            let stopped = p.dead.load(Ordering::SeqCst);
            for (_, answer) in p.pending.lock().unwrap().drain() {
                answer.send(Ok(json!("done"))).unwrap();
            }
            assert_eq!(call.join().unwrap(), Ok(json!("done")));
            assert!(!stopped);
        });
        event();
        assert!(
            !p.dead.load(Ordering::SeqCst),
            "the time counts from the end of the call"
        );
        refused_for_long();
        event();
        assert!(p.dead.load(Ordering::SeqCst));
    }

    #[test]
    fn answers_are_kept_in_order_up_to_a_limit_and_one_large_answer_always_fits() {
        let mut a = Answers::default();
        assert!(a.push("x".repeat(ANSWERS_MAX + 1)));
        assert!(!a.push("y".into()));
        assert!(a.pop().is_some_and(|l| l.len() == ANSWERS_MAX + 1));
        assert!(a.push("1".into()));
        assert!(a.push("2".repeat(ANSWERS_MAX - 1)));
        assert!(!a.push("3".into()));
        assert_eq!(a.pop().as_deref(), Some("1"));
        assert!(a.push("3".into()));
        assert!(a.pop().is_some_and(|l| l.starts_with('2')));
        assert_eq!(a.pop().as_deref(), Some("3"));
        assert_eq!(a.pop(), None);
        assert_eq!(a.bytes, 0);
    }

    #[test]
    fn a_token_bucket_allows_a_burst_then_refuses_with_a_retry_time() {
        let (tx, _rx) = sync_channel(1);
        let p = proc_with(tx);
        for _ in 0..3 {
            p.take("host/lines", 3.0, 0.001).unwrap();
        }
        let (code, msg) = p.take("host/lines", 3.0, 0.001).unwrap_err();
        assert_eq!(code, -32002);
        assert!(
            msg.contains("rate limit") && msg.contains("retry in"),
            "{msg}"
        );
        p.take("host/notify", 3.0, 0.001).unwrap();
    }

    #[test]
    fn an_entry_without_extension_finds_its_exe_on_windows_only() {
        let d = dir();
        std::fs::write(d.join("tool.exe"), "x").unwrap();
        assert_eq!(entry_name(&d, "tool", true), "tool.exe");
        assert_eq!(entry_name(&d, "tool", false), "tool");
        assert_eq!(entry_name(&d, "tool.exe", true), "tool.exe");
        std::fs::write(d.join("other"), "x").unwrap();
        assert_eq!(entry_name(&d, "other", true), "other");
        assert_eq!(entry_name(&d, "missing", true), "missing");
    }

    #[cfg(unix)]
    #[test]
    fn leftover_extension_processes_are_killed_at_daemon_start() {
        let d = dir();
        let sleeper = d.join("ovx-orphan-sleeper");
        std::fs::write(&sleeper, "#!/bin/sh\nsleep 300\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&sleeper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut c = Command::new("/bin/sh");
        c.arg(&sleeper);
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c.current_dir(&d);
        let mut child = c.spawn().unwrap();
        let mut other = Command::new("sleep").arg("300").spawn().unwrap();
        write_pidfile(&d, "orphan", child.id(), "ovx-orphan-sleeper", &d);
        write_pidfile(&d, "reused", other.id(), "sleep", &d);
        let f = pid_dir(&d).join("reused");
        let t = std::fs::read_to_string(&f).unwrap();
        let mut parts: Vec<&str> = t.split('\t').collect();
        parts[1] = "Thu Jan  1 00:00:00 1970";
        std::fs::write(&f, parts.join("\t")).unwrap();
        reap_orphans(&d);
        assert!(child.wait().is_ok_and(|s| !s.success()));
        assert!(!pid_dir(&d).join("orphan").exists());
        assert!(!f.exists());
        assert!(
            other.try_wait().unwrap().is_none(),
            "a process with another start time must survive"
        );
        let _ = other.kill();
        let _ = other.wait();
    }

    #[test]
    fn a_pid_file_is_removed_only_by_the_process_that_wrote_it() {
        let d = dir();
        let f = write_pidfile(&d, "x", 4242, "bin", &d);
        remove_pidfile(&f, 1);
        assert!(f.exists());
        remove_pidfile(&f, 4242);
        assert!(!f.exists());
    }

    #[test]
    fn a_minimal_manifest_is_valid() {
        let d = dir();
        manifest(json!({})).validate(&d).unwrap();
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn bad_manifests_are_refused_with_a_reason() {
        let d = dir();
        let bad = |extra: Value| manifest(extra).validate(&d).unwrap_err();
        assert!(bad(json!({"id": "Hello"})).contains("id"));
        assert!(bad(json!({"id": "../x"})).contains("id"));
        assert!(bad(json!({"api": 2})).contains("API"));
        assert!(bad(json!({"api": 0})).contains("API"));
        assert!(bad(json!({"runtime": "java"})).contains("runtime"));
        assert!(bad(json!({"runtime": "wasi"})).contains(".wasm"));
        assert!(bad(json!({"capabilities": ["root"]})).contains("unknown capability"));
        assert!(bad(json!({"capabilities": ["net"]})).contains("wasi"));
        assert!(bad(json!({"capabilities": ["notify", "notify"]})).contains("duplicate"));
        assert!(bad(json!({"entry": "../run"})).contains("relative"));
        assert!(bad(json!({"entry": "/bin/sh"})).contains("relative"));
        assert!(bad(json!({"entry": "bin/missing"})).contains("does not exist"));
        assert!(
            bad(json!({"commands": [{"id": "a", "title": "A"}, {"id": "a", "title": "B"}]}))
                .contains("duplicate")
        );
        assert!(bad(json!({"commands": [{"id": "a", "title": ""}]})).contains("title"));
        assert!(bad(json!({"tools": [{"name": "Bad"}]})).contains("tool name"));
        assert!(bad(json!({"tools": [{"name": "t", "inputSchema": 3}]})).contains("inputSchema"));
        assert!(bad(json!({"events": ["Line.*"]})).contains("event pattern"));
        assert!(bad(json!({"name": ""})).contains("name"));
        let long = "a".repeat(40);
        assert!(
            bad(json!({"id": long, "tools": [{"name": "tool_with_a_much_longer_name"}]}))
                .contains("64")
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_symlinked_out_of_the_folder_is_refused() {
        let d = dir();
        std::os::unix::fs::symlink("/bin/sh", d.join("bin/escape")).unwrap();
        let e = manifest(json!({"entry": "bin/escape"}))
            .validate(&d)
            .unwrap_err();
        assert!(e.contains("inside"), "{e}");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn event_patterns_match_exact_names_and_prefixes() {
        let p = vec!["line.*".to_string(), "task.created".to_string()];
        assert!(event_matches(&p, "line.state"));
        assert!(event_matches(&p, "task.created"));
        assert!(!event_matches(&p, "task.updated"));
        assert!(!event_matches(&[], "line.state"));
        assert!(event_matches(&["*".into()], "anything"));
    }

    #[test]
    fn an_event_pattern_asks_for_the_access_its_events_give() {
        let needs = |p: &str| event_caps(p).collect::<Vec<_>>();
        assert_eq!(needs("line.updated"), [LINES_READ]);
        assert_eq!(needs("line.*"), [LINES_READ]);
        assert_eq!(needs("workspace.*"), [EVENTS_READ]);
        assert_eq!(needs("lines"), [EVENTS_READ]);
        for wide in ["*", "l*", "line*"] {
            assert_eq!(needs(wide), [LINES_READ, EVENTS_READ], "{wide}");
        }
    }

    #[test]
    fn a_read_manifest_lists_the_access_of_its_events_once() {
        let d = dir();
        let read = |extra: Value| {
            let mut v = json!({"id": "hello", "name": "Hello", "version": "1", "api": 1, "entry": "bin/run"});
            for (k, val) in extra.as_object().cloned().unwrap() {
                v[k] = val;
            }
            std::fs::write(d.join(MANIFEST), v.to_string()).unwrap();
            read_manifest(&d).unwrap().capabilities
        };
        assert_eq!(read(json!({"capabilities": ["notify"]})), ["notify"]);
        assert_eq!(
            read(json!({"capabilities": ["notify"], "events": ["workspace.*", "task.created"]})),
            ["notify", EVENTS_READ]
        );
        assert_eq!(
            read(json!({"capabilities": [EVENTS_READ], "events": ["*"]})),
            [EVENTS_READ, LINES_READ]
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_refusal_says_what_the_extension_newly_asks_for() {
        let state = std::env::temp_dir().join(format!("ov-ext-why-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let m = manifest(json!({"capabilities": ["notify", EVENTS_READ]}));
        assert_eq!(not_enabled(&state, &m), "extension hello is not enabled");
        let grant = |caps: &[&str]| {
            let caps = caps.iter().map(|c| c.to_string()).collect();
            write_enabled(&state, &HashMap::from([("hello".to_string(), caps)])).unwrap();
        };
        grant(&["notify"]);
        let e = not_enabled(&state, &m);
        assert!(e.contains("now also asks for events.read;"), "{e}");
        assert!(e.contains("overseer ext enable hello"), "{e}");
        let m = manifest(json!({"capabilities": ["notify", EVENTS_READ], "events": ["task.*"]}));
        let e = not_enabled(&state, &m);
        assert!(e.contains("because it receives events (task.*);"), "{e}");
        grant(&["net", "notify", EVENTS_READ]);
        assert!(not_enabled(&state, &m).contains("access it asks for changed"));
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn qualified_tool_names_round_trip() {
        let q = qualified("my-ext", "do_it");
        assert_eq!(q, "ext_my-ext_do_it");
        assert_eq!(split_qualified(&q), Some(("my-ext", "do_it")));
        assert_eq!(split_qualified("list_tasks"), None);
        assert_eq!(split_qualified("ext_Bad_x"), None);
        assert_eq!(split_qualified("ext_a_"), None);
    }

    #[test]
    fn the_ui_tree_is_validated() {
        let ok = json!({"type": "stack", "children": [
            {"type": "heading", "text": "Hi"},
            {"type": "table", "columns": ["a"], "rows": [["1"]]},
            {"type": "list", "items": ["x"]},
            {"type": "link", "label": "go", "url": "https://example.com"},
            {"type": "button", "label": "Go", "action": "go"}]});
        validate_ui(&ok).unwrap();
        assert!(validate_ui(&json!({"type": "script"}))
            .unwrap_err()
            .contains("unknown"));
        assert!(validate_ui(&json!("text")).is_err());
        assert!(
            validate_ui(&json!({"type": "link", "url": "javascript:alert(1)"}))
                .unwrap_err()
                .contains("http")
        );
        assert!(
            validate_ui(&json!({"type": "table", "columns": ["a"], "rows": [["1", "2"]]})).is_err()
        );
        assert!(validate_ui(&json!({"type": "table", "columns": ["a"], "rows": [[1]]})).is_err());
        assert!(validate_ui(&json!({"type": "list", "items": [1]})).is_err());
        assert!(validate_ui(&json!({"type": "stack", "children": "x"})).is_err());
        assert!(
            validate_ui(&json!({"type": "text", "text": "x".repeat(MAX_UI_TEXT + 1)})).is_err()
        );
        let mut deep = json!({"type": "text"});
        for _ in 0..=MAX_UI_DEPTH {
            deep = json!({"type": "stack", "children": [deep]});
        }
        assert!(validate_ui(&deep).unwrap_err().contains("deeper"));
        let wide = json!({"type": "stack", "children": (0..=MAX_UI_NODES).map(|_| json!({"type": "text"})).collect::<Vec<_>>()});
        assert!(validate_ui(&wide).unwrap_err().contains("more than"));
    }

    #[test]
    fn wasi_runs_deny_by_default_with_a_memory_cap() {
        let m = manifest(json!({"runtime": "wasi", "entry": "m.wasm"}));
        let a = wasi_argv(&m, Path::new("/ext/m.wasm"), Path::new("/state/data"));
        assert_eq!(a[0], "run");
        assert!(a.iter().any(|x| x.starts_with("max-memory-size=")));
        assert!(a.contains(&"/state/data::/data".to_string()));
        assert!(!a.contains(&"inherit-network".to_string()));
        assert!(a.last().unwrap().ends_with("m.wasm"));
        let n = manifest(json!({"runtime": "wasi", "entry": "m.wasm", "capabilities": ["net"]}));
        assert!(wasi_argv(&n, Path::new("/ext/m.wasm"), Path::new("/d"))
            .contains(&"inherit-network".to_string()));
    }

    #[test]
    fn frames_expose_their_kind_and_data() {
        let f = "id: 3\nevent: line.state\ndata: {\"id\":\"3\",\"data\":{\"x\":1}}\n\n";
        assert_eq!(frame_kind(f), Some("line.state"));
        assert_eq!(frame_data(f), Some(json!({"x": 1})));
        assert_eq!(frame_kind("garbage"), None);
    }

    #[test]
    fn enabling_needs_the_same_capabilities_as_the_manifest() {
        let state = std::env::temp_dir().join(format!("ov-ext-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let m = manifest(json!({"capabilities": ["notify"]}));
        assert!(!is_enabled(&state, &m));
        let mut on = HashMap::new();
        on.insert("hello".to_string(), m.sorted_caps());
        write_enabled(&state, &on).unwrap();
        assert!(is_enabled(&state, &m));
        let more = manifest(json!({"capabilities": ["notify", "lines.read"]}));
        assert!(!is_enabled(&state, &more));
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn nothing_installed_means_nothing_runs() {
        let state = std::env::temp_dir().join("ov-ext-none");
        assert!(enabled_manifests(&state).is_empty());
        assert_eq!(tool_list(&state), json!([]));
        assert!(!running("ghost"));
    }

    type Hook = (&'static str, Box<dyn FnOnce() + Send>);
    static BEFORE: Mutex<Option<Hook>> = Mutex::new(None);

    pub(super) fn before_retiring(id: &str) {
        let hook = BEFORE.lock().unwrap().take_if(|(of, _)| *of == id);
        if let Some((_, f)) = hook {
            f();
        }
    }

    #[test]
    fn the_worker_loop_keeps_its_events_when_enabled_again_as_it_stops() {
        let id = "loop-race";
        let state = dir();
        let again = state.clone();
        let events = Some(("Race".to_string(), vec!["race.created".to_string()]));
        *BEFORE.lock().unwrap() = Some((id, Box::new(move || watch(&again, id, events))));
        let worker = || {
            let g = WORKERS.lock().unwrap();
            g.as_ref().and_then(|m| m.get(id).cloned())
        };
        let until = |f: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(10);
            while !f() {
                assert!(Instant::now() < end, "timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        watch(&state, id, None);
        let first = worker().unwrap();
        crate::board::publish("race.other", json!({}));
        until(&|| BEFORE.lock().unwrap().is_none());
        until(&|| first.known.lock().unwrap().is_some());
        crate::board::publish("race.created", json!({}));
        until(&|| slot(id).cadence.lock().unwrap().last.is_some());
        assert!(Arc::ptr_eq(&first, &worker().unwrap()));
        stop_worker(id);
    }

    #[test]
    fn a_worker_about_to_stop_goes_on_when_its_extension_is_enabled_again() {
        let id = "retire-race";
        let w = Arc::new(Worker {
            stop: AtomicBool::new(false),
            known: Mutex::new(None),
            renewed: AtomicU64::new(0),
        });
        let held = || {
            let g = WORKERS.lock().unwrap();
            g.as_ref().is_some_and(|m| m.contains_key(id))
        };
        WORKERS
            .lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .insert(id.into(), w.clone());
        let seen = w.renewed.load(Ordering::SeqCst);
        let events = vec!["workspace.created".to_string()];
        watch(&dir(), id, Some(("Race".into(), events.clone())));
        assert!(!retire(id, &w, seen) && held());
        assert_eq!(*w.known.lock().unwrap(), Some(("Race".into(), events)));
        assert!(retire(id, &w, w.renewed.load(Ordering::SeqCst)) && !held());
    }
}
