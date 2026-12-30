use crate::acp_catalog::{self, Entry};
use crate::http::{err, q, Request};
use crate::util::{now_ms, ulid};
use crate::Ctx;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

pub const PROTOCOL_VERSION: u64 = 1;
const KEEP_EVENTS: usize = 4000;
const PAGE: usize = 500;
const MAX_LINE: usize = 16 << 20;
const STDERR_LINES: usize = 200;
const STDERR_LINE: usize = 2048;
const MAX_LIVE: usize = 16;
const KEEP_STOPPED: usize = 64;
const REPLY_CAP: usize = 64 << 10;
const READ_CAP: u64 = 10 << 20;
const WRITE_CAP: usize = 32 << 20;
const TERM_OUTPUT: usize = 1 << 20;
const MAX_TERMS: usize = 16;
const MAX_REQS: usize = 64;
const MAX_PERMS: usize = 32;
const MAX_WAIT_MS: u64 = 60_000;
const LOG_CAP: u64 = 16 << 20;
const AUTH_REQUIRED: i64 = -32000;
const AUTH_WORDS: [&str; 10] = [
    "auth",
    "authentication",
    "authenticated",
    "unauthenticated",
    "unauthorized",
    "login",
    "signin",
    "credential",
    "credentials",
    "forbidden",
];

const AUTH_PAIRS: [(&str, &str); 6] = [
    ("sign", "in"),
    ("signed", "in"),
    ("logged", "in"),
    ("api", "key"),
    ("token", "expired"),
    ("not", "authorized"),
];

fn auth_shaped(code: i64, message: &str, data: &Value) -> bool {
    if code != AUTH_REQUIRED {
        return false;
    }
    let m = message.to_lowercase();
    let words: Vec<&str> = m
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .collect();
    if words.iter().any(|w| {
        AUTH_WORDS.contains(w) || *w == "401" || w.contains("api_key") || w.contains("apikey")
    }) {
        return true;
    }
    if words.windows(2).any(|p| AUTH_PAIRS.contains(&(p[0], p[1]))) {
        return true;
    }
    let d = data.to_string().to_lowercase();
    d.contains("authmethods") || d.contains("auth_required") || d.contains("authrequired")
}

fn is_auth_error(e: &CallError) -> bool {
    matches!(e, CallError::Rpc(c, m, d) if auth_shaped(*c, m, d))
}

const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL: i64 = -32603;

type Rpc = (i64, String);
type ExitStatus = (Option<i32>, Option<String>);
type Res<T> = Result<T, (u16, String)>;

fn init_timeout() -> Duration {
    Duration::from_millis(
        std::env::var("OVERSEER_ACP_INIT_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(300_000),
    )
}

fn load_timeout() -> Duration {
    Duration::from_millis(
        std::env::var("OVERSEER_ACP_LOAD_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(120_000),
    )
}

fn live_cap() -> usize {
    std::env::var("OVERSEER_ACP_MAX_LIVE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(MAX_LIVE)
}

static LIVE: AtomicUsize = AtomicUsize::new(0);

fn acquire_permit() -> bool {
    let cap = live_cap();
    let mut n = LIVE.load(Ordering::SeqCst);
    loop {
        if n >= cap {
            return false;
        }
        match LIVE.compare_exchange(n, n + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(v) => n = v,
        }
    }
}

fn release_permit() {
    let mut n = LIVE.load(Ordering::SeqCst);
    while n > 0 {
        match LIVE.compare_exchange(n, n - 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return,
            Err(v) => n = v,
        }
    }
}

fn cap_error() -> (u16, String) {
    (
        429,
        format!(
            "at most {} ACP agents can run at once; stop one first",
            live_cap()
        ),
    )
}

fn idle_after() -> Duration {
    Duration::from_millis(
        std::env::var("OVERSEER_ACP_IDLE_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(15 * 60_000),
    )
}

#[derive(Debug)]
pub enum CallError {
    Rpc(i64, String, Value),
    Closed,
    Timeout,
    Write(String),
}

impl CallError {
    fn text(&self) -> String {
        match self {
            CallError::Rpc(_, m, _) => m.clone(),
            CallError::Closed => "the agent process exited".into(),
            CallError::Timeout => "the agent did not answer in time".into(),
            CallError::Write(e) => format!("cannot write to the agent: {e}"),
        }
    }
}

pub struct Conn {
    stdin: Mutex<Option<ChildStdin>>,
    reaped: AtomicBool,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Result<Value, CallError>>>>,
    dead: AtomicBool,
    born: std::time::Instant,
    activity: AtomicU64,
    pid: u32,
    guarded: bool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Conn {
    fn write(&self, v: &Value) -> Result<(), CallError> {
        self.write_with(v, None)
    }

    fn write_with(
        &self,
        v: &Value,
        hook: Option<&dyn Fn() -> Option<Value>>,
    ) -> Result<(), CallError> {
        let mut line = serde_json::to_vec(v).map_err(|e| CallError::Write(e.to_string()))?;
        line.push(b'\n');
        let mut g = lock(&self.stdin);
        let Some(w) = g.as_mut() else {
            return Err(CallError::Closed);
        };
        if let Some(extra) = hook.and_then(|h| h()) {
            line.extend(serde_json::to_vec(&extra).map_err(|e| CallError::Write(e.to_string()))?);
            line.push(b'\n');
        }
        w.write_all(&line)
            .and_then(|_| w.flush())
            .map_err(|e| CallError::Write(e.to_string()))
    }

    pub fn call(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
    ) -> Result<Value, CallError> {
        self.call_with(method, params, timeout, None, false)
    }

    fn call_idle(&self, method: &str, params: Value, idle: Duration) -> Result<Value, CallError> {
        self.call_with(method, params, Some(idle), None, true)
    }

    fn touch(&self) {
        self.activity
            .store(self.born.elapsed().as_millis() as u64, Ordering::SeqCst);
    }

    fn call_with(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
        hook: Option<&dyn Fn() -> Option<Value>>,
        inactivity: bool,
    ) -> Result<Value, CallError> {
        if self.dead.load(Ordering::SeqCst) {
            return Err(CallError::Closed);
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        lock(&self.pending).insert(id, tx);
        if self.dead.load(Ordering::SeqCst) {
            lock(&self.pending).remove(&id);
            return Err(CallError::Closed);
        }
        if let Err(e) = self.write_with(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
            hook,
        ) {
            lock(&self.pending).remove(&id);
            return Err(e);
        }
        let started = std::time::Instant::now();
        let got = match timeout {
            Some(t) => loop {
                let last = if inactivity {
                    started.max(
                        self.born + Duration::from_millis(self.activity.load(Ordering::SeqCst)),
                    )
                } else {
                    started
                };
                let now = std::time::Instant::now();
                let deadline = last + t;
                if now >= deadline {
                    break Err(CallError::Timeout);
                }
                match rx.recv_timeout(deadline - now) {
                    Ok(v) => break Ok(v),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break Err(CallError::Closed),
                }
            },
            None => rx.recv().map_err(|_| CallError::Closed),
        };
        if matches!(got, Err(CallError::Timeout)) {
            lock(&self.pending).remove(&id);
        }
        got?
    }

    pub fn notify(&self, method: &str, params: Value) {
        let _ = self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn respond(&self, id: Value, r: Result<Value, Rpc>) {
        let v = match r {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        };
        let _ = self.write(&v);
    }

    fn fail_pending(&self) {
        self.dead.store(true, Ordering::SeqCst);
        lock(&self.pending).clear();
    }

    fn kill(&self) {
        self.dead.store(true, Ordering::SeqCst);
        if !self.reaped.load(Ordering::SeqCst) {
            if self.guarded {
                kill_agent(self.pid);
            } else {
                kill_pid(self.pid);
            }
        }
        lock(&self.stdin).take();
    }
}

const GUARDED: bool = cfg!(any(target_os = "linux", target_os = "macos"));

fn kill_agent(pid: u32) {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    kill_pid(pid);
}

fn kill_pid(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    #[cfg(not(unix))]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn spawn_group(c: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    let _ = c;
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn spawn_term(
    cmd: &str,
    args: &[String],
    cwd: &Path,
    c: Command,
) -> std::io::Result<std::process::Child> {
    if !resolves(cmd, cwd, &c) {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    }
    let mut g = guard_command(cmd, args, &c)?;
    g.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    spawn_tied(g, libc::SIGTERM)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn spawn_term(_: &str, _: &[String], _: &Path, c: Command) -> std::io::Result<std::process::Child> {
    spawn_tied(c, 9)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn resolves(cmd: &str, cwd: &Path, c: &Command) -> bool {
    let is_file = |p: &Path| p.is_file();
    if cmd.contains('/') {
        return is_file(&cwd.join(cmd));
    }
    let path = c
        .get_envs()
        .find(|(k, _)| *k == "PATH")
        .and_then(|(_, v)| v.map(|v| v.to_os_string()))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    std::env::split_paths(&path).any(|d| is_file(&d.join(cmd)))
}

fn spawn_tied(c: Command, sig: i32) -> std::io::Result<std::process::Child> {
    #[cfg(target_os = "linux")]
    {
        crate::extensions::spawn_child_sig(c, sig)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = sig;
        let mut c = c;
        c.spawn()
    }
}

#[cfg(unix)]
static GUARD_CHILD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

#[cfg(unix)]
extern "C" fn guard_kill(sig: libc::c_int) {
    let c = GUARD_CHILD.load(Ordering::SeqCst);
    unsafe {
        if c > 0 {
            libc::killpg(c, libc::SIGKILL);
        }
        if sig > 0 {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, sig);
            libc::signal(sig, libc::SIG_DFL);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
            libc::kill(libc::getpid(), sig);
        }
        libc::_exit(137);
    }
}

#[cfg(target_os = "macos")]
fn watch_parent(parent: libc::pid_t) {
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return;
    }
    let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
    ev.ident = parent as libc::uintptr_t;
    ev.filter = libc::EVFILT_PROC;
    ev.flags = libc::EV_ADD | libc::EV_ONESHOT;
    ev.fflags = libc::NOTE_EXIT;
    let r = unsafe { libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
    if r < 0 || unsafe { libc::getppid() } != parent {
        guard_kill(0);
    }
    let _ = std::thread::Builder::new()
        .name("acp-guard-parent".into())
        .spawn(move || {
            let mut out: libc::kevent = unsafe { std::mem::zeroed() };
            loop {
                let n =
                    unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut out, 1, std::ptr::null()) };
                if n > 0
                    || (n < 0
                        && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR))
                {
                    guard_kill(0);
                }
            }
        });
}

#[cfg(unix)]
fn hold_signals() -> libc::sigset_t {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        let mut old: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            libc::sigaddset(&mut set, sig);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, &mut old);
        old
    }
}

#[cfg(unix)]
fn release_signals(old: &libc::sigset_t) {
    unsafe {
        libc::pthread_sigmask(libc::SIG_SETMASK, old, std::ptr::null_mut());
    }
}

pub fn guard(args: &[String]) -> i32 {
    let Some((program, rest)) = args.split_first() else {
        return 2;
    };
    #[cfg(unix)]
    let parent = unsafe { libc::getppid() };
    #[cfg(unix)]
    unsafe {
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            libc::signal(sig, guard_kill as *const () as libc::sighandler_t);
        }
    }
    #[cfg(unix)]
    let held = hold_signals();
    let mut cmd = Command::new(program);
    cmd.args(rest);
    spawn_group(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot start {program}: {e}");
            return 127;
        }
    };
    #[cfg(unix)]
    {
        GUARD_CHILD.store(child.id() as i32, Ordering::SeqCst);
        #[cfg(target_os = "macos")]
        watch_parent(parent);
        release_signals(&held);
        if unsafe { libc::getppid() } != parent {
            guard_kill(0);
        }
    }
    let status = match child.wait() {
        Ok(s) => s,
        Err(_) => return 1,
    };
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
        if let Some(sig) = status.signal() {
            unsafe {
                libc::signal(sig, libc::SIG_DFL);
                libc::kill(libc::getpid(), sig);
            }
        }
    }
    status.code().unwrap_or(1)
}

fn pids_dir(session_dir: &Path) -> PathBuf {
    session_dir
        .parent()
        .and_then(Path::parent)
        .unwrap_or(session_dir)
        .join("acp-pids")
}

pub fn on_daemon_start(state: &Path) {
    crate::extensions::reap_orphans_in(&state.join("acp-pids"));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn guard_command(program: &str, args: &[String], c: &Command) -> std::io::Result<Command> {
    let mut g = Command::new(crate::actions::self_exe());
    g.arg("acp-guard").arg(program).args(args);
    g.current_dir(c.get_current_dir().unwrap_or(Path::new("/")));
    for (k, v) in c.get_envs() {
        match v {
            Some(v) => g.env(k, v),
            None => g.env_remove(k),
        };
    }
    Ok(g)
}

fn spawn_guarded(
    program: &str,
    args: &[String],
    c: Command,
    stdin: Stdio,
) -> std::io::Result<std::process::Child> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let mut g = guard_command(program, args, &c)?;
        g.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped());
        crate::extensions::spawn_child_sig(g, libc::SIGTERM)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (program, args, stdin);
        let mut c = c;
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            c.process_group(0);
        }
        c.spawn()
    }
}

enum Line {
    Text(String),
    TooLong,
    Eof,
}

