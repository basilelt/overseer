use crate::procs::{identity, Probe, System};
use crate::sys::OpenOptionsExt;
use crate::util::format_rfc3339;
use crate::{complain, say};
use crate::{load_config, mkdir_private, scan, Ctx};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::{HandshakeError, Message, WebSocket};

pub const HEARTBEAT: Duration = Duration::from_secs(15);
const SILENCE: Duration = Duration::from_secs(45);
const HANDSHAKE: Duration = Duration::from_secs(15);
const SEND_LIMIT: Duration = Duration::from_secs(30);
/// Bytes a second that a link is expected to carry: a large frame gets more time. A connection that
/// ends with one unanswered halves it for the next, so that it gets through a slower link in the end.
const SEND_RATE: usize = 64 << 10;
const SLOWEST_RATE: usize = 4 << 10;
/// What a frame takes to go out from which it counts as large.
const LARGE: Duration = Duration::from_secs(1);
const PIECE: usize = 16 << 10;
/// Bytes of an unfinished message that show that the peer is still answering.
const PROGRESS: usize = 64 << 10;
const OUTBOX_FRAMES: i64 = 500;
const OUTBOX_BYTES: i64 = 16 << 20;
const CREDS_CHECK: Duration = Duration::from_secs(5);
use crate::wire::*;

pub trait Transport {
    fn send(&mut self, v: &Value) -> Result<(), String>;
    fn recv(&mut self, wait: Duration) -> Result<Option<Value>, String>;
    /// Sends frames that wait for each other: together they get the time that all of them take.
    fn send_all(&mut self, frames: &[Value]) -> Result<(), String> {
        frames.iter().try_for_each(|f| self.send(f))
    }

    /// Whether a good part of a message that is not complete yet came in.
    fn progress(&mut self) -> bool {
        false
    }

    /// How long the peer may need, more than usual, to get what it has not answered yet: `send`
    /// returns while much of a large frame still waits in the buffers of the system.
    fn owed(&self) -> Duration {
        Duration::ZERO
    }

    fn expect_rate(&mut self, _bytes_a_second: usize) {}
}

/// Limits a whole exchange: a timeout of the socket only limits each read or write, and starts
/// again with every byte.
struct Paced {
    sock: TcpStream,
    until: Instant,
    got: usize,
}

impl Paced {
    fn left(&self) -> std::io::Result<Duration> {
        match self.until.saturating_duration_since(Instant::now()) {
            Duration::ZERO => Err(ErrorKind::TimedOut.into()),
            left => Ok(left),
        }
    }
}

/// Writes in pieces: macOS starts the timeout of a socket again each time some room comes free, so
/// one long write could go on far past its limit.
fn in_pieces(
    b: &[u8],
    until: Instant,
    mut write: impl FnMut(&[u8], Duration) -> std::io::Result<usize>,
) -> std::io::Result<usize> {
    let mut done = 0;
    while done < b.len() {
        let left = until.saturating_duration_since(Instant::now());
        let piece = &b[done..b.len().min(done + PIECE)];
        let r = match left {
            Duration::ZERO => Err(ErrorKind::TimedOut.into()),
            // On Windows a socket is of no use after a timeout, so there it has to be the last one.
            _ if cfg!(windows) => write(piece, left),
            _ => write(piece, left.min(Duration::from_secs(1))),
        };
        match r {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if cfg!(unix) && e.kind() == ErrorKind::WouldBlock => {}
            Err(e) if done == 0 => return Err(e),
            Err(_) => break,
        }
    }
    Ok(done)
}

impl Read for Paced {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        // It fails on a closed socket, which the read then reports.
        let _ = self.sock.set_read_timeout(Some(self.left()?));
        let n = self.sock.read(b)?;
        self.got += n;
        Ok(n)
    }
}

impl Write for Paced {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        in_pieces(b, self.until, |piece, wait| {
            let _ = self.sock.set_write_timeout(Some(wait));
            self.sock.write(piece)
        })
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.sock.flush()
    }
}

pub struct Ws {
    ws: WebSocket<Paced>,
    limit: Duration,
    rate: usize,
    sent_by: Instant,
    owed: Duration,
}

impl Ws {
    fn answered(&mut self) {
        self.ws.get_mut().got = 0;
        self.owed = self.sent_by.saturating_duration_since(Instant::now());
    }
}

pub(crate) fn endpoint(api: &str) -> Result<(String, SocketAddr), String> {
    let base = api
        .strip_prefix("http://")
        .or_else(|| api.strip_prefix("ws://"))
        .ok_or("the api URL must start with http:// (no TLS in the daemon, see ADR 0009)")?
        .trim_end_matches('/');
    let host = base.split('/').next().unwrap_or(base);
    let addr = if host
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        host.to_string()
    } else {
        format!("{host}:80")
    };
    let sa = addr
        .to_socket_addrs()
        .map_err(|e| format!("{addr}: {e}"))?
        .next()
        .ok_or_else(|| format!("{addr}: no address"))?;
    Ok((base.to_string(), sa))
}

pub(crate) fn is_loopback(api: &str) -> bool {
    let rest = api.split_once("://").map_or(api, |(_, r)| r);
    let host = rest.split('/').next().unwrap_or(rest);
    let host = match host.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => h,
        _ => host,
    };
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    host.eq_ignore_ascii_case("localhost")
        || match bare {
            Some(v6) => v6
                .parse::<std::net::Ipv6Addr>()
                .is_ok_and(|a| a.is_loopback()),
            None => host
                .parse::<std::net::Ipv4Addr>()
                .is_ok_and(|a| a.is_loopback()),
        }
}

pub(crate) fn api_arg(args: &[String]) -> Option<(&str, bool)> {
    let (rest, insecure): (Vec<&str>, bool) = (
        args.iter()
            .map(String::as_str)
            .filter(|a| *a != "--insecure")
            .collect(),
        args.iter().any(|a| a == "--insecure"),
    );
    match rest[..] {
        ["--api", url] => Some((url, insecure)),
        _ => None,
    }
}

pub(crate) fn check_plain(api: &str, insecure: bool) -> Result<(), String> {
    if insecure || is_loopback(api) {
        return Ok(());
    }
    Err(format!(
        "{api} is plain HTTP to another machine, so the token would travel unencrypted. Reach the api through an SSH tunnel (ssh -L 8080:127.0.0.1:8080 HOST, then --api http://127.0.0.1:8080), or pass --insecure if the network already encrypts it (WireGuard, NetBird, Tailscale)"
    ))
}

pub(crate) fn warn_plain(file: &str, command: &str, v: &Value) {
    let api = v["api"].as_str().unwrap_or_default();
    if let Err(e) = check_plain(api, v["insecure"] == true) {
        complain!("overseer: {file}: {e}. Run `overseer {command}` again to record the choice; it keeps working until then");
    }
}

fn print_notice(frame: &Value) {
    if let Some(n) = frame["notice"].as_str() {
        let n: String = n.chars().filter(|c| !c.is_control()).collect();
        complain!("overseer: sync: {n}");
    }
}

impl Ws {
    pub fn connect(api: &str, station: &str, token: &str) -> Result<Ws, String> {
        Ws::connect_within(api, station, token, SEND_LIMIT, SEND_RATE)
    }

