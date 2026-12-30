use crate::conn::ConnManager;
use crate::http;
use crate::sse::SseParser;
use crate::transport::DaemonConn;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PortSettings {
    pub auto_forward: bool,
    pub ignore: Vec<u16>,
    pub localhost_only: bool,
}

impl Default for PortSettings {
    fn default() -> Self {
        Self {
            auto_forward: true,
            ignore: vec![22],
            localhost_only: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Forward {
    pub remote_port: u16,
    pub local_port: u16,
    pub local_addr: String,
    pub url: String,
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub process: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub term_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct PortsState {
    pub remote: bool,
    pub detected: Vec<Value>,
    pub forwards: Vec<Forward>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<Forward>,
}

pub type Watcher = Box<dyn Fn(&PortsState) + Send + Sync>;

struct Active {
    info: Forward,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct Inner {
    settings: PortSettings,
    remote: bool,
    detected: BTreeMap<u16, Value>,
    forwards: BTreeMap<u16, Active>,
    watchers: HashMap<u32, Watcher>,
    tracker: Option<JoinHandle<()>>,
    generation: u64,
    stopped: std::collections::HashSet<u16>,
    moving: std::collections::HashSet<u16>,
    closed: bool,
}

pub struct Ports {
    conn: Arc<ConnManager>,
    inner: Mutex<Inner>,
}

pub fn candidates(preferred: u16) -> Vec<u16> {
    if preferred == 0 {
        return vec![0];
    }
    let mut out: Vec<u16> = (0..=20u16)
        .filter_map(|i| preferred.checked_add(i))
        .filter(|p| *p != 0)
        .collect();
    out.push(0);
    out
}

pub async fn bind_free(addr: &str, preferred: u16) -> std::io::Result<TcpListener> {
    let mut last = None;
    for p in candidates(preferred) {
        match TcpListener::bind((addr, p)).await {
            Ok(l) => return Ok(l),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free port")))
}

fn port_of(v: &Value) -> Option<u16> {
    v.get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
}

const MAX_AUTO: usize = 64;
const ACCEPT_RETRY: Duration = Duration::from_millis(200);

/// Ports where a program of this computer expects its own service: an automatic forward must not
/// answer there in its place, so it takes a free port instead. A manual forward keeps the number.
const LOCAL_SERVICES: [u16; 18] = [
    1433, 1521, 2375, 2376, 3306, 3389, 5432, 5672, 5900, 5984, 6379, 6443, 8200, 9092, 9200,
    11211, 11434, 27017,
];

fn auto_local(port: u16) -> Option<u16> {
    (port < 1024 || LOCAL_SERVICES.contains(&port)).then_some(0)
}

fn wants_auto(s: &PortSettings, port: u16) -> bool {
    s.auto_forward && !s.ignore.contains(&port)
}

fn bind_addr(s: &PortSettings) -> &'static str {
    if s.localhost_only {
        "127.0.0.1"
    } else {
        "0.0.0.0"
    }
}

impl Inner {
    /// What changed while the listener of `f` was being bound, when it must not serve any more.
    fn outdated(&self, f: &Forward, generation: u64) -> Option<&'static str> {
        if self.generation != generation {
            return Some("the connection changed");
        }
        if self.stopped.contains(&f.remote_port) {
            return Some("the port was stopped");
        }
        (f.source == "auto" && !self.detected.contains_key(&f.remote_port))
            .then_some("the port is no longer open")
    }

    fn free_for_auto(&self, port: u16) -> bool {
        let retry = |a: &Active| a.info.error.is_some() && a.info.source == "auto";
        !self.stopped.contains(&port)
            && !self.moving.contains(&port)
            && self.forwards.get(&port).is_none_or(retry)
    }
}

impl Ports {
    pub fn new(conn: Arc<ConnManager>) -> Arc<Self> {
        Arc::new(Self {
            conn,
            inner: Mutex::new(Inner::default()),
        })
    }

    pub fn snapshot(&self) -> PortsState {
        let g = self.inner.lock().unwrap();
        PortsState {
            remote: g.remote,
            detected: g.detected.values().cloned().collect(),
            forwards: g.forwards.values().map(|a| a.info.clone()).collect(),
            added: vec![],
        }
    }

    fn notify(&self, added: Vec<Forward>) {
        let mut s = self.snapshot();
        s.added = added;
        let g = self.inner.lock().unwrap();
        for w in g.watchers.values() {
            w(&s);
        }
    }

    pub fn watch(&self, id: u32, w: Watcher) {
        let s = self.snapshot();
        w(&s);
        self.inner.lock().unwrap().watchers.insert(id, w);
    }

    pub fn unwatch(&self, id: u32) {
        self.inner.lock().unwrap().watchers.remove(&id);
    }

    pub fn unwatch_all(&self) -> usize {
        let mut g = self.inner.lock().unwrap();
        let n = g.watchers.len();
        g.watchers.clear();
        n
    }

    pub fn reset(&self) {
        let mut g = self.inner.lock().unwrap();
        g.generation += 1;
        if let Some(t) = g.tracker.take() {
            t.abort();
        }
        for (_, a) in std::mem::take(&mut g.forwards) {
            a.task.abort();
        }
        g.detected.clear();
        g.stopped.clear();
        g.remote = false;
        drop(g);
        self.notify(vec![]);
    }

    pub async fn configure(self: &Arc<Self>, settings: PortSettings) {
        let rebind = {
            let mut g = self.inner.lock().unwrap();
            let rebind = g.settings.localhost_only != settings.localhost_only;
            g.settings = settings;
            rebind
        };
        if rebind {
            let (olds, generation): (Vec<u16>, u64) = {
                let g = self.inner.lock().unwrap();
                (g.forwards.keys().copied().collect(), g.generation)
            };
            for remote in olds {
                let old = {
                    let mut g = self.inner.lock().unwrap();
                    if g.generation != generation {
                        break;
                    }
                    let old = g.forwards.remove(&remote);
                    if old.is_some() {
                        g.moving.insert(remote);
                    }
                    old
                };
                let Some(Active { info, task }) = old else {
                    continue;
                };
                task.abort();
                let _ = task.await;
                let local = Some(info.local_port);
                if let Err(e) = self.listen(remote, local, info.source, generation).await {
                    self.keep_failed(info, generation, e);
                }
                self.inner.lock().unwrap().moving.remove(&remote);
            }
        }
        let added = self.sync_auto().await;
        self.notify(added);
    }

    fn keep_failed(&self, mut info: Forward, generation: u64, error: String) {
        let mut g = self.inner.lock().unwrap();
        if g.outdated(&info, generation).is_some() || g.forwards.contains_key(&info.remote_port) {
            return;
        }
        info.error = Some(error);
        let task = tokio::spawn(async {});
        g.forwards.insert(info.remote_port, Active { info, task });
    }

    pub fn stop(&self) {
        {
            let mut g = self.inner.lock().unwrap();
            g.closed = true;
            g.watchers.clear();
            if let Some(t) = g.tracker.take() {
                t.abort();
            }
        }
        self.reset();
    }

    pub fn ensure_tracking(self: &Arc<Self>) {
        let mut g = self.inner.lock().unwrap();
        if g.closed || g.tracker.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        let me = self.clone();
        g.tracker = Some(tokio::spawn(async move { me.track().await }));
    }

    async fn track(self: Arc<Self>) {
        loop {
            let conn = self.conn.wait_current().await;
            let remote = matches!(*conn, DaemonConn::Tunnel(_));
            let generation = {
                let mut g = self.inner.lock().unwrap();
                g.remote = remote;
                g.generation
            };
            if let Ok(res) = conn.request("GET", "/v1/ports", None).await {
                if res.head.status == 200 {
                    let list = http::json_body(&res.body);
                    let ports: Vec<Value> = list.as_array().cloned().unwrap_or_default();
                    self.replace_detected(ports, generation).await;
                }
            }
            let mut parser = SseParser::default();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
            let me = self.clone();
            let applier = tokio::spawn(async move {
                while let Some(ev) = rx.recv().await {
                    me.apply_event(&ev, generation).await;
                }
            });
            crate::sse::stream(&conn, None, &mut parser, |v| {
                if v["type"].as_str().is_some_and(|t| t.starts_with("port.")) {
                    let _ = tx.send(v);
                }
            })
            .await;
            drop(tx);
            let _ = applier.await;
            drop(conn);
            let mut rx = self.conn.subscribe();
            let _ =
                tokio::time::timeout(Duration::from_secs(2), rx.wait_for(|c| c.is_none())).await;
        }
    }

    async fn replace_detected(self: &Arc<Self>, ports: Vec<Value>, generation: u64) {
        {
            let mut g = self.inner.lock().unwrap();
            if g.generation != generation {
                return;
            }
            g.detected = ports
                .into_iter()
                .filter_map(|p| Some((port_of(&p)?, p)))
                .collect();
            let gone: Vec<u16> = g
                .forwards
                .iter()
                .filter(|(p, a)| a.info.source == "auto" && !g.detected.contains_key(p))
                .map(|(p, _)| *p)
                .collect();
            for p in gone {
                if let Some(a) = g.forwards.remove(&p) {
                    a.task.abort();
                }
            }
        }
        let added = self.sync_auto().await;
        self.notify(added);
    }

    async fn apply_event(self: &Arc<Self>, ev: &Value, generation: u64) {
        let data = &ev["data"];
        let Some(port) = port_of(data) else { return };
        let mut added = vec![];
        match ev["type"].as_str() {
            Some("port.opened") => {
                {
                    let mut g = self.inner.lock().unwrap();
                    if g.generation != generation {
                        return;
                    }
                    g.detected.insert(port, data.clone());
                }
                added = self.sync_auto().await;
            }
            Some("port.closed") => {
                {
                    let mut g = self.inner.lock().unwrap();
                    g.detected.remove(&port);
                    let auto = |a: &Active| a.info.source == "auto";
                    if g.forwards.get(&port).is_some_and(auto) {
                        if let Some(a) = g.forwards.remove(&port) {
                            a.task.abort();
                        }
                    }
                }
                added = self.sync_auto().await;
            }
            _ => return,
        }
        self.notify(added);
    }

    async fn sync_auto(self: &Arc<Self>) -> Vec<Forward> {
        let todo: Vec<u16> = {
            let g = self.inner.lock().unwrap();
            if !g.remote {
                return vec![];
            }
            let auto = |a: &&Active| a.info.source == "auto" && a.info.error.is_none();
            let room = MAX_AUTO.saturating_sub(g.forwards.values().filter(auto).count());
            g.detected
                .keys()
                .copied()
                .filter(|p| wants_auto(&g.settings, *p) && g.free_for_auto(*p))
                .take(room)
                .collect()
        };
        let mut added = vec![];
        for p in todo {
            if let Ok(f) = self.forward(p, auto_local(p), "auto").await {
                added.push(f);
            }
        }
        added
    }

    pub async fn forward(
        self: &Arc<Self>,
        remote_port: u16,
        local_port: Option<u16>,
        source: &'static str,
    ) -> Result<Forward, String> {
        let generation = {
            let mut g = self.inner.lock().unwrap();
            if source == "manual" {
                if let Some(a) = g
                    .forwards
                    .get(&remote_port)
                    .filter(|a| a.info.error.is_none())
                {
                    return Err(format!(
                        "port {remote_port} is already forwarded to {}:{}",
                        a.info.local_addr, a.info.local_port
                    ));
                }
                g.stopped.remove(&remote_port);
            }
            g.generation
        };
        let info = self
            .listen(remote_port, local_port, source, generation)
            .await?;
        if source == "manual" {
            self.notify(vec![]);
        }
        Ok(info)
    }

    async fn listen(
        self: &Arc<Self>,
        remote_port: u16,
        local_port: Option<u16>,
        source: &'static str,
        generation: u64,
    ) -> Result<Forward, String> {
        let (addr, detected, remote) = {
            let g = self.inner.lock().unwrap();
            if let Some(a) = g
                .forwards
                .get(&remote_port)
                .filter(|a| a.info.error.is_none())
            {
                return Ok(a.info.clone());
            }
            (
                bind_addr(&g.settings),
                g.detected.get(&remote_port).cloned(),
                g.remote,
            )
        };
        if !remote {
            return Err(
                "ports of the local daemon are reachable directly; forwarding is for remote hosts"
                    .into(),
            );
        }
        let listener = bind_free(addr, local_port.unwrap_or(remote_port))
            .await
            .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        let local = listener.local_addr().map_err(|e| e.to_string())?.port();
        let d = detected.unwrap_or(Value::Null);
        let info = Forward {
            remote_port,
            local_port: local,
            local_addr: addr.into(),
            url: format!("http://localhost:{local}"),
            source,
            process: d["process"].as_str().map(String::from),
            pid: d["pid"].as_u64(),
            term_id: d["termId"].as_str().map(String::from),
            project: d["project"].as_str().map(String::from),
            error: None,
        };
        {
            let mut g = self.inner.lock().unwrap();
            if let Some(why) = g.outdated(&info, generation) {
                return Err(why.into());
            }
            if info.local_addr == bind_addr(&g.settings) {
                let task = tokio::spawn(serve(listener, self.conn.clone(), remote_port));
                let active = Active {
                    info: info.clone(),
                    task,
                };
                if let Some(old) = g.forwards.insert(remote_port, active) {
                    old.task.abort();
                }
                return Ok(info);
            }
        }
        drop(listener);
        Box::pin(self.listen(remote_port, local_port, source, generation)).await
    }

    fn drop_forward(&self, remote_port: u16) -> bool {
        let removed = self.inner.lock().unwrap().forwards.remove(&remote_port);
        removed.map(|a| a.task.abort()).is_some()
    }

    pub fn unforward(&self, remote_port: u16) {
        self.inner.lock().unwrap().stopped.insert(remote_port);
        if self.drop_forward(remote_port) {
            self.notify(vec![]);
        }
    }
}

/// Dropping this future closes the listener and every connection accepted through it.
async fn serve(listener: TcpListener, conn: Arc<ConnManager>, remote_port: u16) {
    let mut open = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((sock, _)) => { open.spawn(relay(sock, conn.clone(), remote_port)); }
                Err(_) => tokio::time::sleep(ACCEPT_RETRY).await,
            },
            Some(_) = open.join_next() => {}
        }
    }
}

async fn relay(mut sock: tokio::net::TcpStream, conn: Arc<ConnManager>, remote_port: u16) {
    let Ok(c) = tokio::time::timeout(Duration::from_secs(30), conn.wait_current()).await else {
        return;
    };
    let DaemonConn::Tunnel(t) = &*c else { return };
    let Ok(mut stream) = t.mux.open(&format!("tcp:{remote_port}")).await else {
        return;
    };
    drop(c);
    let _ = tokio::io::copy_bidirectional(&mut sock, &mut stream).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stopped_ports_never_track_again() {
        let p = Ports::new(Arc::new(ConnManager::default()));
        p.ensure_tracking();
        assert!(p.inner.lock().unwrap().tracker.is_some());
        p.watch(1, Box::new(|_| {}));
        p.stop();
        p.ensure_tracking();
        let g = p.inner.lock().unwrap();
        assert!(g.tracker.is_none() && g.watchers.is_empty());
    }

    #[tokio::test]
    async fn a_reset_restarts_the_tracker_on_the_new_generation() {
        let p = Ports::new(Arc::new(ConnManager::default()));
        p.ensure_tracking();
        let old = p
            .inner
            .lock()
            .unwrap()
            .tracker
            .as_ref()
            .unwrap()
            .abort_handle();
        p.reset();
        p.ensure_tracking();
        let fresh = p
            .inner
            .lock()
            .unwrap()
            .tracker
            .as_ref()
            .unwrap()
            .abort_handle();
        assert_ne!(old.id(), fresh.id());
        tokio::time::timeout(Duration::from_secs(2), async {
            while !old.is_finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the tracker of the previous generation still runs");
    }

    fn remote_ports() -> Arc<Ports> {
        let p = Ports::new(Arc::new(ConnManager::default()));
        p.inner.lock().unwrap().remote = true;
        p
    }

    async fn free_port() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn stopping_a_forward_closes_the_connections_made_through_it() {
        use tokio::io::AsyncReadExt;
        let p = remote_ports();
        let f = p.forward(free_port().await, None, "manual").await.unwrap();
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", f.local_port))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        p.unforward(f.remote_port);
        let mut b = [0u8; 1];
        let end = tokio::time::timeout(Duration::from_secs(5), c.read(&mut b))
            .await
            .expect("the connection outlived its forward");
        assert!(!matches!(end, Ok(n) if n > 0));
    }

    #[tokio::test]
    async fn a_new_listen_address_keeps_the_local_port_and_drops_the_old_listener() {
        let p = remote_ports();
        let f = p.forward(free_port().await, None, "manual").await.unwrap();
        assert_eq!(f.local_addr, "127.0.0.1");
        p.configure(PortSettings {
            localhost_only: false,
            ..Default::default()
        })
        .await;
        let now = &p.snapshot().forwards[0];
        assert_eq!(
            (now.local_addr.as_str(), now.local_port),
            ("0.0.0.0", f.local_port)
        );
        p.reset();
    }

    #[tokio::test]
    async fn a_host_switch_during_a_new_listen_address_brings_nothing_back() {
        let p = remote_ports();
        p.forward(free_port().await, None, "manual").await.unwrap();
        let all = PortSettings {
            localhost_only: false,
            ..Default::default()
        };
        let switch = async {
            p.reset();
            p.inner.lock().unwrap().remote = true;
        };
        tokio::join!(p.configure(all), switch);
        assert_eq!(p.snapshot().forwards, vec![]);
    }

    #[tokio::test]
    async fn a_forward_stopped_during_a_new_listen_address_stays_stopped() {
        let p = remote_ports();
        let f = p.forward(free_port().await, None, "manual").await.unwrap();
        let all = PortSettings {
            localhost_only: false,
            ..Default::default()
        };
        tokio::join!(p.configure(all), async { p.unforward(f.remote_port) });
        assert_eq!(p.snapshot().forwards, vec![]);
    }

    #[tokio::test]
    async fn a_forward_keeps_its_source_when_its_port_opens_during_a_new_listen_address() {
        let p = remote_ports();
        let (port, local) = (free_port().await, free_port().await);
        p.forward(port, Some(local), "manual").await.unwrap();
        let generation = p.inner.lock().unwrap().generation;
        let all = PortSettings {
            localhost_only: false,
            ..Default::default()
        };
        let opened = serde_json::json!({"type": "port.opened", "data": {"port": port}});
        tokio::join!(p.configure(all), p.apply_event(&opened, generation));
        let now = p.snapshot().forwards.remove(0);
        assert_eq!((now.source, now.local_port), ("manual", local));
        assert!(p.inner.lock().unwrap().moving.is_empty());
        p.reset();
    }

    #[tokio::test]
    async fn a_new_listen_address_that_fails_leaves_the_forward_with_its_error() {
        let p = remote_ports();
        let f = p.forward(free_port().await, None, "manual").await.unwrap();
        p.inner.lock().unwrap().remote = false;
        p.configure(PortSettings {
            localhost_only: false,
            ..Default::default()
        })
        .await;
        let now = p.snapshot().forwards;
        assert_eq!((now.len(), now[0].remote_port), (1, f.remote_port));
        assert!(now[0].error.is_some());
        let mut g = p.inner.lock().unwrap();
        assert!(
            !g.free_for_auto(f.remote_port),
            "a manual one is not retried"
        );
        g.forwards.get_mut(&f.remote_port).unwrap().info.source = "auto";
        assert!(g.free_for_auto(f.remote_port));
    }

    #[tokio::test]
    async fn failed_forwards_leave_the_automatic_places_free() {
        let p = remote_ports();
        let gen = p.inner.lock().unwrap().generation;
        let ports: Vec<Value> = (0..MAX_AUTO as u16 + 5)
            .map(|n| serde_json::json!({ "port": 42_000 + n }))
            .collect();
        p.replace_detected(ports, gen).await;
        for a in p.inner.lock().unwrap().forwards.values_mut().take(3) {
            a.info.error = Some("too many open files".into());
        }
        p.sync_auto().await;
        let live = p.snapshot().forwards;
        assert_eq!(live.iter().filter(|f| f.error.is_none()).count(), MAX_AUTO);
        p.reset();
    }

    #[tokio::test]
    async fn a_forward_that_lost_its_listener_says_why_and_can_be_made_again() {
        let p = remote_ports();
        let f = p.forward(free_port().await, None, "manual").await.unwrap();
        let generation = p.inner.lock().unwrap().generation;
        p.drop_forward(f.remote_port);
        p.keep_failed(f.clone(), generation + 1, "no".into());
        assert_eq!(p.snapshot().forwards, vec![]);
        p.keep_failed(f.clone(), generation, "too many open files".into());
        assert_eq!(
            p.snapshot().forwards[0].error.as_deref(),
            Some("too many open files")
        );
        let again = p.forward(f.remote_port, None, "manual").await.unwrap();
        assert_eq!(p.snapshot().forwards, vec![again]);
        p.unforward(f.remote_port);
        p.keep_failed(f, generation, "too many open files".into());
        assert_eq!(p.snapshot().forwards, vec![]);
    }

    #[tokio::test]
    async fn a_forward_bound_during_a_change_does_not_outlive_it() {
        let p = remote_ports();
        let f = Forward {
            remote_port: 9000,
            local_port: 9000,
            local_addr: "127.0.0.1".into(),
            url: String::new(),
            source: "auto",
            process: None,
            pid: None,
            term_id: None,
            project: None,
            error: None,
        };
        let mut g = p.inner.lock().unwrap();
        let now = g.generation;
        assert_eq!(g.outdated(&f, now), Some("the port is no longer open"));
        g.detected.insert(9000, Value::Null);
        assert_eq!(g.outdated(&f, now), None);
        g.stopped.insert(9000);
        assert_eq!(g.outdated(&f, now), Some("the port was stopped"));
        g.stopped.clear();
        g.generation += 1;
        assert_eq!(g.outdated(&f, now), Some("the connection changed"));
    }

    #[tokio::test]
    async fn automatic_forwards_stop_at_the_limit_and_leave_room_when_one_closes() {
        let p = remote_ports();
        let gen = p.inner.lock().unwrap().generation;
        let port = |n: usize| 41_000 + n as u16;
        let ports = (0..MAX_AUTO + 5)
            .map(|n| serde_json::json!({ "port": port(n) }))
            .collect();
        p.replace_detected(ports, gen).await;
        assert_eq!(p.snapshot().forwards.len(), MAX_AUTO);
        p.forward(port(MAX_AUTO + 4), None, "manual").await.unwrap();
        assert_eq!(p.snapshot().forwards.len(), MAX_AUTO + 1);
        let closed = serde_json::json!({"type": "port.closed", "data": {"port": port(0)}});
        p.apply_event(&closed, gen).await;
        assert_eq!(p.snapshot().forwards.len(), MAX_AUTO + 1);
        p.reset();
    }

    #[tokio::test]
    async fn automatic_forwards_leave_the_ports_of_local_services_alone() {
        assert_eq!(auto_local(5432), Some(0));
        assert_eq!(auto_local(80), Some(0));
        assert_eq!(auto_local(5173), None);
        let p = remote_ports();
        let gen = p.inner.lock().unwrap().generation;
        p.replace_detected(vec![serde_json::json!({"port": 11434})], gen)
            .await;
        let auto = p.snapshot().forwards[0].clone();
        assert!(auto.local_port > 1024 && auto.local_port != 11434);
        p.unforward(11434);
        assert_eq!(candidates(0), vec![0]);
        p.reset();
    }

    #[test]
    fn candidate_ports() {
        let c = candidates(5173);
        assert_eq!(&c[..3], &[5173, 5174, 5175]);
        assert_eq!(c.len(), 22);
        assert_eq!(*c.last().unwrap(), 0);
        assert_eq!(candidates(65535), vec![65535, 0]);
    }

    #[tokio::test]
    async fn binds_the_next_free_port_when_taken() {
        let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = taken.local_addr().unwrap().port();
        let l = bind_free("127.0.0.1", port).await.unwrap();
        let got = l.local_addr().unwrap().port();
        assert_ne!(got, port);
        assert!(got > port && got <= port.saturating_add(20) || port > 65515);
    }

    #[test]
    fn auto_forward_respects_settings() {
        let s = PortSettings::default();
        assert!(wants_auto(&s, 5173));
        assert!(!wants_auto(&s, 22));
        assert!(!wants_auto(
            &PortSettings {
                auto_forward: false,
                ..s.clone()
            },
            5173
        ));
        let v: PortSettings = serde_json::from_value(
            serde_json::json!({"autoForward":true,"ignore":[22,9000],"localhostOnly":false}),
        )
        .unwrap();
        assert!(!wants_auto(&v, 9000) && !v.localhost_only);
    }

    #[tokio::test]
    async fn local_mode_lists_ports_without_forwarding() {
        let p = Ports::new(Arc::new(ConnManager::default()));
        let seen = Arc::new(Mutex::new(Vec::<PortsState>::new()));
        let s2 = seen.clone();
        p.watch(1, Box::new(move |s| s2.lock().unwrap().push(s.clone())));
        let gen = p.inner.lock().unwrap().generation;
        p.replace_detected(
            vec![serde_json::json!({"port": 5173, "process": "node"})],
            gen,
        )
        .await;
        assert!(p
            .forward(5173, None, "manual")
            .await
            .unwrap_err()
            .contains("local"));
        let last = seen.lock().unwrap().last().cloned().unwrap();
        assert!(!last.remote && last.forwards.is_empty() && last.added.is_empty());
        assert_eq!(port_of(&last.detected[0]), Some(5173));
        p.reset();
        assert!(seen.lock().unwrap().last().unwrap().detected.is_empty());
    }

    #[tokio::test]
    async fn remote_ports_are_auto_forwarded_and_dropped_on_close() {
        let p = Ports::new(Arc::new(ConnManager::default()));
        p.inner.lock().unwrap().remote = true;
        let seen = Arc::new(Mutex::new(Vec::<PortsState>::new()));
        let s2 = seen.clone();
        p.watch(1, Box::new(move |s| s2.lock().unwrap().push(s.clone())));
        let gen = p.inner.lock().unwrap().generation;
        let free = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let ev = serde_json::json!({"type": "port.opened", "data": {"port": free, "process": "python3", "pid": 7, "termId": "t1"}});
        p.apply_event(&ev, gen).await;
        let last = seen.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last.added.len(), 1);
        let f = &last.added[0];
        assert_eq!(
            (
                f.remote_port,
                f.source,
                f.process.as_deref(),
                f.term_id.as_deref()
            ),
            (free, "auto", Some("python3"), Some("t1"))
        );
        assert_eq!(f.url, format!("http://localhost:{}", f.local_port));
        let ignored = serde_json::json!({"type": "port.opened", "data": {"port": 22}});
        p.apply_event(&ignored, gen).await;
        assert_eq!(p.snapshot().forwards.len(), 1);
        p.apply_event(
            &serde_json::json!({"type": "port.closed", "data": {"port": free}}),
            gen,
        )
        .await;
        let s = p.snapshot();
        assert!(s.forwards.is_empty());
        assert_eq!(s.detected.len(), 1);
        let m = p.forward(free, None, "manual").await.unwrap();
        p.apply_event(
            &serde_json::json!({"type": "port.closed", "data": {"port": free}}),
            gen,
        )
        .await;
        assert_eq!(p.snapshot().forwards, vec![m]);
        assert!(p
            .forward(free, None, "manual")
            .await
            .unwrap_err()
            .contains("already forwarded"));
        p.unforward(free);
        assert!(p.snapshot().forwards.is_empty());
        p.apply_event(&ev, gen).await;
        assert!(
            p.snapshot().forwards.is_empty(),
            "a stopped port is not auto-forwarded again"
        );
        p.configure(PortSettings::default()).await;
        assert!(p.snapshot().forwards.is_empty());
        p.forward(free, None, "manual").await.unwrap();
        p.unforward(free);
    }
}
