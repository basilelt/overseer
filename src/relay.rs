use crate::daemon::{read_head, HeadErr, Stream};
use crate::gate::{Gate, Notice, Pass, Timed, MAX_WAITING};
use crate::http::{header, respond_err, respond_raw};
use std::io::{BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::protocol::{Role, WebSocketConfig};
use tungstenite::{Message, WebSocket};

const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const SILENCE: Duration = Duration::from_secs(60);
const REJECT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_DRAIN: u64 = 64 << 10;
const MAX_FRAME: usize = 256 << 10;
const CHUNK: usize = 16 << 10;
const STACK: usize = 256 << 10;
const DEFAULT_LISTEN: &str = "127.0.0.1:8022";
const DEFAULT_ALLOW: &str = "127.0.0.1:22";
const DEFAULT_ORIGINS: [&str; 3] = [
    "https://basilelt.github.io",
    "http://localhost:*",
    "http://127.0.0.1:*",
];
const DEFAULT_MAX_CONNS: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub listen: SocketAddr,
    pub allow: Vec<String>,
    pub origins: Vec<String>,
    pub max_conns: usize,
}

fn valid_target(t: &str) -> bool {
    t.rsplit_once(':').is_some_and(|(h, p)| {
        !h.is_empty()
            && p.parse::<u16>().is_ok()
            && !h.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

impl Config {
    pub fn parse(rest: &[String]) -> Result<Config, String> {
        let mut listen = None;
        let mut allow = vec![];
        let mut origins = vec![];
        let mut max_conns = DEFAULT_MAX_CONNS;
        let mut it = rest.iter();
        while let Some(a) = it.next() {
            let mut val = || it.next().ok_or(format!("{a} needs a value"));
            match a.as_str() {
                "--listen" => {
                    let v = val()?;
                    listen = Some(
                        v.parse::<SocketAddr>()
                            .map_err(|_| format!("--listen needs ADDR:PORT, got {v}"))?,
                    );
                }
                "--allow" => {
                    let v = val()?;
                    if !valid_target(v) {
                        return Err(format!("--allow needs HOST:PORT, got {v}"));
                    }
                    allow.push(v.to_ascii_lowercase());
                }
                "--origin" => origins.push(val()?.trim_end_matches('/').to_ascii_lowercase()),
                "--max-conns" => {
                    max_conns = val()?
                        .parse::<usize>()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or("--max-conns needs a positive number")?;
                }
                other => return Err(format!("unknown option {other} for `relay`")),
            }
        }
        if allow.is_empty() {
            allow.push(DEFAULT_ALLOW.into());
        }
        if origins.is_empty() {
            origins = DEFAULT_ORIGINS.iter().map(|s| s.to_string()).collect();
        }
        Ok(Config {
            listen: listen.unwrap_or_else(|| DEFAULT_LISTEN.parse().expect("default listen")),
            allow,
            origins,
            max_conns,
        })
    }
}

pub fn origin_ok(origins: &[String], origin: &str) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    origins.iter().any(|e| match e.strip_suffix('*') {
        Some(prefix) => o.strip_prefix(prefix).is_some_and(|port| {
            (1..=5).contains(&port.len()) && port.bytes().all(|b| b.is_ascii_digit())
        }),
        None => *e == o,
    })
}

pub fn pick_target<'a>(allow: &'a [String], to: Option<&str>) -> Option<&'a str> {
    match to {
        None => allow.first().map(String::as_str),
        Some(t) => allow
            .iter()
            .find(|a| a.eq_ignore_ascii_case(t))
            .map(String::as_str),
    }
}

fn keepalive(s: &TcpStream) {
    let _ = s.set_nodelay(true);
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let on: libc::c_int = 1;
        let fd = s.as_raw_fd();
        let p = (&on as *const libc::c_int).cast::<libc::c_void>();
        let n = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        unsafe {
            libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_KEEPALIVE, p, n);
        }
        #[cfg(target_os = "linux")]
        {
            let idle: libc::c_int = 60;
            let p = (&idle as *const libc::c_int).cast::<libc::c_void>();
            unsafe {
                libc::setsockopt(fd, libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, p, n);
            }
        }
    }
}

