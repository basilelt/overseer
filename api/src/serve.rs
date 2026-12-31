use crate::{fail, lock, router, App};
use axum::body::{to_bytes, Body};
use axum::extract::{Request, State};
use axum::http::{header::CONTENT_LENGTH, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Extension;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::Notify;

pub const MAX_BODY_BYTES: usize = 2 << 20;
const BODY_TIMEOUT: Duration = Duration::from_secs(60);
const LOG_EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy)]
pub struct Limits {
    pub head: Duration,
    pub waiting: usize,
    pub grace: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            head: Duration::from_secs(30),
            waiting: 256,
            grace: Duration::from_secs(1),
        }
    }
}

// `eprintln!` panics once whatever reads stderr is gone.
pub(crate) fn log(text: &str) {
    let _ = writeln!(std::io::stderr(), "overseer-api: {text}");
}

struct Waiter {
    id: u64,
    since: Instant,
    close: Arc<Notify>,
}

struct Gate {
    limits: Limits,
    next: AtomicU64,
    queue: Mutex<VecDeque<Waiter>>,
    freed: Notify,
    logged: Mutex<Option<Instant>>,
}

pub struct Slot {
    id: u64,
    close: Arc<Notify>,
    admitted: AtomicBool,
    gate: Arc<Gate>,
}

impl Slot {
    /// False when the connection is being closed to make room: its request must not run.
    pub fn admit(&self) -> bool {
        self.admitted.load(Ordering::SeqCst) || self.leave(true)
    }

    fn leave(&self, admitted: bool) -> bool {
        let mut q = lock(&self.gate.queue);
        let at = q.iter().position(|w| w.id == self.id);
        if let Some(i) = at {
            q.remove(i);
            self.admitted.store(admitted, Ordering::SeqCst);
            self.gate.freed.notify_one();
        }
        at.is_some()
    }

    async fn expired(&self, after: Duration) {
        tokio::time::sleep(after).await;
        if self.admitted.load(Ordering::SeqCst) || !self.leave(false) {
            std::future::pending::<()>().await;
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.leave(false);
    }
}

pub(crate) fn closing() -> Response {
    fail(StatusCode::SERVICE_UNAVAILABLE, "too many connections").into_response()
}

impl Gate {
    fn new(limits: Limits) -> Arc<Gate> {
        Arc::new(Gate {
            limits,
            next: AtomicU64::new(0),
            queue: Mutex::new(VecDeque::new()),
            freed: Notify::new(),
            logged: Mutex::new(None),
        })
    }

    fn make_room(&self) -> Option<Duration> {
        let mut q = lock(&self.queue);
        if q.len() < self.limits.waiting {
            return None;
        }
        let left = self.limits.grace.saturating_sub(q.front()?.since.elapsed());
        if !left.is_zero() {
            return Some(left);
        }
        if let Some(w) = q.pop_front() {
            w.close.notify_one();
        }
        drop(q);
        let mut last = lock(&self.logged);
        if last.is_none_or(|t| t.elapsed() >= LOG_EVERY) {
            *last = Some(Instant::now());
            log(&format!(
                "{} connections without a valid token, closing the oldest",
                self.limits.waiting
            ));
        }
        None
    }

    async fn enter(self: &Arc<Self>) -> Arc<Slot> {
        while let Some(left) = self.make_room() {
            tokio::select! {
                _ = tokio::time::sleep(left) => {}
                _ = self.freed.notified() => {}
            }
        }
        let (id, close) = (
            self.next.fetch_add(1, Ordering::Relaxed),
            Arc::new(Notify::new()),
        );
        lock(&self.queue).push_back(Waiter {
            id,
            since: Instant::now(),
            close: close.clone(),
        });
        Arc::new(Slot {
            id,
            close,
            admitted: AtomicBool::new(false),
            gate: self.clone(),
        })
    }
}

fn too_large(h: &HeaderMap) -> bool {
    h.get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok()?.parse::<usize>().ok())
        .is_some_and(|n| n > MAX_BODY_BYTES)
}

pub async fn signed_in(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    if let Err(e) = app.who(req.headers()) {
        return e.into_response();
    }
    if req
        .extensions()
        .get::<Arc<Slot>>()
        .is_some_and(|s| !s.admit())
    {
        return closing();
    }
    let large = || {
        fail(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!("request body over {} MiB", MAX_BODY_BYTES >> 20),
        )
        .into_response()
    };
    if too_large(req.headers()) {
        return large();
    }
    let (parts, body) = req.into_parts();
    match tokio::time::timeout(BODY_TIMEOUT, to_bytes(body, MAX_BODY_BYTES)).await {
        Ok(Ok(b)) => next.run(Request::from_parts(parts, Body::from(b))).await,
        Ok(Err(_)) => large(),
        Err(_) => fail(
            StatusCode::REQUEST_TIMEOUT,
            &format!(
                "the request body did not arrive within {} s",
                BODY_TIMEOUT.as_secs()
            ),
        )
        .into_response(),
    }
}

pub async fn serve(listener: TcpListener, app: Arc<App>, limits: Limits) {
    let router = router(app);
    let gate = Gate::new(limits);
    loop {
        let stream = match listener.accept().await {
            Ok((s, _)) => s,
            Err(e) => {
                use std::io::ErrorKind::{ConnectionAborted, ConnectionRefused, ConnectionReset};
                if !matches!(
                    e.kind(),
                    ConnectionAborted | ConnectionRefused | ConnectionReset
                ) {
                    log(&format!("cannot accept a connection: {e}"));
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                continue;
            }
        };
        let slot = gate.enter().await;
        let service = TowerToHyperService::new(router.clone().layer(Extension(slot.clone())));
        tokio::spawn(async move {
            let conn = http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades();
            tokio::select! {
                _ = conn => {}
                _ = slot.close.notified() => {}
                _ = slot.expired(limits.head) => {}
            }
        });
    }
}