fn read_line(r: &mut impl BufRead, max: usize) -> Line {
    let mut buf: Vec<u8> = Vec::new();
    let mut over = false;
    loop {
        let (used, done) = {
            let chunk = match r.fill_buf() {
                Ok([]) => {
                    return if buf.is_empty() && !over {
                        Line::Eof
                    } else if over {
                        Line::TooLong
                    } else {
                        Line::Text(String::from_utf8_lossy(&buf).into_owned())
                    };
                }
                Ok(c) => c,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Line::Eof,
            };
            match chunk.iter().position(|b| *b == b'\n') {
                Some(i) => {
                    if !over {
                        buf.extend_from_slice(&chunk[..i]);
                    }
                    (i + 1, true)
                }
                None => {
                    if !over {
                        buf.extend_from_slice(chunk);
                    }
                    (chunk.len(), false)
                }
            }
        };
        r.consume(used);
        if buf.len() > max {
            over = true;
            buf.clear();
        }
        if done {
            return if over {
                Line::TooLong
            } else {
                Line::Text(String::from_utf8_lossy(&buf).into_owned())
            };
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Proc {
    Starting,
    Ready,
    Stopped,
    Failed,
    Auth,
}

impl Proc {
    fn name(self) -> &'static str {
        match self {
            Proc::Starting => "starting",
            Proc::Ready => "ready",
            Proc::Stopped => "stopped",
            Proc::Failed => "failed",
            Proc::Auth => "auth_required",
        }
    }
}

struct Perm {
    tx: Sender<Value>,
    options: Vec<String>,
}

struct Term {
    pid: u32,
    guarded: bool,
    out: Arc<Mutex<(Vec<u8>, bool)>>,
    exit: Arc<(Mutex<Option<ExitStatus>>, Condvar)>,
}

impl Term {
    fn kill(&self) {
        if lock(&self.exit.0).is_none() {
            if self.guarded {
                kill_agent(self.pid);
            } else {
                kill_pid(self.pid);
            }
        }
    }
}

fn cut(s: &mut String, n: usize) {
    if s.len() > n {
        let mut i = n;
        while !s.is_char_boundary(i) {
            i -= 1;
        }
        s.truncate(i);
    }
}

fn shape(v: &mut Value) -> &mut Value {
    if !v.is_object() {
        *v = json!({});
    }
    v
}

#[derive(Default)]
struct Meta {
    modes: Value,
    models: Value,
    config: Value,
    commands: Value,
    plan: Value,
    title: Option<String>,
    caps: Value,
    agent_info: Value,
    auth_methods: Value,
}

struct Inner {
    proc: Proc,
    permit: bool,
    busy: bool,
    error: Option<String>,
    acp_id: Option<String>,
    events: VecDeque<Value>,
    next_seq: u64,
    perms: HashMap<String, Perm>,
    next_perm: u64,
    terms: HashMap<String, Term>,
    next_term: u64,
    stderr: VecDeque<String>,
    reply: String,
    turn: u64,
    gen: u64,
    stopping: bool,
    replay: bool,
    seed: Option<String>,
    late_auth: bool,
    idle_gen: u64,
    boot: u64,
    abandoned: Option<String>,
    reqs: usize,
    log_lines: usize,
    meta: Meta,
    updated_ms: i64,
    log: Option<std::fs::File>,
}

pub struct Session {
    pub id: String,
    entry: &'static Entry,
    cwd: PathBuf,
    dir: PathBuf,
    created_ms: i64,
    mcp: bool,
    parent: Option<String>,
    read_only: std::sync::atomic::AtomicBool,
    ro_applied: std::sync::atomic::AtomicBool,
    inner: Mutex<Inner>,
    cv: Condvar,
    conn: Mutex<Option<Arc<Conn>>>,
    sent_turn: AtomicU64,
    cancel_turn: AtomicU64,
}

const SEED_CAP: usize = 24 << 10;
const SEED_MSG: usize = 4 << 10;

fn transcript(events: &VecDeque<Value>) -> Option<String> {
    let mut turns: Vec<String> = Vec::new();
    for e in events {
        let (who, text) = match e["t"].as_str() {
            Some("prompt") => (
                "User",
                e["content"]
                    .as_array()
                    .map(|b| {
                        b.iter()
                            .filter_map(|b| b["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default(),
            ),
            Some("turn_end") if e["stopReason"] != "error" => {
                ("Assistant", e["text"].as_str().unwrap_or("").to_string())
            }
            _ => continue,
        };
        let mut text = text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        cut(&mut text, SEED_MSG);
        turns.push(format!("{who}: {text}"));
    }
    let mut kept = Vec::new();
    let mut size = 0;
    for t in turns.iter().rev() {
        size += t.len() + 2;
        if size > SEED_CAP && !kept.is_empty() {
            break;
        }
        kept.push(t.as_str());
    }
    if kept.is_empty() {
        return None;
    }
    kept.reverse();
    Some(format!(
        "[Overseer: the agent restarted and lost this session's context. The earlier conversation, for reference only:]\n\n{}\n\n[End of the earlier conversation. The current message follows.]\n\n",
        kept.join("\n\n")
    ))
}

fn with_context(blocks: &[Value], ctx: &str) -> Vec<Value> {
    let mut out = blocks.to_vec();
    match out.first_mut() {
        Some(b) if b["type"] == "text" => {
            let t = b["text"].as_str().unwrap_or("");
            b["text"] = json!(format!("{ctx}{t}"));
        }
        _ => out.insert(0, json!({"type": "text", "text": ctx.trim_end()})),
    }
    out
}

fn sessions() -> &'static Mutex<HashMap<String, Arc<Session>>> {
    static S: OnceLock<Mutex<HashMap<String, Arc<Session>>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn acp_dir(state: &Path) -> PathBuf {
    state.join("acp")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub fn scoped(root: &Path, p: &str, write: bool) -> Result<PathBuf, String> {
    let path = Path::new(p);
    if !path.is_absolute() {
        return Err("path must be absolute".into());
    }
    let mut norm = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                if !norm.pop() {
                    return Err("path escapes the worktree".into());
                }
            }
            Component::CurDir => {}
            c => norm.push(c.as_os_str()),
        }
    }
    let mut head = norm.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let real = loop {
        match head.canonicalize() {
            Ok(r) => break r,
            Err(_) => match head.file_name().map(|n| n.to_os_string()) {
                Some(_) if std::fs::symlink_metadata(&head).is_ok() => {
                    return Err("path is a dangling symbolic link".into());
                }
                Some(n) => {
                    tail.push(n);
                    head.pop();
                }
                None => return Err("path escapes the worktree".into()),
            },
        }
    };
    let mut full = real;
    full.extend(tail.iter().rev());
    if !full.starts_with(root) {
        return Err("path is outside the session worktree".into());
    }
    if write {
        let rel = full.strip_prefix(root).unwrap_or(&full);
        if rel
            .components()
            .any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case(".git"))
        {
            return Err("writing inside .git is not allowed".into());
        }
    }
    Ok(full)
}

impl Session {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        lock(&self.inner)
    }

    fn push(&self, g: &mut Inner, mut ev: Value) -> u64 {
        let seq = g.next_seq;
        g.next_seq += 1;
        ev["seq"] = json!(seq);
        ev["at"] = json!(now_ms());
        if let Some(f) = g.log.as_mut() {
            let mut line = ev.to_string();
            line.push('\n');
            if f.write_all(line.as_bytes()).is_err() {
                g.log = None;
            }
            g.log_lines += 1;
        }
        g.events.push_back(ev);
        while g.events.len() > KEEP_EVENTS {
            g.events.pop_front();
        }
        if g.log.is_some() && g.log_lines > KEEP_EVENTS * 3 {
            let body: String = g.events.iter().map(|e| format!("{e}\n")).collect();
            let tmp = self.dir.join("events.jsonl.tmp");
            if std::fs::write(&tmp, body).is_ok()
                && std::fs::rename(&tmp, self.dir.join("events.jsonl")).is_ok()
            {
                g.log = open_log(&self.dir);
                g.log_lines = g.events.len();
            }
        }
        g.updated_ms = now_ms();
        self.cv.notify_all();
        seq
    }

    fn emit(&self, ev: Value) {
        let mut g = self.inner();
        self.push(&mut g, ev);
    }

    fn set_proc(&self, g: &mut Inner, p: Proc, error: Option<String>) {
        g.proc = p;
        if p != Proc::Auth {
            g.late_auth = false;
        }
        if matches!(p, Proc::Stopped | Proc::Failed) && g.permit {
            g.permit = false;
            release_permit();
        }
        g.error = error.clone();
        let mut ev = json!({"t": "state", "state": p.name()});
        if let Some(e) = error {
            ev["error"] = json!(e);
        }
        self.push(g, ev);
        if matches!(p, Proc::Stopped | Proc::Failed) {
            let v = self.meta_value(g);
            self.write_meta(&v);
        }
    }

    fn conn(&self) -> Option<Arc<Conn>> {
        lock(&self.conn).clone()
    }

    fn state_name(g: &Inner) -> &'static str {
        if g.busy && g.proc == Proc::Ready {
            "busy"
        } else {
            g.proc.name()
        }
    }

    pub fn json(&self) -> Value {
        let g = self.inner();
        let next = g.next_seq;
        json!({
            "id": self.id,
            "agent": self.entry.id,
            "name": self.entry.name,
            "cwd": self.cwd.to_string_lossy(),
            "parent": self.parent,
            "state": Session::state_name(&g),
            "needsInput": !g.perms.is_empty(),
            "error": g.error,
            "acpSessionId": g.acp_id,
            "title": g.meta.title,
            "capabilities": g.meta.caps,
            "agentInfo": g.meta.agent_info,
            "authMethods": g.meta.auth_methods,
            "modes": g.meta.modes,
            "models": g.meta.models,
            "configOptions": g.meta.config,
            "commands": g.meta.commands,
            "plan": g.meta.plan,
            "turn": g.turn,
            "lastReply": g.reply,
            "next": next,
            "stderr": g.stderr.iter().rev().take(20).rev().cloned().collect::<Vec<_>>(),
            "createdAt": self.created_ms,
            "updatedAt": g.updated_ms,
        })
    }

    fn meta_file(&self) -> PathBuf {
        self.dir.join("meta.json")
    }

    fn save(&self) {
        let g = self.inner();
        self.write_meta(&self.meta_value(&g));
    }

    fn meta_value(&self, g: &Inner) -> Value {
        json!({
            "id": self.id,
            "agent": self.entry.id,
            "cwd": self.cwd.to_string_lossy(),
            "acpSessionId": g.acp_id,
            "title": g.meta.title,
            "loadSession": g.meta.caps["loadSession"].as_bool().unwrap_or(false),
            "resumeSession": !g.meta.caps["sessionCapabilities"]["resume"].is_null(),
            "mcp": self.mcp,
            "mcpOff": !self.mcp,
            "parent": self.parent,
            "readOnly": self.read_only.load(std::sync::atomic::Ordering::SeqCst),
            "modes": g.meta.modes,
            "models": g.meta.models,
            "configOptions": g.meta.config,
            "commands": g.meta.commands,
            "plan": g.meta.plan,
            "seed": g.seed,
            "capabilities": g.meta.caps,
            "agentInfo": g.meta.agent_info,
            "authMethods": g.meta.auth_methods,
            "error": g.error,
            "lastState": if g.proc == Proc::Failed { "failed" } else { "stopped" },
            "createdAt": self.created_ms,
            "updatedAt": g.updated_ms,
        })
    }

    fn write_meta(&self, v: &Value) {
        static N: AtomicU64 = AtomicU64::new(0);
        let tmp = self.dir.join(format!(
            "meta.json.{}.tmp",
            N.fetch_add(1, Ordering::Relaxed)
        ));
        if std::fs::write(&tmp, v.to_string()).is_ok()
            && std::fs::rename(&tmp, self.meta_file()).is_err()
        {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    fn apply_update(&self, g: &mut Inner, u: &Value) {
        match u["sessionUpdate"].as_str() {
            Some("current_mode_update") => {
                if let Some(m) = u["currentModeId"].as_str() {
                    shape(&mut g.meta.modes)["currentModeId"] = json!(m);
                }
            }
            Some("available_commands_update") => {
                g.meta.commands = u["availableCommands"].clone();
            }
            Some("plan") => g.meta.plan = u["entries"].clone(),
            Some("session_info_update") => {
                if let Some(t) = u["title"].as_str() {
                    g.meta.title = Some(t.chars().take(200).collect());
                }
            }
            Some("config_option_update") => {
                if !u["configOptions"].is_null() {
                    g.meta.config = u["configOptions"].clone();
                }
            }
            Some("agent_message_chunk") if g.busy && !g.replay && g.reply.len() < REPLY_CAP => {
                if let Some(t) = u["content"]["text"].as_str() {
                    g.reply.push_str(t);
                    cut(&mut g.reply, REPLY_CAP);
                }
            }
            _ => {}
        }
    }

    fn on_update(&self, params: &Value) {
        let mut g = self.inner();
        if let (Some(mine), Some(theirs)) = (g.acp_id.as_deref(), params["sessionId"].as_str()) {
            if mine != theirs {
                return;
            }
        }
        if g.abandoned.is_some() && g.abandoned.as_deref() == params["sessionId"].as_str() {
            return;
        }
        let u = &params["update"];
        if !u.is_object() {
            return;
        }
        let u = u.clone();
        self.apply_update(&mut g, &u);
        if g.replay {
            return;
        }
        self.push(&mut g, json!({"t": "update", "update": u}));
    }

    fn check_session(&self, p: &Value) -> Result<(), Rpc> {
        let g = self.inner();
        match (g.acp_id.as_deref(), p["sessionId"].as_str()) {
            (Some(a), Some(b)) if a == b => Ok(()),
            (None, _) => Ok(()),
            _ => Err((INVALID_PARAMS, "unknown sessionId".into())),
        }
    }

    fn permission(&self, p: &Value) -> Result<Value, Rpc> {
        self.check_session(p)?;
        let options: Vec<String> = p["options"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|o| o["optionId"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let (tx, rx) = channel();
        {
            let mut g = self.inner();
            if matches!(g.proc, Proc::Stopped | Proc::Failed) || g.perms.len() >= MAX_PERMS {
                return Ok(json!({"outcome": {"outcome": "cancelled"}}));
            }
            g.next_perm += 1;
            let req = format!("p{}", g.next_perm);
            g.perms.insert(req.clone(), Perm { tx, options });
            self.push(
                &mut g,
                json!({"t": "permission", "reqId": req, "toolCall": p["toolCall"], "options": p["options"]}),
            );
        }
        let outcome = rx
            .recv()
            .unwrap_or_else(|_| json!({"outcome": "cancelled"}));
        Ok(json!({"outcome": outcome}))
    }

    pub fn answer(&self, req: &str, option: Option<&str>) -> Res<Value> {
        let mut g = self.inner();
        let Some(perm) = g.perms.get(req) else {
            return Err((404, format!("no pending permission {req}")));
        };
        let outcome = match option {
            Some(o) if perm.options.iter().any(|x| x == o) => {
                json!({"outcome": "selected", "optionId": o})
            }
            Some(o) => return Err((400, format!("option {o} is not offered"))),
            None => json!({"outcome": "cancelled"}),
        };
        let perm = g.perms.remove(req).unwrap();
        let _ = perm.tx.send(outcome.clone());
        self.push(
            &mut g,
            json!({"t": "permission_resolved", "reqId": req, "outcome": outcome}),
        );
        Ok(json!({"ok": true}))
    }

    fn cancel_perms(&self, g: &mut Inner) {
        let ids: Vec<String> = g.perms.keys().cloned().collect();
        for id in ids {
            if let Some(p) = g.perms.remove(&id) {
                let outcome = json!({"outcome": "cancelled"});
                let _ = p.tx.send(outcome.clone());
                self.push(
                    g,
                    json!({"t": "permission_resolved", "reqId": id, "outcome": outcome}),
                );
            }
        }
    }

    fn fs_read(&self, p: &Value) -> Result<Value, Rpc> {
        self.check_session(p)?;
        let path = p["path"]
            .as_str()
            .ok_or((INVALID_PARAMS, "path is required".into()))?;
        let full = scoped(&self.cwd, path, false).map_err(|e| (INVALID_PARAMS, e))?;
        let meta =
            std::fs::metadata(&full).map_err(|e| (INVALID_PARAMS, format!("{path}: {e}")))?;
        if !meta.is_file() {
            return Err((INVALID_PARAMS, format!("{path} is not a file")));
        }
        if meta.len() > READ_CAP {
            return Err((
                INVALID_PARAMS,
                format!("{path} is larger than {} MiB", READ_CAP >> 20),
            ));
        }
        let text = std::fs::read(&full).map_err(|e| (INTERNAL, format!("{path}: {e}")))?;
        let text = String::from_utf8_lossy(&text).into_owned();
        let line = p["line"].as_u64().unwrap_or(1).max(1) as usize;
        let content = if line > 1 || p["limit"].is_u64() {
            let limit = p["limit"]
                .as_u64()
                .map(|l| l as usize)
                .unwrap_or(usize::MAX);
            text.split_inclusive('\n')
                .skip(line - 1)
                .take(limit)
                .collect::<String>()
        } else {
            text
        };
        Ok(json!({"content": content}))
    }

    fn fs_write(&self, p: &Value) -> Result<Value, Rpc> {
        self.check_session(p)?;
        self.refuse_read_only()?;
        let path = p["path"]
            .as_str()
            .ok_or((INVALID_PARAMS, "path is required".into()))?;
        let content = p["content"]
            .as_str()
            .ok_or((INVALID_PARAMS, "content is required".into()))?;
        if content.len() > WRITE_CAP {
            return Err((INVALID_PARAMS, "content is too large".into()));
        }
        let full = scoped(&self.cwd, path, true).map_err(|e| (INVALID_PARAMS, e))?;
        if let Some(dir) = full.parent() {
            std::fs::create_dir_all(dir).map_err(|e| (INTERNAL, format!("{path}: {e}")))?;
        }
        std::fs::write(&full, content).map_err(|e| (INTERNAL, format!("{path}: {e}")))?;
        Ok(Value::Null)
    }

    fn term_create(&self, p: &Value) -> Result<Value, Rpc> {
        self.check_session(p)?;
        self.refuse_read_only()?;
        let cmd = p["command"]
            .as_str()
            .filter(|c| !c.is_empty())
            .ok_or((INVALID_PARAMS, "command is required".into()))?;
        let cwd = match p["cwd"].as_str() {
            Some(c) => scoped(&self.cwd, c, false).map_err(|e| (INVALID_PARAMS, e))?,
            None => self.cwd.clone(),
        };
        let mut c = Command::new(cmd);
        c.current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PATH", crate::shellenv::path());
        let targs: Vec<String> = p["args"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        c.args(&targs);
        if let Some(e) = p["env"].as_array() {
            for kv in e {
                if let (Some(k), Some(v)) = (kv["name"].as_str(), kv["value"].as_str()) {
                    c.env(k, v);
                }
            }
        }
        spawn_group(&mut c);
        let limit = p["outputByteLimit"]
            .as_u64()
            .map(|l| l as usize)
            .unwrap_or(TERM_OUTPUT)
            .min(TERM_OUTPUT);
        {
            let g = self.inner();
            if g.terms.len() >= MAX_TERMS {
                return Err((INTERNAL, "too many terminals".into()));
            }
        }
        let spawned = spawn_term(cmd, &targs, &cwd, c);
        let mut child = spawned.map_err(|e| (INTERNAL, format!("cannot run {cmd}: {e}")))?;
        let pid = child.id();
        let out = Arc::new(Mutex::new((Vec::new(), false)));
        let exit = Arc::new((Mutex::new(None), Condvar::new()));
        let mut readers = Vec::new();
        if let Some(o) = child.stdout.take() {
            readers.push(pump(o, out.clone(), limit));
        }
        if let Some(e) = child.stderr.take() {
            readers.push(pump(e, out.clone(), limit));
        }
        let id = {
            let mut g = self.inner();
            if g.terms.len() >= MAX_TERMS || matches!(g.proc, Proc::Stopped | Proc::Failed) {
                drop(g);
                if GUARDED {
                    kill_agent(pid);
                } else {
                    kill_pid(pid);
                }
                let _ = child.wait();
                return Err((INTERNAL, "too many terminals".into()));
            }
            g.next_term += 1;
            let id = format!("t{}", g.next_term);
            g.terms.insert(
                id.clone(),
                Term {
                    pid,
                    guarded: GUARDED,
                    out,
                    exit: exit.clone(),
                },
            );
            id
        };
        std::thread::spawn(move || {
            let status = child.wait().ok();
            let deadline = std::time::Instant::now() + Duration::from_millis(300);
            for r in readers {
                while !r.is_finished() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let v = match status {
                Some(st) => {
                    #[cfg(unix)]
                    let sig = {
                        use std::os::unix::process::ExitStatusExt;
                        st.signal().map(|s| format!("SIG{s}"))
                    };
                    #[cfg(not(unix))]
                    let sig: Option<String> = None;
                    (st.code(), sig)
                }
                None => (None, None),
            };
            *lock(&exit.0) = Some(v);
            exit.1.notify_all();
        });
        Ok(json!({"terminalId": id}))
    }

    fn term_get<R>(&self, p: &Value, f: impl FnOnce(&Term) -> R) -> Result<R, Rpc> {
        self.check_session(p)?;
        let id = p["terminalId"]
            .as_str()
            .ok_or((INVALID_PARAMS, "terminalId is required".into()))?;
        let g = self.inner();
        g.terms
            .get(id)
            .map(f)
            .ok_or((INVALID_PARAMS, format!("unknown terminal {id}")))
    }

    fn term_output(&self, p: &Value) -> Result<Value, Rpc> {
        self.term_get(p, |t| {
            let (bytes, truncated) = {
                let o = lock(&t.out);
                (o.0.clone(), o.1)
            };
            let mut v = json!({"output": String::from_utf8_lossy(&bytes), "truncated": truncated});
            if let Some((code, sig)) = lock(&t.exit.0).clone() {
                v["exitStatus"] = json!({"exitCode": code, "signal": sig});
            }
            v
        })
    }

    fn term_wait(&self, p: &Value) -> Result<Value, Rpc> {
        let exit = self.term_get(p, |t| t.exit.clone())?;
        let mut g = lock(&exit.0);
        while g.is_none() {
            g = exit.1.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        let (code, sig) = g.clone().unwrap();
        Ok(json!({"exitCode": code, "signal": sig}))
    }

    fn term_kill(&self, p: &Value) -> Result<Value, Rpc> {
        self.term_get(p, |t| t.kill())?;
        Ok(Value::Null)
    }

    fn term_release(&self, p: &Value) -> Result<Value, Rpc> {
        self.check_session(p)?;
        let id = p["terminalId"]
            .as_str()
            .ok_or((INVALID_PARAMS, "terminalId is required".into()))?;
        let t = self.inner().terms.remove(id);
        if let Some(t) = t {
            t.kill();
        }
        Ok(Value::Null)
    }

    fn handle(self: &Arc<Self>, conn: Arc<Conn>, id: Value, method: &str, params: Value) {
        let me = self.clone();
        let method = method.to_string();
        {
            let mut g = self.inner();
            if g.reqs >= MAX_REQS {
                drop(g);
                conn.respond(id, Err((INTERNAL, "too many concurrent requests".into())));
                return;
            }
            g.reqs += 1;
        }
        let spawned = std::thread::Builder::new().name("acp-req".into()).spawn({
            let conn = conn.clone();
            let id = id.clone();
            move || {
                let r = match method.as_str() {
                    "session/request_permission" => me.permission(&params),
                    "fs/read_text_file" => me.fs_read(&params),
                    "fs/write_text_file" => me.fs_write(&params),
                    "terminal/create" => me.term_create(&params),
                    "terminal/output" => me.term_output(&params),
                    "terminal/wait_for_exit" => me.term_wait(&params),
                    "terminal/kill" => me.term_kill(&params),
                    "terminal/release" => me.term_release(&params),
                    m => Err((METHOD_NOT_FOUND, format!("method not found: {m}"))),
                };
                conn.respond(id, r);
                me.inner().reqs -= 1;
            }
        });
        if spawned.is_err() {
            self.inner().reqs -= 1;
            conn.respond(id, Err((INTERNAL, "cannot handle the request".into())));
        }
    }

    fn on_exit(&self, gen: u64, status: String) {
        let mut g = self.inner();
        if g.gen != gen {
            return;
        }
        let was = g.proc;
        let stopping = g.stopping;
        g.stopping = false;
        self.cancel_perms(&mut g);
        let terms: Vec<Term> = g.terms.drain().map(|(_, t)| t).collect();
        for t in &terms {
            t.kill();
        }
        let was_busy = g.busy;
        g.busy = false;
        if was == Proc::Failed {
            return;
        }
        if stopping || was == Proc::Stopped {
            if g.proc != Proc::Stopped {
                self.set_proc(&mut g, Proc::Stopped, None);
            }
            return;
        }
        let tail: Vec<&String> = g.stderr.iter().rev().take(5).collect();
        let tail = tail
            .into_iter()
            .rev()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        let mut msg = format!("the agent exited ({status})");
        if !tail.is_empty() {
            msg.push_str(&format!(": {tail}"));
        }
        let next = if matches!(was, Proc::Starting | Proc::Auth) {
            Proc::Failed
        } else {
            Proc::Stopped
        };
        if was_busy {
            let turn = g.turn;
            self.push(
                &mut g,
                json!({"t": "turn_end", "turn": turn, "stopReason": "error", "error": msg}),
            );
        }
        self.set_proc(&mut g, next, Some(msg));
    }

    fn spawn_agent(self: &Arc<Self>, epoch: u64) -> Result<Arc<Conn>, String> {
        {
            let g = self.inner();
            if g.proc != Proc::Starting || g.boot != epoch {
                return Err(String::new());
            }
        }
        let launch = acp_catalog::resolve(self.entry).ok_or_else(|| {
            format!(
                "{} is not installed: {}",
                self.entry.name,
                acp_catalog::install_hint(self.entry)
            )
        })?;
        let path = crate::shellenv::path();
        let mut c = Command::new(&launch.program);
        c.args(&launch.args)
            .current_dir(&self.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PATH", path);
        for (k, v) in self.entry.env {
            c.env(k, v);
        }
        let mut child = spawn_guarded(&launch.program, &launch.args, c, Stdio::piped())
            .map_err(|e| format!("cannot start {}: {e}", launch.program))?;
        let pid = child.id();
        let pidfile = crate::extensions::write_pidfile_in(
            &pids_dir(&self.dir),
            &self.id,
            pid,
            Path::new(&launch.program)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(&launch.program),
            &self.cwd,
        );
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let stderr = child.stderr.take().ok_or("no stderr")?;
        let conn = Arc::new(Conn {
            stdin: Mutex::new(stdin),
            reaped: AtomicBool::new(false),
            next: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            dead: AtomicBool::new(false),
            born: std::time::Instant::now(),
            activity: AtomicU64::new(0),
            guarded: GUARDED,
            pid,
        });
        let gen = {
            let mut g = self.inner();
            if g.proc != Proc::Starting || g.boot != epoch {
                drop(g);
                kill_agent(pid);
                let _ = child.wait();
                crate::extensions::remove_pidfile(&pidfile, pid);
                return Err(String::new());
            }
            g.gen += 1;
            g.stopping = false;
            *lock(&self.conn) = Some(conn.clone());
            g.gen
        };
        let me = self.clone();
        let cn = conn.clone();
        let err_thread = std::thread::Builder::new()
            .name("acp-err".into())
            .spawn(move || {
                let mut r = BufReader::new(stderr);
                loop {
                    match read_line(&mut r, STDERR_LINE * 4) {
                        Line::Text(t) => {
                            let t: String = t.chars().take(STDERR_LINE).collect();
                            let mut g = me.inner();
                            if g.stderr.len() >= STDERR_LINES {
                                g.stderr.pop_front();
                            }
                            g.stderr.push_back(t);
                        }
                        Line::TooLong => {}
                        Line::Eof => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let me = self.clone();
        let cn_activity = conn.clone();
        let reader = std::thread::Builder::new()
            .name("acp-read".into())
            .spawn(move || {
                let mut r = BufReader::new(stdout);
                let mut bad = 0u32;
                loop {
                    match read_line(&mut r, MAX_LINE) {
                        Line::Eof => break,
                        Line::TooLong => {
                            me.emit(json!({"t": "error", "message": "the agent sent a message larger than 16 MiB; it was dropped"}));
                        }
                        Line::Text(t) => {
                            if t.trim().is_empty() {
                                continue;
                            }
                            match serde_json::from_str::<Value>(&t) {
                                Ok(v) => {
                                    if v.is_object() {
                                        cn_activity.touch();
                                    }
                                    let run = std::panic::AssertUnwindSafe(|| me.dispatch(&cn, v));
                                    if std::panic::catch_unwind(run).is_err() {
                                        me.emit(json!({"t": "error", "message": "an agent message could not be processed"}));
                                    }
                                }
                                Err(_) => {
                                    bad += 1;
                                    if bad <= 5 {
                                        let sample: String = t.chars().take(120).collect();
                                        me.emit(json!({"t": "error", "message": format!("the agent sent a message that is not JSON: {sample}")}));
                                    }
                                }
                            }
                        }
                    }
                }
            })
            .map_err(|e| {
                kill_agent(pid);
                e.to_string()
            })?;
        let me = self.clone();
        let cn = conn.clone();
        let waiter = std::thread::Builder::new()
            .name("acp-wait".into())
            .spawn(move || {
                let status = match child.wait() {
                    Ok(s) => s
                        .code()
                        .map(|c| format!("code {c}"))
                        .unwrap_or_else(|| "killed by a signal".into()),
                    Err(e) => e.to_string(),
                };
                #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                kill_pid(pid);
                crate::extensions::remove_pidfile(&pidfile, pid);
                cn.reaped.store(true, Ordering::SeqCst);
                cn.fail_pending();
                lock(&cn.stdin).take();
                let grace = std::time::Instant::now() + Duration::from_millis(300);
                while !(reader.is_finished() && err_thread.is_finished())
                    && std::time::Instant::now() < grace
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                me.on_exit(gen, status);
            });
        if waiter.is_err() {
            kill_agent(pid);
            return Err("cannot watch the agent process".into());
        }
        Ok(conn)
    }

    fn dispatch(self: &Arc<Self>, conn: &Arc<Conn>, v: Value) {
        let method = v["method"].as_str();
        match (method, v.get("id")) {
            (Some(m), Some(id)) if !id.is_null() => {
                self.handle(conn.clone(), id.clone(), m, v["params"].clone())
            }
            (Some("session/update"), _) => self.on_update(&v["params"]),
            (Some(_), _) => {}
            (None, Some(id)) => {
                let Some(n) = id.as_u64() else { return };
                let tx = lock(&conn.pending).remove(&n);
                if let Some(tx) = tx {
                    let r = if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                        Err(CallError::Rpc(
                            e["code"].as_i64().unwrap_or(INTERNAL),
                            e["message"].as_str().unwrap_or("agent error").to_string(),
                            e["data"].clone(),
                        ))
                    } else {
                        Ok(v["result"].clone())
                    };
                    let _ = tx.send(r);
                }
            }
            _ => {}
        }
    }

    fn init_params(&self) -> Value {
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "clientCapabilities": {
                "fs": {"readTextFile": true, "writeTextFile": true},
                "terminal": true
            },
            "clientInfo": {"name": "overseer", "title": "Overseer", "version": env!("CARGO_PKG_VERSION")}
        })
    }

    fn mcp_servers(&self) -> Value {
        if !self.mcp {
            return json!([]);
        }
        let Ok(exe) = std::env::current_exe() else {
            return json!([]);
        };
        let state = self
            .dir
            .parent()
            .and_then(Path::parent)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        json!([{
            "name": "overseer",
            "command": exe.to_string_lossy(),
            "args": ["mcp"],
            "env": [
                {"name": "OVERSEER_STATE_DIR", "value": state},
                {"name": "OVERSEER_TASK_ID", "value": self.id}
            ]
        }])
    }

    fn new_session(
        &self,
        conn: &Arc<Conn>,
        base: Value,
        t: Option<Duration>,
    ) -> Result<(String, Value), CallError> {
        let plain = base["mcpServers"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
            .then(|| {
                let mut p = base.clone();
                p["mcpServers"] = json!([]);
                p
            });
        let r = match (conn.call("session/new", base, t), plain) {
            (Err(CallError::Rpc(c, _, _)), Some(p)) if c != AUTH_REQUIRED => {
                crate::dlog::line(
                    "warn",
                    &format!(
                        "acp {}: session/new refused the MCP server, retrying without",
                        self.id
                    ),
                );
                conn.call("session/new", p, t)
            }
            (r, _) => r,
        };
        r.map(|v| (v["sessionId"].as_str().unwrap_or_default().to_string(), v))
    }

    fn fail(&self, msg: String) {
        let mut g = self.inner();
        g.busy = false;
        self.set_proc(&mut g, Proc::Failed, Some(msg));
    }

    fn fail_at(&self, epoch: u64, msg: String) {
        let mut g = self.inner();
        if g.boot != epoch || !matches!(g.proc, Proc::Starting | Proc::Auth) {
            return;
        }
        g.busy = false;
        g.gen += 1;
        self.set_proc(&mut g, Proc::Failed, Some(msg));
    }

    fn arm_idle(self: &Arc<Self>) {
        let mine = {
            let mut g = self.inner();
            g.idle_gen += 1;
            g.idle_gen
        };
        let me = self.clone();
        let after = idle_after();
        let _ = std::thread::Builder::new().name("acp-idle".into()).spawn(move || {
            let g = me.inner();
            let (g, r) = me
                .cv
                .wait_timeout_while(g, after, |g| g.idle_gen == mine && g.proc == Proc::Ready)
                .unwrap_or_else(|e| e.into_inner());
            let quiet = r.timed_out() && g.idle_gen == mine && g.proc == Proc::Ready && !g.busy && g.perms.is_empty();
            drop(g);
            if quiet {
                me.emit(json!({"t": "notice", "message": "the agent was stopped after being idle; it restarts on the next prompt"}));
                me.stop();
            }
        });
    }

    fn arm_idle_busy(&self) {
        self.inner().idle_gen += 1;
    }

    fn claim_locked(&self, g: &mut Inner) -> Res<Option<u64>> {
        if !matches!(g.proc, Proc::Stopped | Proc::Failed) {
            return Ok(None);
        }
        if !g.permit {
            if !acquire_permit() {
                return Err(cap_error());
            }
            g.permit = true;
        }
        g.boot += 1;
        self.set_proc(g, Proc::Starting, None);
        Ok(Some(g.boot))
    }

    fn claim(&self) -> Res<Option<u64>> {
        let mut g = self.inner();
        self.claim_locked(&mut g)
    }

    fn run_boot(self: &Arc<Self>, epoch: u64) {
        let conn = match self.spawn_agent(epoch) {
            Ok(c) => c,
            Err(e) if e.is_empty() => return,
            Err(e) => return self.fail_at(epoch, e),
        };
        self.ro_applied.store(false, Ordering::SeqCst);
        let init = conn.call("initialize", self.init_params(), Some(init_timeout()));
        let init = match init {
            Ok(v) => v,
            Err(CallError::Closed | CallError::Write(_)) => return,
            Err(e) => {
                self.fail_at(epoch, format!("initialize failed: {}", e.text()));
                conn.kill();
                return;
            }
        };
        let version = init["protocolVersion"].as_u64().unwrap_or(0);
        if version == 0 || version > PROTOCOL_VERSION {
            self.fail_at(
                epoch,
                format!(
                    "the agent speaks ACP version {version}, Overseer speaks {PROTOCOL_VERSION}"
                ),
            );
            conn.kill();
            return;
        }
        {
            let mut g = self.inner();
            if g.boot != epoch || g.proc != Proc::Starting {
                drop(g);
                conn.kill();
                return;
            }
            g.meta.caps = init["agentCapabilities"].clone();
            g.meta.agent_info = init["agentInfo"].clone();
            g.meta.auth_methods = init["authMethods"].clone();
        }
        self.open(&conn, epoch);
    }

    fn fresh(
        &self,
        conn: &Arc<Conn>,
        base: Value,
        t: Option<Duration>,
        epoch: u64,
    ) -> Result<(String, Value), CallError> {
        {
            let mut g = self.inner();
            if g.boot != epoch {
                return Err(CallError::Closed);
            }
            g.abandoned = g.acp_id.take();
            g.replay = false;
            g.seed = transcript(&g.events);
        }
        self.new_session(conn, base, t)
    }

    fn open(self: &Arc<Self>, conn: &Arc<Conn>, epoch: u64) {
        let existing = {
            let mut g = self.inner();
            if g.boot != epoch {
                return;
            }
            g.replay = false;
            g.acp_id.clone()
        };
        let (caps_load, caps_resume) = {
            let g = self.inner();
            (
                g.meta.caps["loadSession"].as_bool().unwrap_or(false),
                !g.meta.caps["sessionCapabilities"]["resume"].is_null(),
            )
        };
        let base = json!({"cwd": self.cwd.to_string_lossy(), "mcpServers": self.mcp_servers()});
        let t = Some(init_timeout());
        let mut notice = None;
        let res = match existing {
            Some(id) if caps_load || caps_resume => {
                let mut methods = Vec::new();
                if caps_load {
                    methods.push("session/load");
                }
                if caps_resume {
                    methods.push("session/resume");
                }
                let mut last = None;
                let mut reloaded = None;
                for method in methods {
                    let mut p = base.clone();
                    p["sessionId"] = json!(id);
                    {
                        let mut g = self.inner();
                        if g.boot != epoch {
                            return;
                        }
                        g.replay = true;
                    }
                    let plain = p["mcpServers"]
                        .as_array()
                        .is_some_and(|a| !a.is_empty())
                        .then(|| {
                            let mut q = p.clone();
                            q["mcpServers"] = json!([]);
                            q
                        });
                    let mut r = conn.call_idle(method, p, load_timeout());
                    if let (Err(CallError::Rpc(c, m, d)), Some(q)) = (&r, plain) {
                        if !auth_shaped(*c, m, d) {
                            r = conn.call_idle(method, q, load_timeout());
                        }
                    }
                    {
                        let mut g = self.inner();
                        if g.boot == epoch {
                            g.replay = false;
                        }
                    }
                    match r {
                        Ok(v) => {
                            reloaded = Some(Ok((id.clone(), v)));
                            break;
                        }
                        Err(CallError::Rpc(c, m, d)) if !auth_shaped(c, &m, &d) => last = Some(m),
                        Err(CallError::Timeout) => {
                            last = Some(CallError::Timeout.text());
                            break;
                        }
                        Err(e) => {
                            reloaded = Some(Err(e));
                            break;
                        }
                    }
                }
                match reloaded {
                    Some(r) => r,
                    None => {
                        let m = last.unwrap_or_default();
                        notice = Some(format!(
                            "the agent could not reload the session ({m}); started a fresh context with the earlier conversation attached to your next message"
                        ));
                        self.fresh(conn, base, t, epoch)
                    }
                }
            }
            Some(_) => {
                notice = Some(
                    "the agent cannot reload sessions; started a fresh context with the earlier conversation attached to your next message"
                        .into(),
                );
                self.fresh(conn, base, t, epoch)
            }
            None => self.new_session(conn, base, t),
        };
        match res {
            Ok((id, v)) => {
                if id.is_empty() {
                    self.fail_at(epoch, "the agent returned no sessionId".into());
                    conn.kill();
                    return;
                }
                {
                    let mut g = self.inner();
                    if g.boot != epoch || g.proc != Proc::Starting {
                        drop(g);
                        conn.kill();
                        return;
                    }
                    note_owned(&self.dir, &id);
                    g.acp_id = Some(id);
                    g.abandoned = None;
                    if v["modes"].is_object() {
                        g.meta.modes = v["modes"].clone();
                    }
                    if v["models"].is_object() {
                        g.meta.models = v["models"].clone();
                    }
                    if !v["configOptions"].is_null() {
                        g.meta.config = v["configOptions"].clone();
                    }
                    if let Some(n) = notice {
                        self.push(&mut g, json!({"t": "notice", "message": n}));
                    }
                    self.set_proc(&mut g, Proc::Ready, None);
                    drop(g);
                    self.arm_idle();
                }
                self.save();
            }
            Err(CallError::Rpc(c, m, d)) if auth_shaped(c, &m, &d) => {
                let mut g = self.inner();
                if g.boot == epoch && g.proc == Proc::Starting {
                    self.set_proc(&mut g, Proc::Auth, Some(m));
                }
            }
            Err(CallError::Closed | CallError::Write(_)) => {}
            Err(e) => {
                self.fail_at(epoch, format!("cannot open the session: {}", e.text()));
                conn.kill();
            }
        }
    }

    pub fn authenticate(self: &Arc<Self>, method: &str) -> Res<Value> {
        let conn = self
            .conn()
            .ok_or((409, "the agent is not running".to_string()))?;
        let epoch;
        let resume_open;
        {
            let mut g = self.inner();
            if g.proc != Proc::Auth || g.busy {
                return Err((409, "the session does not wait for authentication".into()));
            }
            let known = g
                .meta
                .auth_methods
                .as_array()
                .is_some_and(|a| a.iter().any(|m| m["id"] == method));
            if !known {
                return Err((400, format!("unknown auth method {method}")));
            }
            g.boot += 1;
            epoch = g.boot;
            resume_open = g.late_auth && g.acp_id.is_some();
            self.set_proc(&mut g, Proc::Starting, None);
        }
        let r = conn.call(
            "authenticate",
            json!({"methodId": method}),
            Some(init_timeout()),
        );
        if let Err(e) = r {
            let mut g = self.inner();
            if g.proc == Proc::Starting && g.boot == epoch {
                self.set_proc(&mut g, Proc::Auth, Some(e.text()));
                g.late_auth = resume_open;
            }
            return Err((502, format!("authentication failed: {}", e.text())));
        }
        if resume_open {
            let mut g = self.inner();
            let ours = g.proc == Proc::Starting && g.boot == epoch;
            if ours {
                self.set_proc(&mut g, Proc::Ready, None);
            }
            drop(g);
            if ours {
                self.arm_idle();
            }
            self.save();
            return Ok(self.json());
        }
        self.open(&conn, epoch);
        Ok(self.json())
    }

    fn require_conn(&self) -> Res<Arc<Conn>> {
        let g = self.inner();
        if g.proc != Proc::Ready {
            return Err((409, format!("the session is {}", g.proc.name())));
        }
        drop(g);
        self.conn()
            .ok_or((409, "the agent is not running".to_string()))
    }

    pub fn prompt(self: &Arc<Self>, blocks: Vec<Value>) -> Res<Value> {
        let turn = {
            let mut g = self.inner();
            if g.busy {
                return Err((409, "the agent is already working on a prompt".into()));
            }
            match g.proc {
                Proc::Starting => return Err((409, "the agent is still starting".into())),
                Proc::Auth => return Err((409, "the agent needs authentication".into())),
                _ => {}
            }
            let claimed = self.claim_locked(&mut g)?;
            g.busy = true;
            g.turn += 1;
            g.reply.clear();
            (g.turn, claimed)
        };
        let (turn, claimed) = turn;
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("acp-turn".into())
            .spawn(move || me.run_turn(turn, blocks, claimed));
        if let Err(e) = spawned {
            let mut g = self.inner();
            g.busy = false;
            if claimed.is_some() {
                self.set_proc(&mut g, Proc::Failed, Some(e.to_string()));
            }
            return Err((500, e.to_string()));
        }
        Ok(json!({"turn": turn}))
    }

    fn run_turn(self: &Arc<Self>, turn: u64, blocks: Vec<Value>, claimed: Option<u64>) {
        let late = std::cell::Cell::new(None::<String>);
        let finish = |stop: &str, error: Option<String>| {
            let mut g = self.inner();
            if !g.busy {
                return;
            }
            g.busy = false;
            let mut text = g.reply.clone();
            cut(&mut text, REPLY_CAP);
            let mut ev = json!({"t": "turn_end", "turn": turn, "stopReason": stop, "text": text});
            if let Some(e) = error {
                ev["error"] = json!(e);
            }
            self.push(&mut g, ev);
            let has_methods = g
                .meta
                .auth_methods
                .as_array()
                .is_some_and(|a| !a.is_empty());
            if let (Some(m), true, Proc::Ready) = (late.take(), has_methods, g.proc) {
                self.set_proc(&mut g, Proc::Auth, Some(m));
                g.late_auth = true;
                return;
            }
            drop(g);
            self.arm_idle();
        };
        self.arm_idle_busy();
        if let Some(epoch) = claimed.or_else(|| self.claim().unwrap_or(None)) {
            self.run_boot(epoch);
        }
        {
            let g = self.inner();
            let _ = self
                .cv
                .wait_timeout_while(g, init_timeout() * 2, |g| g.proc == Proc::Starting);
        }
        let conn = match self.require_conn() {
            Ok(c) => c,
            Err((_, e)) => {
                let e = self.inner().error.clone().unwrap_or(e);
                return finish("error", Some(e));
            }
        };
        if self.read_only.load(Ordering::SeqCst) && !self.ro_applied.load(Ordering::SeqCst) {
            let Some(mode) = self.read_only_mode() else {
                return finish(
                    "error",
                    Some("this session is read-only but the agent has no read-only mode".into()),
                );
            };
            if let Err((_, e)) = self.configure(&json!({"modeId": mode})) {
                return finish(
                    "error",
                    Some(format!("cannot make the session read-only: {e}")),
                );
            }
            self.ro_applied.store(true, Ordering::SeqCst);
        }
        let (sid, seed) = {
            let mut g = self.inner();
            (g.acp_id.clone().unwrap_or_default(), g.seed.take())
        };
        self.emit(json!({"t": "prompt", "turn": turn, "content": blocks}));
        let sent = match &seed {
            Some(c) => with_context(&blocks, c),
            None => blocks,
        };
        let hook = || {
            self.sent_turn.store(turn, Ordering::SeqCst);
            (self.cancel_turn.load(Ordering::SeqCst) == turn).then(|| {
                json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": sid}})
            })
        };
        match conn.call_with(
            "session/prompt",
            json!({"sessionId": sid, "prompt": sent}),
            None,
            Some(&hook),
            false,
        ) {
            Ok(v) => {
                let stop = v["stopReason"].as_str().unwrap_or("end_turn").to_string();
                finish(&stop, None)
            }
            Err(e) => {
                if seed.is_some() {
                    self.inner().seed = seed;
                }
                if is_auth_error(&e) {
                    late.set(Some(e.text()));
                }
                finish("error", Some(e.text()));
            }
        }
        self.save();
    }

    pub fn cancel(&self) -> Res<Value> {
        let (busy, turn, id) = {
            let mut g = self.inner();
            self.cancel_perms(&mut g);
            (g.busy, g.turn, g.acp_id.clone())
        };
        if busy {
            self.cancel_turn.store(turn, Ordering::SeqCst);
            if self.sent_turn.load(Ordering::SeqCst) == turn {
                if let (Some(c), Some(id)) = (self.conn(), id) {
                    c.notify("session/cancel", json!({"sessionId": id}));
                }
            }
        }
        Ok(json!({"ok": true, "cancelling": busy}))
    }

    pub fn configure(&self, body: &Value) -> Res<Value> {
        let conn = self.require_conn()?;
        let sid = self.inner().acp_id.clone().unwrap_or_default();
        let (method, params) = if let Some(m) = body["modeId"].as_str() {
            ("session/set_mode", json!({"sessionId": sid, "modeId": m}))
        } else if let Some(m) = body["modelId"].as_str() {
            ("session/set_model", json!({"sessionId": sid, "modelId": m}))
        } else if let (Some(c), Some(v)) = (body["configId"].as_str(), body.get("value")) {
            (
                "session/set_config_option",
                json!({"sessionId": sid, "configId": c, "value": v}),
            )
        } else {
            return Err((400, "send modeId, modelId or configId with value".into()));
        };
        let r = conn
            .call(method, params, Some(Duration::from_secs(30)))
            .map_err(|e| (502, e.text()))?;
        let mut g = self.inner();
        if let Some(m) = body["modeId"].as_str() {
            if g.meta.modes["currentModeId"].as_str() != Some(m) {
                shape(&mut g.meta.modes)["currentModeId"] = json!(m);
                self.push(
                    &mut g,
                    json!({"t": "update", "update": {"sessionUpdate": "current_mode_update", "currentModeId": m}}),
                );
            }
        }
        if let Some(m) = body["modelId"].as_str() {
            shape(&mut g.meta.models)["currentModelId"] = json!(m);
        }
        if let Some(c) = r["configOptions"].as_array() {
            g.meta.config = json!(c);
        }
        drop(g);
        self.save();
        Ok(json!({"ok": true}))
    }

    pub fn stop(&self) {
        let conn;
        {
            let mut g = self.inner();
            conn = self.conn();
            g.stopping = true;
            g.gen += 1;
            self.cancel_perms(&mut g);
            for (_, t) in g.terms.drain() {
                t.kill();
            }
            if g.proc != Proc::Stopped {
                self.set_proc(&mut g, Proc::Stopped, None);
            }
        }
        if let Some(c) = conn {
            c.kill();
        }
        self.save();
    }

    pub fn events(&self, after: u64, wait: Duration) -> Value {
        let after = after.min(u64::MAX / 2);
        let mut g = self.inner();
        if g.next_seq <= after + 1 && !wait.is_zero() {
            let (ng, _) = self
                .cv
                .wait_timeout_while(g, wait, |g| g.next_seq <= after + 1)
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
        let first = g
            .events
            .front()
            .and_then(|e| e["seq"].as_u64())
            .unwrap_or(g.next_seq);
        let gap = after + 1 < first && first > 1 && after != 0 || (after == 0 && first > 1);
        let out: Vec<Value> = g
            .events
            .iter()
            .filter(|e| e["seq"].as_u64().unwrap_or(0) > after)
            .take(PAGE)
            .cloned()
            .collect();
        let next = out
            .last()
            .and_then(|e| e["seq"].as_u64())
            .unwrap_or(after.max(g.next_seq.saturating_sub(1)));
        json!({"events": out, "next": next, "gap": gap && after != 0 && after + 1 < first, "state": Session::state_name(&g), "needsInput": !g.perms.is_empty()})
    }

    pub fn set_read_only(&self, on: bool) {
        let was = self.read_only.swap(on, std::sync::atomic::Ordering::SeqCst);
        if was != on {
            self.save();
        }
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only.load(Ordering::SeqCst)
    }

    fn refuse_read_only(&self) -> Result<(), Rpc> {
        if self.read_only.load(std::sync::atomic::Ordering::SeqCst) {
            return Err((
                INVALID_PARAMS,
                "this session is read-only: its delegating agent may not change anything".into(),
            ));
        }
        Ok(())
    }

    pub fn revive(self: &Arc<Self>) -> Res<()> {
        let Some(epoch) = self.claim()? else {
            return Ok(());
        };
        let me = self.clone();
        std::thread::Builder::new()
            .name("acp-boot".into())
            .spawn(move || me.run_boot(epoch))
            .map(|_| ())
            .map_err(|e| {
                self.fail(e.to_string());
                (500, e.to_string())
            })
    }

    pub fn is_stopped(&self) -> bool {
        matches!(self.inner().proc, Proc::Stopped | Proc::Failed)
    }

    pub fn parent(&self) -> Option<&str> {
        self.parent.as_deref()
    }

    pub fn agent_id(&self) -> &'static str {
        self.entry.id
    }

    pub fn agent_name(&self) -> &'static str {
        self.entry.name
    }

    pub fn cwd_str(&self) -> String {
        self.cwd.to_string_lossy().into_owned()
    }

    pub fn working(&self) -> bool {
        let g = self.inner();
        g.busy || g.proc == Proc::Starting
    }

    pub fn in_read_only_mode(&self) -> bool {
        let g = self.inner();
        let on = |list: &Value, key: &str, now: &Value| {
            now.is_string()
                && list
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|m| m[key] == *now && names_read_only(&m[key], &m["name"]))
        };
        let modes = &g.meta.modes;
        on(&modes["availableModes"], "id", &modes["currentModeId"])
            || g.meta
                .config
                .as_array()
                .into_iter()
                .flatten()
                .filter(|c| c["category"] == "mode" || c["id"] == "mode")
                .any(|c| on(&c["options"], "value", &c["currentValue"]))
    }

    pub fn read_only_mode(&self) -> Option<String> {
        let g = self.inner();
        g.meta.modes["availableModes"]
            .as_array()?
            .iter()
            .find(|m| names_read_only(&m["id"], &m["name"]))
            .and_then(|m| m["id"].as_str().map(String::from))
    }

    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let g = self.inner();
        let (g, r) = self
            .cv
            .wait_timeout_while(g, timeout, |g| g.busy || g.proc == Proc::Starting)
            .unwrap_or_else(|e| e.into_inner());
        drop(g);
        !r.timed_out()
    }
}

fn names_read_only(id: &Value, name: &Value) -> bool {
    let t = format!(
        "{} {}",
        id.as_str().unwrap_or(""),
        name.as_str().unwrap_or("")
    )
    .to_ascii_lowercase();
    ["plan", "read-only", "readonly", "read only"]
        .iter()
        .any(|w| t.contains(w))
}

fn pump(
    mut r: impl Read + Send + 'static,
    out: Arc<Mutex<(Vec<u8>, bool)>>,
    limit: usize,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut o = lock(&out);
                    o.0.extend_from_slice(&buf[..n]);
                    if o.0.len() > limit {
                        let mut drop_n = o.0.len() - limit;
                        while drop_n < o.0.len() && (o.0[drop_n] & 0xC0) == 0x80 {
                            drop_n += 1;
                        }
                        o.0.drain(..drop_n);
                        o.1 = true;
                    }
                }
            }
        }
    })
}

fn new_inner(
    next_seq: u64,
    events: VecDeque<Value>,
    log: Option<std::fs::File>,
    acp_id: Option<String>,
    title: Option<String>,
) -> Inner {
    let next_perm = events
        .iter()
        .filter(|e| e["t"] == "permission")
        .filter_map(|e| e["reqId"].as_str()?.strip_prefix('p')?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    Inner {
        proc: Proc::Stopped,
        permit: false,
        busy: false,
        error: None,
        acp_id,
        events,
        next_seq,
        perms: HashMap::new(),
        next_perm,
        terms: HashMap::new(),
        next_term: 0,
        stderr: VecDeque::new(),
        reply: String::new(),
        turn: 0,
        gen: 0,
        stopping: false,
        replay: false,
        seed: None,
        late_auth: false,
        idle_gen: 0,
        boot: 0,
        abandoned: None,
        reqs: 0,
        log_lines: 0,
        meta: Meta {
            title,
            ..Meta::default()
        },
        updated_ms: now_ms(),
        log,
    }
}

fn open_log(dir: &Path) -> Option<std::fs::File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("events.jsonl"))
        .ok()
}

pub struct Start<'a> {
    pub agent: &'a str,
    pub cwd: &'a str,
    pub mcp: bool,
    pub parent: Option<&'a str>,
}

pub fn start(state: &Path, s: Start) -> Res<Arc<Session>> {
    let _ = STATE.set(state.to_path_buf());
    let entry = acp_catalog::get(s.agent).ok_or((400, format!("unknown ACP agent {}", s.agent)))?;
    let cwd = Path::new(s.cwd);
    if !cwd.is_absolute() {
        return Err((400, "cwd must be an absolute path".into()));
    }
    let cwd = cwd.canonicalize().map_err(|e| (400, format!("cwd: {e}")))?;
    if !cwd.is_dir() {
        return Err((400, "cwd is not a directory".into()));
    }
    if acp_catalog::resolve(entry).is_none() {
        return Err((
            424,
            format!(
                "{} is not installed: {}",
                entry.name,
                acp_catalog::install_hint(entry)
            ),
        ));
    }
    if !acquire_permit() {
        return Err(cap_error());
    }
    let id = ulid(now_ms());
    let dir = acp_dir(state).join(&id);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        release_permit();
        return Err((500, e.to_string()));
    }
    let session = Arc::new(Session {
        id: id.clone(),
        entry,
        cwd,
        dir: dir.clone(),
        created_ms: now_ms(),
        mcp: s.mcp,
        parent: s.parent.map(String::from),
        read_only: Default::default(),
        ro_applied: Default::default(),
        inner: Mutex::new(new_inner(1, VecDeque::new(), open_log(&dir), None, None)),
        cv: Condvar::new(),
        conn: Mutex::new(None),
        sent_turn: AtomicU64::new(0),
        cancel_turn: AtomicU64::new(0),
    });
    {
        let mut g = session.inner();
        g.permit = true;
        g.boot = 1;
        session.set_proc(&mut g, Proc::Starting, None);
    }
    {
        let mut m = lock(sessions());
        evict(&mut m);
        m.insert(id, session.clone());
    }
    session.save();
    let me = session.clone();
    if let Err(e) = std::thread::Builder::new()
        .name("acp-boot".into())
        .spawn(move || me.run_boot(1))
    {
        session.fail(e.to_string());
        return Err((500, e.to_string()));
    }
    Ok(session)
}