fn connect(target: &str) -> std::io::Result<TcpStream> {
    let end = Instant::now() + CONNECT_TIMEOUT;
    let mut last = ErrorKind::NotFound.into();
    for addr in target.to_socket_addrs()? {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        match TcpStream::connect_timeout(&addr, left) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

const FULL: &str = "too many connections";

struct Tunnels {
    max: usize,
    from: Mutex<Vec<IpAddr>>,
    notice: Notice,
}

struct Slot {
    tunnels: Arc<Tunnels>,
    from: IpAddr,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut from = self.tunnels.open();
        if let Some(i) = from.iter().position(|a| *a == self.from) {
            from.swap_remove(i);
        }
    }
}

// `eprintln!` panics once whatever reads stderr is gone.
fn log(text: &str) {
    let _ = writeln!(std::io::stderr(), "overseer relay: {text}");
}

fn source(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(a) => {
            let s = a.segments();
            IpAddr::V6([s[0], s[1], s[2], s[3], 0, 0, 0, 0].into())
        }
        v4 => v4,
    }
}

impl Tunnels {
    fn new(max: usize) -> Arc<Tunnels> {
        Arc::new(Tunnels {
            max,
            from: Mutex::new(vec![]),
            notice: Notice::new(log),
        })
    }

    fn open(&self) -> std::sync::MutexGuard<'_, Vec<IpAddr>> {
        self.from.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn refused(&self, open: &[IpAddr], ip: IpAddr) -> Option<&'static str> {
        if open.len() >= self.max {
            return Some(FULL);
        }
        let shared = ip.to_canonical().is_loopback();
        let same = open.iter().filter(|a| **a == source(ip)).count();
        (!shared && same >= self.max - self.max / 4)
            .then_some("too many connections from this address")
    }

    fn take(self: &Arc<Self>, ip: IpAddr) -> Result<Slot, &'static str> {
        let mut open = self.open();
        if let Some(e) = self.refused(&open, ip) {
            drop(open);
            self.notice.say(&format!(
                "{e} ({ip}, --max-conns {}), refusing new ones",
                self.max
            ));
            return Err(e);
        }
        open.push(source(ip));
        Ok(Slot {
            tunnels: self.clone(),
            from: source(ip),
        })
    }
}

struct ReadOnly<R>(R);

impl<R: Read> Read for ReadOnly<R> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}

impl<R> Write for ReadOnly<R> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

type Input = BufReader<Timed<TcpStream>>;
type Shared = Arc<Mutex<WebSocket<TcpStream>>>;

fn lock(w: &Shared) -> std::sync::MutexGuard<'_, WebSocket<TcpStream>> {
    w.lock().unwrap_or_else(|e| e.into_inner())
}

fn ws_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_frame_size(Some(MAX_FRAME))
        .max_message_size(Some(MAX_FRAME))
}

const WRITE_TIMEOUT: Duration = Duration::from_secs(60);

// Closing with unread input resets the connection, which can discard the reply before the client reads it.
fn finish(s: &TcpStream) {
    let _ = s.shutdown(Shutdown::Write);
    let end = Instant::now() + REJECT_TIMEOUT;
    let mut r = s.take(MAX_DRAIN);
    let mut b = [0u8; 4 << 10];
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        if s.set_read_timeout(Some(left)).is_err() || !matches!(r.read(&mut b), Ok(1..)) {
            break;
        }
    }
}

fn refuse<T>(s: &mut TcpStream, code: u16, error: &str) -> Option<T> {
    respond_err(s, code, error);
    None
}