    fn connect_within(
        api: &str,
        station: &str,
        token: &str,
        limit: Duration,
        rate: usize,
    ) -> Result<Ws, String> {
        let (base, sa) = endpoint(api)?;
        let addr = sa.to_string();
        let sock = TcpStream::connect_timeout(&sa, Duration::from_secs(5))
            .map_err(|e| format!("{addr}: {e}"))?;
        let sock = Paced {
            sock,
            until: Instant::now() + limit.min(HANDSHAKE),
            got: 0,
        };
        let mut req = format!("ws://{base}/v1/stations/{station}/sync")
            .into_client_request()
            .map_err(|e| e.to_string())?;
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {token}")
                .parse()
                .map_err(|_| "invalid token")?,
        );
        match tungstenite::client(req, sock) {
            Ok((ws, _)) => Ok(Ws {
                ws,
                limit,
                rate,
                sent_by: Instant::now(),
                owed: Duration::ZERO,
            }),
            Err(HandshakeError::Failure(tungstenite::Error::Http(r))) => {
                Err(format!("api refused the station: HTTP {}", r.status()))
            }
            Err(HandshakeError::Interrupted(_)) => Err(format!("{addr}: timed out")),
            Err(HandshakeError::Failure(tungstenite::Error::Io(e)))
                if e.kind() == ErrorKind::TimedOut =>
            {
                Err(format!("{addr}: timed out"))
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

impl Transport for Ws {
    fn send(&mut self, v: &Value) -> Result<(), String> {
        self.send_all(std::slice::from_ref(v))
    }

    fn send_all(&mut self, frames: &[Value]) -> Result<(), String> {
        let mut by = self.sent_by.max(Instant::now());
        for v in frames {
            let text = v.to_string();
            let takes = Duration::from_secs_f64(text.len() as f64 / self.rate as f64);
            by += takes;
            self.sent_by = by;
            self.owed += takes;
            self.ws.get_mut().until = by + self.limit;
            self.ws
                .send(Message::text(text))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn recv(&mut self, wait: Duration) -> Result<Option<Value>, String> {
        self.ws.get_mut().until = Instant::now() + wait.max(Duration::from_millis(10));
        match self.ws.read() {
            Ok(Message::Text(t)) => {
                self.answered();
                Ok(serde_json::from_str(t.as_str()).ok())
            }
            Ok(Message::Close(_)) => Err("api closed the connection".into()),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn progress(&mut self) -> bool {
        let yes = self.ws.get_ref().got >= PROGRESS;
        if yes {
            self.answered();
        }
        yes
    }

    fn owed(&self) -> Duration {
        self.owed
    }

    fn expect_rate(&mut self, bytes_a_second: usize) {
        self.rate = bytes_a_second;
    }
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sync_meta (k TEXT PRIMARY KEY, v INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sync_outbox (seq INTEGER PRIMARY KEY, frame TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sync_marks (seq INTEGER PRIMARY KEY, mark INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sync_pushed (id TEXT PRIMARY KEY, body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sync_commands (
  id TEXT PRIMARY KEY,
  body TEXT NOT NULL,
  received_at TEXT NOT NULL,
  reported TEXT
);
";

pub struct Client {
    db: Connection,
    state_dir: PathBuf,
    station: String,
    conn: Option<Box<dyn Transport>>,
    snapshot_unacked: Cell<Option<i64>>,
    result_acks: bool,
    answers: bool,
    heard: Instant,
    rate: usize,
    policy: Value,
    /// The API and station of this connection, saved once they have this station's lines.
    to: Cell<Option<i64>>,
}

/// Makes the names in a folder survive a power loss.
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    #[cfg(not(unix))]
    let _ = dir;
}

pub(crate) fn private_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_file(path, bytes, false)
}

fn durable_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_file(path, bytes, true)?;
    if let Some(d) = path.parent() {
        sync_dir(d);
    }
    Ok(())
}

fn write_file(path: &Path, bytes: &[u8], durable: bool) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            if durable {
                f.sync_all()?;
            }
            Ok(())
        })
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-@".contains(&b))
}

pub fn inbox(state_dir: &Path) -> PathBuf {
    state_dir
        .join(crate::paths::COMMANDS_DIR)
        .join(crate::paths::INBOX_DIR)
}

pub fn done(state_dir: &Path) -> PathBuf {
    state_dir
        .join(crate::paths::COMMANDS_DIR)
        .join(crate::paths::DONE_DIR)
}

pub fn complete(
    state_dir: &Path,
    id: &str,
    status: &str,
    reason: Option<&str>,
    now_ms: i64,
) -> Result<(), String> {
    if !safe_id(id) || !STATUS_TERMINAL.contains(&status) {
        return Err("invalid command id or status".into());
    }
    mkdir_private(&done(state_dir)).map_err(|e| e.to_string())?;
    let mut v = json!({ "id": id, "status": status, "completedAt": format_rfc3339(now_ms) });
    if let Some(r) = reason {
        v["reason"] = json!(r);
    }
    durable_file(
        &done(state_dir).join(format!("{id}.json")),
        v.to_string().as_bytes(),
    )
}

impl Client {
    pub fn open(state_dir: &Path, station: &str) -> Result<Client, String> {
        mkdir_private(state_dir).map_err(|e| e.to_string())?;
        let path = state_dir.join(crate::paths::SYNC_DB);
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let db = Connection::open(&path).map_err(|e| e.to_string())?;
        db.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        let c = Client {
            db,
            state_dir: state_dir.into(),
            station: station.into(),
            conn: None,
            snapshot_unacked: Cell::new(None),
            result_acks: false,
            answers: false,
            heard: Instant::now(),
            rate: SEND_RATE,
            policy: json!({}),
            to: Cell::new(None),
        };
        // This process has no connection yet: an earlier one had the same pid.
        c.lost();
        Ok(c)
    }

    fn meta(&self, k: &str, default: i64) -> i64 {
        self.db
            .query_row("SELECT v FROM sync_meta WHERE k = ?1", [k], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
            .unwrap_or(default)
    }

    fn set_meta(&self, k: &str, v: i64) -> Result<(), String> {
        self.db
            .execute(
                "INSERT INTO sync_meta (k, v) VALUES (?1, ?2) ON CONFLICT (k) DO UPDATE SET v = excluded.v",
                params![k, v],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn set_policy(&mut self, owner: &str, trusted: &[String]) {
        self.policy = json!({ "owner": owner, "trustedRequesters": trusted });
    }

    fn with_policy(&self, mut frame: Value) -> Value {
        if let (Some(f), Some(p)) = (frame.as_object_mut(), self.policy.as_object()) {
            f.extend(p.clone());
        }
        frame
    }

    pub fn acked(&self) -> i64 {
        self.meta("acked", 0)
    }

    pub fn unacked(&self) -> i64 {
        self.meta("next_seq", 1) - 1 - self.acked()
    }

    pub fn connected(&self) -> bool {
        self.conn.is_some()
    }

    /// A random number for an update. The API gives back the one of the last update it applied: when
    /// it is not ours, this folder went back to an older copy and used that seq again.
    fn mark(&self, seq: i64) -> Result<i64, String> {
        let mut b = [0u8; 8];
        crate::sys::random(&mut b).map_err(|e| e.to_string())?;
        let mark = (u64::from_ne_bytes(b) >> 11) as i64;
        self.db
            .execute(
                "INSERT OR REPLACE INTO sync_marks (seq, mark) VALUES (?1, ?2)",
                params![seq, mark],
            )
            .and_then(|_| {
                self.db.execute(
                    "DELETE FROM sync_marks WHERE seq <= ?1 AND seq != ?2",
                    params![seq - OUTBOX_FRAMES, self.acked()],
                )
            })
            .map_err(|e| e.to_string())?;
        Ok(mark)
    }

    fn is_ours(&self, seq: i64, mark: &Value) -> bool {
        let Some(mark) = mark.as_i64() else {
            return true;
        };
        self.db
            .query_row(
                "SELECT 1 FROM sync_marks WHERE seq = ?1 AND mark = ?2",
                [seq, mark],
                |_| Ok(()),
            )
            .is_ok()
    }

    pub fn stage(&self, lines: &[Value]) -> Result<Option<i64>, String> {
        let pushed: BTreeMap<String, String> = self
            .db
            .prepare("SELECT id, body FROM sync_pushed")
            .and_then(|mut s| s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .map_err(|e| e.to_string())?;
        let current: BTreeMap<String, &Value> = lines
            .iter()
            .filter_map(|l| Some((l["id"].as_str()?.to_string(), l)))
            .collect();
        let upsert: Vec<&Value> = current
            .iter()
            .filter(|(id, l)| pushed.get(*id) != Some(&l.to_string()))
            .map(|(_, l)| *l)
            .collect();
        if upsert.is_empty() {
            return Ok(None);
        }
        let seq = self.meta("next_seq", 1);
        let tx = self.db.unchecked_transaction().map_err(|e| e.to_string())?;
        let mark = self.mark(seq)?;
        let frame = json!({ "kind": FRAME_DELTA, "seq": seq, MARK: mark, "upsert": upsert });
        let run = || -> rusqlite::Result<()> {
            tx.execute(
                "INSERT INTO sync_outbox (seq, frame) VALUES (?1, ?2)",
                params![seq, frame.to_string()],
            )?;
            // A gap makes the next connection send a snapshot, which holds everything dropped here.
            tx.execute(
                "DELETE FROM sync_outbox WHERE seq <= ?1",
                [seq - OUTBOX_FRAMES],
            )?;
            tx.execute(
                "DELETE FROM sync_outbox WHERE (SELECT SUM(LENGTH(CAST(frame AS BLOB))) FROM sync_outbox) > ?1",
                [OUTBOX_BYTES],
            )?;
            for l in &upsert {
                tx.execute(
                    "INSERT INTO sync_pushed (id, body) VALUES (?1, ?2) ON CONFLICT (id) DO UPDATE SET body = excluded.body",
                    params![l["id"].as_str(), l.to_string()],
                )?;
            }
            Ok(())
        };
        run().map_err(|e| e.to_string())?;
        self.set_meta("next_seq", seq + 1)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(Some(seq))
    }

    pub fn frames_after(&self, api_seq: i64, resync: bool) -> Result<Vec<Value>, String> {
        let next = self.meta("next_seq", 1);
        let outbox: Vec<(i64, String)> = self
            .db
            .prepare("SELECT seq, frame FROM sync_outbox WHERE seq > ?1 ORDER BY seq")
            .and_then(|mut s| {
                s.query_map([api_seq], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .map_err(|e| e.to_string())?;
        let replayable = api_seq < next
            && match outbox.first() {
                Some((s, _)) => *s == api_seq + 1,
                None => next - 1 == api_seq,
            };
        if !resync && replayable {
            return Ok(outbox
                .into_iter()
                .filter_map(|(_, f)| serde_json::from_str(&f).ok())
                .collect());
        }
        let lines: Vec<Value> = self
            .db
            .prepare("SELECT body FROM sync_pushed ORDER BY id")
            .and_then(|mut s| {
                s.query_map([], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()
            })
            .map_err(|e| e.to_string())?
            .iter()
            .filter_map(|b| serde_json::from_str(b).ok())
            .collect();
        self.db
            .execute("DELETE FROM sync_outbox", [])
            .map_err(|e| e.to_string())?;
        let mark = self.mark(next)?;
        self.set_meta("next_seq", next + 1)?;
        self.snapshot_unacked.set(Some(next));
        Ok(vec![
            json!({ "kind": FRAME_SNAPSHOT, "seq": next, MARK: mark, "lines": lines }),
        ])
    }

    fn on_ack(&self, seq: i64) -> Result<(), String> {
        if self.snapshot_unacked.get().is_some_and(|s| seq >= s) {
            self.snapshot_unacked.set(None);
            if let Some(to) = self.to.get() {
                self.set_meta(PEER, to)?;
            }
        }
        self.set_meta("acked", seq)?;
        self.db
            .execute("DELETE FROM sync_outbox WHERE seq <= ?1", [seq])
            .and_then(|_| {
                self.db
                    .execute("DELETE FROM sync_marks WHERE seq < ?1", [seq])
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn receive(&self, cmd: &Value, now_ms: i64) -> Result<Value, String> {
        let id = cmd["id"].as_str().unwrap_or_default();
        let mut echo = cmd.clone();
        if let Some(o) = echo.as_object_mut() {
            o.remove("args");
        }
        if !safe_id(id) {
            echo["status"] = json!(STATUS_REFUSED);
            echo["reason"] = json!("invalid command id");
            return Ok(json!({ "kind": FRAME_COMMAND_RESULT, "command": echo }));
        }
        self.db
            .execute(
                "INSERT OR IGNORE INTO sync_commands (id, body, received_at) VALUES (?1, ?2, ?3)",
                params![id, echo.to_string(), format_rfc3339(now_ms)],
            )
            .map_err(|e| e.to_string())?;
        let reported: Option<String> = self
            .db
            .query_row(
                "SELECT reported FROM sync_commands WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if reported.is_none() && !crate::inbox::known(&self.state_dir, id) {
            let dir = inbox(&self.state_dir);
            mkdir_private(&dir).map_err(|e| e.to_string())?;
            let path = dir.join(format!("{id}.json"));
            durable_file(&path, cmd.to_string().as_bytes())?;
        }
        echo["status"] = json!(STATUS_DELIVERED);
        Ok(json!({ "kind": FRAME_COMMAND_RESULT, "command": echo }))
    }

    pub fn results(&self) -> Vec<(String, Value)> {
        let Ok(rd) = std::fs::read_dir(done(&self.state_dir)) else {
            return vec![];
        };
        let mut out = vec![];
        for path in rd.flatten().map(|e| e.path()) {
            let Some(r) = std::fs::read(&path)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            else {
                continue;
            };
            let Some(id) = r["id"].as_str() else { continue };
            let Ok((body, reported)) = self.db.query_row(
                "SELECT body, reported FROM sync_commands WHERE id = ?1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            ) else {
                continue;
            };
            if reported.is_some() {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            let mut c: Value = serde_json::from_str(&body).unwrap_or(json!({}));
            for k in ["status", "reason", "completedAt"] {
                if !r[k].is_null() {
                    c[k] = r[k].clone();
                }
            }
            out.push((
                id.to_string(),
                json!({ "kind": FRAME_COMMAND_RESULT, "command": c, "ack": true }),
            ));
        }
        out
    }

    fn reported(&self, id: &str, now_ms: i64) {
        let saved = self.db.execute(
            "UPDATE sync_commands SET reported = ?2 WHERE id = ?1",
            params![id, format_rfc3339(now_ms)],
        );
        if let Err(e) = saved {
            complain!("overseer: sync: result of command {id}: {e}");
            return;
        }
        let _ = std::fs::remove_file(done(&self.state_dir).join(format!("{id}.json")));
    }

    pub fn handle(&self, v: &Value, now_ms: i64) -> Result<Vec<Value>, String> {
        match v["kind"].as_str() {
            Some(FRAME_ACK) => {
                print_notice(v);
                let seq = v["seq"].as_i64().unwrap_or(0);
                if v[FRAME_RESYNC] == true {
                    if self.snapshot_unacked.get().is_some() {
                        return Err("api could not apply the snapshot".into());
                    }
                    self.frames_after(seq, true)
                } else {
                    self.on_ack(seq).map(|_| vec![])
                }
            }
            Some(FRAME_COMMAND) => Ok(vec![self.receive(&v["command"], now_ms)?]),
            Some(FRAME_COMMAND_SAVED) => {
                if let Some(id) = v["id"].as_str().filter(|i| safe_id(i)) {
                    self.reported(id, now_ms);
                }
                Ok(vec![])
            }
            Some(FRAME_STATIONS) => {
                write_stations(&self.state_dir, &self.station, v).map(|_| vec![])
            }
            _ => Ok(vec![]),
        }
    }

    fn io<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        let r = f(self);
        if r.is_err() {
            if let Some(owed) = self.conn.as_ref().map(|t| t.owed()) {
                self.gave_up(owed);
            }
            self.disconnect();
        }
        r
    }

    /// A connection ended with this much owed: whether the link was too slow for it.
    fn gave_up(&mut self, owed: Duration) {
        if owed >= LARGE && self.heard.elapsed() >= owed {
            self.rate = (self.rate / 2).max(SLOWEST_RATE);
        }
    }

    fn dial(&mut self, api: &str, token: &str, version: &str, now_ms: i64) -> Result<(), String> {
        let ws = Ws::connect_within(api, &self.station, token, SEND_LIMIT, self.rate)?;
        self.connect_to(api, Box::new(ws), version, now_ms)
    }

    fn send_all(&mut self, frames: &[Value]) -> Result<(), String> {
        let t = self.conn.as_mut().ok_or("not connected")?;
        t.send_all(frames)
    }

    fn holds_link(&self) -> bool {
        self.meta(LINK_PID, 0) == i64::from(std::process::id())
    }

    fn lost(&self) {
        if self.holds_link() {
            let _ = self.set_meta(LINK_PID, 0);
            let _ = self.set_meta(LINK_LOST, crate::util::now_ms());
        }
    }

    fn disconnect(&mut self) {
        if self.conn.take().is_some() {
            self.lost();
        }
    }

    fn finished(&mut self) {
        self.conn = None;
        if self.holds_link() || self.meta(LINK_PID, 0) == 0 {
            let _ = self.set_meta(LINK_PID, 0);
            let _ = self.set_meta(LINK_LOST, 0);
        }
    }

    fn leave(&mut self, station: &str) {
        self.disconnect();
        self.rate = SEND_RATE;
        self.station = station.into();
    }

    pub fn connect_to(
        &mut self,
        api: &str,
        t: Box<dyn Transport>,
        version: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        self.to.set(Some(peer(&self.station, api)));
        self.connect(t, version, now_ms)
    }

    pub fn connect(
        &mut self,
        mut t: Box<dyn Transport>,
        version: &str,
        now_ms: i64,
    ) -> Result<(), String> {
        self.snapshot_unacked.set(None);
        t.send(&self.with_policy(json!({
            "kind": FRAME_HELLO, "stationId": self.station, "daemonVersion": version,
            "lastAckedSeq": self.acked(),
        })))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let ack = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("no ack from the api".into());
            }
            match t.recv(left)? {
                Some(v) if v["kind"] == FRAME_ACK => break v,
                Some(v) => self
                    .handle(&v, now_ms)?
                    .iter()
                    .try_for_each(|f| t.send(f))?,
                None => {}
            }
        };
        print_notice(&ack);
        let other = self.to.get().is_some_and(|to| self.meta(PEER, 0) != to);
        let seq = ack["seq"].as_i64().unwrap_or(0);
        let resync = other || ack[FRAME_RESYNC] == true || !self.is_ours(seq, &ack[MARK]);
        // The acks of the last connection may have been lost with it.
        if !resync && seq > self.acked() && seq < self.meta("next_seq", 1) {
            self.on_ack(seq)?;
        }
        let frames = self.frames_after(seq, resync)?;
        self.heard = Instant::now();
        if let Err(e) = t.send_all(&frames) {
            self.gave_up(t.owed());
            return Err(e);
        }
        self.result_acks = ack[RESULT_ACKS] == true;
        self.answers = self.result_acks;
        self.heard = Instant::now();
        self.hold_link()?;
        self.conn = Some(t);
        Ok(())
    }

    /// Records this process as the one that syncs, unless another one that is connected does.
    fn hold_link(&self) -> Result<(), String> {
        if self.holds_link() || link(&self.state_dir, &System).is_some_and(|l| l.connected) {
            return Ok(());
        }
        let me = std::process::id();
        self.set_meta(LINK_START, identity(&System, me).unwrap_or(0))?;
        self.set_meta(LINK_PID, i64::from(me))?;
        if self.conn.is_some() && self.unacked() > 0 {
            return Err("another sync ended here, connecting again to send what it left".into());
        }
        Ok(())
    }

    /// A connection that could not be made: the last complete pass no longer says it all.
    fn unreachable(&self) {
        if self.meta(LINK_PID, 0) == 0 && self.meta(LINK_LOST, 0) == 0 {
            let _ = self.set_meta(LINK_LOST, crate::util::now_ms());
        }
    }

    pub fn push(&mut self, lines: &[Value]) -> Result<(), String> {
        let Some(seq) = self.stage(lines)? else {
            return Ok(());
        };
        if self.conn.is_none() {
            return Ok(());
        }
        let frame: Option<Value> = self
            .db
            .query_row("SELECT frame FROM sync_outbox WHERE seq = ?1", [seq], |r| {
                r.get::<_, String>(0)
            })
            .ok()
            .and_then(|f| serde_json::from_str(&f).ok());
        let frames = match frame {
            Some(f) => vec![f],
            None => self.frames_after(self.acked(), true)?,
        };
        self.io(|c| c.send_all(&frames))
    }

    pub fn pump(
        &mut self,
        wait: Duration,
        heartbeat: Option<Value>,
        now_ms: i64,
    ) -> Result<(), String> {
        let asked = heartbeat.is_some();
        self.io(|c| {
            if let Some(h) = heartbeat {
                c.send_all(&[h])?;
                c.hold_link()?;
            }
            for (id, f) in c.results() {
                c.send_all(&[f])?;
                if !c.result_acks {
                    c.reported(&id, now_ms);
                }
            }
            let deadline = Instant::now() + wait;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let t = c.conn.as_mut().ok_or("not connected")?;
                match t.recv(left)? {
                    Some(v) => {
                        c.heard = Instant::now();
                        c.answers |= v["kind"] == FRAME_STATIONS;
                        let replies = c.handle(&v, now_ms)?;
                        if c.rate != SEND_RATE && c.unacked() == 0 {
                            c.rate = SEND_RATE;
                            c.conn.iter_mut().for_each(|t| t.expect_rate(SEND_RATE));
                        }
                        c.send_all(&replies)?;
                        if v["kind"] == FRAME_COMMAND || Instant::now() >= deadline + HEARTBEAT {
                            return Ok(());
                        }
                    }
                    None if t.progress() => c.heard = Instant::now(),
                    // Every heartbeat gets an answer, except from an api that never sent one.
                    None if asked && c.answers && c.heard.elapsed() >= SILENCE + t.owed() => {
                        return Err("the api stopped answering".into())
                    }
                    None if Instant::now() >= deadline => return Ok(()),
                    None => {}
                }
            }
        })
    }

    pub fn heartbeat(&self, lines: &[Value]) -> Value {
        let mut h = json!({
            "kind": FRAME_HEARTBEAT,
            "seq": self.acked(),
            "activeCount": lines.iter().filter(|l| l["state"] == crate::wire::STATE_ACTIVE).count(),
        });
        if let Some((used, total)) = meminfo() {
            h["memUsedBytes"] = json!(used);
            h["memTotalBytes"] = json!(total);
        }
        self.with_policy(h)
    }
}

/// The API and the station the updates went to last.
const PEER: &str = "peer";

fn peer(station: &str, api: &str) -> i64 {
    crate::util::fnv1a(format!("{station} {api}").as_bytes()) as i64
}

const LINK_PID: &str = "link_pid";
const LINK_LOST: &str = "link_lost_ms";
const LINK_START: &str = "link_start_ms";

pub struct Link {
    pub connected: bool,
    pub behind: bool,
    pub waiting: i64,
    pub lost_ms: Option<i64>,
}

/// How far this station is behind its API; `None` when it is not enrolled.
pub fn link(state_dir: &Path, probe: &dyn Probe) -> Option<Link> {
    if !state_dir.join(crate::paths::SYNC_FILE).exists() {
        return None;
    }
    let meta: BTreeMap<String, i64> = Connection::open_with_flags(
        state_dir.join(crate::paths::SYNC_DB),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .and_then(|db| {
        db.prepare("SELECT k, v FROM sync_meta")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    })
    .unwrap_or_default();
    let get = |k: &str| meta.get(k).copied().unwrap_or(0);
    let pid = get(LINK_PID);
    let owner = u32::try_from(pid).ok().filter(|p| *p > 0);
    let start = get(LINK_START);
    let connected = owner
        .and_then(|p| identity(probe, p))
        .is_some_and(|i| i == start || i == 0 || start == 0);
    let waiting = (meta.get("next_seq").copied().unwrap_or(1) - 1 - get("acked")).max(0);
    let one_pass = || {
        let to = creds(state_dir).map(|c| peer(&load_config(state_dir).station_id, &c.api));
        let clean = pid == 0 && get(LINK_LOST) == 0 && get("acked") > 0 && waiting == 0;
        clean && to == Some(get(PEER))
    };
    Some(Link {
        connected,
        behind: !connected && !one_pass(),
        waiting,
        lost_ms: (pid == 0 && get(LINK_LOST) > 0).then(|| get(LINK_LOST)),
    })
}

pub fn write_stations(state_dir: &Path, me: &str, v: &Value) -> Result<(), String> {
    let dir = state_dir.join(crate::paths::STATIONS_DIR);
    mkdir_private(&dir).map_err(|e| e.to_string())?;
    let owner = match v.get("owner") {
        Some(o) => o.as_str().map(str::to_string),
        None => Some(load_config(state_dir).owner),
    };
    let mut keep = vec![];
    for st in v["stations"].as_array().into_iter().flatten() {
        let Some(id) = st["stationId"].as_str().filter(|i| safe_id(i) && *i != me) else {
            continue;
        };
        let lines: Vec<&Value> = st["lines"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|l| owner.is_some() && l["owner"].as_str() == owner.as_deref())
            .filter(|l| l["id"].as_str().is_some_and(safe_id))
            .collect();
        let body = json!({ "stationId": id, "lastSeenAt": st["lastSeenAt"], "lines": lines });
        private_file(&dir.join(format!("{id}.json")), body.to_string().as_bytes())?;
        keep.push(format!("{id}.json"));
    }
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".json") && !keep.contains(&name) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    Ok(())
}

fn meminfo() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = |k: &str| -> Option<u64> {
        s.lines()
            .find_map(|l| l.strip_prefix(k))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()
            .map(|n| n * 1024)
    };
    let (total, avail) = (kb("MemTotal:")?, kb("MemAvailable:")?);
    Some((total.saturating_sub(avail), total))
}

#[derive(Clone, PartialEq)]
struct Creds {
    api: String,
    token: String,
    insecure: bool,
}

fn creds(state_dir: &Path) -> Option<Creds> {
    let v: Value =
        serde_json::from_slice(&std::fs::read(state_dir.join(crate::paths::SYNC_FILE)).ok()?)
            .ok()?;
    Some(Creds {
        api: v["api"].as_str()?.to_string(),
        token: v["token"].as_str()?.to_string(),
        insecure: v["insecure"] == true,
    })
}

fn warn_creds(c: &Creds) {
    let v = json!({ "api": c.api, "insecure": c.insecure });
    warn_plain(crate::paths::SYNC_FILE, "enroll", &v);
}

fn enrolled(state_dir: &Path) -> bool {
    state_dir
        .join(crate::paths::SYNC_FILE)
        .try_exists()
        .unwrap_or(true)
}

fn sleep_unless_enrolled_again(state_dir: &Path, current: &Creds, total: Duration) {
    let end = Instant::now() + total;
    while enrolled(state_dir) && creds(state_dir).is_none_or(|c| c == *current) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(CREDS_CHECK));
    }
}

pub fn cli_enroll(args: &[String]) -> ExitCode {
    let (api, insecure) = match api_arg(args) {
        Some((url, i)) if url.starts_with("http://") || url.starts_with("ws://") => (url, i),
        _ => {
            complain!("usage: overseer enroll --api http://HOST:PORT [--insecure]  (station token on stdin)");
            return ExitCode::from(2);
        }
    };
    if let Err(e) = check_plain(api, insecure) {
        complain!("overseer: {e}");
        return ExitCode::from(2);
    }
    let mut token = String::new();
    if std::io::stdin().read_line(&mut token).is_err() || token.trim().is_empty() {
        complain!("overseer: no station token on stdin");
        return ExitCode::from(2);
    }
    let state = crate::default_state_dir();
    let r = mkdir_private(&state)
        .map_err(|e| e.to_string())
        .and_then(|_| {
            private_file(
                &state.join(crate::paths::SYNC_FILE),
                json!({ "api": api, "token": token.trim(), "insecure": insecure })
                    .to_string()
                    .as_bytes(),
            )
        });
    match r {
        Ok(()) => {
            say!(
                "station {} enrolled with {api}",
                load_config(&state).station_id
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            complain!("overseer: {e}");
            ExitCode::FAILURE
        }
    }
}

pub fn cli_sync(args: &[String]) -> ExitCode {
    let once = match args {
        [] => false,
        [a] if a == "--once" => true,
        _ => {
            complain!("usage: overseer sync [--once]");
            return ExitCode::from(2);
        }
    };
    let state = crate::default_state_dir();
    let Some(mut link) = creds(&state) else {
        complain!("overseer: not enrolled, run `overseer enroll --api URL` first");
        return ExitCode::FAILURE;
    };
    warn_creds(&link);
    let mut station = load_config(&state).station_id;
    let mut client = match Client::open(&state, &station) {
        Ok(c) => c,
        Err(e) => {
            complain!("overseer: {e}");
            return ExitCode::FAILURE;
        }
    };
    let version = env!("CARGO_PKG_VERSION");
    let mut backoff = Duration::from_secs(1);
    if once {
        // It has no second try.
        client.rate = SLOWEST_RATE;
    }
    loop {
        match creds(&state) {
            Some(new) if new != link => {
                station = load_config(&state).station_id;
                client.leave(&station);
                complain!("overseer: sync: enrolled again, connecting to {}", new.api);
                warn_creds(&new);
                link = new;
                backoff = Duration::from_secs(1);
            }
            None if !enrolled(&state) => {
                complain!(
                    "overseer: this station is not enrolled any more, stopping; run `overseer enroll --api URL`"
                );
                return ExitCode::FAILURE;
            }
            _ => {}
        }
        let ctx = Ctx::from_env(&System);
        crate::inbox::process(&ctx);
        client.set_policy(
            &ctx.config.owner,
            &crate::inbox::trusted_requesters(&ctx.state_dir),
        );
        let scanned: Option<Vec<Value>> = match scan(&ctx) {
            Ok(l) => Some(l.iter().map(|l| l.to_json()["line"].clone()).collect()),
            Err(e) => {
                complain!("overseer: scan failed, nothing pushed: {e}");
                None
            }
        };
        if let Some(Err(e)) = scanned.as_ref().map(|l| client.push(l)) {
            complain!("overseer: sync: {e}");
        }
        let lines = scanned.as_deref().unwrap_or_default();
        if !client.connected() {
            if let Err(e) = client.dial(&link.api, &link.token, version, ctx.now_ms) {
                client.unreachable();
                complain!("overseer: sync: {e}");
            }
        }
        if client.connected() {
            let hb = scanned.as_ref().map(|l| client.heartbeat(l));
            let wait = if once {
                Duration::from_millis(200)
            } else {
                HEARTBEAT
            };
            match client.pump(wait, hb, ctx.now_ms) {
                Ok(()) => backoff = Duration::from_secs(1),
                Err(e) => complain!("overseer: sync: {e}"),
            }
        }
        if once {
            if !crate::inbox::process(&Ctx::from_env(&System)).is_empty() {
                let _ = client.pump(Duration::from_millis(200), None, ctx.now_ms);
            }
            let owed = client.conn.as_ref().map_or(Duration::ZERO, |t| t.owed());
            let deadline = Instant::now() + owed + Duration::from_secs(10);
            let behind = |c: &Client| c.unacked() > 0 || !c.results().is_empty();
            while client.connected() && behind(&client) && Instant::now() < deadline {
                let _ = client.pump(Duration::from_millis(200), None, ctx.now_ms);
            }
            let ok = client.connected() && !behind(&client);
            say!(
                "station {station}: {} lines, acked seq {}{}",
                lines.len(),
                client.acked(),
                if ok { "" } else { " (not fully synced)" }
            );
            if ok {
                client.finished();
            }
            return if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        if !client.connected() {
            sleep_unless_enrolled_again(&state, &link, backoff);
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    #[derive(Clone, Default)]
    struct Fake {
        incoming: Rc<RefCell<VecDeque<Value>>>,
        sent: Rc<RefCell<Vec<Value>>>,
    }

    impl Transport for Fake {
        fn send(&mut self, v: &Value) -> Result<(), String> {
            self.sent.borrow_mut().push(v.clone());
            Ok(())
        }
        fn recv(&mut self, _: Duration) -> Result<Option<Value>, String> {
            Ok(self.incoming.borrow_mut().pop_front())
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sb-sync-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn line(id: &str, state: &str) -> Value {
        json!({ "id": id, "state": state, "stationId": "vm" })
    }

    fn kinds(f: &Fake) -> Vec<(String, i64)> {
        f.sent
            .borrow()
            .iter()
            .map(|v| {
                (
                    v["kind"].as_str().unwrap().to_string(),
                    v["seq"].as_i64().unwrap_or(-1),
                )
            })
            .collect()
    }

    #[test]
    fn only_a_missing_enrolment_file_ends_the_enrolment() {
        let d = std::env::temp_dir().join(format!("ov-enrolled-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(!enrolled(&d));
        std::fs::write(d.join(crate::paths::SYNC_FILE), "{half").unwrap();
        assert!(enrolled(&d));
        #[cfg(unix)]
        assert!(enrolled(&d.join(crate::paths::SYNC_FILE)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn stage_records_only_changes() {
        let d = dir("stage");
        let c = Client::open(&d, "vm").unwrap();
        assert_eq!(
            c.stage(&[line("a", "active"), line("b", "idle")]).unwrap(),
            Some(1)
        );
        assert_eq!(
            c.stage(&[line("a", "active"), line("b", "idle")]).unwrap(),
            None
        );
        assert_eq!(c.stage(&[line("a", "held")]).unwrap(), Some(2));
        let f = c.frames_after(1, false).unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0]["upsert"][0]["state"], "held");
        assert!(f[0].get("remove").is_none());
        assert_eq!(c.stage(&[]).unwrap(), None);
        let snap = c.frames_after(0, true).unwrap();
        assert_eq!(snap[0]["lines"].as_array().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn first_connect_sends_a_snapshot_then_replays_after_an_outage() {
        let d = dir("connect");
        let mut c = Client::open(&d, "vm").unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        let f = Fake::default();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 0, "resync": true }));
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        assert_eq!(kinds(&f), [("hello".into(), -1), ("snapshot".into(), 2)]);
        assert_eq!(f.sent.borrow()[1]["lines"][0]["id"], "a");
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 2 }));
        c.pump(Duration::ZERO, None, 0).unwrap();
        assert_eq!((c.acked(), c.unacked()), (2, 0));

        c.conn = None;
        c.stage(&[line("a", "idle")]).unwrap();
        c.stage(&[line("a", "held"), line("b", "active")]).unwrap();
        let f = Fake::default();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 3, "resync": false }));
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        assert_eq!(f.sent.borrow()[0]["lastAckedSeq"], 2);
        assert_eq!(kinds(&f), [("hello".into(), -1), ("delta".into(), 4)]);

        let f = Fake::default();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 1, "resync": false }));
        c.on_ack(4).unwrap();
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        assert_eq!(kinds(&f), [("hello".into(), -1), ("snapshot".into(), 5)]);
        assert_eq!(f.sent.borrow()[1]["lines"].as_array().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn another_api_gets_a_snapshot_even_when_its_count_matches() {
        let d = dir("other-api");
        let mut c = Client::open(&d, "vm").unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        let to = |c: &mut Client, api: &str| {
            let f = Fake::default();
            let seq = c.meta("next_seq", 1) - 1;
            let ack = json!({ "kind": "ack", "seq": seq, "resync": false });
            f.incoming.borrow_mut().push_back(ack);
            c.connect_to(api, Box::new(f.clone()), "t", 0).unwrap();
            snapshots(&f)
        };
        let acked = |c: &Client| c.on_ack(c.meta("next_seq", 1) - 1).unwrap();
        assert_eq!(to(&mut c, "http://one"), 1, "a new state folder");
        assert_eq!(to(&mut c, "http://one"), 1, "the first one was lost");
        acked(&c);
        assert_eq!(to(&mut c, "http://one"), 0);
        assert_eq!(to(&mut c, "http://two"), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_wait_ends_when_the_station_is_enrolled_again_or_no_longer() {
        let d = dir("wait");
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join(crate::paths::SYNC_FILE);
        let write = |token: &str| {
            private_file(
                &f,
                json!({"api": "http://a", "token": token})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap()
        };
        write("one");
        let old = creds(&d).unwrap();
        let hour = Duration::from_secs(3600);
        sleep_unless_enrolled_again(&d, &old, Duration::from_millis(20));
        write("two");
        sleep_unless_enrolled_again(&d, &old, hour);
        std::fs::remove_file(&f).unwrap();
        sleep_unless_enrolled_again(&d, &old, hour);
        let _ = std::fs::remove_dir_all(d);
    }

    fn resync_ack() -> Value {
        json!({ "kind": "ack", "seq": 0, "resync": true })
    }

    fn snapshots(f: &Fake) -> usize {
        f.sent
            .borrow()
            .iter()
            .filter(|v| v["kind"] == "snapshot")
            .count()
    }

    #[test]
    fn a_resync_ack_after_our_snapshot_drops_the_connection_instead_of_resending() {
        let d = dir("resync-loop");
        let mut c = Client::open(&d, "vm").unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        let f = Fake::default();
        f.incoming.borrow_mut().push_back(resync_ack());
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        assert_eq!(snapshots(&f), 1);
        for _ in 0..5 {
            f.incoming.borrow_mut().push_back(resync_ack());
        }
        let err = c.pump(Duration::ZERO, None, 0).unwrap_err();
        assert!(err.contains("snapshot"), "{err}");
        assert!(!c.connected());
        assert_eq!(snapshots(&f), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_resync_ack_after_a_delta_gets_one_snapshot_and_a_second_one_errors() {
        let d = dir("resync-delta");
        let mut c = Client::open(&d, "vm").unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        let f = Fake::default();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 0, "resync": false }));
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        assert_eq!(snapshots(&f), 0);
        for _ in 0..5 {
            f.incoming.borrow_mut().push_back(resync_ack());
        }
        assert!(c.pump(Duration::ZERO, None, 0).is_err());
        assert_eq!(snapshots(&f), 1);
        assert!(!c.connected());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_ack_of_the_snapshot_allows_a_later_resync() {
        let d = dir("resync-after-ack");
        let mut c = Client::open(&d, "vm").unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        let f = Fake::default();
        f.incoming.borrow_mut().push_back(resync_ack());
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 2, "resync": false }));
        f.incoming.borrow_mut().push_back(resync_ack());
        c.pump(Duration::ZERO, None, 0).unwrap();
        assert_eq!(snapshots(&f), 2);
        assert!(c.connected());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn commands_are_spooled_once_and_results_reported_once() {
        let d = dir("commands");
        let mut c = Client::open(&d, "vm").unwrap();
        let cmd = json!({ "kind": "command", "command": {
            "id": "cmd-1", "lineId": "vm-1", "kind": "relaunch", "requestedBy": "bob",
            "requestedAt": "2026-10-28T10:00:00Z", "status": "pending", "args": { "message": "hi" },
        }});
        let r1 = c.handle(&cmd, 0).unwrap();
        let r2 = c.handle(&cmd, 0).unwrap();
        assert_eq!(r1, r2);
        assert_eq!(r1[0]["command"]["status"], "delivered");
        assert!(r1[0]["command"].get("args").is_none());
        let spooled: Value =
            serde_json::from_slice(&std::fs::read(inbox(&d).join("cmd-1.json")).unwrap()).unwrap();
        assert_eq!(spooled["args"]["message"], "hi");
        assert_eq!(std::fs::read_dir(inbox(&d)).unwrap().count(), 1);

        let evil = json!({ "kind": "command", "command": { "id": "../x", "lineId": "vm-1", "kind": "hold" } });
        assert_eq!(
            c.handle(&evil, 0).unwrap()[0]["command"]["status"],
            "refused"
        );
        assert!(!d.join("commands/x.json").exists());

        assert!(complete(&d, "../x", "succeeded", None, 0).is_err());
        complete(&d, "cmd-1", "refused", Some("agent is mid-turn"), 0).unwrap();
        let f = Fake::default();
        c.conn = Some(Box::new(f.clone()));
        c.pump(Duration::ZERO, None, 0).unwrap();
        c.pump(Duration::ZERO, None, 0).unwrap();
        let sent = f.sent.borrow();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["command"]["status"], "refused");
        assert_eq!(sent[0]["command"]["reason"], "agent is mid-turn");
        assert_eq!(sent[0]["command"]["lineId"], "vm-1");
        let _ = std::fs::remove_dir_all(d);
    }

    fn hold(id: &str) -> Value {
        json!({ "kind": "command", "command": { "id": id, "lineId": "vm-1", "kind": "hold" } })
    }

    #[test]
    fn a_command_is_acknowledged_only_once_it_is_stored() {
        let d = dir("command-store");
        let c = Client::open(&d, "vm").unwrap();
        mkdir_private(inbox(&d).parent().unwrap()).unwrap();
        std::fs::write(inbox(&d), "in the way").unwrap();
        assert!(c.handle(&hold("c1"), 0).is_err());
        std::fs::remove_file(inbox(&d)).unwrap();
        let r = c.handle(&hold("c1"), 0).unwrap();
        assert_eq!(r[0]["command"]["status"], "delivered");
        assert!(inbox(&d).join("c1.json").is_file());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_command_delivered_again_is_not_stored_again_wherever_it_is() {
        let d = dir("command-twice");
        let c = Client::open(&d, "vm").unwrap();
        c.handle(&hold("c1"), 0).unwrap();
        let waiting = inbox(&d).join("c1.json");
        let running = crate::inbox::running(&d);
        mkdir_private(&running).unwrap();
        std::fs::rename(&waiting, running.join("42-c1.json")).unwrap();
        c.handle(&hold("c1"), 0).unwrap();
        assert!(!waiting.exists());
        complete(&d, "c1", "succeeded", None, 0).unwrap();
        std::fs::remove_file(running.join("42-c1.json")).unwrap();
        c.handle(&hold("c1"), 0).unwrap();
        assert!(!waiting.exists());
        c.reported("c1", 0);
        c.handle(&hold("c1"), 0).unwrap();
        assert!(!waiting.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_result_is_sent_until_an_api_that_confirms_results_has_saved_it() {
        let d = dir("result-ack");
        let mut c = Client::open(&d, "vm").unwrap();
        c.handle(&hold("c1"), 0).unwrap();
        complete(&d, "c1", "succeeded", None, 0).unwrap();
        let f = Fake::default();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 0, "resultAcks": true }));
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        let sent = || {
            let all = f.sent.borrow();
            let n = |v: &&Value| v["kind"] == "command_result" && v["ack"] == true;
            all.iter().filter(n).count()
        };
        c.pump(Duration::ZERO, None, 0).unwrap();
        c.pump(Duration::ZERO, None, 0).unwrap();
        assert_eq!(sent(), 2);
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "command_saved", "id": "c1" }));
        c.pump(Duration::ZERO, None, 0).unwrap();
        c.pump(Duration::ZERO, None, 0).unwrap();
        assert_eq!(sent(), 3);
        assert!(c.results().is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_long_outage_keeps_a_bounded_outbox_the_last_state_and_every_result() {
        let d = dir("outage");
        let mut c = Client::open(&d, "vm").unwrap();
        let rows = |c: &Client| -> i64 {
            c.db.query_row("SELECT count(*) FROM sync_outbox", [], |r| r.get(0))
                .unwrap()
        };
        c.handle(&hold("c1"), 0).unwrap();
        complete(&d, "c1", "succeeded", None, 0).unwrap();
        c.db.execute_batch("PRAGMA synchronous = OFF").unwrap();
        for i in 0..OUTBOX_FRAMES + 100 {
            let state = if i % 2 == 0 { "active" } else { "idle" };
            c.stage(&[line("a", state), line("b", "held")]).unwrap();
        }
        assert_eq!(rows(&c), OUTBOX_FRAMES);
        assert_eq!(c.unacked(), OUTBOX_FRAMES + 100);

        let mut big = line("a", "active");
        big["note"] = json!("x".repeat(OUTBOX_BYTES as usize));
        c.stage(&[big]).unwrap();
        assert_eq!(rows(&c), 0);
        c.stage(&[line("a", "held")]).unwrap();

        let f = Fake::default();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 0 }));
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        c.pump(Duration::ZERO, None, 0).unwrap();
        let sent = f.sent.borrow();
        assert_eq!(sent[1]["kind"], "snapshot");
        assert_eq!(sent[1]["lines"][0]["state"], "held");
        assert_eq!(sent[1]["lines"].as_array().unwrap().len(), 2);
        assert_eq!(sent[2]["command"]["status"], "succeeded");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_state_of_the_link_says_how_far_behind_the_station_is() {
        let d = dir("link");
        let mut c = Client::open(&d, "vm").unwrap();
        assert!(link(&d, &System).is_none());
        let enroll = |api: &str| {
            let v = json!({"api": api, "token": "t"}).to_string();
            std::fs::write(d.join(crate::paths::SYNC_FILE), v).unwrap();
        };
        enroll("http://one");
        std::fs::write(d.join("config.json"), r#"{"stationId":"vm"}"#).unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        let l = link(&d, &System).unwrap();
        assert_eq!((l.connected, l.waiting, l.lost_ms), (false, 1, None));
        assert!(l.behind);
        let f = Fake::default();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 1 }));
        c.connect_to("http://one", Box::new(f.clone()), "t", 0)
            .unwrap();
        assert!(link(&d, &System).unwrap().connected);
        c.on_ack(c.meta("next_seq", 1) - 1).unwrap();
        c.disconnect();
        let l = link(&d, &System).unwrap();
        assert_eq!((l.connected, l.behind, l.waiting), (false, true, 0));
        assert!(l.lost_ms.is_some());
        c.finished();
        assert!(!link(&d, &System).unwrap().behind, "one pass is complete");
        enroll("http://two");
        assert!(link(&d, &System).unwrap().behind, "another api");
        enroll("http://one");
        c.unreachable();
        assert!(link(&d, &System).unwrap().behind, "an api that is gone");
        c.finished();
        assert!(!link(&d, &System).unwrap().behind);
        c.stage(&[line("a", "held")]).unwrap();
        assert!(link(&d, &System).unwrap().behind);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_api_that_stops_answering_is_left_and_one_that_never_answers_is_not() {
        let d = dir("silent");
        for (acks, left) in [(true, true), (false, false)] {
            let mut c = Client::open(&d, "vm").unwrap();
            let f = Fake::default();
            f.incoming
                .borrow_mut()
                .push_back(json!({ "kind": "ack", "seq": 0, "resultAcks": acks }));
            c.connect(Box::new(f.clone()), "t", 0).unwrap();
            c.pump(Duration::ZERO, None, 0).unwrap();
            c.heard = Instant::now().checked_sub(SILENCE).unwrap();
            assert!(c.pump(Duration::ZERO, None, 0).is_ok());
            assert_eq!(c.pump(Duration::ZERO, Some(json!({})), 0).is_err(), left);
            assert_eq!(c.connected(), !left);
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_result_stays_when_it_cannot_be_marked_as_reported() {
        let d = dir("mark");
        let c = Client::open(&d, "vm").unwrap();
        c.handle(&hold("c1"), 0).unwrap();
        complete(&d, "c1", "succeeded", None, 0).unwrap();
        c.db.execute_batch(
            "CREATE TRIGGER full BEFORE UPDATE ON sync_commands BEGIN SELECT RAISE(ABORT, 'full'); END",
        )
        .unwrap();
        c.reported("c1", 0);
        assert_eq!(c.results().len(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_link_is_connected_only_while_the_process_that_made_it_lives() {
        let d = dir("link-pid");
        let mut c = Client::open(&d, "vm").unwrap();
        std::fs::write(d.join(crate::paths::SYNC_FILE), "{}").unwrap();
        let mut other = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let start = identity(&System, other.id()).unwrap();
        c.set_meta(LINK_PID, i64::from(other.id())).unwrap();
        c.set_meta(LINK_START, start).unwrap();
        assert!(link(&d, &System).unwrap().connected);
        c.set_meta(LINK_START, start ^ 1).unwrap();
        assert!(!link(&d, &System).unwrap().connected, "a reused pid");
        c.set_meta(LINK_START, start).unwrap();
        c.hold_link().unwrap();
        assert!(!c.holds_link(), "the other one is connected");
        other.kill().unwrap();
        other.wait().unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        c.conn = Some(Box::new(Fake::default()));
        assert!(c.hold_link().is_err(), "what the other one left is sent");
        assert!(c.holds_link(), "it takes over from one that is gone");
        c.hold_link().unwrap();
        c.set_meta(LINK_PID, i64::from(std::process::id())).unwrap();
        c.set_meta(LINK_START, 0).unwrap();
        Client::open(&d, "vm").unwrap();
        let l = link(&d, &System).unwrap();
        assert!(!l.connected && l.lost_ms.is_some(), "the pid of a restart");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_ack_lost_with_the_connection_is_made_up_for_by_the_next_one() {
        let d = dir("lost-ack");
        let mut c = Client::open(&d, "vm").unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        let f = Fake::default();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 1, "resync": false }));
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        assert_eq!((c.acked(), c.unacked()), (1, 0));
        assert_eq!(kinds(&f), [("hello".into(), -1)]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_peer_that_reads_nothing_does_not_hold_up_the_station() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let peer = std::thread::spawn(move || {
            let ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
            let _ = wait.recv();
            drop(ws);
        });
        let mut ws = Ws::connect_within(&api, "vm", "t", HANDSHAKE, usize::MAX).unwrap();
        ws.limit = Duration::from_millis(100);
        let big = json!("x".repeat(1 << 20));
        assert!((0..64).any(|_| ws.send(&big).is_err()));
        drop(stop);
        peer.join().unwrap();
    }

    fn stays(mut s: TcpStream) {
        let _ = s.read(&mut [0u8; 1]);
        std::thread::sleep(Duration::from_secs(5));
    }

    fn ws_with(peer: impl FnOnce(TcpStream) + Send + 'static, limit: Duration) -> Ws {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
            peer(ws.get_ref().try_clone().unwrap());
        });
        let mut ws = Ws::connect_within(&api, "vm", "t", HANDSHAKE, usize::MAX).unwrap();
        ws.limit = limit;
        ws
    }

    #[test]
    fn a_peer_that_reads_very_slowly_does_not_hold_up_the_station() {
        let reads = |mut s: TcpStream| {
            let mut b = vec![0u8; 256 << 10];
            while s.read(&mut b).is_ok_and(|n| n > 0) {
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        let mut ws = ws_with(reads, Duration::from_millis(300));
        assert!(ws.send(&json!("x".repeat(24 << 20))).is_err());
        let frames = vec![json!("x".repeat(1 << 20)); 24];
        let mut ws = ws_with(reads, Duration::from_millis(300));
        let started = Instant::now();
        assert!(ws.send_all(&frames).is_err(), "many frames");
        let until = ws.ws.get_ref().until;
        assert!(until < started + Duration::from_millis(350), "one limit");
    }

    #[test]
    fn a_handshake_that_comes_byte_by_byte_does_not_hold_up_the_station() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut s = l.accept().unwrap().0;
            let _ = s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nX: ");
            while s.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(30));
            }
        });
        let limit = Duration::from_millis(200);
        let e = Ws::connect_within(&api, "vm", "t", limit, usize::MAX).err();
        assert!(e.as_ref().is_some_and(|e| e.contains("timed out")), "{e:?}");
    }

    #[test]
    fn a_large_frame_gets_more_time_than_a_small_one() {
        let reads = |mut s: TcpStream| {
            let mut b = vec![0u8; 1 << 20];
            while s.read(&mut b).is_ok_and(|n| n > 0) {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let mut ws = ws_with(reads, Duration::from_millis(1));
        ws.rate = 1 << 20;
        ws.send(&json!("x".repeat(24 << 20))).unwrap();
    }

    #[test]
    fn a_write_checks_its_time_limit_between_short_pieces() {
        let b = vec![0u8; 100 << 10];
        let later = Instant::now() + SEND_LIMIT;
        let mut sizes = vec![];
        let all = in_pieces(&b, later, |p, wait| {
            assert!(cfg!(windows) || wait <= Duration::from_secs(1));
            sizes.push(p.len());
            Ok(p.len())
        });
        assert_eq!(all.unwrap(), b.len());
        assert!(sizes.iter().all(|n| *n <= PIECE));

        let soon = Instant::now() + Duration::from_millis(50);
        let some = in_pieces(&b, soon, |_, _| {
            std::thread::sleep(Duration::from_millis(5));
            Ok(1)
        });
        assert!((1..100).contains(&some.unwrap()));
        let none = in_pieces(&b, soon, |p, _| Ok(p.len()));
        assert_eq!(none.unwrap_err().kind(), ErrorKind::TimedOut);
        let broken = in_pieces(&b, later, |_, _| Err(ErrorKind::BrokenPipe.into()));
        assert_eq!(broken.unwrap_err().kind(), ErrorKind::BrokenPipe);
    }

    #[test]
    fn an_api_gets_the_time_that_a_large_frame_takes_before_it_counts_as_silent() {
        let d = dir("drains");
        for (size, ok) in [(60 << 10, true), (10, false)] {
            let mut ws = ws_with(stays, SEND_LIMIT);
            ws.rate = 1 << 10;
            ws.send(&json!("x".repeat(size))).unwrap();
            let mut c = Client::open(&d, "vm").unwrap();
            c.conn = Some(Box::new(ws));
            c.answers = true;
            c.heard = Instant::now().checked_sub(SILENCE).unwrap();
            c.heard -= Duration::from_secs(5);
            let beat = Some(c.heartbeat(&[]));
            assert_eq!(c.pump(Duration::ZERO, beat, 0).is_ok(), ok, "{size}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_answer_leaves_only_what_is_still_on_its_way() {
        let says_hi = |mut s: TcpStream| {
            let _ = s.write_all(&[0x81, 2, b'1', b'2']);
            stays(s);
        };
        let mut ws = ws_with(says_hi, SEND_LIMIT);
        ws.owed = Duration::from_secs(500);
        ws.sent_by = Instant::now() + Duration::from_secs(60);
        assert_eq!(ws.recv(Duration::from_secs(5)), Ok(Some(json!(12))));
        let left = ws.owed().as_secs();
        assert!((50..=60).contains(&left), "{left}");
    }

    #[test]
    fn frames_that_wait_for_each_other_get_the_time_of_all() {
        let mut ws = ws_with(stays, SEND_LIMIT);
        ws.rate = 1 << 10;
        let start = Instant::now();
        for _ in 0..3 {
            ws.send(&json!("x".repeat(10 << 10))).unwrap();
        }
        assert!(ws.sent_by >= start + Duration::from_secs(30));
        assert!(ws.ws.get_ref().until >= ws.sent_by + SEND_LIMIT);
    }

    fn api_that_acks() -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut ws = tungstenite::accept(l.accept().unwrap().0).unwrap();
            while let Ok(m) = ws.read() {
                let v: Value = serde_json::from_str(m.to_text().unwrap()).unwrap();
                let seq = v["seq"].as_i64().unwrap_or(0);
                let ack = json!({ "kind": "ack", "seq": seq, "resync": seq == 0 });
                let _ = ws.send(Message::text(ack.to_string()));
            }
        });
        api
    }

    #[test]
    fn a_link_that_is_too_slow_for_a_frame_gets_more_time_until_all_went_through() {
        struct Stuck(Duration);
        impl Transport for Stuck {
            fn send(&mut self, _: &Value) -> Result<(), String> {
                Err("timed out".into())
            }
            fn recv(&mut self, _: Duration) -> Result<Option<Value>, String> {
                Ok(None)
            }
            fn owed(&self) -> Duration {
                self.0
            }
        }
        let d = dir("slower");
        let mut c = Client::open(&d, "vm").unwrap();
        let fail = |c: &mut Client, owed: u64, after: u64| {
            c.heard = Instant::now()
                .checked_sub(Duration::from_secs(after))
                .unwrap();
            c.conn = Some(Box::new(Stuck(Duration::from_secs(owed))));
            c.pump(Duration::ZERO, Some(json!({})), 0).unwrap_err();
            c.rate
        };
        assert_eq!(fail(&mut c, 0, 60), SEND_RATE, "nothing large was sent");
        assert_eq!(fail(&mut c, 20, 5), SEND_RATE, "it had time left");
        assert!(c.dial("http://127.0.0.1:1", "t", "v", 0).is_err());
        assert_eq!(c.rate, SEND_RATE, "nothing was sent at all");
        assert_eq!(fail(&mut c, 20, 60), SEND_RATE / 2);
        for _ in 0..20 {
            fail(&mut c, 20, 60);
        }
        assert_eq!(c.rate, SLOWEST_RATE);
        let f = Fake::default();
        f.incoming.borrow_mut().push_back(json!({ "kind": "x" }));
        c.stage(&[line("a", "idle")]).unwrap();
        c.conn = Some(Box::new(f));
        c.pump(Duration::ZERO, None, 0).unwrap();
        assert_eq!(c.rate, SLOWEST_RATE, "an answer, but not all is acked");
        c.conn = None;

        let mut big = line("a", "active");
        big["title"] = json!("x".repeat(40 << 10));
        c.stage(&[big]).unwrap();
        c.dial(&api_that_acks(), "t", "v", 0).unwrap();
        let owed = |c: &Client| c.conn.as_ref().unwrap().owed().as_secs();
        assert!(owed(&c) >= 10, "{}", owed(&c));
        while c.unacked() > 0 {
            c.pump(Duration::from_millis(20), None, 0).unwrap();
        }
        assert_eq!(c.rate, SEND_RATE);
        c.conn.as_mut().unwrap().recv(Duration::ZERO).unwrap();
        let before = c.conn.as_ref().unwrap().owed();
        c.send_all(&[json!({ "kind": "x", "x": "x".repeat(64 << 10) })])
            .unwrap();
        let more = c.conn.as_ref().unwrap().owed() - before;
        assert!(more < Duration::from_secs(2), "{more:?}");
        c.rate = SLOWEST_RATE;
        c.leave("vm");
        assert_eq!(c.rate, SEND_RATE, "another api");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_frame_that_does_not_go_out_while_connecting_slows_the_next_connection() {
        struct Half(Fake, Duration, Duration);
        impl Transport for Half {
            fn send(&mut self, v: &Value) -> Result<(), String> {
                match v["kind"] == FRAME_HELLO {
                    true => self.0.send(v),
                    false => {
                        std::thread::sleep(self.1);
                        Err("timed out".into())
                    }
                }
            }
            fn recv(&mut self, wait: Duration) -> Result<Option<Value>, String> {
                self.0.recv(wait)
            }
            fn owed(&self) -> Duration {
                self.2
            }
        }
        let d = dir("half");
        let mut c = Client::open(&d, "vm").unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        let f = Fake::default();
        let ack = json!({ "kind": "ack", "seq": 0, "resync": true });
        f.incoming.borrow_mut().push_back(ack.clone());
        let t = Box::new(Half(f.clone(), LARGE, LARGE));
        assert!(c.connect(t, "t", 0).is_err());
        assert_eq!(c.rate, SEND_RATE / 2);
        c.heard = Instant::now().checked_sub(SILENCE).unwrap();
        f.incoming.borrow_mut().push_back(ack);
        let t = Box::new(Half(f, Duration::ZERO, LARGE * 20));
        assert!(c.connect(t, "t", 0).is_err());
        assert_eq!(c.rate, SEND_RATE / 2, "it failed at once");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_large_message_that_is_still_coming_counts_as_an_answer() {
        let sends = |bytes: usize| {
            move |mut s: TcpStream| {
                let head = [&[0x81, 0x7f][..], &(1u64 << 20).to_be_bytes()].concat();
                let _ = s.write_all(&head);
                let _ = s.write_all(&vec![b'x'; bytes]);
                std::thread::sleep(Duration::from_secs(5));
            }
        };
        let d = dir("comes");
        for (bytes, ok) in [(2 * PROGRESS, true), (10, false)] {
            let mut c = Client::open(&d, "vm").unwrap();
            c.conn = Some(Box::new(ws_with(sends(bytes), SEND_LIMIT)));
            c.answers = true;
            c.heard = Instant::now().checked_sub(SILENCE).unwrap();
            let beat = Some(c.heartbeat(&[]));
            let r = c.pump(Duration::from_millis(300), beat, 0);
            assert_eq!(r.is_ok(), ok, "{bytes}: {r:?}");
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_message_that_comes_byte_by_byte_does_not_hold_up_the_station() {
        let drips = |mut s: TcpStream| {
            let _ = s.write_all(&[0x81, 0x7e, 0x10, 0x00]);
            while s.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let mut ws = ws_with(drips, SEND_LIMIT);
        let started = Instant::now();
        assert_eq!(ws.recv(Duration::from_millis(200)), Ok(None));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(!ws.progress(), "a few bytes are not an answer");
    }

    #[test]
    fn every_update_has_a_mark_and_only_those_the_api_may_name_are_kept() {
        let d = dir("marks");
        let c = Client::open(&d, "vm").unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        let snap = c.frames_after(0, true).unwrap().remove(0);
        let seq = snap["seq"].as_i64().unwrap();
        assert!(snap["mark"].is_i64() && c.is_ours(seq, &snap["mark"]));
        assert!(!c.is_ours(seq, &json!(snap["mark"].as_i64().unwrap() ^ 1)));
        c.on_ack(seq).unwrap();
        for i in 0..OUTBOX_FRAMES + 20 {
            c.stage(&[line("a", &i.to_string())]).unwrap();
        }
        assert!(c.is_ours(seq, &snap["mark"]), "the last one acked");
        let kept = || -> i64 {
            let n = "SELECT count(*) FROM sync_marks";
            c.db.query_row(n, [], |r| r.get(0)).unwrap()
        };
        assert!(kept() <= OUTBOX_FRAMES + 1, "{}", kept());
        c.on_ack(c.meta("next_seq", 1) - 1).unwrap();
        assert_eq!(kept(), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_folder_that_went_back_to_an_older_copy_sends_everything() {
        let d = dir("rollback");
        let c = Client::open(&d, "vm").unwrap();
        c.stage(&[line("a", "active")]).unwrap();
        c.on_ack(1).unwrap();
        let (db, old) = (d.join(crate::paths::SYNC_DB), d.join("old.db"));
        c.db.execute("VACUUM INTO ?1", [old.to_str().unwrap()])
            .unwrap();
        let last = |c: &Client| -> Value {
            let f = "SELECT frame FROM sync_outbox ORDER BY seq DESC LIMIT 1";
            let f: String = c.db.query_row(f, [], |r| r.get(0)).unwrap();
            serde_json::from_str(&f).unwrap()
        };
        c.stage(&[line("b", "active")]).unwrap();
        let applied = last(&c);
        c.on_ack(2).unwrap();
        drop(c);
        let ack = |mark: &Value| {
            let f = Fake::default();
            let ack = json!({ "kind": "ack", "seq": 2, "resync": false, "mark": mark });
            f.incoming.borrow_mut().push_back(ack);
            f
        };
        let mut c = Client::open(&d, "vm").unwrap();
        let f = ack(&applied["mark"]);
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        assert_eq!(snapshots(&f), 0, "the same folder");
        drop(c);
        let _ = std::fs::remove_file(d.join("sync.db-wal"));
        std::fs::rename(&old, &db).unwrap();
        let mut c = Client::open(&d, "vm").unwrap();
        for id in ["c", "d", "e"] {
            c.stage(&[line(id, "active")]).unwrap();
        }
        let f = ack(&Value::Null);
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        assert_eq!(snapshots(&f), 0, "an api without marks");
        c.on_ack(1).unwrap();
        c.stage(&[line("f", "active")]).unwrap();
        let f = ack(&applied["mark"]);
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        assert_eq!(snapshots(&f), 1);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn hello_and_heartbeat_carry_who_may_send_commands() {
        let d = dir("policy");
        let mut c = Client::open(&d, "vm").unwrap();
        c.set_policy("alice", &["hub".to_string()]);
        let f = Fake::default();
        f.incoming
            .borrow_mut()
            .push_back(json!({ "kind": "ack", "seq": 0, "resync": false, "notice": "hi" }));
        c.connect(Box::new(f.clone()), "t", 0).unwrap();
        for v in [f.sent.borrow()[0].clone(), c.heartbeat(&[])] {
            assert_eq!(v["owner"], "alice");
            assert_eq!(v["trustedRequesters"], json!(["hub"]));
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn stations_keep_the_lines_of_the_owner_the_api_names() {
        let d = dir("stations");
        mkdir_private(&d).unwrap();
        std::fs::write(d.join("config.json"), r#"{"owner":"me@example.com"}"#).unwrap();
        let kept = |frame: Value| -> usize {
            write_stations(&d, "vm", &frame).unwrap();
            let v: Value =
                serde_json::from_slice(&std::fs::read(d.join("stations/o.json")).unwrap()).unwrap();
            v["lines"].as_array().unwrap().len()
        };
        let stations = json!([{ "stationId": "o", "lines": [
            { "id": "1", "owner": "alice" }, { "id": "2", "owner": "alice" },
            { "id": "3", "owner": "me@example.com" }, { "id": "4" },
        ] }]);
        assert_eq!(kept(json!({ "stations": stations })), 1);
        assert_eq!(kept(json!({ "owner": "alice", "stations": stations })), 2);
        assert_eq!(kept(json!({ "owner": null, "stations": stations })), 0);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn plain_urls_are_accepted_only_for_this_machine_or_with_the_flag() {
        for ok in [
            "http://localhost:8080",
            "ws://LOCALHOST/x",
            "http://127.0.0.1:1",
            "http://127.0.1.1",
            "http://[::1]:8080/p",
            "http://[::1]",
        ] {
            assert!(check_plain(ok, false).is_ok(), "{ok}");
        }
        for far in [
            "http://api.example.com:8080",
            "http://10.0.0.1",
            "http://0.0.0.0:80",
            "http://localhost.example.com",
            "http://127.0.0.1.example.com",
            "http://127.0.0.1@example.com",
            "http://127.0.0.1:80@example.com:80",
            "http://[fd00::1]:80",
            "http://",
        ] {
            assert!(check_plain(far, false).is_err(), "{far}");
            assert!(check_plain(far, true).is_ok(), "{far}");
        }
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(api_arg(&args(&["--api", "u"])), Some(("u", false)));
        assert_eq!(
            api_arg(&args(&["--insecure", "--api", "u"])),
            Some(("u", true))
        );
        assert_eq!(api_arg(&args(&["--insecure"])), None);
        assert_eq!(api_arg(&args(&["--api", "u", "x"])), None);
    }
}