fn evict(m: &mut HashMap<String, Arc<Session>>) {
    if m.len() <= KEEP_STOPPED {
        return;
    }
    let mut idle: Vec<(i64, String)> = m
        .iter()
        .filter(|(_, s)| Arc::strong_count(s) == 1)
        .filter_map(|(id, s)| {
            let g = s.inner();
            (matches!(g.proc, Proc::Stopped | Proc::Failed) && !g.busy)
                .then(|| (g.updated_ms, id.clone()))
        })
        .collect();
    idle.sort();
    let drop = m.len() - KEEP_STOPPED;
    for (_, id) in idle.into_iter().take(drop) {
        m.remove(&id);
    }
}

static OWNED: Mutex<Option<HashMap<PathBuf, std::collections::HashSet<String>>>> = Mutex::new(None);

fn note_owned(dir: &Path, agent_session: &str) {
    let Some(root) = dir.parent() else { return };
    if let Some(m) = lock(&OWNED).as_mut() {
        if let Some(set) = m.get_mut(root) {
            set.insert(agent_session.to_string());
        }
    }
}

pub fn owned_agent_sessions(state: &Path) -> std::collections::HashSet<String> {
    let root = acp_dir(state);
    let mut live: std::collections::HashSet<String> = lock(sessions())
        .values()
        .filter_map(|s| s.inner().acp_id.clone())
        .collect();
    let mut g = lock(&OWNED);
    let map = g.get_or_insert_with(HashMap::new);
    if let Some(set) = map.get(&root) {
        live.extend(set.iter().cloned());
        return live;
    }
    let mut set = std::collections::HashSet::new();
    if let Ok(rd) = std::fs::read_dir(&root) {
        for e in rd.flatten() {
            if let Some(id) =
                load_meta(&e.path()).and_then(|m| m["acpSessionId"].as_str().map(str::to_string))
            {
                set.insert(id);
            }
        }
    }
    map.insert(root, set.clone());
    live.extend(set);
    live
}

