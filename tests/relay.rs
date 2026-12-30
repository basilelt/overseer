use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tungstenite::protocol::Role;
use tungstenite::{Message, WebSocket};

const ORIGIN: &str = "https://basilelt.github.io";
const KEY: &str = "dGhlIHNhbXBsZSBub25jZQ==";

struct Relay {
    child: Child,
    addr: String,
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn echo() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let (mut r, mut w) = (s.try_clone().unwrap(), s);
                let mut b = vec![0u8; 8192];
                while let Ok(n) = r.read(&mut b) {
                    if n == 0 || w.write_all(&b[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    addr
}

fn relay(args: &[&str]) -> Relay {
    relay_env(args, &[])
}

fn relay_env(args: &[&str], env: &[(&str, &str)]) -> Relay {
    let mut child = Command::new(env!("CARGO_BIN_EXE_overseer"))
        .arg("relay")
        .args(["--listen", "127.0.0.1:0"])
        .args(args)
        .env_clear()
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stderr.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let addr = line
        .split("listening on ")
        .nth(1)
        .and_then(|r| r.split(',').next())
        .unwrap_or_else(|| panic!("no address in {line:?}"))
        .to_string();
    Relay { child, addr }
}

fn upgrade_req(path: &str, origin: Option<&str>) -> String {
    let o = origin
        .map(|o| format!("Origin: {o}\r\n"))
        .unwrap_or_default();
    format!("GET {path} HTTP/1.1\r\nHost: x\r\n{o}Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {KEY}\r\nSec-WebSocket-Version: 13\r\n\r\n")
}

fn raw(addr: &str, req: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

fn status(resp: &str) -> u16 {
    resp.split_whitespace().nth(1).unwrap().parse().unwrap()
}

fn open(r: &Relay, path: &str) -> WebSocket<TcpStream> {
    let mut s = TcpStream::connect(&r.addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    s.write_all(upgrade_req(path, Some(ORIGIN)).as_bytes())
        .unwrap();
    let mut head = vec![];
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(s.read(&mut b).unwrap(), 1);
        head.push(b[0]);
    }
    let head = String::from_utf8(head).unwrap();
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    assert!(head.contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="), "{head}");
    WebSocket::from_raw_socket(s, Role::Client, None)
}

#[test]
fn healthz_needs_no_origin() {
    let r = relay(&[]);
    let resp = raw(&r.addr, "GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(status(&resp), 200, "{resp}");
    assert!(resp.ends_with(r#"{"ok":true}"#), "{resp}");
}

#[test]
fn echoes_binary_frames_both_ways() {
    let e = echo();
    let r = relay(&["--allow", &e]);
    let mut ws = open(&r, "/ssh");
    ws.send(Message::binary(b"hello".to_vec())).unwrap();
    assert_eq!(ws.read().unwrap(), Message::binary(b"hello".to_vec()));
    let mut ws2 = open(&r, &format!("/ssh?to={}", e.replace(':', "%3A")));
    ws2.send(Message::binary(vec![0, 255, 1])).unwrap();
    assert_eq!(ws2.read().unwrap(), Message::binary(vec![0, 255, 1]));
    ws.send(Message::Ping(b"p".to_vec().into())).unwrap();
    assert_eq!(ws.read().unwrap(), Message::Pong(b"p".to_vec().into()));
}

#[test]
fn closing_the_websocket_closes_the_tcp_side() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = l.local_addr().unwrap().to_string();
    let r = relay(&["--allow", &target]);
    let mut ws = open(&r, "/ssh");
    let (mut up, _) = l.accept().unwrap();
    up.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    ws.close(None).unwrap();
    let mut b = [0u8; 1];
    assert_eq!(up.read(&mut b).unwrap_or(0), 0);
}

#[test]
fn closing_the_tcp_side_closes_the_websocket() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let target = l.local_addr().unwrap().to_string();
    let r = relay(&["--allow", &target]);
    let mut ws = open(&r, "/ssh");
    let (up, _) = l.accept().unwrap();
    drop(up);
    loop {
        match ws.read() {
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

#[test]
fn rejections_are_http_errors_with_json_bodies() {
    let e = echo();
    let r = relay(&["--allow", &e]);
    let cases: Vec<(String, u16, &str)> = vec![
        (upgrade_req("/ssh", None), 403, "origin not allowed"),
        (
            upgrade_req("/ssh", Some("https://evil.example")),
            403,
            "origin not allowed",
        ),
        (upgrade_req("/ssh", Some("null")), 403, "origin not allowed"),
        (
            upgrade_req("/ssh?to=127.0.0.1%3A1", Some(ORIGIN)),
            403,
            "target not allowed",
        ),
        (
            upgrade_req("/ssh?to=evil.example%3A22", Some(ORIGIN)),
            403,
            "target not allowed",
        ),
        (
            format!("GET /ssh HTTP/1.1\r\nHost: x\r\nOrigin: {ORIGIN}\r\n\r\n"),
            400,
            "websocket upgrade required",
        ),
        (upgrade_req("/other", Some(ORIGIN)), 404, "not found"),
        (
            upgrade_req("/ssh", Some(ORIGIN)).replacen("GET", "POST", 1),
            404,
            "not found",
        ),
    ];
    for (req, code, msg) in cases {
        let resp = raw(&r.addr, &req);
        assert_eq!(status(&resp), code, "{req}\n{resp}");
        assert!(resp.contains("Content-Type: application/json"), "{resp}");
        assert!(resp.ends_with(&format!(r#"{{"error":"{msg}"}}"#)), "{resp}");
    }
}

#[test]
fn unreachable_target_is_502() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead = l.local_addr().unwrap().to_string();
    drop(l);
    let r = relay(&["--allow", &dead]);
    let resp = raw(&r.addr, &upgrade_req("/ssh", Some(ORIGIN)));
    assert_eq!(status(&resp), 502, "{resp}");
    assert!(
        resp.ends_with(r#"{"error":"cannot reach target"}"#),
        "{resp}"
    );
}

#[test]
fn custom_origin_and_garbage_input() {
    let e = echo();
    let r = relay(&["--allow", &e, "--origin", "https://my.site"]);
    let resp = raw(&r.addr, &upgrade_req("/ssh", Some(ORIGIN)));
    assert_eq!(status(&resp), 403, "{resp}");
    let resp = raw(&r.addr, &upgrade_req("/ssh", Some("https://my.site")));
    assert_eq!(status(&resp), 101, "{resp}");
    let resp = raw(&r.addr, "\x00\x01garbage\r\n\r\n");
    assert!(resp.is_empty() || status(&resp) == 400, "{resp}");
    let resp = raw(
        &r.addr,
        &format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(20000)),
    );
    assert_eq!(status(&resp), 414, "{resp}");
    assert_eq!(
        status(&raw(&r.addr, "GET /healthz HTTP/1.1\r\n\r\n")),
        200,
        "still serving"
    );
}

#[test]
fn oversized_frames_end_the_connection() {
    let e = echo();
    let r = relay(&["--allow", &e]);
    let mut ws = open(&r, "/ssh");
    let _ = ws.send(Message::binary(vec![7u8; 300 << 10]));
    loop {
        match ws.read() {
            Ok(Message::Binary(_)) => panic!("oversized frame was relayed"),
            Ok(Message::Close(_)) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

#[test]
fn connections_over_the_limit_get_503_and_slots_come_back() {
    let e = echo();
    let r = relay(&["--allow", &e, "--max-conns", "2"]);
    let a = open(&r, "/ssh");
    let mut b = open(&r, "/ssh");
    b.send(Message::binary(vec![1])).unwrap();
    assert_eq!(b.read().unwrap(), Message::binary(vec![1]));
    let resp = raw(&r.addr, "GET /healthz HTTP/1.1\r\n\r\n");
    assert_eq!(status(&resp), 503, "{resp}");
    assert!(
        resp.ends_with(r#"{"error":"too many connections"}"#),
        "{resp}"
    );
    drop(a);
    let mut c = None;
    for _ in 0..100 {
        let resp = raw(&r.addr, "GET /healthz HTTP/1.1\r\n\r\n");
        if status(&resp) == 200 {
            c = Some(());
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(c.is_some(), "slot was not released");
}

#[test]
fn a_client_that_vanished_gives_its_slot_back_and_a_quiet_one_keeps_it() {
    let e = echo();
    let env = [("OVERSEER_RELAY_SILENCE_MS", "300")];
    let r = relay_env(&["--allow", &e, "--max-conns", "2"], &env);
    let _vanished = open(&r, "/ssh");
    let mut quiet = open(&r, "/ssh");
    let full = raw(&r.addr, "GET /healthz HTTP/1.1\r\n\r\n");
    assert_eq!(status(&full), 503, "{full}");
    for _ in 0..6 {
        assert!(matches!(quiet.read().unwrap(), Message::Ping(_)));
        quiet.flush().unwrap();
    }
    let free = raw(&r.addr, "GET /healthz HTTP/1.1\r\n\r\n");
    assert_eq!(status(&free), 200, "{free}");
    quiet.send(Message::binary(vec![7])).unwrap();
    while quiet.read().unwrap() != Message::binary(vec![7]) {}
}

fn in_two_halves(addr: &str, req: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
    let (first, rest) = req.split_at(req.len() / 2);
    s.write_all(first.as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    s.write_all(rest.as_bytes()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out)
        .unwrap_or_else(|e| panic!("{e} after {out:?}"));
    out
}

#[test]
fn a_refusal_reaches_a_client_that_is_still_sending() {
    let e = echo();
    let r = relay(&["--allow", &e, "--max-conns", "1"]);
    let held = open(&r, "/ssh");
    let resp = in_two_halves(&r.addr, "GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n");
    assert_eq!(status(&resp), 503, "{resp}");
    assert!(
        resp.ends_with(r#"{"error":"too many connections"}"#),
        "{resp}"
    );
    drop(held);
}

#[test]
fn refusals_stay_whole_while_other_refused_clients_linger() {
    let e = echo();
    let r = relay(&["--allow", &e, "--max-conns", "1"]);
    let held = open(&r, "/ssh");
    for _ in 0..200 {
        let idle = TcpStream::connect(&r.addr).unwrap();
        let resp = raw(&r.addr, "GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n");
        assert!(
            resp.ends_with(r#"{"error":"too many connections"}"#),
            "{resp:?}"
        );
        drop(idle);
    }
    drop(held);
}

#[test]
fn a_client_that_never_finishes_its_head_gets_a_408() {
    let e = echo();
    let r = relay(&["--allow", &e]);
    std::thread::scope(|sc| {
        for head in ["", "GET /healthz HTTP/1.1\r\nX: "] {
            let addr = &r.addr;
            sc.spawn(move || {
                let resp = raw(addr, head);
                assert!(resp.starts_with("HTTP/1.1 408 "), "{head:?}: {resp:?}");
                assert!(resp.ends_with(r#"{"error":"request timeout"}"#), "{resp:?}");
            });
        }
    });
}

#[test]
fn a_reply_closes_the_connection_without_waiting_for_the_head_deadline() {
    let e = echo();
    let r = relay(&["--allow", &e]);
    let started = std::time::Instant::now();
    for (req, code) in [
        ("GET /healthz HTTP/1.1\r\n\r\n", 200),
        ("GET /other HTTP/1.1\r\n\r\n", 404),
        ("GET /ssh HTTP/1.1\r\n\r\n", 403),
    ] {
        let mut s = TcpStream::connect(&r.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out)
            .unwrap_or_else(|e| panic!("{req}: {e} after {out:?}"));
        assert_eq!(status(&out), code, "{out}");
    }
    assert!(
        started.elapsed() < Duration::from_secs(9),
        "a closed reply kept its socket open: {:?}",
        started.elapsed()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_target_that_never_answers_gets_a_502() {
    use std::os::fd::AsRawFd;
    let full = TcpListener::bind("127.0.0.1:0").unwrap();
    assert_eq!(unsafe { libc::listen(full.as_raw_fd(), 0) }, 0);
    let to = full.local_addr().unwrap();
    let mut queued = vec![];
    while let Ok(s) = TcpStream::connect_timeout(&to, Duration::from_millis(500)) {
        queued.push(s);
    }
    let r = relay(&["--allow", &to.to_string()]);
    let resp = raw(&r.addr, &upgrade_req("/ssh", Some(ORIGIN)));
    assert_eq!(status(&resp), 502, "{resp}");
}

fn sink() -> (String, std::sync::mpsc::Receiver<usize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut b = vec![0u8; 65536];
                let mut n = 0;
                while let Ok(k) = s.read(&mut b) {
                    if k == 0 {
                        break;
                    }
                    n += k;
                    let _ = tx.send(n);
                }
            });
        }
    });
    (addr, rx)
}

fn transfer(r: &Relay, rx: &std::sync::mpsc::Receiver<usize>, total: usize) {
    let mut ws = open(r, "/ssh");
    let chunk = vec![9u8; 16 << 10];
    let mut sent = 0;
    while sent < total {
        let n = chunk.len().min(total - sent);
        ws.send(Message::binary(chunk[..n].to_vec())).unwrap();
        sent += n;
    }
    while rx.recv_timeout(Duration::from_secs(30)).unwrap() < total {}
}

fn rss_kib(pid: u32) -> Option<u64> {
    std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[test]
fn memory_stays_flat_when_the_data_grows_tenfold() {
    let (addr, rx) = sink();
    let r = relay(&["--allow", &addr]);
    let small = 1 << 20;
    transfer(&r, &rx, small);
    while rx.try_recv().is_ok() {}
    let Some(before) = rss_kib(r.child.id()) else {
        return;
    };
    transfer(&r, &rx, small * 10);
    let after = rss_kib(r.child.id()).unwrap();
    assert!(after < before + 4096, "rss {before} KiB -> {after} KiB");
}

#[test]
fn large_echo_roundtrip_is_byte_exact() {
    let e = echo();
    let r = relay(&["--allow", &e]);
    let mut ws = open(&r, "/ssh");
    let data: Vec<u8> = (0..(2 << 20)).map(|i| (i % 253) as u8).collect();
    let mut sender = ws.get_ref().try_clone().unwrap();
    let rd = std::thread::spawn({
        let data = data.clone();
        move || {
            let mut w = WebSocket::from_raw_socket(sender.try_clone().unwrap(), Role::Client, None);
            for c in data.chunks(16 << 10) {
                w.send(Message::binary(c.to_vec())).unwrap();
            }
            let _ = sender.flush();
        }
    });
    let mut got = vec![];
    while got.len() < data.len() {
        match ws.read().unwrap() {
            Message::Binary(b) => got.extend_from_slice(&b),
            m => panic!("{m:?}"),
        }
    }
    rd.join().unwrap();
    assert!(got == data);
}

#[test]
fn a_head_that_trickles_in_is_cut_off_after_its_deadline() {
    let e = echo();
    let r = relay(&["--allow", &e, "--max-conns", "1"]);
    let mut s = TcpStream::connect(&r.addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let started = std::time::Instant::now();
    let mut cut = false;
    for b in b"GET /healthz HTTP/1.1\r\nX: ".iter() {
        if s.write_all(&[*b]).is_err() {
            cut = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(1500));
        if started.elapsed() > Duration::from_secs(16) {
            break;
        }
    }
    let mut rest = Vec::new();
    let _ = s.read_to_end(&mut rest);
    assert!(
        cut || started.elapsed() < Duration::from_secs(18),
        "the trickling head held the slot"
    );
    let resp = raw(&r.addr, "GET /healthz HTTP/1.1\r\n\r\n");
    assert_eq!(status(&resp), 200, "{resp}");
}

#[cfg(target_os = "linux")]
#[test]
fn refused_clients_that_stay_connected_do_not_pile_up() {
    let e = echo();
    let r = relay(&["--allow", &e]);
    let refused: Vec<TcpStream> = (0..200)
        .map(|_| {
            let mut s = TcpStream::connect(&r.addr).unwrap();
            let _ = s.write_all(b"GET /nope HTTP/1.1\r\nHost: x\r\n\r\n");
            s
        })
        .collect();
    let threads = std::fs::read_dir(format!("/proc/{}/task", r.child.id()))
        .unwrap()
        .count();
    assert!(threads < 80, "{threads}");
    let mut ws = open(&r, "/ssh");
    ws.send(Message::binary(vec![1])).unwrap();
    assert_eq!(ws.read().unwrap(), Message::binary(vec![1]));
    drop(refused);
}

#[test]
fn idle_connections_leave_the_tunnels_to_real_clients() {
    let e = echo();
    let r = relay(&["--allow", &e, "--max-conns", "2"]);
    #[cfg(target_os = "linux")]
    let threads = || {
        std::fs::read_dir(format!("/proc/{}/task", r.child.id()))
            .unwrap()
            .count()
    };
    #[cfg(target_os = "linux")]
    let before = threads();
    let mut idle: Vec<TcpStream> = (0..100)
        .map(|_| TcpStream::connect(&r.addr).unwrap())
        .collect();
    let mut a = open(&r, "/ssh");
    let _b = open(&r, "/ssh");
    a.send(Message::binary(vec![1])).unwrap();
    assert_eq!(a.read().unwrap(), Message::binary(vec![1]));
    idle[0]
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut b = [0u8; 256];
    let _ = idle[0].read(&mut b);
    drop((idle, a, _b));
    #[cfg(target_os = "linux")]
    for _ in 0..100 {
        if threads() == before {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    #[cfg(target_os = "linux")]
    assert_eq!(threads(), before);
}