fn admit(
    s: &mut TcpStream,
    r: &mut BufReader<Timed<TcpStream>>,
    waiting: &mut Option<Pass>,
    peer: IpAddr,
    cfg: &Config,
    tunnels: &Arc<Tunnels>,
) -> Option<(TcpStream, String, Slot)> {
    let req = match read_head(r) {
        Ok(h) => h.req,
        Err(HeadErr::TooLarge(c)) => return refuse(s, c, "request too large"),
        Err(HeadErr::Io(ErrorKind::InvalidData)) => return refuse(s, 400, "bad request"),
        Err(HeadErr::Io(ErrorKind::WouldBlock | ErrorKind::TimedOut)) => {
            return refuse(s, 408, "request timeout")
        }
        Err(HeadErr::Io(_)) => return None,
    };
    if req.method != "GET" {
        return refuse(s, 404, "not found");
    }
    match req.path.as_str() {
        "/healthz" => {
            if tunnels.open().len() >= tunnels.max {
                return refuse(s, 503, FULL);
            }
            respond_raw(s, 200, "application/json", br#"{"ok":true}"#);
            return None;
        }
        "/ssh" => {}
        _ => return refuse(s, 404, "not found"),
    }
    if !header(&req, "origin").is_some_and(|o| origin_ok(&cfg.origins, o)) {
        return refuse(s, 403, "origin not allowed");
    }
    let upgrade = header(&req, "upgrade").is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
    let Some(key) = header(&req, "sec-websocket-key").filter(|_| upgrade) else {
        return refuse(s, 400, "websocket upgrade required");
    };
    let Some(target) = pick_target(&cfg.allow, req.param("to").as_deref()) else {
        return refuse(s, 403, "target not allowed");
    };
    let slot = match tunnels.take(peer) {
        Ok(slot) => slot,
        Err(e) => return refuse(s, 503, e),
    };
    if !waiting.take().is_some_and(Pass::admit) {
        return None;
    }
    let Ok(up) = connect(target) else {
        return refuse(s, 502, "cannot reach target");
    };
    Some((
        up,
        tungstenite::handshake::derive_accept_key(key.as_bytes()),
        slot,
    ))
}

fn handle(mut s: TcpStream, peer: IpAddr, cfg: &Config, tunnels: &Arc<Tunnels>, waiting: Pass) {
    let mut waiting = Some(waiting);
    let _ = s.set_write_timeout(Some(HEAD_TIMEOUT));
    let Ok(clone) = s.try_clone() else { return };
    let mut r = BufReader::with_capacity(8 << 10, Timed::new(clone, HEAD_TIMEOUT));
    let Some((up, accept, slot)) = admit(&mut s, &mut r, &mut waiting, peer, cfg, tunnels) else {
        return finish(&s);
    };
    keepalive(&up);
    keepalive(&s);
    let head = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
    if s.write_all(head.as_bytes()).is_err() {
        return;
    }
    r.get_mut().untimed(Some(silence()));
    let _ = s.set_write_timeout(Some(WRITE_TIMEOUT));
    pump(s, r, up, slot);
}

fn silence() -> Duration {
    std::env::var("OVERSEER_RELAY_SILENCE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|ms| *ms > 0)
        .map_or(SILENCE, Duration::from_millis)
}

fn hang_up(a: &TcpStream, b: &TcpStream) {
    let _ = a.shutdown(Shutdown::Both);
    let _ = b.shutdown(Shutdown::Both);
}

fn pump(s: TcpStream, r: Input, up: TcpStream, _slot: Slot) {
    let (Ok(s2), Ok(up_w), Ok(mut up_r)) = (s.try_clone(), up.try_clone(), up.try_clone()) else {
        return;
    };
    let writer: Shared = Arc::new(Mutex::new(WebSocket::from_raw_socket(
        s,
        Role::Server,
        Some(ws_config()),
    )));
    let down = {
        let (writer, s, up) = (writer.clone(), s2.try_clone(), up_w);
        let Ok(s) = s else { return };
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || ws_to_tcp(ReadOnly(r), up, &writer, &s))
    };
    let Ok(down) = down else {
        return hang_up(&s2, &up);
    };
    let mut buf = vec![0u8; CHUNK];
    loop {
        match up_r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let sent = lock(&writer).send(Message::binary(buf[..n].to_vec()));
                if sent.is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    {
        let mut w = lock(&writer);
        let _ = w.close(None);
        let _ = w.flush();
    }
    hang_up(&s2, &up);
    let _ = down.join();
}

fn ws_to_tcp(r: ReadOnly<Input>, mut up: TcpStream, writer: &Shared, s: &TcpStream) {
    let mut ws = WebSocket::from_raw_socket(r, Role::Server, Some(ws_config()));
    let mut asked = false;
    loop {
        let got = ws.read();
        if got.is_ok() {
            asked = false;
        }
        match got {
            Ok(Message::Binary(b)) => {
                if up.write_all(&b).is_err() {
                    break;
                }
            }
            Ok(Message::Ping(p)) => {
                if lock(writer).send(Message::Pong(p)).is_err() {
                    break;
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if e.kind() == ErrorKind::Interrupted => {}
            // A client that vanished behind a TLS front keeps its TCP connection open, so only
            // an unanswered ping frees its slot.
            Err(tungstenite::Error::Io(e))
                if !asked && matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                asked = true;
                let ping = Message::Ping(Vec::new().into());
                if lock(writer).send(ping).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    hang_up(s, &up);
}

pub fn serve(listener: TcpListener, cfg: Config) -> ! {
    let cfg = Arc::new(cfg);
    let tunnels = Tunnels::new(cfg.max_conns);
    let gate = Gate::new(MAX_WAITING, log);
    loop {
        let Ok((s, peer)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let waiting = gate.enter(s.closer());
        let (cfg, tunnels) = (cfg.clone(), tunnels.clone());
        let _ = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(move || handle(s, peer.ip(), &cfg, &tunnels, waiting));
    }
}

pub fn run(rest: &[String]) -> ExitCode {
    let cfg = match Config::parse(rest) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("overseer: {e}");
            return ExitCode::from(2);
        }
    };
    let listener = match TcpListener::bind(cfg.listen) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("overseer: cannot listen on {}: {e}", cfg.listen);
            return ExitCode::FAILURE;
        }
    };
    let at = listener.local_addr().unwrap_or(cfg.listen);
    eprintln!(
        "overseer relay: listening on {at}, allowing {}",
        cfg.allow.join(", ")
    );
    serve(listener, cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn defaults_are_documented_values() {
        let c = Config::parse(&[]).unwrap();
        assert_eq!(c.listen, "127.0.0.1:8022".parse().unwrap());
        assert_eq!(c.allow, ["127.0.0.1:22"]);
        assert_eq!(c.max_conns, 16);
        assert_eq!(c.origins.len(), 3);
    }

    #[test]
    fn flags_repeat_and_override_defaults() {
        let c = Config::parse(&a(
            "--allow Host:22 --allow b:2222 --origin https://X.io/ --max-conns 2 --listen 0.0.0.0:1",
        ))
        .unwrap();
        assert_eq!(c.allow, ["host:22", "b:2222"]);
        assert_eq!(c.origins, ["https://x.io"]);
        assert_eq!(c.max_conns, 2);
        assert_eq!(c.listen.port(), 1);
    }

    #[test]
    fn bad_values_are_errors() {
        for bad in [
            "--allow",
            "--allow x",
            "--allow :22",
            "--allow h:70000",
            "--allow h\u{1}:22",
            "--listen x",
            "--max-conns 0",
            "--max-conns -1",
            "--zzz",
        ] {
            assert!(Config::parse(&a(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn origin_matching() {
        let o = Config::parse(&[]).unwrap().origins;
        assert!(origin_ok(&o, "https://basilelt.github.io"));
        assert!(origin_ok(&o, "HTTPS://BasileLT.github.io"));
        assert!(origin_ok(&o, "http://localhost:5173"));
        assert!(origin_ok(&o, "http://127.0.0.1:1"));
        assert!(!origin_ok(&o, "http://localhost"));
        assert!(!origin_ok(&o, "http://localhost:"));
        assert!(!origin_ok(&o, "http://localhost:12345678"));
        assert!(!origin_ok(&o, "http://localhost:80x"));
        assert!(!origin_ok(&o, "http://localhost.evil.com:80"));
        assert!(!origin_ok(&o, "https://basilelt.github.io.evil.com"));
        assert!(!origin_ok(&o, "https://basilelt.github.io:8443"));
        assert!(!origin_ok(&o, "https://evil.io"));
        assert!(!origin_ok(&o, "null"));
        assert!(!origin_ok(&o, ""));
    }

    #[test]
    fn target_selection_is_exact_and_case_insensitive() {
        let allow = a("a:22 b:2222");
        assert_eq!(pick_target(&allow, None), Some("a:22"));
        assert_eq!(pick_target(&allow, Some("B:2222")), Some("b:2222"));
        assert_eq!(pick_target(&allow, Some("a:2")), None);
        assert_eq!(pick_target(&allow, Some("a:22 ")), None);
        assert_eq!(pick_target(&allow, Some("c:22")), None);
        assert_eq!(pick_target(&[], None), None);
    }

    #[test]
    fn query_is_percent_decoded_before_matching() {
        let req = crate::http::Request {
            method: "GET".into(),
            path: "/ssh".into(),
            query: vec![("to".into(), "b%3A2222".into())],
            headers: vec![],
            body: vec![],
        };
        let allow = a("a:22 b:2222");
        assert_eq!(
            pick_target(&allow, req.param("to").as_deref()),
            Some("b:2222")
        );
    }

    #[test]
    fn one_remote_address_leaves_tunnels_for_the_others() {
        let t = Tunnels::new(16);
        let (a, b): (IpAddr, IpAddr) = (
            "203.0.113.7".parse().unwrap(),
            "2001:db8::1".parse().unwrap(),
        );
        let held: Vec<Slot> = (0..12).map(|_| t.take(a).ok().unwrap()).collect();
        assert_eq!(
            t.take(a).err(),
            Some("too many connections from this address")
        );
        let mapped: IpAddr = "::ffff:203.0.113.7".parse().unwrap();
        assert!(t.take(mapped).is_err());
        let rest: Vec<Slot> = (0..4).map(|_| t.take(b).ok().unwrap()).collect();
        assert_eq!(t.take(b).err(), Some("too many connections"));
        drop(rest);
        drop(held);
        assert!(t.open().is_empty());
    }

    #[test]
    fn clients_behind_a_local_proxy_share_every_tunnel() {
        let t = Tunnels::new(16);
        let local: IpAddr = "127.0.0.1".parse().unwrap();
        let held: Vec<Slot> = (0..16).map(|_| t.take(local).ok().unwrap()).collect();
        assert_eq!(t.take(local).err(), Some("too many connections"));
        drop(held);
        let few = Tunnels::new(2);
        let one: IpAddr = "203.0.113.7".parse().unwrap();
        let _held = (few.take(one).ok().unwrap(), few.take(one).ok().unwrap());
    }

    #[test]
    fn addresses_of_one_ipv6_network_count_together() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(
            source(ip("2001:db8:1:2::1")),
            source(ip("2001:db8:1:2:ffff::9"))
        );
        assert_ne!(source(ip("2001:db8:1:2::1")), source(ip("2001:db8:1:3::1")));
    }

    #[test]
    fn connect_fails_on_a_closed_port() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let t = l.local_addr().unwrap().to_string();
        drop(l);
        assert!(connect(&t).is_err());
        assert!(connect("not a target").is_err());
    }
}