fn load_meta(dir: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(dir.join("meta.json")).ok()?).ok()
}

fn load_events(dir: &Path) -> (VecDeque<Value>, u64) {
    let path = dir.join("events.jsonl");
    if std::fs::metadata(&path)
        .map(|m| m.len() > LOG_CAP)
        .unwrap_or(false)
    {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let keep = &lines[lines.len().saturating_sub(KEEP_EVENTS)..];
        let _ = std::fs::write(&path, keep.join("\n") + "\n");
    }
    let mut ev = VecDeque::new();
    let mut next = 1;
    if let Ok(f) = std::fs::File::open(&path) {
        for l in BufReader::new(f).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                next = next.max(v["seq"].as_u64().unwrap_or(0) + 1);
                ev.push_back(v);
                if ev.len() > KEEP_EVENTS {
                    ev.pop_front();
                }
            }
        }
    }
    (ev, next)
}

pub fn get(state: &Path, id: &str) -> Res<Arc<Session>> {
    let _ = STATE.set(state.to_path_buf());
    if !valid_id(id) {
        return Err((400, "invalid session id".into()));
    }
    if let Some(s) = lock(sessions()).get(id) {
        return Ok(s.clone());
    }
    let dir = acp_dir(state).join(id);
    let meta = load_meta(&dir).ok_or((404, format!("no ACP session {id}")))?;
    let entry = acp_catalog::get(meta["agent"].as_str().unwrap_or(""))
        .ok_or((410, "the agent is no longer known".to_string()))?;
    let cwd = PathBuf::from(meta["cwd"].as_str().unwrap_or(""));
    let cwd = cwd.canonicalize().unwrap_or(cwd);
    let (events, next) = load_events(&dir);
    let last_turn = events
        .iter()
        .filter_map(|e| e["turn"].as_u64())
        .max()
        .unwrap_or(0);
    let mut inner = new_inner(
        next,
        events,
        open_log(&dir),
        meta["acpSessionId"].as_str().map(String::from),
        meta["title"].as_str().map(String::from),
    );
    inner.turn = last_turn;
    for (key, slot) in [
        ("modes", &mut inner.meta.modes),
        ("models", &mut inner.meta.models),
        ("configOptions", &mut inner.meta.config),
        ("commands", &mut inner.meta.commands),
        ("plan", &mut inner.meta.plan),
        ("agentInfo", &mut inner.meta.agent_info),
        ("authMethods", &mut inner.meta.auth_methods),
    ] {
        if !meta[key].is_null() {
            *slot = meta[key].clone();
        }
    }
    inner.meta.caps = json!({
        "loadSession": meta["loadSession"].as_bool().unwrap_or(false),
        "sessionCapabilities": if meta["resumeSession"].as_bool().unwrap_or(false) { json!({"resume": {}}) } else { json!({}) }
    });
    if meta["capabilities"].is_object() {
        inner.meta.caps = meta["capabilities"].clone();
    }
    for e in &inner.events {
        if e["t"] != "update" {
            continue;
        }
        match e["update"]["sessionUpdate"].as_str() {
            Some("plan") => inner.meta.plan = e["update"]["entries"].clone(),
            Some("session_info_update") => {
                if let Some(t) = e["update"]["title"].as_str() {
                    inner.meta.title = Some(t.chars().take(200).collect());
                }
            }
            _ => {}
        }
    }
    inner.seed = meta["seed"].as_str().map(String::from);
    inner.error = meta["error"].as_str().map(String::from);
    if meta["lastState"] == "failed" {
        inner.proc = Proc::Failed;
    }
    let s = Arc::new(Session {
        id: id.to_string(),
        entry,
        cwd,
        dir,
        created_ms: meta["createdAt"].as_i64().unwrap_or_else(now_ms),
        mcp: !meta["mcpOff"].as_bool().unwrap_or(false),
        parent: meta["parent"].as_str().map(String::from),
        read_only: meta["readOnly"].as_bool().unwrap_or(false).into(),
        ro_applied: Default::default(),
        inner: Mutex::new(inner),
        cv: Condvar::new(),
        conn: Mutex::new(None),
        sent_turn: AtomicU64::new(0),
        cancel_turn: AtomicU64::new(0),
    });
    let mut m = lock(sessions());
    evict(&mut m);
    let fresh = !m.contains_key(id);
    let s = m.entry(id.to_string()).or_insert(s).clone();
    if fresh && !ended_cleanly(&s) {
        s.emit(json!({"t": "state", "state": "stopped"}));
    }
    drop(m);
    Ok(s)
}

