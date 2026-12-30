use crate::daemon::Stream;
use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(crate) const MAX_WAITING: usize = 64;
const GRACE: Duration = Duration::from_secs(1);
const LOG_EVERY: Duration = Duration::from_secs(60);

pub(crate) type HangUp = Box<dyn FnOnce() + Send>;

struct Waiter {
    id: u64,
    since: Instant,
    hang_up: Option<HangUp>,
}

#[derive(Default)]
struct State {
    next: u64,
    queue: VecDeque<Waiter>,
}

pub(crate) struct Gate {
    max: usize,
    grace: Duration,
    state: Mutex<State>,
    freed: Condvar,
    notice: Notice,
}

pub(crate) struct Notice {
    log: fn(&str),
    last: Mutex<Option<Instant>>,
}

impl Notice {
    pub(crate) fn new(log: fn(&str)) -> Notice {
        Notice {
            log,
            last: Mutex::new(None),
        }
    }

    pub(crate) fn say(&self, text: &str) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|t| t.elapsed() >= LOG_EVERY) {
            *last = Some(Instant::now());
            (self.log)(text);
        }
    }
}

pub(crate) struct Pass {
    id: u64,
    gate: Arc<Gate>,
}

impl Pass {
    /// False when the connection was closed to make room: its request must not run.
    pub(crate) fn admit(self) -> bool {
        self.leave()
    }

    fn leave(&self) -> bool {
        let mut st = self.gate.lock();
        let at = st.queue.iter().position(|w| w.id == self.id);
        if let Some(i) = at {
            st.queue.remove(i);
            self.gate.freed.notify_all();
        }
        at.is_some()
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Gate {
    pub(crate) fn new(max: usize, log: fn(&str)) -> Arc<Gate> {
        Arc::new(Gate {
            max,
            grace: GRACE,
            state: Mutex::default(),
            freed: Condvar::new(),
            notice: Notice::new(log),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn enter(self: &Arc<Self>, hang_up: Option<HangUp>) -> Pass {
        let mut st = self.lock();
        while st.queue.len() >= self.max {
            let age = st.queue.front().map_or(self.grace, |w| w.since.elapsed());
            let left = self.grace.saturating_sub(age);
            if left.is_zero() {
                if let Some(f) = st.queue.pop_front().and_then(|w| w.hang_up) {
                    f();
                }
                self.notice.say(&format!(
                    "{} connections wait without an accepted request, closing the oldest",
                    self.max
                ));
            } else {
                st = self
                    .freed
                    .wait_timeout(st, left)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
        let id = st.next;
        st.next += 1;
        st.queue.push_back(Waiter {
            id,
            since: Instant::now(),
            hang_up,
        });
        Pass {
            id,
            gate: self.clone(),
        }
    }
}

pub(crate) struct Timed<S> {
    inner: S,
    end: Option<Instant>,
    each: Duration,
}

impl<S: Stream> Timed<S> {
    pub(crate) fn new(inner: S, total: Duration) -> Timed<S> {
        Timed {
            inner,
            end: Some(Instant::now() + total),
            each: total,
        }
    }

    pub(crate) fn each_read(mut self, each: Duration) -> Timed<S> {
        self.each = each;
        self
    }

    pub(crate) fn untimed(&mut self, each_read: Option<Duration>) {
        self.end = None;
        let _ = self.inner.set_read_timeout(each_read);
    }
}

impl<S: Stream> Read for Timed<S> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        if let Some(end) = self.end {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ErrorKind::TimedOut.into());
            }
            self.inner.set_read_timeout(Some(left.min(self.each)))?;
        }
        self.inner.read(b)
    }
}

impl<S: Write> Write for Timed<S> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.inner.write(b)
    }

    fn write_vectored(&mut self, b: &[std::io::IoSlice<'_>]) -> std::io::Result<usize> {
        self.inner.write_vectored(b)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<S: Stream> Stream for Timed<S> {
    fn set_read_timeout(&self, d: Option<Duration>) -> std::io::Result<()> {
        self.inner.set_read_timeout(d)
    }

    fn reader(&self) -> Option<Box<dyn Read + Send>> {
        self.inner.reader()
    }

    fn peer(&self) -> Option<u32> {
        self.inner.peer()
    }

    fn hang_up(&self) {
        self.inner.hang_up()
    }

    fn closer(&self) -> Option<HangUp> {
        self.inner.closer()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    fn gate(max: usize, grace: Duration) -> Arc<Gate> {
        let mut g = Gate::new(max, |_| {});
        Arc::get_mut(&mut g).unwrap().grace = grace;
        g
    }

    fn closing(tx: &mpsc::Sender<u8>, n: u8) -> Option<HangUp> {
        let tx = tx.clone();
        Some(Box::new(move || tx.send(n).unwrap()))
    }

    #[test]
    fn the_oldest_waiting_connection_makes_room() {
        let g = gate(2, Duration::ZERO);
        let (tx, rx) = mpsc::channel();
        let passes: Vec<Pass> = (0..4).map(|n| g.enter(closing(&tx, n))).collect();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0, 1]);
        drop(passes);
        assert!(g.lock().queue.is_empty());
        assert_eq!(rx.try_iter().count(), 0);
    }

    #[test]
    fn an_admitted_connection_is_never_closed() {
        let g = gate(2, Duration::ZERO);
        let (tx, rx) = mpsc::channel();
        drop(g.enter(closing(&tx, 9)));
        let _passes: Vec<Pass> = (0..3).map(|n| g.enter(closing(&tx, n))).collect();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn a_connection_closed_to_make_room_is_not_admitted_any_more() {
        let g = gate(1, Duration::ZERO);
        let (first, second) = (g.enter(None), g.enter(None));
        assert!(!first.admit());
        assert!(second.admit());
        assert!(g.lock().queue.is_empty());
    }

    #[test]
    fn a_burst_waits_for_the_ones_before_it_instead_of_closing_them() {
        let g = gate(2, Duration::from_secs(60));
        let closed = Arc::new(AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..20 {
                s.spawn(|| {
                    let c = closed.clone();
                    let _pass = g.enter(Some(Box::new(move || {
                        c.fetch_add(1, Ordering::SeqCst);
                    })));
                });
            }
        });
        assert_eq!(closed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_notice_is_said_once_a_minute() {
        static SAID: AtomicUsize = AtomicUsize::new(0);
        let n = Notice::new(|_| {
            SAID.fetch_add(1, Ordering::SeqCst);
        });
        n.say("a");
        n.say("b");
        assert_eq!(SAID.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_head_sent_byte_by_byte_ends_at_its_deadline() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (s, _) = l.accept().unwrap();
        std::thread::spawn(move || {
            while c.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let mut t = Timed::new(s, Duration::from_millis(200));
        let started = Instant::now();
        let e = std::io::copy(&mut t, &mut std::io::sink()).unwrap_err();
        assert!(matches!(
            e.kind(),
            ErrorKind::TimedOut | ErrorKind::WouldBlock
        ));
        assert!(started.elapsed() < Duration::from_secs(5));
        t.untimed(Some(Duration::from_secs(5)));
        assert_eq!(t.read(&mut [0u8; 1]).unwrap(), 1);
    }
}
