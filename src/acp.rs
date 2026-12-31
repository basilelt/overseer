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
const BACKGROUND_CHECK: Duration = Duration::from_secs(60);
const KEEP_BYTES: usize = 4 << 20;
const KEEP_ALL_BYTES: usize = 64 << 20;
const PAGE_BYTES: usize = 1 << 20;
const LOG_CAP: usize = 16 << 20;
const ORPHAN_MS: i64 = 7 * 24 * 3_600_000;
const OLD_LOG: &str = "events.old.jsonl";
const OLD_LOG_TMP: &str = "events.old.jsonl.tmp";
const LOG_RETRY_MS: i64 = 5_000;
const CANCEL_WAIT: Duration = Duration::from_secs(1);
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

#[derive(Clone, Copy, PartialEq)]
enum Wait {
    Fixed,
    Answers,
    Activity,
}

pub struct Conn {
    stdin: Mutex<Option<ChildStdin>>,
    reaped: AtomicBool,
    next: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Result<Value, CallError>>>>,
    dead: AtomicBool,
    born: std::time::Instant,
    activity: AtomicU64,
    asking: AtomicUsize,
    answered: AtomicU64,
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
        self.call_with(method, params, timeout, None, Wait::Fixed)
    }

    fn call_open(&self, method: &str, params: Value) -> Result<Value, CallError> {
        self.call_with(method, params, Some(init_timeout()), None, Wait::Answers)
    }

    fn call_idle(&self, method: &str, params: Value, idle: Duration) -> Result<Value, CallError> {
        self.call_with(method, params, Some(idle), None, Wait::Activity)
    }

    fn age_ms(&self) -> u64 {
        self.born.elapsed().as_millis() as u64
    }

    fn touch(&self) {
        self.activity.store(self.age_ms(), Ordering::SeqCst);
    }

    fn call_with(
        &self,
        method: &str,
        params: Value,
        timeout: Option<Duration>,
        hook: Option<&dyn Fn() -> Option<Value>>,
        wait: Wait,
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
                let now = std::time::Instant::now();
                let at = |ms: &AtomicU64| {
                    started.max(self.born + Duration::from_millis(ms.load(Ordering::SeqCst)))
                };
                let last = match wait {
                    Wait::Fixed => started,
                    _ if self.asking.load(Ordering::SeqCst) > 0 => now,
                    Wait::Answers => at(&self.answered),
                    Wait::Activity => at(&self.activity).max(at(&self.answered)),
                };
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

fn npx_dir(session_dir: &Path) -> Result<PathBuf, String> {
    let run = session_dir.join("run");
    let _ = std::fs::remove_dir_all(&run);
    let dir = run.join(ulid(now_ms()));
    // npm walks up to the nearest folder with a node_modules or package.json.
    let stop = dir.join("node_modules");
    crate::mkdir_private(&dir)
        .and_then(|_| std::fs::create_dir(&stop))
        .map_err(|e| format!("{}: {e}", stop.display()))?;
    Ok(dir)
}

fn pids_dir(session_dir: &Path) -> PathBuf {
    session_dir
        .parent()
        .and_then(Path::parent)
        .unwrap_or(session_dir)
        .join("acp-pids")
}

pub fn on_daemon_start(state: &Path) {
    let pids = state.join("acp-pids");
    let cut: Vec<String> = std::fs::read_dir(&pids)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    crate::extensions::reap_orphans_in(&pids);
    for id in cut {
        let _ = get(state, &id);
    }
    let state = state.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("acp-clean".into())
        .spawn(move || {
            wake_sleepers(&state);
            let Ok(reg) = crate::registry::Registry::open(&state) else {
                return;
            };
            let known = |id: &str| {
                load_meta(&acp_dir(&state).join(id)).is_some()
                    || !matches!(crate::tasks::get(&reg, id), Err((404, _)))
            };
            let n = clean_folders(&state, &known);
            if n > 0 {
                crate::dlog::line("info", &format!("acp: removed {n} unused session folders"));
            }
        });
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
    fn running(&self) -> bool {
        lock(&self.exit.0).is_none()
    }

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

fn add_reply(reply: &mut String, t: &str) -> bool {
    let over = reply.len() + t.len() > REPLY_CAP;
    let mut n = t.len().min(REPLY_CAP.saturating_sub(reply.len()));
    while !t.is_char_boundary(n) {
        n -= 1;
    }
    reply.push_str(&t[..n]);
    over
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
    reply_cut: bool,
    stop: Option<String>,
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
    log_bytes: usize,
    log_retry_ms: i64,
    sizes: VecDeque<usize>,
    bytes: usize,
    meta: Meta,
    updated_ms: i64,
    log: Option<std::fs::File>,
    unlogged: Option<u64>,
    pending: Vec<Value>,
    pending_from: u64,
    turn_error: Option<String>,
    refused: bool,
    acted: bool,
    again: bool,
    asked_ms: i64,
    asleep: Option<bool>,
    announced: Option<Value>,
    removed: bool,
    /// The start whose first message `send_when_ready` still has to send: no other one goes first.
    preparing: Option<u64>,
    awaiting: bool,
}

impl Inner {
    fn new_question(&mut self) {
        self.asked_ms = now_ms().max(self.asked_ms + 1);
    }

    fn active(&self) -> bool {
        self.busy
            || self.preparing.is_some()
            || !self.perms.is_empty()
            || self.proc == Proc::Starting
    }

    fn has_auth_methods(&self) -> bool {
        self.meta
            .auth_methods
            .as_array()
            .is_some_and(|a| !a.is_empty())
    }

    fn answered_since(&self, seq: u64) -> bool {
        self.events
            .iter()
            .rev()
            .take_while(|e| e["seq"].as_u64() >= Some(seq))
            .any(|e| {
                matches!(
                    e["update"]["sessionUpdate"].as_str(),
                    Some(
                        "agent_message_chunk"
                            | "agent_thought_chunk"
                            | "tool_call"
                            | "tool_call_update"
                            | "plan"
                    )
                )
            })
    }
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
    pending_saved: AtomicBool,
}

const SEED_CAP: usize = 24 << 10;
const SEED_MSG: usize = 4 << 10;

fn unsent(pending: &[Value]) -> Option<String> {
    (!pending.is_empty()).then(|| text_of(pending))
}

fn text_of(blocks: &[Value]) -> String {
    blocks
        .iter()
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn transcript(events: &VecDeque<Value>, before: u64) -> Option<String> {
    let mut turns: Vec<String> = Vec::new();
    let taken_back: Vec<(u64, u64)> = events
        .iter()
        .filter(|e| e["t"] == "taken_back")
        .filter_map(|e| Some((e["from"].as_u64()?, e["seq"].as_u64()?)))
        .collect();
    for e in events {
        let seq = e["seq"].as_u64().unwrap_or(0);
        let unsent = seq >= before || taken_back.iter().any(|(a, b)| (*a..*b).contains(&seq));
        if e["t"] == "prompt" && unsent {
            continue;
        }
        let (who, text) = match e["t"].as_str() {
            Some("prompt") => (
                "User",
                e["content"]
                    .as_array()
                    .map(|b| text_of(b))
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

static QUIET: (AtomicU64, Mutex<()>, Condvar) = (AtomicU64::new(0), Mutex::new(()), Condvar::new());
static HOLD: AtomicBool = AtomicBool::new(false);

fn held() -> Res<()> {
    if HOLD.load(Ordering::SeqCst) {
        return Err((
            503,
            "Overseer is updating, send it again in a moment".into(),
        ));
    }
    Ok(())
}

fn make_room() {
    if LIVE.load(Ordering::SeqCst) < live_cap() {
        return;
    }
    let oldest = all()
        .into_iter()
        .filter_map(|s| {
            let g = s.inner();
            let at = (g.proc == Proc::Auth && !g.busy).then_some(g.updated_ms)?;
            drop(g);
            Some((at, s))
        })
        .min_by_key(|(at, _)| *at);
    if let Some((_, s)) = oldest {
        s.emit(json!({"t": "notice", "message": "the agent was still waiting for a sign-in and made room for another one; resume it to sign in"}));
        s.stop();
    }
}

fn all() -> Vec<Arc<Session>> {
    lock(sessions()).values().cloned().collect()
}

pub fn active() -> usize {
    all().iter().filter(|s| s.active()).count()
}

pub fn wait_quiet() {
    loop {
        let seen = QUIET.0.load(Ordering::SeqCst);
        if active() == 0 {
            return;
        }
        let g = lock(&QUIET.1);
        drop(
            QUIET
                .2
                .wait_while(g, |_| QUIET.0.load(Ordering::SeqCst) == seen)
                .unwrap_or_else(|e| e.into_inner()),
        );
    }
}

pub fn hold() -> bool {
    HOLD.store(true, Ordering::SeqCst);
    if active() == 0 {
        return true;
    }
    release();
    false
}

pub fn release() {
    HOLD.store(false, Ordering::SeqCst);
    for s in all() {
        if s.inner().asleep.is_some() {
            s.wake();
        } else if !s.inner().refused {
            s.flush();
        }
    }
}

fn wake_sleepers(state: &Path) {
    let Ok(rd) = std::fs::read_dir(acp_dir(state)) else {
        return;
    };
    for e in rd.flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        if load_meta(&e.path()).is_none_or(|m| m["lastState"] != "auth") {
            continue;
        }
        if let Ok(s) = get(state, &id) {
            s.wake();
        }
    }
}

pub fn stop_idle(within: Duration) {
    let mut conns = vec![];
    for s in all().iter().filter(|s| !s.is_stopped()) {
        let asleep = {
            let mut g = s.inner();
            if g.proc == Proc::Auth {
                g.asleep = Some(g.late_auth);
            }
            g.asleep.is_some()
        };
        if !asleep {
            s.emit(json!({"t": "notice", "message": "the agent was stopped to update Overseer; it restarts on the next prompt"}));
        }
        let conn = s.halt(&mut s.inner());
        conns.extend(conn.clone());
        s.end(conn);
    }
    let end = std::time::Instant::now() + within;
    while conns.iter().any(|c| !c.reaped.load(Ordering::SeqCst)) && std::time::Instant::now() < end
    {
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Session {
    fn wake(self: &Arc<Self>) {
        let claimed = {
            let mut g = self.inner();
            if g.asleep.is_none() {
                return;
            }
            self.claim_locked(&mut g)
        };
        if let Err((_, e)) = claimed.and_then(|c| self.boot(c)) {
            crate::dlog::line("warn", &format!("acp {}: not started again: {e}", self.id));
        }
    }

    fn active(&self) -> bool {
        self.inner().active()
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        lock(&self.inner)
    }

    fn push(&self, g: &mut Inner, mut ev: Value) -> u64 {
        let seq = g.next_seq;
        g.next_seq += 1;
        ev["seq"] = json!(seq);
        ev["at"] = json!(now_ms());
        let line = format!("{ev}\n");
        self.log_event(g, seq, &line);
        g.bytes += line.len();
        g.sizes.push_back(line.len());
        g.events.push_back(ev);
        while g.events.len() > KEEP_EVENTS || (g.bytes > KEEP_BYTES && g.events.len() > 1) {
            g.events.pop_front();
            g.bytes -= g.sizes.pop_front().unwrap_or(0);
        }
        if g.log.is_some() && (g.log_lines > KEEP_EVENTS * 3 || g.log_bytes > LOG_CAP) {
            self.rotate_log(g);
        }
        g.updated_ms = now_ms();
        self.announce(g);
        self.cv.notify_all();
        seq
    }

    fn unpush(&self, g: &mut Inner, seq: u64) {
        g.events.pop_back();
        g.bytes -= g.sizes.pop_back().unwrap_or(0);
        g.next_seq = seq;
        g.unlogged = g.unlogged.filter(|n| *n < seq);
    }

    fn log_event(&self, g: &mut Inner, seq: u64, line: &str) {
        if g.removed {
            return;
        }
        let from = *g.unlogged.get_or_insert(seq);
        if g.log.is_none() && now_ms() >= g.log_retry_ms {
            g.log = open_log(&self.dir);
        }
        let mut lines: String = if from < seq && g.log.is_some() {
            g.events
                .iter()
                .filter(|e| e["seq"].as_u64() >= Some(from))
                .map(|e| format!("{e}\n"))
                .collect()
        } else {
            String::new()
        };
        lines.push_str(line);
        if g.log
            .as_mut()
            .is_some_and(|f| f.write_all(lines.as_bytes()).is_ok())
        {
            g.unlogged = None;
            g.log_lines += lines.matches('\n').count();
            g.log_bytes += lines.len();
        } else {
            g.log = None;
            g.log_retry_ms = now_ms() + LOG_RETRY_MS;
        }
    }

    fn rotate_log(&self, g: &mut Inner) {
        let path = self.dir.join("events.jsonl");
        let tmp = self.dir.join("events.jsonl.tmp");
        let body: String = g.events.iter().map(|e| format!("{e}\n")).collect();
        if std::fs::write(&tmp, &body).is_err() {
            let _ = std::fs::remove_file(&tmp);
            g.log_lines = 0;
            g.log_bytes = 0;
            return;
        }
        let old = self.dir.join(OLD_LOG);
        let copy = self.dir.join(OLD_LOG_TMP);
        let _ = std::fs::remove_file(&copy);
        let kept = std::fs::hard_link(&path, &copy)
            .or_else(|_| std::fs::copy(&path, &copy).map(|_| ()))
            .and_then(|()| std::fs::rename(&copy, &old));
        if let Err(e) = kept {
            let _ = std::fs::remove_file(&copy);
            let _ = std::fs::remove_file(&tmp);
            g.log_lines = 0;
            g.log_bytes = 0;
            let msg = format!("acp {}: the log is not shortened, no copy: {e}", self.id);
            return crate::dlog::line("warn", &msg);
        }
        if std::fs::rename(&tmp, &path).is_ok() {
            g.log = open_log(&self.dir);
        }
        g.log_lines = g.events.len();
        g.log_bytes = body.len();
    }

    fn announce(&self, g: &mut Inner) {
        if !g.active() {
            QUIET.0.fetch_add(1, Ordering::SeqCst);
            drop(lock(&QUIET.1));
            QUIET.2.notify_all();
        }
        if g.removed {
            return;
        }
        let row = self.row(g);
        let mut sig = row.clone();
        sig["updatedAt"] = Value::Null;
        if g.announced.as_ref() == Some(&sig) {
            return;
        }
        g.announced = Some(sig);
        crate::board::publish("acp.updated", json!({"session": row}));
    }

    fn row(&self, g: &Inner) -> Value {
        json!({
            "id": self.id,
            "agent": self.entry.id,
            "name": self.entry.name,
            "cwd": self.cwd.to_string_lossy(),
            "parent": self.parent,
            "state": Session::state_name(g),
            "needsInput": !g.perms.is_empty(),
            "ask": (!g.perms.is_empty() || g.proc == Proc::Auth).then_some(g.asked_ms),
            "error": g.error,
            "turnError": g.turn_error,
            "stopReason": g.stop,
            "title": g.meta.title,
            "createdAt": self.created_ms,
            "updatedAt": g.updated_ms,
        })
    }

    fn end_turn(&self, g: &mut Inner, stop: &str, error: Option<String>) {
        if !g.busy {
            return;
        }
        g.busy = false;
        let text = g.reply.clone();
        let mut ev = json!({"t": "turn_end", "turn": g.turn, "stopReason": stop, "text": text});
        if g.reply_cut {
            ev["cut"] = json!(true);
        }
        g.stop = Some(stop.to_string());
        g.refused = !g.pending.is_empty() && error.is_some() && g.proc == Proc::Ready;
        if g.pending.is_empty() || g.refused {
            g.turn_error = error.clone();
        }
        if !g.pending.is_empty() {
            ev["unsent"] = json!(true);
        }
        if let Some(e) = error {
            ev["error"] = json!(e);
        }
        self.push(g, ev);
    }

    fn emit(&self, ev: Value) {
        let mut g = self.inner();
        self.push(&mut g, ev);
    }

    fn set_proc(&self, g: &mut Inner, p: Proc, error: Option<String>) {
        g.proc = p;
        if !matches!(p, Proc::Starting | Proc::Ready) {
            g.preparing = None;
        }
        if p == Proc::Auth && !g.again {
            g.new_question();
        }
        if p != Proc::Auth {
            g.late_auth = false;
            g.again = false;
        }
        if p == Proc::Failed {
            g.asleep = None;
        }
        if matches!(p, Proc::Stopped | Proc::Failed) {
            self.cancel_perms(g);
            for (_, t) in g.terms.drain() {
                t.kill();
            }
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
        if matches!(p, Proc::Stopped | Proc::Failed | Proc::Auth) {
            self.save_locked(g);
        }
    }

    fn conn(&self) -> Option<Arc<Conn>> {
        lock(&self.conn).clone()
    }

    fn state_name(g: &Inner) -> &'static str {
        if g.busy && g.proc == Proc::Ready {
            "busy"
        } else if g.preparing.is_some() {
            Proc::Starting.name()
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
            "turnError": g.turn_error,
            "stopReason": g.stop,
            "unsent": unsent(&g.pending),
            "awaiting": g.awaiting.then_some(true),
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
            "replyCut": g.reply_cut.then_some(true),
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
        self.save_locked(&g);
    }

    fn save_locked(&self, g: &Inner) -> bool {
        if !g.removed {
            if !self.write_meta(&self.meta_value(g)) {
                return false;
            }
            self.pending_saved
                .store(!g.pending.is_empty(), Ordering::SeqCst);
        }
        true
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
            "awaiting": g.awaiting,
            "pending": g.pending,
            "pendingFrom": g.pending_from,
            "capabilities": g.meta.caps,
            "agentInfo": g.meta.agent_info,
            "authMethods": g.meta.auth_methods,
            "error": g.error,
            "turnError": g.turn_error,
            "stopReason": g.stop,
            "lastState": match g.proc {
                Proc::Failed => "failed",
                _ if g.asleep.is_some() || g.proc == Proc::Auth => "auth",
                _ => "stopped",
            },
            "lateAuth": g.asleep.unwrap_or(g.late_auth),
            "askedAt": g.asked_ms,
            "createdAt": self.created_ms,
            "updatedAt": g.updated_ms,
        })
    }

    fn write_meta(&self, v: &Value) -> bool {
        static N: AtomicU64 = AtomicU64::new(0);
        let tmp = self.dir.join(format!(
            "meta.json.{}.tmp",
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let ok = std::fs::write(&tmp, v.to_string()).is_ok()
            && std::fs::rename(&tmp, self.meta_file()).is_ok();
        if !ok {
            let _ = std::fs::remove_file(&tmp);
        }
        ok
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
            Some("agent_message_chunk") if g.busy && !g.replay && !g.reply_cut => {
                if let Some(t) = u["content"]["text"].as_str() {
                    g.reply_cut = add_reply(&mut g.reply, t);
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

    fn permission(&self, conn: &Arc<Conn>, p: &Value) -> Result<Value, Rpc> {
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
            let current = self.conn().is_some_and(|c| Arc::ptr_eq(&c, conn))
                && !conn.dead.load(Ordering::SeqCst);
            if !current
                || matches!(g.proc, Proc::Stopped | Proc::Failed)
                || g.perms.len() >= MAX_PERMS
            {
                return Ok(json!({"outcome": {"outcome": "cancelled"}}));
            }
            g.next_perm += 1;
            g.new_question();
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
            .env("PATH", crate::shellenv::path())
            .env(crate::tasks::ID_ENV, &self.id);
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
            g.acted |= matches!(
                method.as_str(),
                "session/request_permission" | "fs/write_text_file" | "terminal/create"
            );
        }
        let spawned = std::thread::Builder::new().name("acp-req".into()).spawn({
            let conn = conn.clone();
            let id = id.clone();
            move || {
                let r = match method.as_str() {
                    "session/request_permission" => {
                        conn.asking.fetch_add(1, Ordering::SeqCst);
                        let r = me.permission(&conn, &params);
                        conn.answered.store(conn.age_ms(), Ordering::SeqCst);
                        conn.asking.fetch_sub(1, Ordering::SeqCst);
                        r
                    }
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
        if was == Proc::Failed {
            let error = g.error.clone();
            return self.end_turn(&mut g, "error", error);
        }
        if stopping || was == Proc::Stopped {
            self.end_turn(&mut g, "cancelled", None);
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
        self.end_turn(&mut g, "error", Some(msg.clone()));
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
        let cwd = match launch.source {
            acp_catalog::Source::Npx => npx_dir(&self.dir)?,
            _ => self.cwd.clone(),
        };
        let mut c = Command::new(&launch.program);
        c.args(&launch.args)
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PATH", path)
            .env(acp_catalog::SESSION_DIR, &self.cwd)
            .env(crate::tasks::ID_ENV, &self.id);
        for (k, v) in self.entry.env {
            c.env(k, v);
        }
        let mut child = spawn_guarded(&launch.program, &launch.args, c, Stdio::piped())
            .map_err(|e| format!("cannot start {}: {e}", launch.program))?;
        let pid = child.id();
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
            asking: AtomicUsize::new(0),
            answered: AtomicU64::new(0),
            guarded: GUARDED,
            pid,
        });
        let gen = {
            let mut g = self.inner();
            if g.proc != Proc::Starting || g.boot != epoch {
                drop(g);
                kill_agent(pid);
                let _ = child.wait();
                return Err(String::new());
            }
            g.gen += 1;
            g.stopping = false;
            *lock(&self.conn) = Some(conn.clone());
            g.gen
        };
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

    fn new_session(&self, conn: &Arc<Conn>, base: Value) -> Result<(String, Value), CallError> {
        let plain = base["mcpServers"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
            .then(|| {
                let mut p = base.clone();
                p["mcpServers"] = json!([]);
                p
            });
        let r = match (conn.call_open("session/new", base), plain) {
            (Err(CallError::Rpc(c, _, _)), Some(p)) if c != AUTH_REQUIRED => {
                crate::dlog::line(
                    "warn",
                    &format!(
                        "acp {}: session/new refused the MCP server, retrying without",
                        self.id
                    ),
                );
                conn.call_open("session/new", p)
            }
            (r, _) => r,
        };
        r.map(|v| (v["sessionId"].as_str().unwrap_or_default().to_string(), v))
    }

    fn fail(&self, msg: String) {
        let mut g = self.inner();
        self.end_turn(&mut g, "error", Some(msg.clone()));
        self.set_proc(&mut g, Proc::Failed, Some(msg));
    }

    fn fail_at(&self, epoch: u64, msg: String) {
        let mut g = self.inner();
        if g.boot != epoch || !matches!(g.proc, Proc::Starting | Proc::Auth) {
            return;
        }
        self.end_turn(&mut g, "error", Some(msg.clone()));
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
        let _ = std::thread::Builder::new()
            .name("acp-idle".into())
            .spawn(move || loop {
                let g = me.inner();
                let since = now_ms().saturating_sub(g.updated_ms).max(0) as u64;
                let left = after.saturating_sub(Duration::from_millis(since));
                let wait = left.max(Duration::from_millis(10)).min(after);
                let (g, r) = me
                    .cv
                    .wait_timeout_while(g, wait, |g| {
                        g.idle_gen == mine && g.proc == Proc::Ready
                    })
                    .unwrap_or_else(|e| e.into_inner());
                if !r.timed_out() || g.busy || !g.perms.is_empty() {
                    return;
                }
                if g.preparing.is_some() || g.terms.values().any(Term::running) {
                    drop(g);
                    std::thread::sleep(BACKGROUND_CHECK.min(after));
                    continue;
                }
                if now_ms().saturating_sub(g.updated_ms) < after.as_millis() as i64 {
                    continue;
                }
                let mut g = g;
                me.push(&mut g, json!({"t": "notice", "message": "the agent was stopped after being idle; it restarts on the next prompt"}));
                let conn = me.halt(&mut g);
                drop(g);
                return me.end(conn);
            });
    }

    fn arm_idle_busy(&self) {
        self.inner().idle_gen += 1;
    }

    fn claim_locked(&self, g: &mut Inner) -> Res<Option<u64>> {
        if g.removed {
            return Err((404, format!("no ACP session {}", self.id)));
        }
        held()?;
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
        g.refused = false;
        self.set_proc(g, Proc::Starting, None);
        Ok(Some(g.boot))
    }

    fn claim(&self) -> Res<Option<u64>> {
        if self.is_stopped() {
            make_room();
        }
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
        let init = conn.call_open("initialize", self.init_params());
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
        epoch: u64,
    ) -> Result<(String, Value), CallError> {
        {
            let mut g = self.inner();
            if g.boot != epoch {
                return Err(CallError::Closed);
            }
            g.abandoned = g.acp_id.take();
            g.replay = false;
            let before = if g.pending.is_empty() {
                u64::MAX
            } else {
                g.pending_from
            };
            g.seed = transcript(&g.events, before);
        }
        self.new_session(conn, base)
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
                        self.fresh(conn, base, epoch)
                    }
                }
            }
            Some(_) => {
                notice = Some(
                    "the agent cannot reload sessions; started a fresh context with the earlier conversation attached to your next message"
                        .into(),
                );
                self.fresh(conn, base, epoch)
            }
            None => self.new_session(conn, base),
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
                    if g.asleep.take() == Some(true) {
                        g.again = true;
                        self.set_proc(&mut g, Proc::Auth, None);
                        g.late_auth = true;
                        self.save_locked(&g);
                        return;
                    }
                    self.set_proc(&mut g, Proc::Ready, None);
                    drop(g);
                    self.arm_idle();
                }
                self.save();
                self.flush();
            }
            Err(CallError::Rpc(c, m, d)) if auth_shaped(c, &m, &d) => {
                let mut g = self.inner();
                if g.boot == epoch && g.proc == Proc::Starting {
                    g.again = g.asleep.take().is_some();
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
            held()?;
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
        let r = conn.call_open("authenticate", json!({"methodId": method}));
        if let Err(e) = r {
            let mut g = self.inner();
            if g.proc == Proc::Starting && g.boot == epoch {
                self.set_proc(&mut g, Proc::Auth, Some(e.text()));
                g.late_auth = resume_open;
                self.save_locked(&g);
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
            if ours {
                self.flush();
            }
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
        if self.is_stopped() {
            make_room();
        }
        self.prompt_with(blocks, None)
    }

    fn prompt_with(self: &Arc<Self>, blocks: Vec<Value>, first_of: Option<u64>) -> Res<Value> {
        let (turn, claimed) = {
            let mut g = self.inner();
            if g.removed {
                return Err((404, format!("no ACP session {}", self.id)));
            }
            if first_of.is_some() && g.preparing != first_of {
                return Err((409, "the agent was stopped".into()));
            }
            if first_of.is_none() && g.preparing.is_some() {
                return Err((409, "the agent is still starting".into()));
            }
            if g.busy {
                return Err((409, "the agent is already working on a prompt".into()));
            }
            match g.proc {
                Proc::Starting => return Err((409, "the agent is still starting".into())),
                Proc::Auth => return Err((409, "the agent needs authentication".into())),
                _ => {}
            }
            held()?;
            let claimed = self.claim_locked(&mut g)?;
            g.preparing = None;
            self.accept(&mut g, blocks);
            (g.turn, claimed)
        };
        self.spawn_turn(turn, claimed)?;
        Ok(json!({"turn": turn}))
    }

    fn accept(&self, g: &mut Inner, blocks: Vec<Value>) {
        g.busy = true;
        g.awaiting = false;
        g.turn += 1;
        g.reply.clear();
        g.reply_cut = false;
        g.stop = None;
        g.turn_error = None;
        g.refused = false;
        if g.pending.is_empty() {
            g.pending_from = g.next_seq;
        }
        g.pending.extend(blocks.iter().cloned());
        let turn = g.turn;
        self.push(g, json!({"t": "prompt", "turn": turn, "content": blocks}));
        self.save_locked(g);
    }

    fn spawn_turn(self: &Arc<Self>, turn: u64, claimed: Option<u64>) -> Res<()> {
        let me = self.clone();
        std::thread::Builder::new()
            .name("acp-turn".into())
            .spawn(move || me.run_turn(turn, claimed))
            .map(|_| ())
            .map_err(|e| {
                let mut g = self.inner();
                self.end_turn(&mut g, "error", Some(e.to_string()));
                if claimed.is_some() {
                    self.set_proc(&mut g, Proc::Failed, Some(e.to_string()));
                }
                (500, e.to_string())
            })
    }

    fn first_prompt(self: &Arc<Self>, blocks: Vec<Value>) {
        let turn = {
            let mut g = self.inner();
            self.accept(&mut g, blocks);
            g.turn
        };
        let _ = self.spawn_turn(turn, None);
    }

    fn flush(self: &Arc<Self>) {
        let turn = {
            let mut g = self.inner();
            if g.busy
                || g.preparing.is_some()
                || g.pending.is_empty()
                || g.proc != Proc::Ready
                || held().is_err()
            {
                return;
            }
            g.busy = true;
            g.reply.clear();
            g.reply_cut = false;
            g.stop = None;
            g.turn_error = None;
            self.sent_turn.store(0, Ordering::SeqCst);
            self.cancel_turn.store(0, Ordering::SeqCst);
            let turn = g.turn;
            self.push(&mut g, json!({"t": "sent", "turn": turn}));
            turn
        };
        let _ = self.spawn_turn(turn, None);
    }

    fn run_turn(self: &Arc<Self>, turn: u64, claimed: Option<u64>) {
        let late = std::cell::Cell::new(None::<String>);
        let finish = |stop: &str, error: Option<String>| {
            let mut g = self.inner();
            if !g.busy || g.turn != turn {
                return;
            }
            let has_methods = g.has_auth_methods();
            let auth = match (late.take(), has_methods, g.proc) {
                (Some(m), true, Proc::Ready) => {
                    g.proc = Proc::Auth;
                    Some(m)
                }
                _ => None,
            };
            self.end_turn(&mut g, stop, error);
            if let Some(m) = auth {
                self.set_proc(&mut g, Proc::Auth, Some(m));
                g.late_auth = true;
                self.save_locked(&g);
                return;
            }
            drop(g);
            self.arm_idle();
        };
        self.arm_idle_busy();
        if let Some(epoch) = claimed {
            self.run_boot(epoch);
        }
        {
            let mut g = self.inner();
            loop {
                let (next, r) = self
                    .cv
                    .wait_timeout_while(g, init_timeout() * 2, |g| g.proc == Proc::Starting)
                    .unwrap_or_else(|e| e.into_inner());
                g = next;
                if !r.timed_out() || g.perms.is_empty() {
                    break;
                }
            }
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
        let (sid, seed, blocks, from) = {
            let mut g = self.inner();
            if g.pending.is_empty() {
                drop(g);
                return finish("cancelled", None);
            }
            let blocks = std::mem::take(&mut g.pending);
            let seed = g.seed.take();
            g.acted = false;
            // A message that stays stored as unsent would go out a second time after a restart.
            if !self.save_locked(&g) && self.pending_saved.load(Ordering::SeqCst) {
                g.pending = blocks;
                g.seed = seed;
                drop(g);
                return finish(
                    "error",
                    Some("Overseer cannot write to its disk, so the message was not sent".into()),
                );
            }
            (
                g.acp_id.clone().unwrap_or_default(),
                seed,
                blocks,
                g.next_seq,
            )
        };
        let sent = match &seed {
            Some(c) => with_context(&blocks, c),
            None => blocks.clone(),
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
            Wait::Fixed,
        ) {
            Ok(v) => {
                let stop = v["stopReason"].as_str().unwrap_or("end_turn").to_string();
                finish(&stop, None)
            }
            Err(CallError::Closed) => {
                let g = self.inner();
                let (mut g, _) = self
                    .cv
                    .wait_timeout_while(g, Duration::from_secs(1), |g| {
                        g.busy && g.turn == turn && g.proc == Proc::Ready
                    })
                    .unwrap_or_else(|e| e.into_inner());
                g.seed = seed;
                let stopped = g.proc == Proc::Stopped && g.error.is_none();
                drop(g);
                if stopped {
                    finish("cancelled", None);
                } else {
                    finish("error", Some(CallError::Closed.text()));
                }
            }
            Err(e) => {
                let auth = is_auth_error(&e);
                let cancelled;
                {
                    let mut g = self.inner();
                    g.seed = seed;
                    cancelled = self.cancel_turn.load(Ordering::SeqCst) == turn;
                    let unread = matches!(e, CallError::Write(_))
                        || (auth && !g.acted && !g.answered_since(from));
                    if cancelled && matches!(e, CallError::Write(_)) {
                        let from = g.pending_from;
                        self.push(
                            &mut g,
                            json!({"t": "taken_back", "turn": turn, "from": from}),
                        );
                    }
                    if unread && !cancelled {
                        g.pending = blocks;
                        if !g.busy {
                            let turn = g.turn;
                            self.push(
                                &mut g,
                                json!({"t": "turn_end", "turn": turn, "stopReason": "error", "unsent": true, "error": e.text()}),
                            );
                        }
                    }
                }
                if auth {
                    late.set(Some(e.text()));
                }
                if cancelled {
                    finish("cancelled", None);
                } else {
                    finish("error", Some(e.text()));
                }
            }
        }
        self.save();
    }

    /// Drops what the agent has not read yet, so the turn in progress ends as cancelled.
    fn take_back(&self) -> Res<(bool, u64, Option<String>, Option<String>)> {
        let mut g = self.inner();
        self.cancel_perms(&mut g);
        let back = unsent(&g.pending);
        if back.is_some() {
            let blocks = std::mem::take(&mut g.pending);
            let stored = !self.save_locked(&g) && self.pending_saved.load(Ordering::SeqCst);
            let turn = g.turn;
            let from = g.pending_from;
            let seq = self.push(
                &mut g,
                json!({"t": "taken_back", "turn": turn, "from": from}),
            );
            // With neither file written the message would be back, and go out, after a restart.
            if stored && g.unlogged.is_some() {
                self.unpush(&mut g, seq);
                g.pending = blocks;
                self.announce(&mut g);
                return Err((
                    507,
                    "Overseer cannot write to its disk, so the message cannot be taken back yet"
                        .into(),
                ));
            }
        }
        if g.busy {
            self.cancel_turn.store(g.turn, Ordering::SeqCst);
        }
        Ok((g.busy, g.turn, g.acp_id.clone(), back))
    }

    /// For an agent that is to be stopped anyway: unlike `cancel`, it does not wait for one that no longer reads.
    pub fn discard(&self) {
        let _ = self.take_back();
        self.stop();
    }

    /// Reserves a session that is starting for the message of `send_when_ready`, and returns the start it belongs to.
    pub fn prepare(&self) -> u64 {
        let mut g = self.inner();
        self.await_message(&mut g);
        g.boot
    }

    /// The title of a delegated session until its agent gives one.
    pub fn set_title(&self, title: &str) {
        let mut g = self.inner();
        if g.meta.title.is_none() && !title.is_empty() {
            g.meta.title = Some(title.chars().take(200).collect());
            self.save_locked(&g);
            self.announce(&mut g);
        }
    }

    fn await_message(&self, g: &mut Inner) {
        // What the agent said before does not answer the message that is on its way.
        g.awaiting = true;
        g.stop = None;
        g.turn_error = None;
        g.reply.clear();
        g.reply_cut = false;
        if matches!(g.proc, Proc::Starting | Proc::Ready) && !g.busy {
            g.preparing = Some(g.boot);
        }
        self.save_locked(g);
    }

    /// Runs `ready` once the agent has started, then sends it the message. The session counts as starting until then.
    /// False when that takes longer than `within`: it goes on by itself.
    pub fn send_when_ready(
        self: &Arc<Self>,
        boot: u64,
        within: Duration,
        text: String,
        ready: impl FnOnce(&Arc<Session>) -> Res<()> + Send + 'static,
    ) -> Res<bool> {
        if self.started(boot, Some(within)) {
            return self.sent_when_ready(boot, &text, ready).map(|_| true);
        }
        let me = self.clone();
        std::thread::Builder::new()
            .name("acp-delegate".into())
            .spawn(move || {
                me.started(boot, None);
                if let Err((_, e)) = me.sent_when_ready(boot, &text, ready) {
                    me.abandon(boot, e);
                }
            })
            .map_err(|e| {
                self.abandon(boot, e.to_string());
                (500, e.to_string())
            })?;
        Ok(false)
    }

    fn sent_when_ready(
        self: &Arc<Self>,
        boot: u64,
        text: &str,
        ready: impl FnOnce(&Arc<Session>) -> Res<()>,
    ) -> Res<()> {
        {
            let g = self.inner();
            if g.preparing != Some(boot) || g.proc != Proc::Ready {
                let why = match g.proc {
                    Proc::Auth => "it needs the user to sign in",
                    Proc::Failed => "it did not become ready",
                    _ => "it was stopped",
                };
                let why = g.error.as_deref().unwrap_or(why);
                return Err((502, format!("{} did not start: {why}", self.entry.name)));
            }
        }
        ready(self)
            .and_then(|_| self.send_reserved(boot, text))
            .inspect_err(|(_, e)| self.abandon(boot, e.clone()))
    }

    /// Ends the start `boot` without its message, unless the session was stopped or started again since.
    fn abandon(&self, boot: u64, why: String) {
        let conn = {
            let mut g = self.inner();
            if g.boot != boot
                || g.busy
                || matches!(g.proc, Proc::Stopped | Proc::Failed | Proc::Auth)
            {
                return;
            }
            let conn = self.halt(&mut g);
            self.set_proc(&mut g, Proc::Failed, Some(why));
            conn
        };
        self.end(conn);
    }

    /// False when the agent is still starting after `within`. A start always ends, by its own limits.
    fn started(&self, boot: u64, within: Option<Duration>) -> bool {
        let until = within.map(|w| std::time::Instant::now() + w);
        let mut g = self.inner();
        while g.proc == Proc::Starting && g.preparing == Some(boot) {
            let left = until.map_or(BACKGROUND_CHECK, |u| {
                u.saturating_duration_since(std::time::Instant::now())
            });
            if left.is_zero() {
                return false;
            }
            g = self
                .cv
                .wait_timeout(g, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        true
    }

    pub fn cancel(&self) -> Res<Value> {
        let (busy, turn, id, back) = self.take_back()?;
        if busy && self.sent_turn.load(Ordering::SeqCst) == turn {
            if let (Some(c), Some(id)) = (self.conn(), id) {
                // An agent that stopped reading would hold this request for as long as it lives.
                let (tx, rx) = channel();
                let _ = std::thread::Builder::new()
                    .name("acp-cancel".into())
                    .spawn(move || {
                        c.notify("session/cancel", json!({"sessionId": id}));
                        let _ = tx.send(());
                    });
                let _ = rx.recv_timeout(CANCEL_WAIT);
            }
        }
        let mut v = json!({"ok": true, "cancelling": busy});
        if let Some(t) = back {
            v["unsent"] = json!(t);
        }
        Ok(v)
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
        let conn = {
            let mut g = self.inner();
            g.asleep = None;
            self.halt(&mut g)
        };
        self.end(conn);
    }

    fn halt(&self, g: &mut Inner) -> Option<Arc<Conn>> {
        g.stopping = true;
        g.gen += 1;
        self.cancel_perms(g);
        for (_, t) in g.terms.drain() {
            t.kill();
        }
        if g.proc != Proc::Stopped {
            self.set_proc(g, Proc::Stopped, None);
        }
        self.conn()
    }

    fn end(&self, conn: Option<Arc<Conn>>) {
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
        let start = g
            .events
            .partition_point(|e| e["seq"].as_u64().unwrap_or(0) <= after);
        let mut size = 0;
        let out: Vec<Value> = g
            .events
            .iter()
            .zip(&g.sizes)
            .skip(start)
            .take(PAGE)
            .take_while(|(_, n)| {
                let first = size == 0;
                size += *n;
                first || size <= PAGE_BYTES
            })
            .map(|(e, _)| e.clone())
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

    /// Starts a stopped agent for the message of `send_when_ready`, and returns that start.
    pub fn revive(self: &Arc<Self>) -> Res<u64> {
        make_room();
        let boot = {
            let mut g = self.inner();
            let Some(boot) = self.claim_locked(&mut g)? else {
                return Err((409, "the agent is already starting or working".into()));
            };
            self.await_message(&mut g);
            boot
        };
        self.boot(Some(boot))?;
        Ok(boot)
    }

    /// Keeps an idle agent free for one message; None when it has to be started first.
    pub fn reserve(&self) -> Res<Option<u64>> {
        let mut g = self.inner();
        if g.preparing.is_some() || g.proc == Proc::Starting {
            return Err((
                409,
                format!(
                    "{} is still starting: wait for it with await_task, then send this again",
                    self.entry.name
                ),
            ));
        }
        if g.busy {
            return Err((409, "the agent is already working on a prompt".into()));
        }
        match g.proc {
            Proc::Ready => {
                g.preparing = Some(g.boot);
                Ok(g.preparing)
            }
            Proc::Auth => Err((409, "the agent needs authentication".into())),
            _ => Ok(None),
        }
    }

    pub fn release(&self, boot: u64) {
        let mut g = self.inner();
        if g.preparing == Some(boot) {
            g.preparing = None;
            self.announce(&mut g);
        }
    }

    pub fn send_reserved(self: &Arc<Self>, boot: u64, text: &str) -> Res<()> {
        self.prompt_with(vec![json!({"type": "text", "text": text})], Some(boot))
            .map(|_| ())
    }

    fn boot(self: &Arc<Self>, claimed: Option<u64>) -> Res<()> {
        let Some(epoch) = claimed else {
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
        g.busy || g.preparing.is_some() || g.proc == Proc::Starting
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
    let sizes: VecDeque<usize> = events.iter().map(weight).collect();
    let bytes = sizes.iter().sum();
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
        reply_cut: false,
        stop: None,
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
        log_bytes: 0,
        log_retry_ms: 0,
        sizes,
        bytes,
        meta: Meta {
            title,
            ..Meta::default()
        },
        updated_ms: now_ms(),
        log,
        unlogged: None,
        pending: vec![],
        pending_from: 0,
        turn_error: None,
        refused: false,
        acted: false,
        again: false,
        asked_ms: 0,
        asleep: None,
        announced: None,
        removed: false,
        preparing: None,
        awaiting: false,
    }
}

fn weight(ev: &Value) -> usize {
    struct Count(usize);
    impl Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut n = Count(0);
    let _ = serde_json::to_writer(&mut n, ev);
    n.0
}

fn open_log(dir: &Path) -> Option<std::fs::File> {
    use std::io::{Seek, SeekFrom};
    let mut f = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(dir.join("events.jsonl"))
        .ok()?;
    let mut last = *b"\n";
    if f.seek(SeekFrom::End(-1)).is_ok() && f.read_exact(&mut last).is_ok() && last[0] != b'\n' {
        f.write_all(b"\n").ok()?;
    }
    Some(f)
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
    held()?;
    make_room();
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
        pending_saved: AtomicBool::new(false),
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
        m.insert(id.clone(), session.clone());
    }
    if let Err(e) = held() {
        let _ = remove(state, &id);
        return Err(e);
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
    let mut over: usize = m.values().map(|s| s.inner().bytes).sum();
    if m.len() <= KEEP_STOPPED && over <= KEEP_ALL_BYTES {
        return;
    }
    let mut idle: Vec<(i64, String, usize)> = m
        .iter()
        .filter(|(_, s)| Arc::strong_count(s) == 1)
        .filter_map(|(id, s)| {
            let g = s.inner();
            (matches!(g.proc, Proc::Stopped | Proc::Failed) && !g.busy)
                .then(|| (g.updated_ms, id.clone(), g.bytes))
        })
        .collect();
    idle.sort();
    for (_, id, bytes) in idle {
        if m.len() <= KEEP_STOPPED && over <= KEEP_ALL_BYTES {
            break;
        }
        m.remove(&id);
        over -= bytes;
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

type Stamp = (std::time::SystemTime, u64);

fn listed(dir: &Path) -> Option<Value> {
    static ROWS: Mutex<Option<HashMap<PathBuf, (Stamp, Value)>>> = Mutex::new(None);
    let stamp = std::fs::metadata(dir.join("meta.json"))
        .and_then(|m| Ok((m.modified()?, m.len())))
        .ok();
    let mut g = lock(&ROWS);
    let rows = g.get_or_insert_with(HashMap::new);
    let Some(stamp) = stamp else {
        rows.remove(dir);
        return None;
    };
    if let Some((_, row)) = rows.get(dir).filter(|(s, _)| *s == stamp) {
        return Some(row.clone());
    }
    let m = load_meta(dir)?;
    let row = json!({
        "id": dir.file_name().map(|n| n.to_string_lossy()),
        "agent": m["agent"],
        "name": acp_catalog::get(m["agent"].as_str().unwrap_or("")).map(|a| a.name),
        "cwd": m["cwd"],
        "parent": m["parent"],
        "state": if m["lastState"] == "failed" { "failed" } else { "stopped" },
        "error": m["error"],
        "turnError": m["turnError"],
        "stopReason": m["stopReason"],
        "title": m["title"],
        "createdAt": m["createdAt"],
        "updatedAt": m["updatedAt"],
    });
    rows.insert(dir.to_path_buf(), (stamp, row.clone()));
    Some(row)
}

fn is_ours(name: &str) -> bool {
    name.len() == 26 && valid_id(name)
}

fn leftover(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|rd| {
        rd.flatten().all(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n == "events.jsonl"
                || n == OLD_LOG
                || n == OLD_LOG_TMP
                || n == "events.jsonl.tmp"
                || (n.starts_with("meta.json.") && n.ends_with(".tmp"))
        })
    })
}

pub fn clean_folders(state: &Path, known: &dyn Fn(&str) -> bool) -> usize {
    let now = now_ms();
    let Ok(rd) = std::fs::read_dir(acp_dir(state)) else {
        return 0;
    };
    let mut gone = 0;
    for e in rd.flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        if !is_ours(&id) || !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if lock(sessions()).contains_key(&id) {
            continue;
        }
        let dir = e.path();
        let unused = if dir.join("meta.json").exists() {
            load_meta(&dir).is_some_and(|m| {
                m["pending"].as_array().is_none_or(Vec::is_empty)
                    && m["updatedAt"].as_i64().is_some_and(|t| now - t > ORPHAN_MS)
                    && m["parent"].as_str().is_some_and(|p| !known(p))
            })
        } else {
            let at = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
            at.and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d.as_millis() as i64 > ORPHAN_MS)
                && leftover(&dir)
        };
        if unused && remove_folder(state, &id) {
            gone += 1;
        }
    }
    gone
}

fn remove_folder(state: &Path, id: &str) -> bool {
    if acp_dir(state).join(id).join("meta.json").exists() {
        return remove(state, id).is_ok();
    }
    erase(&acp_dir(state).join(id)).is_ok()
}

fn load_meta(dir: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(dir.join("meta.json")).ok()?).ok()
}

fn load_events(dir: &Path) -> (VecDeque<Value>, u64) {
    let mut ev: VecDeque<(Value, usize)> = VecDeque::new();
    let mut next = 1;
    let (mut size, mut bad) = (0, 0u32);
    let Ok(f) = std::fs::File::open(dir.join("events.jsonl")) else {
        return (VecDeque::new(), next);
    };
    let mut r = BufReader::new(f);
    loop {
        let line = match read_line(&mut r, MAX_LINE * 4) {
            Line::Eof => break,
            Line::TooLong => {
                bad += 1;
                continue;
            }
            Line::Text(l) if l.trim().is_empty() => continue,
            Line::Text(l) => l,
        };
        let seq = |v: &Value| v["seq"].as_u64().filter(|n| *n >= next);
        let Some((v, n)) = serde_json::from_str::<Value>(&line)
            .ok()
            .and_then(|v| seq(&v).map(|n| (v, n)))
        else {
            bad += 1;
            continue;
        };
        next = n + 1;
        size += line.len();
        ev.push_back((v, line.len()));
        while ev.len() > KEEP_EVENTS || (size > KEEP_BYTES && ev.len() > 1) {
            size -= ev.pop_front().map_or(0, |e| e.1);
        }
    }
    if bad > 0 {
        crate::dlog::line(
            "warn",
            &format!(
                "acp: skipped {bad} damaged lines of {}, the file is left as it is",
                dir.join("events.jsonl").display()
            ),
        );
    }
    (ev.into_iter().map(|e| e.0).collect(), next)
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
    inner.log_lines = inner.events.len();
    inner.log_bytes = std::fs::metadata(dir.join("events.jsonl")).map_or(0, |m| m.len() as usize);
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
    inner.pending = meta["pending"].as_array().cloned().unwrap_or_default();
    inner.pending_from = meta["pendingFrom"].as_u64().unwrap_or(0);
    inner.asked_ms = meta["askedAt"].as_i64().unwrap_or(0);
    let stored = !inner.pending.is_empty();
    let cut_turn = restore_turn(&mut inner);
    if meta["awaiting"] == true {
        inner.awaiting = true;
        inner.stop = None;
        inner.turn_error = None;
        inner.reply.clear();
        inner.reply_cut = false;
    }
    inner.error = meta["error"].as_str().map(String::from);
    if meta["lastState"] == "failed" {
        inner.proc = Proc::Failed;
    }
    if meta["lastState"] == "auth" {
        inner.asleep = Some(meta["lateAuth"].as_bool().unwrap_or(false));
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
        pending_saved: AtomicBool::new(stored),
    });
    let mut m = lock(sessions());
    evict(&mut m);
    let fresh = !m.contains_key(id);
    if fresh && !s.meta_file().exists() {
        return Err((404, format!("no ACP session {id}")));
    }
    let s = m.entry(id.to_string()).or_insert(s).clone();
    if fresh && cut_turn {
        let mut g = s.inner();
        g.busy = true;
        s.end_turn(
            &mut g,
            "interrupted",
            Some("Overseer restarted while the agent was working".into()),
        );
    }
    if fresh && (cut_turn || !ended_cleanly(&s)) {
        s.emit(json!({"t": "state", "state": "stopped"}));
    }
    drop(m);
    Ok(s)
}

fn restore_turn(g: &mut Inner) -> bool {
    let from = g.pending_from;
    let taken_back = |e: &Value| e["t"] == "taken_back" && e["seq"].as_u64() >= Some(from);
    if g.events.iter().any(taken_back) {
        g.pending.clear();
    }
    let marker = g
        .events
        .iter()
        .rposition(|e| matches!(e["t"].as_str(), Some("prompt" | "sent" | "turn_end")));
    let from = match marker {
        Some(i) if g.events[i]["t"] == "turn_end" => {
            let e = &g.events[i];
            g.reply = e["text"].as_str().unwrap_or("").to_string();
            g.reply_cut = e["cut"] == true;
            g.stop = e["stopReason"].as_str().map(String::from);
            if e["unsent"] != true {
                g.turn_error = e["error"].as_str().map(String::from);
                if e["seq"].as_u64() >= Some(g.pending_from) {
                    g.pending.clear();
                }
            }
            return false;
        }
        Some(i) => i,
        None if g
            .events
            .front()
            .is_some_and(|e| e["seq"].as_u64() > Some(1)) =>
        {
            0
        }
        None => return false,
    };
    let mut reply = String::new();
    let mut cut = false;
    for e in g.events.iter().skip(from) {
        if e["update"]["sessionUpdate"] == "agent_message_chunk" && !cut {
            cut = add_reply(
                &mut reply,
                e["update"]["content"]["text"].as_str().unwrap_or(""),
            );
        }
    }
    g.reply = reply;
    g.reply_cut = cut;
    true
}

fn ended_cleanly(s: &Session) -> bool {
    let g = s.inner();
    match g.events.back() {
        None => true,
        Some(e) => e["t"] == "state" && matches!(e["state"].as_str(), Some("stopped" | "failed")),
    }
}

static STATE: OnceLock<PathBuf> = OnceLock::new();

/// What a message sent by a session is signed with.
pub fn sender_name(id: &str) -> Option<String> {
    let live = lock(sessions()).get(id).map(|s| s.entry.name);
    let name = live.or_else(|| {
        let dir = acp_dir(STATE.get()?).join(id);
        let meta = valid_id(id).then(|| load_meta(&dir))??;
        Some(crate::acp_catalog::get(meta["agent"].as_str()?)?.name)
    })?;
    Some(format!("{name} session"))
}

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

pub fn exists(state: &Path, id: &str) -> bool {
    valid_id(id) && load_meta(&acp_dir(state).join(id)).is_some()
}

/// The agent of every running session and the commands it runs through `terminal/create`.
pub fn roots() -> Vec<(u32, String)> {
    let all: Vec<_> = lock(sessions()).values().cloned().collect();
    let mut out = vec![];
    for s in &all {
        let conn = s.conn().filter(|c| !c.reaped.load(Ordering::SeqCst));
        out.extend(conn.map(|c| (c.pid, s.id.clone())));
        let g = s.inner();
        let running = g.terms.values().filter(|t| t.running());
        out.extend(running.map(|t| (t.pid, s.id.clone())));
    }
    out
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
            out.extend(listed(&e.path()));
        }
    }
    out.sort_by_key(|v| std::cmp::Reverse(v["updatedAt"].as_i64().unwrap_or(0)));
    Value::Array(out)
}

pub fn live() -> Value {
    let mut out: Vec<Value> = all().iter().map(|s| s.row(&s.inner())).collect();
    out.sort_by_key(|v| std::cmp::Reverse(v["updatedAt"].as_i64().unwrap_or(0)));
    Value::Array(out)
}

fn erase(dir: &Path) -> std::io::Result<()> {
    for _ in 0..20 {
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => return Ok(()),
        }
    }
    std::fs::remove_dir_all(dir)
}

pub fn remove(state: &Path, id: &str) -> Res<Value> {
    let found = get(state, id);
    if let Ok(s) = &found {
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
    let mut late = None;
    {
        let mut m = lock(sessions());
        if let Some(s) = found.ok().or_else(|| m.get(id).cloned()) {
            let mut g = s.inner();
            g.removed = true;
            g.log = None;
            drop(g);
            late = Some(s);
        }
        m.remove(id);
        let _ = std::fs::remove_file(acp_dir(state).join(id).join("meta.json"));
    }
    if let Some(s) = late {
        s.stop();
    }
    if let Err(e) = erase(&acp_dir(state).join(id)) {
        crate::dlog::line("warn", &format!("acp {id}: cannot delete its folder: {e}"));
    }
    crate::board::publish("acp.removed", json!({"id": id}));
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
        ("GET", ["v1", "acp", "sessions"]) if r.is_one("live") => Ok((200, live())),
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
                    s.first_prompt(vec![json!({"type": "text", "text": t})]);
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
            asking: AtomicUsize::new(0),
            answered: AtomicU64::new(0),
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
            pending_saved: AtomicBool::new(false),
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
        let (s, c) = fake("perm", "sleep 5");
        let s2 = s.clone();
        s.inner().proc = Proc::Ready;
        let h = std::thread::spawn(move || {
            s2.permission(&c, &json!({"sessionId": "s1", "toolCall": {"toolCallId": "t"}, "options": [{"optionId": "a", "name": "A", "kind": "allow_once"}]}))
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
    fn a_question_of_an_agent_that_was_replaced_is_dropped() {
        let (s, _c) = fake("permold", "sleep 5");
        let (_s2, old) = fake("permold2", "sleep 5");
        s.inner().proc = Proc::Ready;
        let r = s.permission(&old, &json!({"sessionId": "s1", "options": []}));
        assert_eq!(r.unwrap()["outcome"]["outcome"], "cancelled");
        assert_eq!(s.json()["needsInput"], false);
    }

    #[test]
    fn cancel_resolves_pending_permissions_as_cancelled() {
        let (s, c) = fake("permc", "sleep 5");
        s.inner().proc = Proc::Ready;
        let s2 = s.clone();
        let h = std::thread::spawn(move || {
            s2.permission(&c, &json!({"sessionId": "s1", "options": []}))
        });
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
        let t = transcript(&ev, u64::MAX).unwrap();
        assert!(t.len() < SEED_CAP + 1024);
        assert!(t.contains("Assistant: a39"));
        assert!(!t.contains("Assistant: a0\n"));
        assert!(!t.contains("boom"));
        assert!(transcript(&VecDeque::new(), u64::MAX).is_none());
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
        let rows = list(&state);
        let row = rows.as_array().unwrap().iter().find(|r| r["id"] == "01RT");
        assert_eq!(row.unwrap()["state"], "failed");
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
            Wait::Fixed,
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
    fn an_unsent_message_waits_for_the_one_that_starts_the_agent_again() {
        let (s, _c) = fake("preparing", "sleep 5");
        {
            let mut g = s.inner();
            g.proc = Proc::Ready;
            g.pending = vec![json!({"type": "text", "text": "old"})];
            g.preparing = Some(g.boot);
        }
        s.flush();
        assert!(!s.inner().busy);
        assert!(s.working());
        let prompt = |t: &str| vec![json!({"type": "text", "text": t})];
        let boot = s.inner().boot;
        assert_eq!(
            s.prompt(prompt("typed meanwhile")).unwrap_err().1,
            "the agent is still starting"
        );
        s.prompt_with(prompt("new"), Some(boot)).unwrap();
        let sent: Vec<Value> = {
            let g = s.inner();
            g.events
                .iter()
                .filter(|e| e["t"] == "prompt")
                .cloned()
                .collect()
        };
        assert_eq!(sent.len(), 1);
        assert_eq!(s.inner().preparing, None);
        s.stop();
        let e = s.prompt_with(vec![], Some(boot)).unwrap_err();
        assert_eq!(e.0, 409, "a stopped agent is not started again");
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
        c.dead.store(true, Ordering::SeqCst);
        let _ = s.fresh(&c, json!({}), boot);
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
        assert!(s.fresh(&c, json!({}), 4).is_err());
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
        assert_eq!(ev.len(), 4);
        assert_eq!(ev[2]["t"], "turn_end");
        assert_eq!(ev[2]["stopReason"], "interrupted");
        assert_eq!(ev[3]["t"], "state");
        assert_eq!(ev[3]["state"], "stopped");
        assert_eq!(ev[3]["seq"], 4);
        let again = get(&state, "01CRASH").unwrap();
        assert_eq!(
            again.events(0, Duration::ZERO)["events"]
                .as_array()
                .unwrap()
                .len(),
            4
        );
        remove(&state, "01CRASH").unwrap();
    }

    fn stored(tag: &str, id: &str, extra: Value, log: &[u8]) -> (PathBuf, PathBuf) {
        let state = tmp(tag);
        let dir = acp_dir(&state).join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let mut meta = json!({"id": id, "agent": "goose", "cwd": state, "acpSessionId": "abc", "updatedAt": 5, "createdAt": 4});
        for (k, v) in extra.as_object().unwrap() {
            meta[k] = v.clone();
        }
        std::fs::write(dir.join("meta.json"), meta.to_string()).unwrap();
        std::fs::write(dir.join("events.jsonl"), log).unwrap();
        (state, dir)
    }

    fn said(s: &Session) -> Vec<Value> {
        s.events(0, Duration::ZERO)["events"]
            .as_array()
            .unwrap()
            .clone()
    }

    #[test]
    fn a_damaged_log_loses_only_the_damaged_lines_and_is_never_rewritten() {
        let mut log = b"{\"seq\":1,\"t\":\"a\"}\n".to_vec();
        log.extend(b"{\"seq\":2,\"t\":\"\xff\xfe broken utf8\"}\n");
        log.extend(b"{\"seq\":3,\"t\":\"b\"}\n\0\0\0\0\n{\"seq\":3,\"t\":\"twice\"}\n");
        log.extend(b"{\"seq\":4,\"t\":\"c\"}\n{\"seq\":5,\"t\":\"to");
        let (state, dir) = stored("damaged", "01DAMAGED", json!({}), &log);
        let s = get(&state, "01DAMAGED").unwrap();
        let kinds: Vec<Value> = said(&s).iter().map(|e| e["t"].clone()).collect();
        assert_eq!(kinds[0], "a");
        assert!(kinds.contains(&json!("b")) && kinds.contains(&json!("c")));
        assert!(!kinds.contains(&json!("twice")));
        s.emit(json!({"t": "after"}));
        let now = std::fs::read(dir.join("events.jsonl")).unwrap();
        assert!(now.starts_with(&log));
        let (again, _) = load_events(&dir);
        assert_eq!(again.back().unwrap()["t"], "after");
        remove(&state, "01DAMAGED").unwrap();
    }

    #[test]
    fn events_that_could_not_be_written_are_written_later() {
        let (state, dir) = stored("diskfull", "01DISK", json!({}), b"");
        let s = get(&state, "01DISK").unwrap();
        std::fs::remove_file(dir.join("events.jsonl")).unwrap();
        std::fs::create_dir(dir.join("events.jsonl")).unwrap();
        s.inner().log = None;
        s.emit(json!({"t": "lost?"}));
        s.emit(json!({"t": "also"}));
        assert!(s.inner().log.is_none());
        std::fs::remove_dir(dir.join("events.jsonl")).unwrap();
        s.inner().log_retry_ms = 0;
        s.emit(json!({"t": "last"}));
        let (ev, _) = load_events(&dir);
        let kinds: Vec<&str> = ev.iter().filter_map(|e| e["t"].as_str()).collect();
        assert_eq!(kinds, ["lost?", "also", "last"]);
        remove(&state, "01DISK").unwrap();
    }

    #[test]
    fn a_session_keeps_a_bounded_number_of_bytes_in_memory_and_on_disk() {
        let (state, dir) = stored("bytes", "01BYTES", json!({}), b"");
        let s = get(&state, "01BYTES").unwrap();
        let blob = "x".repeat(1 << 20);
        for i in 0..20 {
            s.emit(json!({"t": "x", "i": i, "blob": blob}));
        }
        let g = s.inner();
        assert!(g.bytes <= KEEP_BYTES, "{}", g.bytes);
        assert_eq!(g.bytes, g.sizes.iter().sum::<usize>());
        assert_eq!(g.sizes.len(), g.events.len());
        drop(g);
        let len = |n: &str| std::fs::metadata(dir.join(n)).map_or(0, |m| m.len());
        assert!(len("events.jsonl") <= (LOG_CAP + (2 << 20)) as u64);
        assert!(
            len(OLD_LOG) > KEEP_BYTES as u64,
            "no copy of the trimmed log"
        );
        let page = s.events(1, Duration::ZERO);
        assert_eq!(page["gap"], true);
        assert_eq!(page["events"].as_array().unwrap().len(), 1);
        let huge = "y".repeat(KEEP_BYTES * 2);
        s.emit(json!({"t": "huge", "blob": huge}));
        assert_eq!(said(&s)[0]["t"], "huge");
        remove(&state, "01BYTES").unwrap();
    }

    #[test]
    fn a_log_that_cannot_be_copied_first_is_not_shortened() {
        let (state, dir) = stored("nocopy", "01NOCOPY", json!({}), b"");
        std::fs::create_dir(dir.join(OLD_LOG)).unwrap();
        let s = get(&state, "01NOCOPY").unwrap();
        s.emit(json!({"t": "first"}));
        let blob = "x".repeat(1 << 20);
        for _ in 0..20 {
            s.emit(json!({"t": "x", "blob": blob}));
        }
        let log = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        assert!(log.contains("\"first\""));
        assert_eq!(log.lines().count(), 21);
        std::fs::remove_dir(dir.join(OLD_LOG)).unwrap();
        for _ in 0..20 {
            s.emit(json!({"t": "x", "blob": blob}));
        }
        let old = std::fs::read_to_string(dir.join(OLD_LOG)).unwrap();
        assert!(old.contains("\"first\""));
        assert!(!dir.join(OLD_LOG_TMP).exists());
        remove(&state, "01NOCOPY").unwrap();
    }

    #[test]
    fn one_bad_byte_in_an_oversized_log_does_not_cost_the_conversation() {
        let state = tmp("badbyte");
        let dir = acp_dir(&state).join("01BADBYTE");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta.json"),
            json!({"id": "01BADBYTE", "agent": "goose", "cwd": state, "acpSessionId": "abc", "updatedAt": 5, "createdAt": 4}).to_string(),
        )
        .unwrap();
        let pad = "x".repeat(4000);
        let mut log = vec![];
        let mut i = 0;
        while log.len() <= LOG_CAP {
            i += 1;
            log.extend(format!("{{\"seq\":{i},\"t\":\"x\",\"pad\":\"{pad}\"}}\n").bytes());
        }
        log.extend(b"{\"seq\":99999,\"t\":\"cut \xc3\n");
        std::fs::write(dir.join("events.jsonl"), &log).unwrap();
        let s = get(&state, "01BADBYTE").unwrap();
        assert!(s
            .inner()
            .events
            .iter()
            .any(|e| e["seq"] == i && e["t"] == "x"));
        for _ in 0..3 {
            s.emit(json!({"t": "more"}));
        }
        let on_disk = |n: &str| std::fs::read(dir.join(n)).unwrap();
        let now = on_disk("events.jsonl");
        assert!(String::from_utf8_lossy(&now).contains(&format!("\"seq\":{i},")));
        assert_eq!(&on_disk("events.old.jsonl")[..log.len()], &log[..]);
        remove(&state, "01BADBYTE").unwrap();
    }

    #[test]
    fn a_message_that_cannot_be_taken_back_on_disk_stays() {
        let (state, dir) = stored("backfull", "01BACK", json!({}), b"");
        let s = get(&state, "01BACK").unwrap();
        let block = |t: &str| json!({"type": "text", "text": t});
        s.accept(&mut s.inner(), vec![block("go")]);
        s.end_turn(&mut s.inner(), "error", None);
        std::fs::remove_file(dir.join("events.jsonl")).unwrap();
        std::fs::create_dir(dir.join("events.jsonl")).unwrap();
        s.inner().log = None;
        let last = s.inner().next_seq;
        std::fs::remove_file(s.meta_file()).unwrap();
        std::fs::create_dir(s.meta_file()).unwrap();
        assert_eq!(s.cancel().unwrap_err().0, 507);
        assert_eq!(s.json()["unsent"], "go");
        assert_eq!(s.inner().next_seq, last);
        assert_ne!(s.inner().events.back().unwrap()["t"], "taken_back");
        std::fs::remove_dir(s.meta_file()).unwrap();
        assert_eq!(s.cancel().unwrap()["unsent"], "go");
        assert_eq!(s.json()["unsent"], Value::Null);
        remove(&state, "01BACK").unwrap();
    }

    #[test]
    fn a_stored_message_whose_turn_ended_is_not_unsent() {
        let log = b"{\"seq\":1,\"t\":\"prompt\",\"turn\":1}\n{\"seq\":2,\"t\":\"turn_end\",\"turn\":1,\"stopReason\":\"end_turn\"}\n";
        let meta =
            |from: u64| json!({"pending": [{"type": "text", "text": "go"}], "pendingFrom": from});
        let (state, _) = stored("sentstale", "01SENT", meta(1), log);
        assert_eq!(get(&state, "01SENT").unwrap().json()["unsent"], Value::Null);
        remove(&state, "01SENT").unwrap();
        let (state, _) = stored("newer", "01NEWER", meta(3), log);
        assert_eq!(get(&state, "01NEWER").unwrap().json()["unsent"], "go");
        remove(&state, "01NEWER").unwrap();
    }

    #[test]
    fn a_page_carries_a_bounded_number_of_bytes_and_the_next_one_goes_on() {
        let (s, _c) = fake("page-bytes", "sleep 5");
        let blob = "x".repeat(300 << 10);
        for i in 0..8 {
            s.emit(json!({"t": "x", "i": i, "blob": blob}));
        }
        let mut after = 0;
        let mut seen = vec![];
        for _ in 0..8 {
            let p = s.events(after, Duration::ZERO);
            let ev = p["events"].as_array().unwrap();
            assert!(p.to_string().len() < PAGE_BYTES + (1 << 10));
            seen.extend(ev.iter().map(|e| e["i"].as_u64().unwrap()));
            after = p["next"].as_u64().unwrap();
        }
        assert_eq!(seen, (0..8).collect::<Vec<_>>());
        s.stop();
    }

    #[test]
    fn the_answer_and_the_error_of_the_last_turn_survive_a_restart() {
        let log = b"{\"seq\":1,\"t\":\"prompt\",\"turn\":1}\n{\"seq\":2,\"t\":\"turn_end\",\"turn\":1,\"stopReason\":\"error\",\"text\":\"half\",\"error\":\"overloaded\"}\n{\"seq\":3,\"t\":\"state\",\"state\":\"stopped\"}\n";
        let (state, _) = stored("reply", "01REPLY", json!({}), log);
        let v = get(&state, "01REPLY").unwrap().json();
        assert_eq!(v["lastReply"], "half");
        assert_eq!(v["turnError"], "overloaded");
        assert_eq!(v["next"], 4);
        remove(&state, "01REPLY").unwrap();
    }

    #[test]
    fn nothing_brings_the_folder_of_a_removed_session_back() {
        for i in 0..20 {
            let (state, dir) = stored(&format!("rm{i}"), "01REMOVED", json!({}), b"");
            let s = get(&state, "01REMOVED").unwrap();
            let gate = Arc::new(std::sync::Barrier::new(3));
            let noisy: Vec<_> = (0..2)
                .map(|_| {
                    let (s, gate) = (s.clone(), gate.clone());
                    std::thread::spawn(move || {
                        gate.wait();
                        for _ in 0..200 {
                            s.save();
                            s.emit(json!({"t": "x"}));
                        }
                    })
                })
                .collect();
            gate.wait();
            remove(&state, "01REMOVED").unwrap();
            for t in noisy {
                t.join().unwrap();
            }
            assert!(!dir.exists(), "round {i}");
            assert_eq!(get(&state, "01REMOVED").err().unwrap().0, 404);
            assert_eq!(s.prompt(vec![]).err().unwrap().0, 404);
        }
    }

    #[test]
    fn only_folders_that_nothing_uses_any_more_are_cleaned() {
        let state = tmp("clean");
        let root = acp_dir(&state);
        let old = now_ms() - ORPHAN_MS - 60_000;
        let put = |n: u32, meta: Value| {
            let id = format!("01CLEAN{n:019}");
            let dir = root.join(&id);
            std::fs::create_dir_all(&dir).unwrap();
            let mut m = json!({"id": id, "agent": "goose", "cwd": state, "updatedAt": old, "parent": "gone"});
            for (k, v) in meta.as_object().unwrap() {
                m[k] = v.clone();
            }
            std::fs::write(dir.join("meta.json"), m.to_string()).unwrap();
            dir
        };
        let orphan = put(1, json!({}));
        let keep = [
            put(2, json!({"parent": null})),
            put(3, json!({"parent": "alive"})),
            put(4, json!({"updatedAt": now_ms()})),
            put(
                5,
                json!({"pending": [{"type": "text", "text": "not sent"}]}),
            ),
            put(6, json!({"updatedAt": null})),
        ];
        let empty = root.join(format!("01CLEAN{:019}", 7));
        let foreign = root.join(format!("01CLEAN{:019}", 8));
        let fresh = root.join(format!("01CLEAN{:019}", 9));
        let named = root.join("my-notes");
        for d in [&empty, &foreign, &fresh, &named] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(empty.join("events.jsonl"), "").unwrap();
        std::fs::write(foreign.join("notes.txt"), "mine").unwrap();
        let ago = std::time::SystemTime::now() - Duration::from_millis(ORPHAN_MS as u64 + 60_000);
        for d in [&empty, &foreign, &named] {
            std::fs::File::open(d).unwrap().set_modified(ago).unwrap();
        }
        assert_eq!(clean_folders(&state, &|p| p == "alive"), 2);
        assert!(!orphan.exists() && !empty.exists());
        for d in keep.iter().chain([&foreign, &fresh, &named]) {
            assert!(d.exists(), "{}", d.display());
        }
    }

    #[test]
    fn the_list_reads_the_folder_of_a_stopped_session_once() {
        let (state, dir) = stored("listed", "01LISTED", json!({"title": "one"}), b"");
        assert_eq!(listed(&dir).unwrap()["title"], "one");
        let m = std::fs::metadata(dir.join("meta.json")).unwrap();
        let same = "x".repeat(m.len() as usize);
        std::fs::write(dir.join("meta.json"), same).unwrap();
        std::fs::File::options()
            .write(true)
            .open(dir.join("meta.json"))
            .unwrap()
            .set_modified(m.modified().unwrap())
            .unwrap();
        assert_eq!(listed(&dir).unwrap()["title"], "one");
        std::fs::write(
            dir.join("meta.json"),
            json!({"agent": "goose", "title": "two"}).to_string(),
        )
        .unwrap();
        assert_eq!(listed(&dir).unwrap()["title"], "two");
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(listed(&dir).is_none());
        drop(state);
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