fn ended_cleanly(s: &Session) -> bool {
    let g = s.inner();
    match g.events.back() {
        None => true,
        Some(e) => e["t"] == "state" && matches!(e["state"].as_str(), Some("stopped" | "failed")),
    }
}

static STATE: OnceLock<PathBuf> = OnceLock::new();

pub fn live_parent_of(id: &str) -> Option<Option<String>> {
    if let Some(s) = lock(sessions()).get(id) {
        return Some(s.parent.clone());
    }
    if !valid_id(id) {
        return None;
    }
    let meta = load_meta(&acp_dir(STATE.get()?).join(id))?;
    Some(meta["parent"].as_str().map(String::from))
}

pub fn delegated() -> Vec<Arc<Session>> {
    lock(sessions())
        .values()
        .filter(|s| s.parent.is_some())
        .cloned()
        .collect()
}

pub fn list(state: &Path) -> Value {
    let mut out: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for s in lock(sessions()).values() {
        seen.insert(s.id.clone());
        out.push(s.json());
    }
    if let Ok(rd) = std::fs::read_dir(acp_dir(state)) {
        for e in rd.flatten() {
            let id = e.file_name().to_string_lossy().into_owned();
            if seen.contains(&id) {
                continue;
            }
            if let Some(m) = load_meta(&e.path()) {
                out.push(json!({
                    "id": id,
                    "agent": m["agent"],
                    "name": acp_catalog::get(m["agent"].as_str().unwrap_or("")).map(|a| a.name),
                    "cwd": m["cwd"],
                    "parent": m["parent"],
                    "state": if m["lastState"] == "failed" { "failed" } else { "stopped" },
                    "error": m["error"],
                    "title": m["title"],
                    "createdAt": m["createdAt"],
                    "updatedAt": m["updatedAt"],
                }));
            }
        }
    }
    out.sort_by_key(|v| std::cmp::Reverse(v["updatedAt"].as_i64().unwrap_or(0)));
    Value::Array(out)
}

