use crate::askpass::{Handler, Prompt};
use crate::http;
use crate::install::{self, Fallback, Platform, ServerUpdate, SERVER_VERSION};
use crate::ssh;
use crate::sshg::SshCmd;
use crate::transport::{self, local_socket, DaemonConn};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum TargetKind {
    Local,
    Ssh,
    Direct,
    Other(String),
}

impl TargetKind {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Local => "local",
            Self::Ssh => "ssh",
            Self::Direct => "direct",
            Self::Other(s) => s,
        }
    }

    pub fn is_remote(&self) -> bool {
        match self {
            Self::Ssh | Self::Direct => true,
            Self::Local | Self::Other(_) => false,
        }
    }
}

impl Default for TargetKind {
    fn default() -> Self {
        Self::Other(String::new())
    }
}

impl From<String> for TargetKind {
    fn from(s: String) -> Self {
        match s.as_str() {
            "local" => Self::Local,
            "ssh" => Self::Ssh,
            "direct" => Self::Direct,
            _ => Self::Other(s),
        }
    }
}

impl From<&str> for TargetKind {
    fn from(s: &str) -> Self {
        s.to_string().into()
    }
}

impl From<TargetKind> for String {
    fn from(k: TargetKind) -> Self {
        match k {
            TargetKind::Other(s) => s,
            k => k.as_str().to_string(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Target {
    pub kind: TargetKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ConnState {
    pub phase: &'static str,
    pub target: Target,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    #[serde(rename = "agentForward", skip_serializing_if = "Option::is_none")]
    pub agent_forward: Option<bool>,
    #[serde(
        rename = "passwordNotSaved",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub password_not_saved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<Prompt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<ServerUpdate>,
}

impl ConnState {
    pub fn new(phase: &'static str, target: &Target) -> Self {
        Self {
            phase,
            target: target.clone(),
            ..Default::default()
        }
    }
}

pub type Emit = Arc<dyn Fn(ConnState) + Send + Sync>;

pub struct Reporter {
    emit: Emit,
    last: Mutex<ConnState>,
    retired: std::sync::atomic::AtomicBool,
}

impl Reporter {
    pub fn new(emit: Emit, target: &Target) -> Arc<Self> {
        Arc::new(Self {
            emit,
            last: Mutex::new(ConnState::new("idle", target)),
            retired: Default::default(),
        })
    }

    fn retire(&self) {
        self.retired
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn retired(&self) -> bool {
        self.retired.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set(&self, mut s: ConnState) {
        if self.retired() {
            return;
        }
        let mut last = self.last.lock().unwrap();
        if s.resolved.is_none() && s.target == last.target {
            s.resolved.clone_from(&last.resolved);
        }
        if s.target == last.target {
            s.agent_forward = s.agent_forward.or(last.agent_forward);
            s.password_not_saved |= last.password_not_saved;
        }
        let changed = describe_change(&last, &s);
        *last = s.clone();
        drop(last);
        if let Some(line) = changed {
            if s.phase == "error" {
                crate::diag::error("conn", line);
            } else if s.phase == "reconnecting" {
                crate::diag::warn("conn", line);
            } else {
                crate::diag::info("conn", line);
            }
        }
        (self.emit)(s);
    }

    fn remember_resolved(&self, r: &str) {
        let mut last = self.last.lock().unwrap();
        if last.resolved.as_deref() != Some(r) {
            crate::diag::info(
                "conn",
                format!(
                    "{} resolved: {}",
                    target_label(&last.target),
                    without_proxy_command(r)
                ),
            );
        }
        last.resolved = Some(r.to_string());
    }

    fn remember_agent_forward(&self, on: Option<bool>) {
        self.last.lock().unwrap().agent_forward = on;
    }

    pub fn remember_unsaved_password(&self, unsaved: bool) {
        self.last.lock().unwrap().password_not_saved = unsaved;
    }

    pub fn prompt(&self, p: Option<Prompt>) {
        if self.retired() {
            return;
        }
        let mut s = self.last.lock().unwrap().clone();
        match &p {
            Some(p) => crate::diag::info(
                "conn",
                format!("{} prompt shown ({})", target_label(&s.target), p.kind),
            ),
            None if s.prompt.is_some() => crate::diag::info("conn", "prompt closed"),
            None => {}
        }
        s.prompt = p;
        (self.emit)(s);
    }
}

fn without_proxy_command(s: &str) -> String {
    const LEAD: &str = " via ProxyCommand `";
    s.split('\n')
        .map(|l| match (l.find(LEAD), l.rfind('`')) {
            (Some(i), Some(end)) if end >= i + LEAD.len() => {
                format!("{}{}", &l[..i + LEAD.len() - 2], &l[end + 1..])
            }
            _ => l.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Clone, Default)]
pub struct Ctx {
    pub resource_dir: Option<PathBuf>,
    pub bin_dir: Option<PathBuf>,
    pub exe_dir: Option<PathBuf>,
    pub ssh: SshCmd,
    pub askpass: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub forward_agent: bool,
}

pub fn backoff(attempt: u32) -> Duration {
    Duration::from_millis((500u64 << attempt.min(6)).min(30_000))
}

#[derive(Debug, PartialEq)]
pub enum Next {
    Retry(Duration),
    GiveUp,
}

#[derive(Default)]
pub struct Reconnect {
    attempt: u32,
}

impl Reconnect {
    pub fn attempt(&self) -> u32 {
        self.attempt + 1
    }

    pub fn woke(&mut self) {
        self.attempt = 0;
    }

    pub fn failed(&mut self, err: &str) -> Next {
        if ssh::permanent(err) {
            return Next::GiveUp;
        }
        let d = backoff(self.attempt);
        self.attempt += 1;
        Next::Retry(d)
    }
}

type Session = (Target, Arc<Reporter>, Ctx);

const REPLACED: &str = "this connection was closed or replaced";
const CONNECT_RETRY: Duration = Duration::from_millis(250);

pub struct ConnManager {
    tx: watch::Sender<Option<Arc<DaemonConn>>>,
    epoch: watch::Sender<u64>,
    monitor: Mutex<Option<JoinHandle<()>>>,
    reporter: Mutex<Option<Arc<Reporter>>>,
    session: Mutex<Option<Session>>,
    cancelled: std::sync::atomic::AtomicBool,
    wake: tokio::sync::Notify,
    watch_pace: fn(u32) -> Duration,
}

impl Default for ConnManager {
    fn default() -> Self {
        Self {
            tx: watch::channel(None).0,
            epoch: watch::channel(0).0,
            monitor: Mutex::new(None),
            reporter: Mutex::new(None),
            session: Mutex::new(None),
            cancelled: Default::default(),
            wake: Default::default(),
            watch_pace: backoff,
        }
    }
}

impl ConnManager {
    #[cfg(test)]
    pub fn use_conn(&self, c: DaemonConn) {
        self.tx.send_replace(Some(Arc::new(c)));
    }

    pub fn current(&self) -> Option<Arc<DaemonConn>> {
        self.tx.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<Arc<DaemonConn>>> {
        self.tx.subscribe()
    }

    pub async fn current_within(&self, bound: Duration) -> Option<Arc<DaemonConn>> {
        if let Some(c) = self.current() {
            return Some(c);
        }
        tokio::time::timeout(bound, self.wait_current()).await.ok()
    }

    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
        bound: Duration,
    ) -> Result<http::Response, String> {
        let end = std::time::Instant::now() + bound;
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            let conn = self
                .current_within(left)
                .await
                .ok_or("not connected to a daemon")?;
            match conn.open().await {
                Ok(io) => return conn.request_on(io, method, path, body).await,
                Err(e) if left.is_zero() => return Err(e.to_string()),
                Err(_) => tokio::time::sleep(CONNECT_RETRY).await,
            }
        }
    }

    pub async fn wait_current(&self) -> Arc<DaemonConn> {
        let mut rx = self.tx.subscribe();
        let c = rx
            .wait_for(|c| c.is_some())
            .await
            .ok()
            .and_then(|c| c.clone());
        match c {
            Some(c) => c,
            None => std::future::pending().await,
        }
    }

    pub fn clear_prompt(&self, cancelled: bool) {
        if cancelled {
            self.cancelled
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(r) = self.reporter.lock().unwrap().as_ref() {
            r.prompt(None);
        }
    }

    fn with_cancel(&self, e: String) -> String {
        if self
            .cancelled
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            return format!("{e}\n(prompt cancelled)");
        }
        e
    }

    pub fn wake(&self) {
        crate::diag::info("conn", "wake: checking the connection after resume");
        self.wake.notify_waiters();
        let Some(conn) = self.current() else { return };
        tauri::async_runtime::spawn(async move {
            let alive = tokio::time::timeout(
                Duration::from_secs(5),
                conn.request("GET", "/v1/version", None),
            )
            .await
            .is_ok_and(|r| r.is_ok());
            if let (false, DaemonConn::Tunnel(t)) = (alive, &*conn) {
                crate::diag::warn("conn", "no answer after resume, dropping the tunnel");
                t.mux.kill("no answer after the app resumed");
            }
        });
    }

    pub fn disconnect(&self) {
        if let Some((t, _, _)) = self.session.lock().unwrap().as_ref() {
            crate::diag::info("conn", format!("{} disconnect", target_label(t)));
        }
        self.end();
    }

    fn end(&self) -> u64 {
        let (mine, ()) = self.supersede(|| {
            if let Some(r) = self.reporter.lock().unwrap().take() {
                r.retire();
            }
            self.session.lock().unwrap().take();
        });
        mine
    }

    /// `step` runs in the same step as the change, before any other attempt can start.
    fn supersede<T>(&self, step: impl FnOnce() -> T) -> (u64, T) {
        let mut mine = 0;
        let mut out = None;
        self.epoch.send_modify(|e| {
            *e += 1;
            mine = *e;
            if let Some(h) = self.monitor.lock().unwrap().take() {
                h.abort();
            }
            self.tx.send_replace(None);
            out = Some(step());
        });
        (mine, out.unwrap())
    }

    /// Runs `f` only while no later connect or disconnect replaced the attempt `mine`.
    fn if_current(&self, mine: u64, f: impl FnOnce()) -> bool {
        let epoch = self.epoch.borrow();
        let current = *epoch == mine;
        if current {
            f();
        }
        current
    }

    async fn establish(
        &self,
        mine: u64,
        (target, rep, ctx): (&Target, &Arc<Reporter>, &Ctx),
        steps: bool,
        replace: bool,
    ) -> Result<Established, String> {
        let mut epoch = self.epoch.subscribe();
        tokio::select! {
            r = establish(target, rep, ctx, steps, replace) => r,
            _ = epoch.wait_for(|e| *e != mine) => Err(REPLACED.into()),
        }
    }

    pub async fn connect(
        self: &Arc<Self>,
        target: Target,
        emit: Emit,
        ctx: Ctx,
    ) -> Result<(), String> {
        let mine = self.end();
        let rep = Reporter::new(emit, &target);
        self.if_current(mine, || {
            *self.reporter.lock().unwrap() = Some(rep.clone());
            *self.session.lock().unwrap() = Some((target.clone(), rep.clone(), ctx.clone()));
        });
        self.start(mine, target, rep, ctx, true, false).await
    }

    pub async fn restart_server(self: &Arc<Self>) -> Result<(), String> {
        let (mine, session) = self.supersede(|| self.session.lock().unwrap().clone());
        let (target, rep, ctx) = session.ok_or("not connected")?;
        rep.set(ConnState {
            attempt: Some(1),
            detail: Some("restarting the server".into()),
            ..ConnState::new("reconnecting", &target)
        });
        self.start(mine, target, rep, ctx, false, true).await
    }

    async fn start(
        self: &Arc<Self>,
        mine: u64,
        target: Target,
        rep: Arc<Reporter>,
        ctx: Ctx,
        steps: bool,
        replace: bool,
    ) -> Result<(), String> {
        let watch = |target: Target, rep: Arc<Reporter>, lost: Option<String>| {
            let (me, ctx) = (self.clone(), ctx.clone());
            *self.monitor.lock().unwrap() = Some(tokio::spawn(async move {
                me.monitor(mine, target, rep, ctx, lost).await
            }));
        };
        match self
            .establish(mine, (&target, &rep, &ctx), steps, replace)
            .await
        {
            Ok(e) => {
                let current = self.if_current(mine, || {
                    self.tx.send_replace(Some(Arc::new(e.conn)));
                    rep.set(ConnState {
                        version: Some(e.version),
                        server: e.server,
                        ..ConnState::new("connected", &target)
                    });
                    watch(target, rep, None);
                });
                if current {
                    Ok(())
                } else {
                    Err(REPLACED.into())
                }
            }
            Err(e) => {
                self.if_current(mine, || {
                    rep.set(ConnState {
                        error: Some(e.clone()),
                        ..ConnState::new("error", &target)
                    });
                    if is_local(&target) {
                        watch(target, rep, Some(e.clone()));
                    }
                });
                Err(e)
            }
        }
    }

    async fn local_returns(&self) {
        let mut attempt = 0;
        loop {
            tokio::select! {
                _ = tokio::time::sleep((self.watch_pace)(attempt)) => {}
                _ = self.wake.notified() => attempt = 0,
            }
            attempt += 1;
            let alive = match transport::local() {
                Ok(c) => wait_version(&c, 1).await.is_ok(),
                Err(_) => false,
            };
            if alive {
                return;
            }
        }
    }

    async fn monitor(
        self: Arc<Self>,
        mine: u64,
        target: Target,
        rep: Arc<Reporter>,
        ctx: Ctx,
        mut lost: Option<String>,
    ) {
        loop {
            let reason = if let Some(r) = lost.take() {
                self.local_returns().await;
                r
            } else {
                let Some(conn) = self.current() else { return };
                let reason = match &*conn {
                    DaemonConn::Tunnel(t) => t.mux.dead().await,
                    _ => watch_daemon(&conn, Duration::from_secs(5)).await,
                };
                drop(conn);
                reason
            };
            crate::diag::warn(
                "conn",
                format!("{} connection lost: {reason}", target_label(&target)),
            );
            if !self.if_current(mine, || {
                self.tx.send_replace(None);
            }) {
                return;
            }
            let mut rc = Reconnect::default();
            let mut last = reason;
            loop {
                rep.set(ConnState {
                    attempt: Some(rc.attempt()),
                    detail: Some(last.clone()),
                    ..ConnState::new("reconnecting", &target)
                });
                self.cancelled
                    .store(false, std::sync::atomic::Ordering::Relaxed);
                match self
                    .establish(mine, (&target, &rep, &ctx), false, false)
                    .await
                {
                    Ok(e) => {
                        if !self.if_current(mine, || {
                            self.tx.send_replace(Some(Arc::new(e.conn)));
                            rep.set(ConnState {
                                version: Some(e.version),
                                server: e.server,
                                ..ConnState::new("connected", &target)
                            });
                        }) {
                            return;
                        }
                        break;
                    }
                    Err(e) => match rc.failed(&self.with_cancel(e.clone())) {
                        Next::Retry(d) => {
                            last = e;
                            tokio::select! {
                                _ = tokio::time::sleep(d) => {}
                                _ = self.wake.notified() => rc.woke(),
                            }
                        }
                        Next::GiveUp => {
                            rep.set(ConnState {
                                error: Some(e.clone()),
                                ..ConnState::new("error", &target)
                            });
                            if !is_local(&target) {
                                return;
                            }
                            lost = Some(e);
                            break;
                        }
                    },
                }
            }
        }
    }
}

fn is_local(t: &Target) -> bool {
    !t.kind.is_remote()
}

fn target_label(t: &Target) -> String {
    match &t.host {
        Some(h) => format!("{} {h}", t.kind.as_str()),
        None => t.kind.as_str().to_string(),
    }
}

fn describe_change(last: &ConnState, s: &ConnState) -> Option<String> {
    if last.phase == s.phase
        && last.detail == s.detail
        && last.error == s.error
        && last.attempt == s.attempt
        && last.version == s.version
        && last.target == s.target
    {
        return None;
    }
    let mut out = format!("{} {}", target_label(&s.target), s.phase);
    if let Some(a) = s.attempt {
        out.push_str(&format!(" (attempt {a})"));
    }
    if let Some(v) = &s.version {
        out.push_str(&format!(", server {v}"));
    }
    if let Some(d) = &s.detail {
        out.push_str(&format!(": {d}"));
    }
    if let Some(e) = &s.error {
        out.push_str(&format!(": {e}"));
    }
    if let Some(u) = &s.server {
        out.push_str(&format!(
            "; server update pending: running {}, installed {}, {} live terminals ({})",
            u.running, u.installed, u.terms, u.reason
        ));
    }
    Some(without_proxy_command(&out))
}

fn step(rep: &Reporter, target: &Target, phase: &'static str, detail: Option<String>) {
    rep.set(ConnState {
        detail,
        ..ConnState::new(phase, target)
    });
}

pub struct Established {
    pub conn: DaemonConn,
    pub version: String,
    pub server: Option<ServerUpdate>,
}

struct Opened {
    conn: DaemonConn,
    version: String,
    installed: Option<String>,
    upgrade: Value,
}

impl Opened {
    fn remote(conn: DaemonConn, version: String, installed: Option<String>) -> Self {
        Self {
            conn,
            version,
            installed,
            upgrade: json!({ "version": SERVER_VERSION }),
        }
    }
}

async fn establish(
    target: &Target,
    rep: &Arc<Reporter>,
    ctx: &Ctx,
    steps: bool,
    mut replace: bool,
) -> Result<Established, String> {
    loop {
        let o = open(target, rep, ctx, steps, replace).await?;
        if !install::should_upgrade(&o.version, SERVER_VERSION, o.installed.as_deref()) {
            return Ok(Established {
                conn: o.conn,
                version: o.version,
                server: None,
            });
        }
        if steps {
            step(
                rep,
                target,
                "starting",
                Some(format!("{} → {SERVER_VERSION}", o.version)),
            );
        }
        crate::diag::info(
            "conn",
            format!(
                "{} runs server {}, upgrading to {SERVER_VERSION} in place",
                target_label(target),
                o.version
            ),
        );
        let reason = match hot_upgrade(&o.conn, &o.upgrade).await {
            Ok(Upgrade::Done(v)) => {
                crate::diag::info("conn", format!("hot upgrade done, server {v}"));
                return Ok(Established {
                    conn: o.conn,
                    version: v,
                    server: None,
                });
            }
            Ok(Upgrade::Waiting(turns)) => {
                let reason = format!("the upgrade waits for {turns} agent turns");
                crate::diag::info("conn", &reason);
                return Ok(Established {
                    conn: o.conn,
                    server: Some(ServerUpdate {
                        running: o.version.clone(),
                        installed: SERVER_VERSION.into(),
                        terms: 0,
                        turns,
                        waiting: true,
                        reason,
                    }),
                    version: o.version,
                });
            }
            Err(e) => e,
        };
        let terms = live_terms(&o.conn).await;
        let turns = live_turns(&o.conn).await;
        crate::diag::warn(
            "conn",
            format!(
                "hot upgrade unavailable ({reason}), {} live terminals",
                terms.map(|t| t.to_string()).unwrap_or_else(|| "?".into())
            ),
        );
        match install::fallback(&o.version, SERVER_VERSION, terms, turns, &reason, replace) {
            Fallback::Replace => {
                crate::diag::info("conn", "restarting the server with --replace");
                drop(o);
                replace = true;
            }
            Fallback::Offer(u) => {
                return Ok(Established {
                    conn: o.conn,
                    version: o.version,
                    server: Some(u),
                })
            }
        }
    }
}

async fn open(
    target: &Target,
    rep: &Arc<Reporter>,
    ctx: &Ctx,
    steps: bool,
    replace: bool,
) -> Result<Opened, String> {
    if steps {
        step(rep, target, "connecting", None);
    }
    match (&target.kind, &target.host) {
        (TargetKind::Ssh, Some(host)) => {
            establish_ssh(host, target, rep, ctx, steps, replace).await
        }
        (TargetKind::Ssh, None) => Err("ssh target without a host".into()),
        (TargetKind::Direct, Some(id)) => {
            establish_direct(id, target, rep, ctx, steps, replace).await
        }
        (TargetKind::Direct, None) => Err("direct target without a saved host".into()),
        (TargetKind::Local | TargetKind::Other(_), _) => {
            establish_local(target, rep, ctx, steps, replace).await
        }
    }
}

fn error_of(res: &http::Response) -> String {
    http::error_field(&http::json_body(&res.body))
        .unwrap_or_else(|| format!("HTTP {}", res.head.status))
}

enum Upgrade {
    Done(String),
    Waiting(usize),
}

async fn hot_upgrade(conn: &DaemonConn, body: &Value) -> Result<Upgrade, String> {
    if body.is_null() {
        return Err("no server binary to upgrade to".into());
    }
    let res = conn
        .request("POST", "/v1/upgrade", Some(body.to_string().as_bytes()))
        .await
        .map_err(|e| format!("hot upgrade: {e}"))?;
    if res.head.status != 202 {
        return Err(format!("hot upgrade: {}", error_of(&res)));
    }
    if let Some(n) = http::json_body(&res.body)["waiting"]
        .as_u64()
        .filter(|n| *n > 0)
    {
        return Ok(Upgrade::Waiting(n as usize));
    }
    let end = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut last = String::new();
    while tokio::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(300)).await;
        match conn.version().await {
            Ok(v) if !install::older(&v, SERVER_VERSION) => return Ok(Upgrade::Done(v)),
            Ok(v) => last = format!("still {v}"),
            Err(e) => last = e,
        }
    }
    Err(format!(
        "hot upgrade: the daemon did not come back as {SERVER_VERSION} ({last})"
    ))
}

async fn live_terms(conn: &DaemonConn) -> Option<usize> {
    let res = conn.request("GET", "/v1/terms", None).await.ok()?;
    (res.head.status == 200)
        .then(|| install::live_terms(&http::json_body(&res.body)))
        .flatten()
}

async fn live_turns(conn: &DaemonConn) -> Option<usize> {
    let res = conn
        .request("GET", "/v1/acp/sessions?live=1", None)
        .await
        .ok()?;
    match res.head.status {
        200 => install::live_turns(&http::json_body(&res.body)),
        404 => Some(0),
        _ => None,
    }
}

async fn probe_pid(conn: &DaemonConn, within: Duration) -> Option<Option<u64>> {
    let res = tokio::time::timeout(within, conn.request("GET", "/v1/version", None))
        .await
        .ok()?
        .ok()?;
    Some(
        http::json_body(&res.body)
            .get("pid")
            .and_then(|v| v.as_u64()),
    )
}

async fn watch_daemon(conn: &DaemonConn, every: Duration) -> String {
    let mut pid = probe_pid(conn, every).await.flatten();
    loop {
        tokio::time::sleep(every).await;
        match probe_pid(conn, every).await {
            None => return "the daemon stopped answering".into(),
            Some(now) => {
                if pid.is_some() && now.is_some() && now != pid {
                    return "the daemon restarted".into();
                }
                pid = pid.or(now);
            }
        }
    }
}

async fn wait_version(conn: &DaemonConn, tries: u32) -> Result<String, String> {
    let mut last = String::new();
    for i in 0..tries {
        match conn.version().await {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
        if i + 1 < tries {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    Err(last)
}

fn local_binary(ctx: &Ctx) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "overseer.exe"
    } else {
        "overseer"
    };
    let mut c: Vec<PathBuf> = Vec::new();
    if let Some(e) = &ctx.exe_dir {
        c.push(e.join(name));
    }
    if cfg!(windows) {
        if let Some(r) = &ctx.resource_dir {
            c.push(install::windows_resource(r, std::env::consts::ARCH));
        }
    }
    if let Some(p) = Platform::local() {
        c.extend(install::binary_candidates(
            p,
            ctx.resource_dir.as_deref(),
            ctx.bin_dir.as_deref(),
            None,
        ));
    }
    if let Some(path) = std::env::var_os("PATH") {
        c.extend(std::env::split_paths(&path).map(|d| d.join(name)));
    }
    let bin = c.into_iter().find(|p| p.is_file())?;
    let appdir = std::env::var_os("APPDIR").map(PathBuf::from);
    let home = dirs::home_dir().unwrap_or_default();
    Some(install::stable_local_binary(
        &bin,
        appdir.as_deref(),
        &home,
        SERVER_VERSION,
    ))
}

async fn run(bin: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let out = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .map_err(|_| format!("{} {}: timed out", bin.display(), args.join(" ")))?
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    if !out.status.success() {
        return Err(format!(
            "{} {} failed: {}",
            bin.display(),
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

async fn local_opened(conn: DaemonConn, version: String, ctx: &Ctx) -> Opened {
    let mut o = Opened {
        conn,
        version,
        installed: None,
        upgrade: Value::Null,
    };
    if install::older(&o.version, SERVER_VERSION) {
        if let Some(bin) = local_binary(ctx) {
            if let Ok(out) = run(&bin, &["version"]).await {
                o.installed = out.split_whitespace().nth(1).map(String::from);
                o.upgrade = json!({ "path": bin.display().to_string() });
            }
        }
    }
    o
}

async fn establish_local(
    target: &Target,
    rep: &Reporter,
    ctx: &Ctx,
    steps: bool,
    replace: bool,
) -> Result<Opened, String> {
    if let (false, Ok(conn)) = (replace, transport::local()) {
        match wait_version(&conn, 1).await {
            Ok(v) => return Ok(local_opened(conn, v, ctx).await),
            Err(e) if e.contains("protocol") => return Err(e),
            Err(_) => {}
        }
    }
    if steps {
        step(rep, target, "starting", None);
    }
    let bin = local_binary(ctx).ok_or_else(|| {
        format!(
            "the overseer daemon is not running at {} and no overseer binary was found (app folder, bundled resources, server binaries folder, PATH)",
            local_socket().display()
        )
    })?;
    let args: &[&str] = if replace {
        &["daemon", "--detach", "--replace"]
    } else {
        &["daemon", "--detach"]
    };
    let started = run(&bin, args).await;
    let conn = if cfg!(windows) {
        transport::local()?
    } else {
        let printed = started
            .as_ref()
            .ok()
            .and_then(|s| s.lines().last())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        DaemonConn::Local(printed.unwrap_or_else(local_socket))
    };
    match wait_version(&conn, 20).await {
        Ok(v) => Ok(local_opened(conn, v, ctx).await),
        Err(e) => Err(started
            .err()
            .unwrap_or_else(|| format!("daemon did not answer after start: {e}"))),
    }
}

pub fn ssh_options(ctx: &Ctx, replace: bool) -> ssh::Options {
    let (res, bin, exe) = (
        ctx.resource_dir.clone(),
        ctx.bin_dir.clone(),
        ctx.exe_dir.clone(),
    );
    ssh::Options {
        ssh: ctx.ssh.clone(),
        askpass_program: ctx.askpass.clone(),
        binaries: Box::new(move |p| {
            install::binary_candidates(p, res.as_deref(), bin.as_deref(), exe.as_deref())
        }),
        replace,
        forward_agent: ctx.forward_agent,
    }
}

async fn establish_ssh(
    host: &str,
    target: &Target,
    rep: &Arc<Reporter>,
    ctx: &Ctx,
    steps: bool,
    replace: bool,
) -> Result<Opened, String> {
    let r = rep.clone();
    let on_prompt: Handler = Arc::new(move |p| {
        r.prompt(Some(p));
        Box::pin(std::future::pending())
    });
    let on_step = |phase: &'static str, detail: Option<String>, resolved: &str| {
        rep.remember_resolved(resolved);
        if steps {
            step(rep, target, phase, detail);
        }
    };
    let tunnel =
        Arc::new(ssh::connect(host, &ssh_options(ctx, replace), on_prompt, &on_step).await?);
    rep.remember_agent_forward(tunnel.agent_forward);
    opened_remote(tunnel).await
}

async fn opened_remote(tunnel: Arc<ssh::Tunnel>) -> Result<Opened, String> {
    ssh::watch_exit(&tunnel);
    let installed = tunnel.installed.clone();
    let conn = DaemonConn::Tunnel(tunnel);
    let v = wait_version(&conn, 20)
        .await
        .map_err(|e| format!("remote daemon did not answer: {e}"))?;
    Ok(Opened::remote(conn, v, installed))
}

async fn establish_direct(
    id: &str,
    target: &Target,
    rep: &Arc<Reporter>,
    ctx: &Ctx,
    steps: bool,
    replace: bool,
) -> Result<Opened, String> {
    let dir = ctx.data_dir.clone().ok_or("no app data folder")?;
    let on_step = |phase: &'static str, detail: Option<String>| {
        if steps {
            step(rep, target, phase, detail);
        }
    };
    let (tunnel, described) = crate::direct::connect(
        &dir,
        ctx.cache_dir.as_deref(),
        id,
        rep.clone(),
        replace,
        &on_step,
    )
    .await?;
    rep.remember_resolved(&described);
    opened_remote(Arc::new(tunnel)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Option<Arc<DaemonConn>> {
        Some(Arc::new(DaemonConn::Local("/tmp/x.sock".into())))
    }

    #[tokio::test]
    async fn current_within_returns_a_live_connection_at_once() {
        let m = ConnManager::default();
        m.tx.send_replace(conn());
        assert!(m.current_within(Duration::ZERO).await.is_some());
    }

    #[tokio::test]
    async fn current_within_waits_for_the_reconnection() {
        let m = Arc::new(ConnManager::default());
        let later = m.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            later.tx.send_replace(conn());
        });
        assert!(m.current_within(Duration::from_secs(5)).await.is_some());
    }

    fn dead_socket(name: &str) -> (std::path::PathBuf, ConnManager) {
        let path = std::env::temp_dir().join(format!("ov-{name}-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let m = ConnManager::default();
        m.tx.send_replace(Some(Arc::new(DaemonConn::Local(path.clone()))));
        (path, m)
    }

    #[tokio::test]
    async fn request_retries_refused_connections_until_the_daemon_is_back() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (path, m) = dead_socket("back");
        let at = path.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(600)).await;
            let l = tokio::net::UnixListener::bind(&at).unwrap();
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let _ = s.read(&mut buf).await;
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}")
                .await
                .unwrap();
        });
        let res = m
            .request("POST", "/v1/terms", Some(b"{}"), Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(res.head.status, 200);
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn request_reports_the_refusal_once_the_wait_is_over() {
        let (_, m) = dead_socket("down");
        let err = m
            .request("GET", "/v1/lines", None, Duration::from_millis(400))
            .await
            .unwrap_err();
        assert!(!err.contains("not connected"), "{err}");
    }

    #[tokio::test]
    async fn request_without_a_connection_waits_then_reports_it() {
        let m = ConnManager::default();
        let err = m
            .request("GET", "/v1/lines", None, Duration::from_millis(50))
            .await
            .unwrap_err();
        assert_eq!(err, "not connected to a daemon");
    }

    #[tokio::test]
    async fn current_within_gives_up_after_the_bound() {
        let m = ConnManager::default();
        assert!(m.current_within(Duration::from_millis(20)).await.is_none());
    }

    async fn serve_pids(path: &Path, pids: Vec<u32>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::UnixListener::bind(path).unwrap();
        let mut n = 0;
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let pid = pids[n.min(pids.len() - 1)];
            n += 1;
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf).await;
            let body = format!("{{\"version\":\"{SERVER_VERSION}\",\"pid\":{pid}}}");
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = s.write_all(head.as_bytes()).await;
        }
    }

    #[tokio::test]
    async fn a_daemon_that_restarted_between_probes_counts_as_lost() {
        let path = std::env::temp_dir().join(format!("ov-pid-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let at = path.clone();
        let srv = tokio::spawn(async move { serve_pids(&at, vec![10, 10, 11]).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let c = DaemonConn::Local(path.clone());
        let why = tokio::time::timeout(
            Duration::from_secs(5),
            watch_daemon(&c, Duration::from_millis(20)),
        )
        .await
        .unwrap();
        assert_eq!(why, "the daemon restarted");
        srv.abort();
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn a_daemon_with_a_stable_pid_stays_watched_until_it_stops_answering() {
        let path = std::env::temp_dir().join(format!("ov-pid2-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let at = path.clone();
        let srv = tokio::spawn(async move { serve_pids(&at, vec![10]).await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let c = DaemonConn::Local(path.clone());
        let w = watch_daemon(&c, Duration::from_millis(20));
        tokio::pin!(w);
        assert!(tokio::time::timeout(Duration::from_millis(300), &mut w)
            .await
            .is_err());
        srv.abort();
        let why = tokio::time::timeout(Duration::from_secs(5), w)
            .await
            .unwrap();
        assert_eq!(why, "the daemon stopped answering");
        let _ = std::fs::remove_file(path);
    }

    async fn serve_version(path: &Path) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::UnixListener::bind(path).unwrap();
        let body = format!("{{\"version\":\"{SERVER_VERSION}\"}}");
        loop {
            let (mut s, _) = l.accept().await.unwrap();
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf).await;
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes()).await;
            });
        }
    }

    #[tokio::test]
    async fn a_local_daemon_that_comes_back_after_the_spawn_failed_is_reconnected_without_retry() {
        let _g = crate::TEST_ENV.lock().await;
        let dir = std::env::temp_dir().join(format!("ov-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("d.sock");
        let old = (
            std::env::var_os("OVERSEER_SOCKET"),
            std::env::var_os("PATH"),
        );
        std::env::set_var("OVERSEER_SOCKET", &sock);
        std::env::set_var("PATH", &dir);
        let m = Arc::new(ConnManager {
            watch_pace: |_| Duration::from_millis(20),
            ..Default::default()
        });
        let phases = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let seen = phases.clone();
        let emit: Emit = Arc::new(move |s| seen.lock().unwrap().push(s.phase));
        let target = Target {
            kind: "local".into(),
            host: None,
            label: "Local".into(),
        };
        let err = m.connect(target, emit, Ctx::default()).await.unwrap_err();
        assert!(err.contains("no overseer binary"), "{err}");
        assert_eq!(phases.lock().unwrap().last(), Some(&"error"));
        assert!(m.current().is_none());
        let server = tokio::spawn({
            let sock = sock.clone();
            async move { serve_version(&sock).await }
        });
        assert!(m.current_within(Duration::from_secs(10)).await.is_some());
        assert_eq!(phases.lock().unwrap().last(), Some(&"connected"));
        m.disconnect();
        server.abort();
        match old.0 {
            Some(v) => std::env::set_var("OVERSEER_SOCKET", v),
            None => std::env::remove_var("OVERSEER_SOCKET"),
        }
        if let Some(v) = old.1 {
            std::env::set_var("PATH", v);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_connection_closed_while_it_starts_ends_at_once_and_reports_nothing_more() {
        let m = Arc::new(ConnManager::default());
        let seen = Arc::new(Mutex::new(Vec::<(&'static str, String)>::new()));
        let emit = |name: &str| -> Emit {
            let (seen, name) = (seen.clone(), name.to_string());
            Arc::new(move |s| seen.lock().unwrap().push((s.phase, name.clone())))
        };
        let target = |host: &str| Target {
            kind: "ssh".into(),
            host: Some(host.into()),
            label: host.into(),
        };
        let dir = std::env::temp_dir().join(format!("ov-late-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ssh = dir.join("ssh");
        std::fs::write(&ssh, "#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
        std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let ctx = Ctx {
            ssh: SshCmd {
                program: ssh,
                config: None,
            },
            ..Default::default()
        };
        let first = tokio::spawn({
            let (m, emit, ctx) = (m.clone(), emit("a"), ctx.clone());
            let target = target("a");
            async move { m.connect(target, emit, ctx).await }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        let second = tokio::spawn({
            let (m, emit) = (m.clone(), emit("b"));
            let target = target("b");
            async move { m.connect(target, emit, ctx).await }
        });
        let late = tokio::time::timeout(Duration::from_secs(5), first)
            .await
            .expect("the replaced attempt still runs")
            .unwrap();
        assert_eq!(late.unwrap_err(), REPLACED);
        seen.lock().unwrap().clear();
        m.disconnect();
        let late = tokio::time::timeout(Duration::from_secs(5), second)
            .await
            .expect("the closed attempt still runs")
            .unwrap();
        assert_eq!(late.unwrap_err(), REPLACED);
        assert_eq!(*seen.lock().unwrap(), vec![]);
        assert!(m.current().is_none() && m.monitor.lock().unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_late_result_is_not_published_over_a_newer_connection() {
        let m = ConnManager::default();
        let old = m.end();
        assert!(m.if_current(old, || m.use_conn(DaemonConn::Local("/tmp/a.sock".into()))));
        let new = m.end();
        assert!(m.current().is_none());
        assert!(!m.if_current(old, || m.use_conn(DaemonConn::Local("/tmp/a.sock".into()))));
        assert!(m.current().is_none());
        assert!(m.if_current(new, || {}));
    }

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff(0), Duration::from_millis(500));
        assert_eq!(backoff(1), Duration::from_secs(1));
        assert_eq!(backoff(5), Duration::from_secs(16));
        assert_eq!(backoff(6), Duration::from_secs(30));
        assert_eq!(backoff(40), Duration::from_secs(30));
    }

    #[test]
    fn reconnect_retries_transient_errors_and_stops_on_permanent_ones() {
        let mut rc = Reconnect::default();
        assert_eq!(rc.attempt(), 1);
        assert_eq!(
            rc.failed("ssh: connect to host w port 22: No route to host"),
            Next::Retry(Duration::from_millis(500))
        );
        assert_eq!(
            rc.failed("Connection timed out during banner exchange"),
            Next::Retry(Duration::from_secs(1))
        );
        assert_eq!(
            rc.failed("Permission denied (publickey)."),
            Next::Retry(Duration::from_secs(2))
        );
        assert_eq!(rc.attempt(), 4);
        for _ in 0..10 {
            rc.failed("network is unreachable");
        }
        assert_eq!(
            rc.failed("network is unreachable"),
            Next::Retry(Duration::from_secs(30))
        );
        assert_eq!(rc.failed("Host key verification failed."), Next::GiveUp);
        rc.woke();
        assert_eq!(rc.attempt(), 1);
        assert_eq!(
            rc.failed("ssh: connect to host w port 22: Network is unreachable"),
            Next::Retry(Duration::from_millis(500))
        );
        assert_eq!(
            rc.failed(&crate::direct::client::host_key_changed("w", 22)),
            Next::GiveUp
        );
        assert_eq!(
            rc.failed(&crate::direct::client::auth_failed("u@w:22")),
            Next::GiveUp
        );
        assert_eq!(
            rc.failed("Host key of w not trusted (cancelled)"),
            Next::GiveUp
        );
        assert_eq!(rc.failed(crate::ssh::NOT_INSTALLED), Next::GiveUp);
        assert_eq!(
            Reconnect::default().failed("prompt cancelled"),
            Next::GiveUp
        );
        let m = ConnManager::default();
        assert_eq!(
            m.with_cancel("Permission denied (publickey).".into()),
            "Permission denied (publickey)."
        );
        m.clear_prompt(true);
        let e = m.with_cancel("Permission denied (publickey).".into());
        assert_eq!(Reconnect::default().failed(&e), Next::GiveUp);
        assert_eq!(m.with_cancel("x".into()), "x");
    }

    #[test]
    fn reporter_keeps_the_resolution_and_overlays_prompts() {
        let seen = Arc::new(Mutex::new(Vec::<ConnState>::new()));
        let s2 = seen.clone();
        let t = Target {
            kind: "ssh".into(),
            host: Some("ws".into()),
            label: "ws".into(),
        };
        let rep = Reporter::new(Arc::new(move |s| s2.lock().unwrap().push(s)), &t);
        rep.remember_resolved("ws → w:22");
        rep.set(ConnState::new("connecting", &t));
        let (_, p, _) = crate::askpass::ask("pw: ".into(), "");
        rep.prompt(Some(p));
        rep.prompt(None);
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].resolved.as_deref(), Some("ws → w:22"));
        assert_eq!(
            (seen[1].phase, seen[1].prompt.as_ref().map(|p| p.kind)),
            ("connecting", Some("secret"))
        );
        assert!(seen[2].prompt.is_none() && seen[2].resolved.is_some());
    }

    #[test]
    fn a_later_state_keeps_the_agent_choice_of_its_host() {
        let seen: Arc<Mutex<Vec<ConnState>>> = Arc::default();
        let s = seen.clone();
        let host = |h: &str| Target {
            kind: "ssh".into(),
            host: Some(h.into()),
            label: h.into(),
        };
        let rep = Reporter::new(Arc::new(move |c| s.lock().unwrap().push(c)), &host("a"));
        rep.remember_agent_forward(Some(false));
        rep.set(ConnState::new("connected", &host("a")));
        rep.remember_agent_forward(None);
        rep.set(ConnState::new("connected", &host("a")));
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].agent_forward, Some(false));
        assert_eq!(seen[1].agent_forward, None);
    }

    #[test]
    fn logged_lines_leave_the_proxy_command_out() {
        assert_eq!(
            without_proxy_command(
                "ssh: closed\n(h → 10.0.0.2:22 as bob via ProxyCommand `nc -X `cat p` %h`, agent /a, from ssh -G)"
            ),
            "ssh: closed\n(h → 10.0.0.2:22 as bob via ProxyCommand, agent /a, from ssh -G)"
        );
        let plain = "h → 10.0.0.2:22 via ProxyJump b";
        assert_eq!(without_proxy_command(plain), plain);
        let t = Target::default();
        let failed = ConnState {
            error: Some("closed\n(h via ProxyCommand `nc --auth pw`, from ssh -G)".into()),
            ..ConnState::new("error", &t)
        };
        let line = describe_change(&ConnState::new("connecting", &t), &failed).unwrap();
        assert!(line.contains("via ProxyCommand, from ssh -G"), "{line}");
        assert!(!line.contains("pw"), "{line}");
    }

    #[test]
    fn conn_state_serializes_like_the_frontend_type() {
        let s = ConnState {
            phase: "installing",
            target: Target {
                kind: "ssh".into(),
                host: Some("devbox".into()),
                label: "devbox".into(),
            },
            version: Some("0.1.0".into()),
            detail: Some("linux-x86_64 (8.0 MB)".into()),
            resolved: Some("devbox → d:22".into()),
            agent_forward: Some(false),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::json!({"phase":"installing","target":{"kind":"ssh","host":"devbox","label":"devbox"},"version":"0.1.0","detail":"linux-x86_64 (8.0 MB)","resolved":"devbox → d:22","agentForward":false})
        );
        let t: Target =
            serde_json::from_value(serde_json::json!({"kind":"local","label":"Local"})).unwrap();
        assert_eq!(t.host, None);
    }

    #[test]
    fn target_kinds_keep_their_wire_strings() {
        for (wire, kind) in [
            ("local", TargetKind::Local),
            ("ssh", TargetKind::Ssh),
            ("direct", TargetKind::Direct),
            ("future", TargetKind::Other("future".into())),
        ] {
            let t: Target = serde_json::from_value(json!({"kind": wire})).unwrap();
            assert_eq!(t.kind, kind);
            assert_eq!(serde_json::to_value(&t).unwrap()["kind"], wire);
        }
        assert_eq!(serde_json::to_value(Target::default()).unwrap()["kind"], "");
    }

    #[test]
    fn only_ssh_and_direct_targets_are_remote() {
        assert!(TargetKind::Ssh.is_remote());
        assert!(TargetKind::Direct.is_remote());
        assert!(!TargetKind::Local.is_remote());
        assert!(!TargetKind::Other("anything".into()).is_remote());
        assert!(!TargetKind::default().is_remote());
        assert!(!is_local(&Target {
            kind: "ssh".into(),
            ..Default::default()
        }));
        assert!(is_local(&Target {
            kind: "anything".into(),
            ..Default::default()
        }));
    }

    #[tokio::test]
    async fn a_remote_target_without_a_host_is_refused() {
        let ctx = Ctx::default();
        for (kind, err) in [
            ("ssh", "ssh target without a host"),
            ("direct", "direct target without a saved host"),
        ] {
            let t = Target {
                kind: kind.into(),
                ..Default::default()
            };
            let rep = Arc::new(Reporter::new(Arc::new(|_| {}), &t));
            assert_eq!(open(&t, &rep, &ctx, false, false).await.err().unwrap(), err);
        }
    }
}