pub fn remove(state: &Path, id: &str) -> Res<Value> {
    if let Ok(s) = get(state, id) {
        s.stop();
    } else if !valid_id(id) || load_meta(&acp_dir(state).join(id)).is_none() {
        return Err((404, format!("no ACP session {id}")));
    }
    let owned = lock(sessions())
        .get(id)
        .and_then(|s| s.inner().acp_id.clone())
        .or_else(|| {
            load_meta(&acp_dir(state).join(id))
                .and_then(|m| m["acpSessionId"].as_str().map(str::to_string))
        });
    lock(sessions()).remove(id);
    let _ = std::fs::remove_dir_all(acp_dir(state).join(id));
    if let (Some(owned), Some(m)) = (owned, lock(&OWNED).as_mut()) {
        if let Some(set) = m.get_mut(&acp_dir(state)) {
            set.remove(&owned);
        }
    }
    Ok(json!({"ok": true}))
}

fn blocks(body: &Value) -> Res<Vec<Value>> {
    if let Some(a) = body["content"].as_array() {
        if a.is_empty() || !a.iter().all(|b| b["type"].is_string()) {
            return Err((
                400,
                "content must be a non-empty list of ACP content blocks".into(),
            ));
        }
        return Ok(a.clone());
    }
    match body["text"].as_str().map(str::trim) {
        Some(t) if !t.is_empty() => Ok(vec![json!({"type": "text", "text": t})]),
        _ => Err((400, "text is required".into())),
    }
}

fn id_param(r: &Request, k: &str) -> Option<u64> {
    q(r, k).and_then(|v| v.parse().ok())
}

pub fn routes(ctx: &Ctx, r: &Request, segs: &[&str], body: &Value) -> Option<(u16, Value)> {
    let state = &ctx.state_dir;
    let out: Res<(u16, Value)> = match (r.method.as_str(), segs) {
        ("GET", ["v1", "acp", "agents"]) => Ok((200, acp_catalog::list_json())),
        ("GET", ["v1", "acp", "sessions"]) => Ok((200, list(state))),
        ("POST", ["v1", "acp", "sessions"]) => {
            let agent = body["agent"].as_str().unwrap_or("");
            let cwd = body["cwd"].as_str().unwrap_or("");
            start(
                state,
                Start {
                    agent,
                    cwd,
                    mcp: body["mcp"].as_bool().unwrap_or(true),
                    parent: None,
                },
            )
            .map(|s| {
                if let Some(t) = body["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    let s2 = s.clone();
                    let t = t.to_string();
                    std::thread::spawn(move || {
                        s2.wait_idle(Duration::from_secs(300));
                        if s2.inner().proc == Proc::Ready {
                            let _ = s2.prompt(vec![json!({"type": "text", "text": t})]);
                        }
                    });
                }
                (201, s.json())
            })
        }
        ("GET", ["v1", "acp", "sessions", id]) => get(state, id).map(|s| (200, s.json())),
        ("DELETE", ["v1", "acp", "sessions", id]) => remove(state, id).map(|v| (200, v)),
        ("GET", ["v1", "acp", "sessions", id, "events"]) => get(state, id).map(|s| {
            let wait = id_param(r, "wait").unwrap_or(0).min(MAX_WAIT_MS);
            (
                200,
                s.events(
                    id_param(r, "after").unwrap_or(0),
                    Duration::from_millis(wait),
                ),
            )
        }),
        ("POST", ["v1", "acp", "sessions", id, "prompt"]) => get(state, id).and_then(|s| {
            let b = blocks(body)?;
            let started = s.prompt(b)?;
            if r.is_true("wait") {
                let wait = id_param(r, "timeout").unwrap_or(600_000).min(3_600_000);
                s.wait_idle(Duration::from_millis(wait));
                let g = s.inner();
                let end = g
                    .events
                    .iter()
                    .rev()
                    .find(|e| e["t"] == "turn_end" && e["turn"] == started["turn"])
                    .cloned();
                return Ok((
                    200,
                    json!({"turn": started["turn"], "end": end, "state": Session::state_name(&g)}),
                ));
            }
            Ok((202, started))
        }),
        ("POST", ["v1", "acp", "sessions", id, "cancel"]) => {
            get(state, id).and_then(|s| s.cancel()).map(|v| (200, v))
        }
        ("POST", ["v1", "acp", "sessions", id, "stop"]) => get(state, id).map(|s| {
            s.stop();
            (200, json!({"ok": true}))
        }),
        ("POST", ["v1", "acp", "sessions", id, "resume"]) => get(state, id).and_then(|s| {
            let Some(epoch) = s.claim()? else {
                let name = s.inner().proc.name();
                return Err((409, format!("the session is {name}")));
            };
            let me = s.clone();
            if let Err(e) = std::thread::Builder::new()
                .name("acp-boot".into())
                .spawn(move || me.run_boot(epoch))
            {
                s.fail(e.to_string());
                return Err((500, e.to_string()));
            }
            Ok((202, s.json()))
        }),
        ("POST", ["v1", "acp", "sessions", id, "config"]) => get(state, id)
            .and_then(|s| s.configure(body))
            .map(|v| (200, v)),
        ("POST", ["v1", "acp", "sessions", id, "authenticate"]) => get(state, id)
            .and_then(|s| {
                let m = body["methodId"]
                    .as_str()
                    .ok_or((400, "methodId is required".to_string()))?;
                s.authenticate(m)
            })
            .map(|v| (200, v)),
        ("POST", ["v1", "acp", "sessions", id, "permissions", req]) => get(state, id)
            .and_then(|s| {
                let opt = if body["cancelled"].as_bool() == Some(true) {
                    None
                } else {
                    Some(
                        body["optionId"]
                            .as_str()
                            .ok_or((400, "optionId or cancelled is required".to_string()))?,
                    )
                };
                s.answer(req, opt)
            })
            .map(|v| (200, v)),
        _ => return None,
    };
    Some(out.unwrap_or_else(|(c, e)| err(c, e)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_auth_shaped_32000_errors_count_as_auth_required() {
        use super::auth_shaped;
        let n = Value::Null;
        assert!(auth_shaped(-32000, "Authentication required", &n));
        assert!(auth_shaped(-32000, "Please run `tool login`", &n));
        assert!(auth_shaped(-32000, "denied", &json!({"authMethods": []})));
        assert!(!auth_shaped(-32000, "Server overloaded, retry later", &n));
        assert!(!auth_shaped(-32603, "Authentication required", &n));
        assert!(!auth_shaped(-32000, "", &n));
        assert!(auth_shaped(-32000, "You are not signed in", &n));
        assert!(auth_shaped(-32000, "GEMINI_API_KEY is not set", &n));
        assert!(auth_shaped(-32000, "Access token expired", &n));
        assert!(!auth_shaped(
            -32000,
            "the author wrote a dialog in the catalog",
            &n
        ));
        assert!(!auth_shaped(-32000, "cannot write log in /tmp/x", &n));
    }

    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sb-acp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    #[test]
    fn scoped_allows_inside_and_new_files() {
        let d = tmp("scope");
        std::fs::write(d.join("a.txt"), "x").unwrap();
        assert_eq!(
            scoped(&d, d.join("a.txt").to_str().unwrap(), false).unwrap(),
            d.join("a.txt")
        );
        assert_eq!(
            scoped(&d, d.join("new/deep/f.txt").to_str().unwrap(), true).unwrap(),
            d.join("new/deep/f.txt")
        );
    }

    #[test]
    fn scoped_rejects_relative_escape_and_dotdot() {
        let d = tmp("scope2");
        assert!(scoped(&d, "a.txt", false).is_err());
        let up = format!("{}/../outside", d.display());
        assert!(scoped(&d, &up, false).is_err());
        assert!(scoped(&d, "/etc/passwd", false).is_err());
        assert!(scoped(&d, "/../../etc/passwd", false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn scoped_rejects_symlink_escape() {
        let d = tmp("scope3");
        let out = tmp("scope3-out");
        std::os::unix::fs::symlink(&out, d.join("link")).unwrap();
        assert!(scoped(&d, d.join("link/f.txt").to_str().unwrap(), true).is_err());
        assert!(scoped(&d, d.join("link").to_str().unwrap(), false).is_err());
    }

    #[test]
    fn scoped_blocks_git_writes_but_not_reads() {
        let d = tmp("scope4");
        std::fs::create_dir_all(d.join(".git")).unwrap();
        let hook = d.join(".git/hooks/pre-commit");
        assert!(scoped(&d, hook.to_str().unwrap(), true).is_err());
        assert!(scoped(&d, hook.to_str().unwrap(), false).is_ok());
        assert!(scoped(&d, d.join(".gitignore").to_str().unwrap(), true).is_ok());
    }

    #[test]
    fn read_line_splits_and_flags_oversize() {
        let mut r = std::io::Cursor::new(b"abc\n\nxyz".to_vec());
        assert!(matches!(read_line(&mut r, 100), Line::Text(t) if t == "abc"));
        assert!(matches!(read_line(&mut r, 100), Line::Text(t) if t.is_empty()));
        assert!(matches!(read_line(&mut r, 100), Line::Text(t) if t == "xyz"));
        assert!(matches!(read_line(&mut r, 100), Line::Eof));
        let mut big = std::io::Cursor::new(format!("{}\nok\n", "a".repeat(5000)).into_bytes());
        assert!(matches!(read_line(&mut big, 100), Line::TooLong));
        assert!(matches!(read_line(&mut big, 100), Line::Text(t) if t == "ok"));
    }

    #[test]
    fn blocks_accepts_text_and_content() {
        assert_eq!(blocks(&json!({"text": " hi "})).unwrap()[0]["text"], "hi");
        assert!(blocks(&json!({"text": "  "})).is_err());
        assert!(blocks(&json!({"content": []})).is_err());
        assert!(blocks(&json!({"content": [{"nope": 1}]})).is_err());
        assert_eq!(
            blocks(&json!({"content": [{"type": "text", "text": "a"}]}))
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn ids_are_validated() {
        assert!(valid_id("01ABC"));
        assert!(!valid_id("../x"));
        assert!(!valid_id(""));
    }

    #[test]
    fn unknown_session_is_404_and_bad_id_400() {
        let d = tmp("get");
        assert_eq!(get(&d, "NOPE").err().unwrap().0, 404);
        assert_eq!(get(&d, "a/b").err().unwrap().0, 400);
    }

    #[test]
    fn start_validates_input() {
        let d = tmp("start");
        let e = |agent, cwd| {
            start(
                &d,
                Start {
                    agent,
                    cwd,
                    mcp: false,
                    parent: None,
                },
            )
            .err()
            .unwrap()
            .0
        };
        assert_eq!(e("nope", "/tmp"), 400);
        assert_eq!(e("goose", "rel"), 400);
        assert_eq!(e("goose", "/definitely/not/here"), 400);
    }

    fn fake(tag: &str, script: &str) -> (Arc<Session>, Arc<Conn>) {
        let d = tmp(tag);
        let mut c = Command::new("sh");
        c.args(["-c", script])
            .current_dir(&d)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        spawn_group(&mut c);
        let mut child = c.spawn().unwrap();
        let pid = child.id();
        let stdin = child.stdin.take();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        let conn = Arc::new(Conn {
            stdin: Mutex::new(stdin),
            reaped: AtomicBool::new(false),
            next: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            dead: AtomicBool::new(false),
            born: std::time::Instant::now(),
            activity: AtomicU64::new(0),
            guarded: false,
            pid,
        });
        let s = Arc::new(Session {
            id: format!("T{tag}"),
            entry: acp_catalog::get("goose").unwrap(),
            cwd: d.clone(),
            dir: d,
            created_ms: 0,
            mcp: false,
            parent: None,
            read_only: Default::default(),
            ro_applied: Default::default(),
            inner: Mutex::new(new_inner(1, VecDeque::new(), None, Some("s1".into()), None)),
            cv: Condvar::new(),
            conn: Mutex::new(Some(conn.clone())),
            sent_turn: AtomicU64::new(0),
            cancel_turn: AtomicU64::new(0),
        });
        (s, conn)
    }

    #[test]
    fn permission_ids_continue_after_a_reload() {
        let events: VecDeque<Value> = [
            json!({"seq": 1, "t": "permission", "reqId": "p1"}),
            json!({"seq": 2, "t": "permission_resolved", "reqId": "p1"}),
            json!({"seq": 3, "t": "permission", "reqId": "p7"}),
        ]
        .into();
        let mut i = new_inner(4, events, None, None, None);
        i.next_perm += 1;
        assert_eq!(format!("p{}", i.next_perm), "p8");
    }

    #[test]
    fn call_times_out_and_cleans_pending() {
        let (_s, c) = fake("timeout", "sleep 5");
        let r = c.call("x", json!({}), Some(Duration::from_millis(100)));
        assert!(matches!(r, Err(CallError::Timeout)));
        assert!(lock(&c.pending).is_empty());
        c.kill();
    }

    #[test]
    fn call_after_kill_is_closed() {
        let (_s, c) = fake("closed", "sleep 5");
        c.kill();
        assert!(matches!(
            c.call("x", json!({}), None),
            Err(CallError::Closed)
        ));
    }

    #[test]
    fn permission_is_answered_once_with_an_offered_option() {
        let (s, _c) = fake("perm", "sleep 5");
        let s2 = s.clone();
        s.inner().proc = Proc::Ready;
        let h = std::thread::spawn(move || {
            s2.permission(&json!({"sessionId": "s1", "toolCall": {"toolCallId": "t"}, "options": [{"optionId": "a", "name": "A", "kind": "allow_once"}]}))
        });
        for _ in 0..200 {
            if !s.inner().perms.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(s.answer("p1", Some("zzz")).err().unwrap().0, 400);
        assert_eq!(s.answer("p9", Some("a")).err().unwrap().0, 404);
        s.answer("p1", Some("a")).unwrap();
        assert_eq!(
            h.join().unwrap().unwrap(),
            json!({"outcome": {"outcome": "selected", "optionId": "a"}})
        );
        assert_eq!(s.answer("p1", Some("a")).err().unwrap().0, 404);
    }

    #[test]
    fn cancel_resolves_pending_permissions_as_cancelled() {
        let (s, _c) = fake("permc", "sleep 5");
        s.inner().proc = Proc::Ready;
        let s2 = s.clone();
        let h =
            std::thread::spawn(move || s2.permission(&json!({"sessionId": "s1", "options": []})));
        for _ in 0..200 {
            if !s.inner().perms.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        s.cancel().unwrap();
        assert_eq!(
            h.join().unwrap().unwrap()["outcome"]["outcome"],
            "cancelled"
        );
    }

    #[test]
    fn requests_for_another_session_are_refused() {
        let (s, _c) = fake("other", "sleep 5");
        assert_eq!(
            s.fs_read(&json!({"sessionId": "zzz", "path": "/x"}))
                .err()
                .unwrap()
                .0,
            INVALID_PARAMS
        );
    }

    #[test]
    fn fs_read_and_write_stay_in_the_worktree() {
        let (s, _c) = fake("fs", "sleep 5");
        let f = s.cwd.join("sub/f.txt");
        s.fs_write(
            &json!({"sessionId": "s1", "path": f.to_str().unwrap(), "content": "a\nb\nc\n"}),
        )
        .unwrap();
        let r = |extra: Value| {
            let mut p = json!({"sessionId": "s1", "path": f.to_str().unwrap()});
            for (k, v) in extra.as_object().unwrap() {
                p[k] = v.clone();
            }
            s.fs_read(&p).unwrap()["content"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(r(json!({})), "a\nb\nc\n");
        assert_eq!(r(json!({"line": 2, "limit": 1})), "b\n");
        assert_eq!(r(json!({"line": 3})), "c\n");
        assert!(s
            .fs_read(&json!({"sessionId": "s1", "path": "/etc/passwd"}))
            .is_err());
        assert!(s
            .fs_write(&json!({"sessionId": "s1", "path": "/tmp/sb-acp-escape", "content": "x"}))
            .is_err());
        assert!(s.fs_read(&json!({"sessionId": "s1"})).is_err());
        assert!(s
            .fs_write(&json!({"sessionId": "s1", "path": f.to_str().unwrap()}))
            .is_err());
        assert!(s
            .fs_read(&json!({"sessionId": "s1", "path": s.cwd.join("sub").to_str().unwrap()}))
            .is_err());
    }

    #[test]
    fn unknown_agent_request_is_method_not_found_shape() {
        let (s, c) = fake("unk", "sleep 5");
        s.handle(c.clone(), json!(7), "nope/nothing", json!({}));
        c.kill();
    }

    #[test]
    fn events_pages_and_reports_state() {
        let (s, _c) = fake("ev", "sleep 5");
        for i in 0..3 {
            s.emit(json!({"t": "x", "i": i}));
        }
        let v = s.events(0, Duration::ZERO);
        assert_eq!(v["events"].as_array().unwrap().len(), 3);
        assert_eq!(v["next"], 3);
        let v = s.events(3, Duration::ZERO);
        assert!(v["events"].as_array().unwrap().is_empty());
        assert_eq!(v["next"], 3);
        let v = s.events(1, Duration::ZERO);
        assert_eq!(v["events"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn events_long_poll_wakes_on_push() {
        let (s, _c) = fake("poll", "sleep 5");
        let s2 = s.clone();
        let h = std::thread::spawn(move || s2.events(0, Duration::from_secs(10)));
        std::thread::sleep(Duration::from_millis(50));
        s.emit(json!({"t": "x"}));
        assert_eq!(h.join().unwrap()["events"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn event_log_is_bounded() {
        let (s, _c) = fake("cap", "sleep 5");
        for i in 0..(KEEP_EVENTS + 50) {
            s.emit(json!({"t": "x", "i": i}));
        }
        assert_eq!(s.inner().events.len(), KEEP_EVENTS);
        let v = s.events(1, Duration::ZERO);
        assert_eq!(v["gap"], true);
    }

    #[test]
    fn updates_for_another_session_are_dropped_and_state_tracked() {
        let (s, _c) = fake("upd", "sleep 5");
        s.on_update(
            &json!({"sessionId": "other", "update": {"sessionUpdate": "plan", "entries": [1]}}),
        );
        assert!(s.inner().events.is_empty());
        s.on_update(&json!({"sessionId": "s1", "update": {"sessionUpdate": "plan", "entries": [{"content": "a"}]}}));
        s.on_update(&json!({"sessionId": "s1", "update": {"sessionUpdate": "session_info_update", "title": "T"}}));
        s.on_update(&json!({"sessionId": "s1", "update": {"sessionUpdate": "current_mode_update", "currentModeId": "plan"}}));
        s.on_update(&json!({"sessionId": "s1", "update": "bad"}));
        let j = s.json();
        assert_eq!(j["plan"][0]["content"], "a");
        assert_eq!(j["title"], "T");
        assert_eq!(j["modes"]["currentModeId"], "plan");
        assert_eq!(s.inner().events.len(), 3);
    }

    #[test]
    fn replay_updates_change_state_but_not_the_log() {
        let (s, _c) = fake("replay", "sleep 5");
        s.inner().replay = true;
        s.on_update(&json!({"sessionId": "s1", "update": {"sessionUpdate": "session_info_update", "title": "R"}}));
        assert!(s.inner().events.is_empty());
        assert_eq!(s.json()["title"], "R");
    }

    #[test]
    fn prompt_rejects_when_busy_starting_or_auth() {
        let (s, _c) = fake("busy", "sleep 5");
        s.inner().proc = Proc::Starting;
        assert_eq!(
            s.prompt(vec![json!({"type": "text", "text": "x"})])
                .err()
                .unwrap()
                .0,
            409
        );
        s.inner().proc = Proc::Auth;
        assert_eq!(s.prompt(vec![]).err().unwrap().0, 409);
        s.inner().proc = Proc::Ready;
        s.inner().busy = true;
        assert_eq!(s.prompt(vec![]).err().unwrap().0, 409);
    }

    #[test]
    fn configure_needs_a_known_field() {
        let (s, _c) = fake("cfg", "sleep 5");
        s.inner().proc = Proc::Ready;
        assert_eq!(s.configure(&json!({})).err().unwrap().0, 400);
        s.inner().proc = Proc::Stopped;
        assert_eq!(s.configure(&json!({"modeId": "x"})).err().unwrap().0, 409);
    }

    #[cfg(unix)]
    #[test]
    fn scoped_rejects_dangling_symlinks_and_nested_git() {
        let d = tmp("scope5");
        let out = tmp("scope5-out");
        std::os::unix::fs::symlink(out.join("secret.txt"), d.join("link")).unwrap();
        assert!(scoped(&d, d.join("link").to_str().unwrap(), true).is_err());
        assert!(scoped(&d, d.join("sub/.GIT/hooks/x").to_str().unwrap(), true).is_err());
        assert!(scoped(&d, d.join("sub/.gitignore").to_str().unwrap(), true).is_ok());
    }

    #[test]
    fn transcript_keeps_the_newest_turns_within_its_cap_and_skips_errors() {
        let mut ev = VecDeque::new();
        for i in 0..40 {
            ev.push_back(json!({"t": "prompt", "content": [{"type": "text", "text": format!("q{i} {}", "x".repeat(3000))}]}));
            ev.push_back(
                json!({"t": "turn_end", "stopReason": "end_turn", "text": format!("a{i}")}),
            );
        }
        ev.push_back(json!({"t": "turn_end", "stopReason": "error", "text": "boom"}));
        let t = transcript(&ev).unwrap();
        assert!(t.len() < SEED_CAP + 1024);
        assert!(t.contains("Assistant: a39"));
        assert!(!t.contains("Assistant: a0\n"));
        assert!(!t.contains("boom"));
        assert!(transcript(&VecDeque::new()).is_none());
    }

    #[test]
    fn context_goes_into_the_first_text_block_or_a_new_one() {
        let b = with_context(&[json!({"type": "text", "text": "hi"})], "C: ");
        assert_eq!(b[0]["text"], "C: hi");
        let b = with_context(&[json!({"type": "image", "data": "x"})], "C: ");
        assert_eq!((b.len(), b[0]["text"].as_str()), (2, Some("C:")));
    }

    #[test]
    fn cut_respects_char_boundaries() {
        let mut s = format!("{}éé", "a".repeat(REPLY_CAP - 1));
        cut(&mut s, REPLY_CAP);
        assert_eq!(s.len(), REPLY_CAP - 1);
        let mut short = "é".to_string();
        cut(&mut short, 10);
        assert_eq!(short, "é");
    }

    #[test]
    fn a_read_only_mode_is_seen_in_any_matching_mode_or_option() {
        let (s, _c) = fake("ro-modes", "sleep 5");
        let modes = |now: &str| {
            json!({"currentModeId": now, "availableModes": [
                {"id": "default", "name": "Default"}, {"id": "plan", "name": "Plan"},
                {"id": "look", "name": "Read only"}]})
        };
        for (now, want) in [("default", false), ("plan", true), ("look", true)] {
            s.inner().meta.modes = modes(now);
            assert_eq!(s.in_read_only_mode(), want, "{now}");
        }
        s.inner().meta.modes = Value::Null;
        for (now, want) in [("write", false), ("ro", true)] {
            s.inner().meta.config = json!([
                {"id": "model", "currentValue": "plan", "options": [{"value": "plan", "name": "Plan"}]},
                {"id": "perm", "category": "mode", "currentValue": now, "options": [
                    {"value": "write", "name": "Write"}, {"value": "ro", "name": "Read-only"}]}]);
            assert_eq!(s.in_read_only_mode(), want, "{now}");
        }
    }

    #[test]
    fn odd_modes_do_not_panic_the_session() {
        let (s, _c) = fake("modes", "sleep 5");
        s.inner().meta.modes = json!("x");
        s.on_update(&json!({"sessionId": "s1", "update": {"sessionUpdate": "current_mode_update", "currentModeId": "m"}}));
        assert_eq!(s.json()["modes"]["currentModeId"], "m");
    }

    #[test]
    fn terminal_output_keeps_the_tail_on_a_char_boundary() {
        let out = Arc::new(Mutex::new((Vec::new(), false)));
        let h = pump(
            std::io::Cursor::new("HEADHEADéTAIL".as_bytes().to_vec()),
            out.clone(),
            5,
        );
        h.join().unwrap();
        let o = lock(&out);
        assert!(o.1);
        assert_eq!(String::from_utf8(o.0.clone()).unwrap(), "TAIL");
    }

    #[test]
    fn kill_does_not_wait_for_a_blocked_write() {
        let (s, c) = fake("blocked", "sleep 30");
        let c2 = c.clone();
        let big = "x".repeat(1 << 20);
        let w = std::thread::spawn(move || {
            c2.call("x", json!({"p": big}), Some(Duration::from_secs(20)))
        });
        std::thread::sleep(Duration::from_millis(200));
        let t = std::time::Instant::now();
        s.stop();
        assert!(t.elapsed() < Duration::from_secs(3));
        let _ = w.join();
    }

    #[test]
    fn terminals_are_capped_per_session() {
        let (s, _c) = fake("terms", "sleep 5");
        for i in 0..MAX_TERMS {
            s.inner().terms.insert(
                format!("t{i}"),
                Term {
                    pid: 0,
                    guarded: false,
                    out: Arc::new(Mutex::new((Vec::new(), false))),
                    exit: Arc::new((Mutex::new(Some((Some(0), None))), Condvar::new())),
                },
            );
        }
        let r = s.term_create(&json!({"sessionId": "s1", "command": "true"}));
        assert!(r.is_err());
    }

    #[test]
    fn claim_lets_one_boot_through_at_a_time() {
        let (s, _c) = fake("claim", "sleep 5");
        s.inner().proc = Proc::Stopped;
        assert_eq!(s.claim(), Ok(Some(1)));
        assert_eq!(s.claim(), Ok(None));
        s.inner().proc = Proc::Failed;
        assert_eq!(s.claim(), Ok(Some(2)));
        s.inner().proc = Proc::Ready;
        assert_eq!(s.claim(), Ok(None));
        let mut g = s.inner();
        s.set_proc(&mut g, Proc::Stopped, None);
    }

    #[test]
    fn evict_drops_only_idle_stopped_sessions_beyond_the_keep_limit() {
        let mut m: HashMap<String, Arc<Session>> = HashMap::new();
        for i in 0..(KEEP_STOPPED * 3) {
            let (s, _c) = fake(&format!("ev{i}"), "true");
            s.inner().proc = Proc::Stopped;
            s.inner().updated_ms = i as i64;
            m.insert(s.id.clone(), s);
        }
        let (busy, _c) = fake("evbusy", "true");
        busy.inner().proc = Proc::Stopped;
        busy.inner().busy = true;
        busy.inner().updated_ms = -1;
        m.insert(busy.id.clone(), busy.clone());
        let (live, _c) = fake("evlive", "true");
        live.inner().proc = Proc::Ready;
        live.inner().updated_ms = -2;
        m.insert(live.id.clone(), live);
        let (failed, _c) = fake("evfailed", "true");
        failed.inner().proc = Proc::Failed;
        failed.inner().updated_ms = -3;
        m.insert(failed.id.clone(), failed);
        let held = m.get("Tev0").unwrap().clone();
        evict(&mut m);
        assert_eq!(m.len(), KEEP_STOPPED);
        assert!(!m.contains_key("Tevfailed"));
        assert!(m.contains_key("Tevbusy"));
        assert!(m.contains_key("Tevlive"));
        assert!(m.contains_key("Tev0"));
        assert!(!m.contains_key("Tev1"));
        assert!(m.contains_key(&format!("Tev{}", KEEP_STOPPED * 3 - 1)));
        drop(held);
    }

    #[test]
    fn evict_work_scales_linearly_with_the_map() {
        let run = |n: usize| {
            let mut m: HashMap<String, Arc<Session>> = HashMap::new();
            for i in 0..n {
                let (s, _c) = fake(&format!("ew{n}x{i}"), "true");
                s.inner().proc = if i % 2 == 0 {
                    Proc::Stopped
                } else {
                    Proc::Failed
                };
                m.insert(s.id.clone(), s);
            }
            evict(&mut m);
            m.len()
        };
        assert_eq!(run(KEEP_STOPPED * 2), KEEP_STOPPED);
        assert_eq!(run(KEEP_STOPPED * 20), KEEP_STOPPED);
    }

    #[test]
    fn a_stale_boot_cannot_touch_a_newer_claim() {
        let (s, _c) = fake("stale-boot", "sleep 5");
        s.inner().proc = Proc::Stopped;
        let first = s.claim().unwrap().unwrap();
        s.stop();
        let second = s.claim().unwrap().unwrap();
        assert!(second > first);
        s.fail_at(first, "late failure".into());
        assert_eq!(s.inner().proc, Proc::Starting);
        s.fail_at(second, "real failure".into());
        assert_eq!(s.inner().proc, Proc::Failed);
        assert!(!s.inner().permit);
    }

    #[test]
    fn a_boot_that_lost_its_claim_does_not_start_an_agent() {
        let (mut s, _c) = fake("lost-claim", "sleep 5");
        let nested = s.dir.join("acp").join(&s.id);
        std::fs::create_dir_all(&nested).unwrap();
        Arc::get_mut(&mut s).unwrap().dir = nested;
        s.inner().proc = Proc::Stopped;
        let pidfile = pids_dir(&s.dir).join(&s.id);
        std::fs::create_dir_all(pids_dir(&s.dir)).unwrap();
        std::fs::write(&pidfile, "untouched").unwrap();
        let epoch = s.claim().unwrap().unwrap();
        s.stop();
        assert_eq!(s.spawn_agent(epoch).err(), Some(String::new()));
        let newer = s.claim().unwrap().unwrap();
        assert_eq!(s.spawn_agent(epoch).err(), Some(String::new()));
        assert!(newer > epoch);
        s.stop();
        assert_eq!(
            std::fs::read_to_string(&pidfile).unwrap(),
            "untouched",
            "an agent was started"
        );
    }

    #[test]
    fn a_session_stopped_while_it_authenticates_still_answers() {
        let (s, c) = fake("late-auth-stop", "sleep 5");
        {
            let mut g = s.inner();
            g.proc = Proc::Auth;
            g.late_auth = true;
            g.meta.auth_methods = json!([{"id": "m"}]);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let me = s.clone();
        std::thread::spawn(move || tx.send(me.authenticate("m").map(|v| v["state"].clone())));
        while lock(&c.pending).is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
        s.set_proc(&mut s.inner(), Proc::Stopped, None);
        s.dispatch(&c, json!({"id": 1, "result": {}}));
        let r = rx.recv_timeout(Duration::from_secs(10));
        assert_eq!(r.expect("authenticate hangs"), Ok(json!("stopped")));
        kill_agent(c.pid);
    }

    #[test]
    fn a_failed_boot_ignores_the_exit_of_its_own_killed_process() {
        let (s, _c) = fake("fail-gen", "sleep 5");
        s.inner().proc = Proc::Stopped;
        let epoch = s.claim().unwrap().unwrap();
        let gen = s.inner().gen;
        s.fail_at(epoch, "bad version".into());
        s.claim().unwrap();
        s.on_exit(gen, "killed by a signal".into());
        assert_eq!(s.inner().proc, Proc::Starting);
        assert_eq!(s.inner().error, None);
    }

    #[test]
    fn updates_for_an_abandoned_session_are_not_logged() {
        let (s, _c) = fake("abandoned", "sleep 5");
        s.inner().acp_id = Some("old".into());
        {
            let mut g = s.inner();
            g.abandoned = g.acp_id.take();
        }
        s.on_update(&json!({"sessionId": "old", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "late"}}}));
        assert!(s.inner().events.is_empty());
        s.on_update(&json!({"sessionId": "new", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "ok"}}}));
        assert_eq!(s.inner().events.len(), 1);
    }

    #[test]
    fn meta_round_trips_the_error_plan_and_failed_state() {
        let state = tmp("meta-rt");
        let cwd = tmp("meta-rt-cwd");
        let dir = acp_dir(&state).join("01RT");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta.json"),
            json!({"agent": "goose", "cwd": cwd, "lastState": "failed", "error": "boom",
                "plan": [{"content": "a"}], "models": {"currentModelId": "m"},
                "commands": [{"name": "x"}], "configOptions": [{"id": "c"}]})
            .to_string(),
        )
        .unwrap();
        let v = get(&state, "01RT").unwrap().json();
        assert_eq!(v["state"], "failed");
        assert_eq!(v["error"], "boom");
        assert_eq!(v["plan"][0]["content"], "a");
        assert_eq!(v["models"]["currentModelId"], "m");
        assert_eq!(v["commands"][0]["name"], "x");
        assert_eq!(v["configOptions"][0]["id"], "c");
        let row = list(&state);
        assert_eq!(row[0]["state"], "failed");
        let _ = remove(&state, "01RT");
    }

    #[test]
    fn permits_are_taken_once_per_live_agent_and_returned_on_stop() {
        let (s, _c) = fake("permit", "sleep 5");
        s.inner().proc = Proc::Stopped;
        assert_eq!(s.claim(), Ok(Some(s.inner().boot)));
        assert!(s.inner().permit);
        let mut g = s.inner();
        s.set_proc(&mut g, Proc::Failed, None);
        assert!(!g.permit);
        s.set_proc(&mut g, Proc::Stopped, None);
        drop(g);
        assert_eq!(s.claim(), Ok(Some(s.inner().boot)));
        s.stop();
        assert!(!s.inner().permit);
    }

    #[test]
    fn a_cancel_raised_before_the_prompt_is_written_rides_right_behind_it() {
        let d = tmp("hookout");
        let out = d.join("wire.txt");
        let (_s, c) = fake("hook", &format!("cat > {}", out.display()));
        let hook = || Some(json!({"jsonrpc": "2.0", "method": "session/cancel"}));
        let r = c.call_with(
            "session/prompt",
            json!({}),
            Some(Duration::from_millis(300)),
            Some(&hook),
            false,
        );
        assert!(matches!(r, Err(CallError::Timeout)));
        std::thread::sleep(Duration::from_millis(100));
        let text = std::fs::read_to_string(&out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].contains("session/prompt"));
        assert!(lines[1].contains("session/cancel"));
    }

    #[test]
    fn cancel_before_the_prompt_is_sent_is_remembered_for_the_turn() {
        let (s, _c) = fake("early", "sleep 5");
        {
            let mut g = s.inner();
            g.proc = Proc::Ready;
            g.busy = true;
            g.turn = 7;
        }
        s.cancel().unwrap();
        assert_eq!(s.cancel_turn.load(Ordering::SeqCst), 7);
        assert_eq!(s.sent_turn.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stop_marks_stopped_and_cancels() {
        let (s, c) = fake("stop", "sleep 30");
        s.inner().proc = Proc::Ready;
        s.stop();
        assert_eq!(s.json()["state"], "stopped");
        assert!(c.dead.load(Ordering::SeqCst));
    }

    #[test]
    fn exit_while_busy_ends_the_turn_with_an_error() {
        let (s, _c) = fake("exit", "sleep 5");
        {
            let mut g = s.inner();
            g.proc = Proc::Ready;
            g.busy = true;
            g.gen = 3;
            g.stderr.push_back("boom".into());
        }
        s.on_exit(3, "code 3".into());
        let j = s.json();
        assert_eq!(j["state"], "stopped");
        assert!(j["error"].as_str().unwrap().contains("boom"));
        let ev = s.events(0, Duration::ZERO);
        assert!(ev["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["t"] == "turn_end" && e["stopReason"] == "error"));
    }

    #[test]
    fn exit_of_an_old_process_is_ignored() {
        let (s, _c) = fake("oldgen", "sleep 5");
        s.inner().proc = Proc::Ready;
        s.inner().gen = 5;
        s.on_exit(4, "x".into());
        assert_eq!(s.json()["state"], "ready");
    }

    #[test]
    fn exit_during_startup_is_failed() {
        let (s, _c) = fake("startexit", "sleep 5");
        s.inner().proc = Proc::Starting;
        s.on_exit(0, "code 1".into());
        assert_eq!(s.json()["state"], "failed");
    }

    #[test]
    fn dispatch_ignores_noise() {
        let (s, c) = fake("noise", "sleep 5");
        s.dispatch(&c, json!({"jsonrpc": "2.0"}));
        s.dispatch(&c, json!({"id": "str", "result": 1}));
        s.dispatch(&c, json!({"id": 99, "result": 1}));
        s.dispatch(&c, json!({"method": "unknown/notification"}));
        assert!(s.inner().events.is_empty());
    }

    fn saved(s: &Session) -> Value {
        serde_json::from_str(&std::fs::read_to_string(s.meta_file()).unwrap()).unwrap()
    }

    #[test]
    fn a_concurrent_save_cannot_overwrite_the_meta_of_a_session_that_stopped() {
        let (s, _c) = fake("save-race", "sleep 5");
        s.inner().meta.plan = json!("x".repeat(64 << 10));
        for i in 0..200 {
            let gate = Arc::new(std::sync::Barrier::new(2));
            let saver = {
                let (s, gate) = (s.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    s.save()
                })
            };
            gate.wait();
            s.set_proc(&mut s.inner(), Proc::Stopped, Some(i.to_string()));
            saver.join().unwrap();
            assert_eq!(saved(&s)["error"], i.to_string());
        }
        s.stop();
    }

    #[test]
    fn plan_and_title_logged_mid_turn_survive_a_kill_before_any_meta_save() {
        let state = tmp("midturn");
        let cwd = tmp("midturn-cwd");
        let dir = acp_dir(&state).join("01MID");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta.json"),
            json!({"id": "01MID", "agent": "goose", "cwd": cwd, "acpSessionId": "abc", "title": "old", "plan": [{"content": "stale"}], "updatedAt": 5, "createdAt": 4}).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            concat!(
                "{\"seq\":1,\"t\":\"update\",\"update\":{\"sessionUpdate\":\"plan\",\"entries\":[{\"content\":\"one\"}]}}\n",
                "{\"seq\":2,\"t\":\"update\",\"update\":{\"sessionUpdate\":\"session_info_update\",\"title\":\"Mid\"}}\n",
                "{\"seq\":3,\"t\":\"update\",\"update\":{\"sessionUpdate\":\"plan\",\"entries\":[{\"content\":\"two\"}]}}\n"
            ),
        )
        .unwrap();
        let s = get(&state, "01MID").unwrap();
        let v = s.json();
        assert_eq!(v["title"], "Mid");
        assert_eq!(v["plan"][0]["content"], "two");
    }

    #[test]
    fn fresh_clears_the_replay_flag_and_the_old_session_id() {
        let (s, c) = fake("freshclear", "sleep 5");
        s.inner().replay = true;
        let boot = s.inner().boot;
        let _ = s.fresh(&c, json!({}), Some(Duration::from_millis(50)), boot);
        let g = s.inner();
        assert!(!g.replay);
        assert_eq!(g.abandoned.as_deref(), Some("s1"));
        assert!(g.acp_id.is_none());
    }

    #[test]
    fn a_stale_boot_cannot_touch_the_session_of_the_newer_one() {
        let (s, c) = fake("staleboot", "sleep 5");
        {
            let mut g = s.inner();
            g.boot = 5;
            g.replay = true;
        }
        assert!(s
            .fresh(&c, json!({}), Some(Duration::from_millis(50)), 4)
            .is_err());
        {
            let g = s.inner();
            assert!(
                g.replay,
                "a stale fresh() must not clear the newer boot's replay flag"
            );
            assert_eq!(g.acp_id.as_deref(), Some("s1"));
            assert!(g.seed.is_none());
        }
        s.open(&c, 4);
        let g = s.inner();
        assert!(g.replay, "a stale open() must leave the newer boot alone");
        assert_eq!(g.acp_id.as_deref(), Some("s1"));
    }

    #[test]
    fn open_clears_a_replay_flag_left_over_from_an_earlier_boot() {
        let (s, c) = fake("openclear", "sleep 5");
        let epoch = {
            let mut g = s.inner();
            g.replay = true;
            g.boot
        };
        c.kill();
        s.open(&c, epoch);
        assert!(!s.inner().replay);
    }

    #[test]
    fn the_seed_survives_a_restart() {
        let state = tmp("seedpersist");
        let cwd = tmp("seedpersist-cwd");
        let dir = acp_dir(&state).join("01SEED");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta.json"),
            json!({"id": "01SEED", "agent": "goose", "cwd": cwd, "acpSessionId": "abc", "seed": "User: hi", "updatedAt": 5, "createdAt": 4}).to_string(),
        )
        .unwrap();
        let s = get(&state, "01SEED").unwrap();
        assert_eq!(s.inner().seed.as_deref(), Some("User: hi"));
        s.save();
        assert_eq!(saved(&s)["seed"], "User: hi");
    }

    #[test]
    fn a_call_survives_past_its_timeout_while_the_agent_keeps_talking() {
        let (s, c) = fake("inactivity", "sleep 5");
        let c2 = c.clone();
        let h = std::thread::spawn(move || {
            for _ in 0..4 {
                std::thread::sleep(Duration::from_millis(100));
                c2.touch();
            }
            lock(&c2.pending).clear();
        });
        let r = c.call_idle("x", json!({}), Duration::from_millis(250));
        h.join().unwrap();
        assert!(
            matches!(r, Err(CallError::Closed)),
            "{:?}",
            r.err().map(|e| e.text())
        );
        let r = c.call("x", json!({}), Some(Duration::from_millis(150)));
        assert!(matches!(r, Err(CallError::Timeout)));
        drop(s);
    }

    #[test]
    fn persisted_sessions_listed_and_reloaded() {
        let state = tmp("persist");
        let cwd = tmp("persist-cwd");
        let dir = acp_dir(&state).join("01PERSIST");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta.json"),
            json!({"id": "01PERSIST", "agent": "goose", "cwd": cwd, "acpSessionId": "abc", "loadSession": true, "updatedAt": 5, "createdAt": 4}).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            "{\"seq\":1,\"t\":\"x\"}\nnot json\n{\"seq\":2,\"t\":\"state\",\"state\":\"stopped\"}\n",
        )
        .unwrap();
        let l = list(&state);
        let row = l
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "01PERSIST")
            .unwrap();
        assert_eq!(row["state"], "stopped");
        let s = get(&state, "01PERSIST").unwrap();
        let v = s.events(0, Duration::ZERO);
        assert_eq!(v["events"].as_array().unwrap().len(), 2);
        assert_eq!(s.json()["next"], 3);
        assert_eq!(s.json()["acpSessionId"], "abc");
        assert_eq!(remove(&state, "01PERSIST").unwrap()["ok"], true);
        assert!(!dir.exists());
    }

    #[test]
    fn a_session_loaded_after_a_crash_closes_its_open_turn() {
        let state = tmp("crashed");
        let cwd = tmp("crashed-cwd");
        let dir = acp_dir(&state).join("01CRASH");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta.json"),
            json!({"id": "01CRASH", "agent": "goose", "cwd": cwd, "acpSessionId": "abc", "updatedAt": 5, "createdAt": 4}).to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            "{\"seq\":1,\"t\":\"prompt\"}\n{\"seq\":2,\"t\":\"update\",\"update\":{\"sessionUpdate\":\"tool_call\",\"toolCallId\":\"t\",\"status\":\"in_progress\"}}\n",
        )
        .unwrap();
        let s = get(&state, "01CRASH").unwrap();
        let ev = s.events(0, Duration::ZERO)["events"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(ev.len(), 3);
        assert_eq!(ev[2]["t"], "state");
        assert_eq!(ev[2]["state"], "stopped");
        assert_eq!(ev[2]["seq"], 3);
        let again = get(&state, "01CRASH").unwrap();
        assert_eq!(
            again.events(0, Duration::ZERO)["events"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        remove(&state, "01CRASH").unwrap();
    }

    #[test]
    fn unknown_agent_is_gone_and_missing_folder_still_loads() {
        let state = tmp("gone");
        let dir = acp_dir(&state).join("01GONE");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta.json"),
            json!({"agent": "goose", "cwd": "/no/such/dir"}).to_string(),
        )
        .unwrap();
        assert!(get(&state, "01GONE").is_ok());
        let dir2 = acp_dir(&state).join("01GONE2");
        std::fs::create_dir_all(&dir2).unwrap();
        std::fs::write(
            dir2.join("meta.json"),
            json!({"agent": "nope", "cwd": "/"}).to_string(),
        )
        .unwrap();
        assert_eq!(get(&state, "01GONE2").err().unwrap().0, 410);
    }
}
