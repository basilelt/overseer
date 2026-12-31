use overseer_api::serve::{serve, Limits, MAX_BODY_BYTES};
use overseer_api::util::{sha256, sign};
use overseer_api::App;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

const ADMIN: &str = "test-admin-token";
const T0: i64 = 1_793_000_000_000;

struct Srv {
    app: Arc<App>,
    addr: String,
    clock: Arc<AtomicI64>,
    dir: PathBuf,
    _rt: tokio::runtime::Runtime,
}

impl Drop for Srv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Station(WebSocket<TcpStream>);

impl Station {
    fn send(&mut self, v: Value) {
        self.0.send(Message::text(v.to_string())).unwrap();
    }

    fn recv(&mut self) -> Value {
        loop {
            match self.0.read().expect("frame from api") {
                Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
                Message::Close(_) => panic!("closed"),
                _ => {}
            }
        }
    }

    fn hello(&mut self, station: &str, last: i64) -> Value {
        self.send(json!({ "kind": "hello", "stationId": station, "daemonVersion": "test", "lastAckedSeq": last }));
        self.recv()
    }

    fn hello_with(&mut self, station: &str, policy: Value) -> Value {
        let mut h = json!({ "kind": "hello", "stationId": station, "daemonVersion": "test", "lastAckedSeq": 0 });
        h.as_object_mut()
            .unwrap()
            .extend(policy.as_object().unwrap().clone());
        self.send(h);
        self.recv()
    }

    fn snapshot(&mut self, seq: i64, lines: Value) -> Value {
        self.send(json!({ "kind": "snapshot", "seq": seq, "lines": lines }));
        self.recv()
    }

    fn others(&mut self) -> Value {
        self.send(json!({ "kind": "heartbeat" }));
        self.recv()
    }

    fn closed(&mut self) -> bool {
        loop {
            match self.0.read() {
                Ok(Message::Close(_)) => return true,
                Err(tungstenite::Error::Io(e)) => {
                    return e.kind() == std::io::ErrorKind::ConnectionReset
                }
                Err(_) => return true,
                Ok(_) => {}
            }
        }
    }
}

fn line(id: &str, station: &str, owner: &str, state: &str, ticket: Option<&str>) -> Value {
    let mut l = json!({
        "id": id, "owner": owner, "stationId": station, "agent": "claude",
        "agentSessionId": format!("sess-{id}"), "repo": "github.com/acme/webshop",
        "branch": "main", "worktreePath": "/w", "origin": "dev", "state": state,
        "lastActivityAt": "2026-10-28T10:00:00Z",
    });
    if let Some(t) = ticket {
        l["ticketKey"] = json!(t);
    }
    l
}

fn ids(v: &Value) -> Vec<String> {
    let mut out: Vec<String> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["line"]["id"].as_str().unwrap().to_string())
        .collect();
    out.sort();
    out
}

impl Srv {
    fn start() -> Srv {
        Srv::limited(Limits::default())
    }

    fn limited(limits: Limits) -> Srv {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sb-api-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let clock = Arc::new(AtomicI64::new(T0));
        let c = clock.clone();
        let app = App::open(
            &dir.join("api.db"),
            Some(ADMIN),
            Arc::new(move || c.load(Ordering::SeqCst)),
        )
        .unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let a = app.clone();
        rt.spawn(async move {
            a.start(None);
            serve(listener, a, limits).await;
        });
        Srv {
            app,
            addr,
            clock,
            dir,
            _rt: rt,
        }
    }

    fn advance(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }

    fn raw(&self, method: &str, path: &str, headers: &str, body: &str) -> TcpStream {
        let mut s = TcpStream::connect(&self.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: test\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        s
    }

    fn http(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (u16, Value) {
        let auth = token
            .map(|t| format!("Authorization: Bearer {t}\r\n"))
            .unwrap_or_default();
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut s = self.raw(method, path, &auth, &body);
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let status = out[9..12].parse().unwrap();
        let rest = out.split_once("\r\n\r\n").map(|x| x.1).unwrap_or("");
        (status, serde_json::from_str(rest).unwrap_or(Value::Null))
    }

    fn enrol(&self, station: &str, kind: &str) -> String {
        self.enrol_for(station, kind, "alice")
    }

    fn enrol_for(&self, station: &str, kind: &str, owner: &str) -> String {
        let (st, v) = self.http(
            "POST",
            "/v1/stations",
            Some(ADMIN),
            Some(json!({ "stationId": station, "kind": kind, "owner": owner })),
        );
        assert_eq!(st, 201, "{v}");
        v["token"].as_str().unwrap().to_string()
    }

    fn user(&self, name: &str) -> String {
        let (st, v) = self.http(
            "POST",
            "/v1/users",
            Some(ADMIN),
            Some(json!({ "name": name })),
        );
        assert_eq!(st, 201, "{v}");
        v["token"].as_str().unwrap().to_string()
    }

    fn station(&self, id: &str, token: &str) -> Result<Station, tungstenite::Error> {
        let s = TcpStream::connect(&self.addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut req = format!("ws://{}/v1/stations/{id}/sync", self.addr)
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("authorization", format!("Bearer {token}").parse().unwrap());
        match tungstenite::client(req, s) {
            Ok((ws, _)) => Ok(Station(ws)),
            Err(tungstenite::HandshakeError::Failure(e)) => Err(e),
            Err(_) => panic!("handshake interrupted"),
        }
    }

    fn db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.dir.join("api.db")).unwrap()
    }

    fn count(&self, sql: &str) -> i64 {
        self.db().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn stored_bytes(&self) -> Vec<u8> {
        ["api.db", "api.db-wal"]
            .iter()
            .flat_map(|f| std::fs::read(self.dir.join(f)).unwrap_or_default())
            .collect()
    }

    fn sse(&self, token: &str, query: &str, last: Option<i64>) -> Sse {
        let mut h = format!("Authorization: Bearer {token}\r\nAccept: text/event-stream\r\n");
        if let Some(l) = last {
            h.push_str(&format!("Last-Event-ID: {l}\r\n"));
        }
        let s = self.raw("GET", &format!("/v1/events{query}"), &h, "");
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        Sse(s, String::new())
    }
}

fn contains(hay: &[u8], needle: &str) -> bool {
    hay.windows(needle.len()).any(|w| w == needle.as_bytes())
}

struct Sse(TcpStream, String);

impl Sse {
    fn ended(&mut self) -> bool {
        let mut buf = [0u8; 4096];
        loop {
            match self.0.read(&mut buf) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    }

    fn next(&mut self) -> Option<(i64, String, Value)> {
        loop {
            while let Some(i) = self.1.find("\n\n") {
                let block: String = self.1.drain(..i + 2).collect();
                let field = |k: &str| {
                    block
                        .lines()
                        .find_map(|l| l.strip_prefix(k))
                        .map(|v| v.trim().to_string())
                };
                if let (Some(id), Some(ev), Some(data)) =
                    (field("id:"), field("event:"), field("data:"))
                {
                    return Some((
                        id.parse().unwrap(),
                        ev,
                        serde_json::from_str(&data).unwrap(),
                    ));
                }
            }
            let mut buf = [0u8; 4096];
            match self.0.read(&mut buf) {
                Ok(0) | Err(_) => return None,
                Ok(n) => self
                    .1
                    .push_str(&String::from_utf8_lossy(&buf[..n]).replace("\r\n", "\n")),
            }
        }
    }
}

fn wait_for(mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("condition not met in time");
}

#[test]
fn two_stations_lines_appear_in_one_read_and_tokens_are_hashed() {
    let srv = Srv::start();
    let ta = srv.enrol("mac-bob", "mac");
    let tb = srv.enrol("vm-node2-dev1", "vm");
    let u = srv.user("bob");
    let again = json!({ "stationId": "mac-bob", "kind": "mac" });
    assert_eq!(
        srv.http("POST", "/v1/stations", Some(ADMIN), Some(again.clone()))
            .0,
        409
    );
    assert_eq!(
        srv.http("POST", "/v1/stations", Some(&u), Some(again)).0,
        403
    );
    assert_eq!(srv.http("GET", "/v1/lines", None, None).0, 401);
    assert!(srv.station("mac-bob", &tb).is_err());

    let mut a = srv.station("mac-bob", &ta).unwrap();
    assert_eq!(
        a.hello("mac-bob", 0),
        json!({ "kind": "ack", "seq": 0, "resync": true, "resultAcks": true })
    );
    a.send(json!({ "kind": "snapshot", "seq": 1, "lines": [
        line("mac-bob-1", "mac-bob", "alice", "active", Some("AS-1")),
        line("mac-bob-2", "mac-bob", "bob", "idle", None),
    ]}));
    assert_eq!(a.recv()["seq"], 1);
    let mut b = srv.station("vm-node2-dev1", &tb).unwrap();
    b.hello("vm-node2-dev1", 0);
    b.send(json!({ "kind": "snapshot", "seq": 1, "lines": [
        line("vm-node2-dev1-1", "vm-node2-dev1", "alice", "held", Some("AS-1")),
    ]}));
    assert_eq!(b.recv()["seq"], 1);
    b.send(json!({ "kind": "delta", "seq": 2, "upsert": [line("mac-bob-9", "mac-bob", "alice", "active", None)] }));
    assert_eq!(b.recv()["seq"], 2);

    let (st, v) = srv.http("GET", "/v1/lines?owner=alice", Some(&u), None);
    assert_eq!(st, 200);
    assert_eq!(ids(&v), ["mac-bob-1", "mac-bob-2", "vm-node2-dev1-1"]);
    assert!(v
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l["stationOnline"] == true));
    assert_eq!(
        ids(&srv
            .http("GET", "/v1/lines?ticketKey=AS-1", Some(&u), None)
            .1)
        .len(),
        2
    );
    assert_eq!(
        ids(&srv
            .http("GET", "/v1/lines?stationId=vm-node2-dev1", Some(&u), None)
            .1),
        ["vm-node2-dev1-1"]
    );
    let (st, one) = srv.http("GET", "/v1/lines/mac-bob-2", Some(&u), None);
    assert_eq!((st, one["line"]["owner"].as_str()), (200, Some("alice")));
    assert_eq!(srv.http("GET", "/v1/lines/nope", Some(&u), None).0, 404);

    let stored = srv.stored_bytes();
    for t in [&ta, &tb, &u] {
        assert!(!contains(&stored, t), "token stored in clear");
    }
    assert!(contains(&stored, &sha256(&ta)));
}

#[test]
fn station_offline_ten_minutes_resyncs_without_duplicates() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let u = srv.user("alice");
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    s.send(json!({ "kind": "snapshot", "seq": 1, "lines": [
        line("vm-1", "vm", "alice", "active", None),
        line("vm-2", "vm", "alice", "active", None),
    ]}));
    assert_eq!(s.recv()["seq"], 1);
    s.send(
        json!({ "kind": "delta", "seq": 2, "upsert": [line("vm-1", "vm", "alice", "idle", None)] }),
    );
    assert_eq!(s.recv()["seq"], 2);
    s.send(json!({ "kind": "heartbeat", "activeCount": 1, "memUsedBytes": 5, "memTotalBytes": 9 }));
    let st = s.recv();
    assert_eq!(
        (st["kind"].as_str(), st["stations"].as_array().map(Vec::len)),
        (Some("stations"), Some(0))
    );
    s.send(json!({ "kind": "delta", "seq": 2, "upsert": [] }));
    assert_eq!(s.recv()["seq"], 2);
    drop(s);

    srv.advance(10 * 60_000);
    srv.app.sweep();
    let (_, stations) = srv.http("GET", "/v1/stations", Some(&u), None);
    assert_eq!(stations[0]["online"], false);
    assert_eq!(stations[0]["activeCount"], 1);
    let (_, v) = srv.http("GET", "/v1/lines", Some(&u), None);
    assert!(v
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l["stationOnline"] == false));
    assert_eq!(
        srv.count("SELECT count(*) FROM events WHERE type = 'station.offline'"),
        1
    );

    let mut s = srv.station("vm", &t).unwrap();
    assert_eq!(
        s.hello("vm", 1),
        json!({ "kind": "ack", "seq": 2, "resync": false, "resultAcks": true })
    );
    let replay = [
        json!({ "kind": "delta", "seq": 2, "upsert": [line("vm-1", "vm", "alice", "idle", None)] }),
        json!({ "kind": "delta", "seq": 3, "upsert": [line("vm-3", "vm", "alice", "active", None)] }),
        json!({ "kind": "delta", "seq": 4, "upsert": [line("vm-1", "vm", "alice", "held", None)] }),
        json!({ "kind": "delta", "seq": 3, "upsert": [line("vm-3", "vm", "alice", "active", None)] }),
    ];
    let acks: Vec<Value> = replay
        .into_iter()
        .map(|f| {
            s.send(f);
            s.recv()["seq"].clone()
        })
        .collect();
    assert_eq!(acks, [json!(2), json!(3), json!(4), json!(4)]);

    let (_, v) = srv.http("GET", "/v1/lines?includeHungUp=true", Some(&u), None);
    assert_eq!(ids(&v), ["vm-1", "vm-2", "vm-3"]);
    assert!(v
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l["stationOnline"] == true));
    let held = srv.http("GET", "/v1/lines/vm-1", Some(&u), None).1;
    assert_eq!(held["line"]["state"], "held");
    assert_eq!(srv.count("SELECT count(*) FROM lines"), 3);
    assert_eq!(
        srv.count("SELECT count(*) FROM events WHERE type = 'line.created'"),
        3
    );
    assert_eq!(
        srv.count("SELECT count(*) FROM events WHERE type = 'line.state_changed'"),
        2
    );
    assert_eq!(
        srv.count("SELECT count(*) FROM events WHERE type = 'station.online'"),
        2
    );

    s.send(json!({ "kind": "delta", "seq": 6, "upsert": [] }));
    assert_eq!(s.recv(), json!({ "kind": "ack", "seq": 4, "resync": true }));
    s.send(json!({ "kind": "snapshot", "seq": 7, "lines": [line("vm-1", "vm", "alice", "held", None)] }));
    assert_eq!(s.recv()["seq"], 7);
    assert_eq!(srv.count("SELECT count(*) FROM lines"), 3);
    assert_eq!(
        srv.count("SELECT count(*) FROM events WHERE type = 'line.created'"),
        3
    );
}

#[test]
fn relayed_hold_is_audited_and_content_is_not_stored() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let u = srv.user("alice");
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    s.send(json!({ "kind": "snapshot", "seq": 1, "lines": [line("vm-1", "vm", "alice", "idle", None)] }));
    s.recv();

    let post = |body: Value| srv.http("POST", "/v1/lines/vm-1/commands", Some(&u), Some(body));
    let (st, cmd) = post(json!({ "id": "cmd-1", "kind": "hold" }));
    assert_eq!(st, 202, "{cmd}");
    assert_eq!(
        (cmd["status"].as_str(), cmd["requestedBy"].as_str()),
        (Some("pending"), Some("alice"))
    );
    let frame = s.recv();
    assert_eq!(
        (frame["kind"].as_str(), frame["command"]["id"].as_str()),
        (Some("command"), Some("cmd-1"))
    );
    s.send(
        json!({ "kind": "command_result", "command": { "id": "cmd-1", "status": "delivered" } }),
    );
    s.send(json!({ "kind": "command_result", "command": { "id": "cmd-1", "status": "refused", "reason": "agent is mid-turn" } }));
    s.send(
        json!({ "kind": "command_result", "command": { "id": "cmd-1", "status": "succeeded" } }),
    );
    let audit = || srv.http("GET", "/v1/lines/vm-1/commands", Some(&u), None).1;
    wait_for(|| audit()[0]["status"] == "refused");
    let a = audit();
    assert_eq!(a.as_array().unwrap().len(), 1);
    assert_eq!(a[0]["reason"], "agent is mid-turn");
    assert_eq!(a[0]["requestedBy"], "alice");
    assert!(a[0]["completedAt"].is_string());

    assert_eq!(
        post(json!({ "id": "cmd-1", "kind": "hold" })).1["status"],
        "refused"
    );
    assert_eq!(audit().as_array().unwrap().len(), 1);
    assert_eq!(
        srv.count("SELECT count(*) FROM events WHERE type = 'command.requested'"),
        1
    );
    assert_eq!(
        srv.count("SELECT count(*) FROM events WHERE type = 'command.completed'"),
        1
    );
    assert_eq!(post(json!({ "id": "x", "kind": "explode" })).0, 400);
    assert_eq!(post(json!({ "id": "y", "kind": "link" })).0, 400);
    assert_eq!(
        srv.http(
            "POST",
            "/v1/lines/nope/commands",
            Some(&u),
            Some(json!({ "id": "z", "kind": "hold" }))
        )
        .0,
        404
    );

    let secret = "PLEASE-FIX-THE-LOGIN-BUG-7731";
    let (st, c) = post(json!({ "id": "cmd-2", "kind": "relaunch", "args": { "message": secret } }));
    assert_eq!(st, 202);
    assert!(c.get("args").is_none());
    assert_eq!(s.recv()["command"]["args"]["message"], secret);
    assert!(!contains(&srv.stored_bytes(), secret));

    drop(s);
    srv.advance(60_000);
    srv.app.sweep();
    assert_eq!(post(json!({ "id": "cmd-3", "kind": "close" })).0, 409);
    assert_eq!(audit().as_array().unwrap().len(), 2);
}

#[test]
fn revoked_tokens_are_refused_and_live_socket_closed() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let u = srv.user("bob");
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    assert_eq!(
        srv.http("DELETE", "/v1/stations/vm/token", Some(&u), None)
            .0,
        403
    );
    assert_eq!(
        srv.http("DELETE", "/v1/stations/vm/token", Some(ADMIN), None)
            .0,
        204
    );
    let closed = loop {
        match s.0.read() {
            Ok(Message::Close(_)) | Err(_) => break true,
            Ok(_) => {}
        }
    };
    assert!(closed);
    match srv.station("vm", &t) {
        Err(tungstenite::Error::Http(r)) => assert_eq!(r.status(), 401),
        _ => panic!("revoked token accepted"),
    }
    let (_, st) = srv.http("GET", "/v1/stations", Some(&u), None);
    assert_eq!(st[0]["revoked"], true);
    let t2 = srv.enrol("vm", "vm");
    assert!(srv.station("vm", &t2).is_ok());
    assert!(srv.station("vm", &t).is_err());

    assert_eq!(
        srv.http("DELETE", "/v1/users/bob/token", Some(ADMIN), None)
            .0,
        204
    );
    assert_eq!(srv.http("GET", "/v1/lines", Some(&u), None).0, 401);
}

#[test]
fn sse_replays_from_last_event_id_then_streams_live() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let u = srv.user("bob");
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    s.send(json!({ "kind": "snapshot", "seq": 1, "lines": [
        line("vm-1", "vm", "alice", "active", None),
        line("vm-2", "vm", "alice", "active", None),
    ]}));
    s.recv();

    let mut all = srv.sse(&u, "", Some(0));
    let got: Vec<(i64, String)> = (0..3)
        .map(|_| all.next().map(|e| (e.0, e.1)).unwrap())
        .collect();
    assert_eq!(
        got,
        [
            (1, "station.online".into()),
            (2, "line.created".into()),
            (3, "line.created".into())
        ]
    );

    let mut tail = srv.sse(&u, "", Some(2));
    let (id, _, ev) = tail.next().unwrap();
    assert_eq!((id, ev["data"]["line"]["id"].as_str()), (3, Some("vm-2")));
    s.send(json!({ "kind": "delta", "seq": 2, "upsert": [line("vm-1", "vm", "alice", "hung-up", None)] }));
    s.recv();
    let (id, ty, ev) = tail.next().unwrap();
    assert_eq!((id, ty.as_str()), (4, "line.state_changed"));
    assert_eq!(
        (ev["data"]["from"].as_str(), ev["data"]["to"].as_str()),
        (Some("active"), Some("hung-up"))
    );
    assert_eq!(tail.next().unwrap().1, "line.hung_up");

    let mut created = srv.sse(&u, "?types=line.created", Some(0));
    assert_eq!(created.next().unwrap().0, 2);
    assert_eq!(created.next().unwrap().0, 3);
    assert!(created.next().is_none());
    assert!(srv.http("GET", "/v1/events", None, None).0 == 401);
}

#[test]
fn revoking_a_user_ends_their_open_event_streams_and_no_others() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let (bob, carol) = (srv.user("bob"), srv.user("carol"));
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    let mut b = srv.sse(&bob, "", Some(0));
    let mut c = srv.sse(&carol, "", Some(0));
    let mut a = srv.sse(ADMIN, "", Some(0));
    for live in [&mut b, &mut c, &mut a] {
        assert_eq!(live.next().unwrap().1, "station.online");
    }
    assert_eq!(
        srv.http("DELETE", "/v1/users/bob/token", Some(ADMIN), None)
            .0,
        204
    );
    assert!(b.ended(), "the revoked user's stream stayed open");
    s.send(json!({ "kind": "snapshot", "seq": 1, "lines": [
        line("vm-1", "vm", "alice", "active", None),
    ]}));
    s.recv();
    for live in [&mut c, &mut a] {
        assert_eq!(live.next().unwrap().1, "line.created");
    }
    let bob = srv.user("bob");
    let mut b = srv.sse(&bob, "", Some(1));
    assert_eq!(b.next().unwrap().1, "line.created");
}

#[test]
fn webhooks_are_hmac_signed() {
    let srv = Srv::start();
    let hook = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/hook", hook.local_addr().unwrap());
    let u = srv.user("bob");
    let body = json!({ "url": url, "types": ["line.created"] });
    assert_eq!(
        srv.http("POST", "/v1/webhooks", Some(&u), Some(body.clone()))
            .0,
        403
    );
    let https = json!({ "url": "https://x/y", "types": ["line.created"] });
    assert_eq!(
        srv.http("POST", "/v1/webhooks", Some(ADMIN), Some(https)).0,
        400
    );
    let (st, w) = srv.http("POST", "/v1/webhooks", Some(ADMIN), Some(body));
    assert_eq!(st, 201);
    let secret = w["secret"].as_str().unwrap().to_string();

    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut c, _) = hook.accept().unwrap();
        let mut req = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = c.read(&mut buf).unwrap();
            req.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&req).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                if body.len() >= len {
                    c.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap();
                    tx.send((head.to_string(), body.to_string())).unwrap();
                    return;
                }
            }
        }
    });

    let t = srv.enrol("vm", "vm");
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    s.send(json!({ "kind": "snapshot", "seq": 1, "lines": [line("vm-1", "vm", "alice", "active", None)] }));
    s.recv();

    let (head, body) = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let header = |k: &str| {
        head.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}: ")))
            .unwrap()
            .to_string()
    };
    assert_eq!(header("X-Overseer-Event"), "line.created");
    let sig = header("X-Overseer-Signature");
    let ts: i64 = sig[2..sig.find(',').unwrap()].parse().unwrap();
    assert_eq!(ts, T0 / 1000);
    assert_eq!(sig, sign(&secret, ts, &body));
    assert_ne!(sig, sign("wrong", ts, &body));
    let ev: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(ev["data"]["line"]["id"], "vm-1");
    assert_eq!(ev["id"], header("X-Overseer-Delivery"));
}

#[test]
fn post_lines_starts_on_a_runner_without_storing_the_prompt() {
    let srv = Srv::start();
    srv.app.act_for_others(vec!["feedback-hub".into()]);
    let u = srv.user("feedback-hub");
    let prompt = "USER-FEEDBACK-CONTENT-4242";
    let body = json!({
        "owner": "feedback-bot", "repo": "github.com/acme/webshop", "branch": "feedback/AS-9",
        "agent": "claude", "origin": "feedback", "ticketKey": "AS-9", "prompt": prompt,
        "idempotencyKey": "fb-1",
    });
    assert_eq!(
        srv.http("POST", "/v1/lines", Some(&u), Some(body.clone()))
            .0,
        503
    );

    let t = srv.enrol("runner-3", "runner");
    let mut s = srv.station("runner-3", &t).unwrap();
    s.hello_with(
        "runner-3",
        json!({ "owner": "alice", "trustedRequesters": ["feedback-hub"] }),
    );
    s.send(json!({ "kind": "snapshot", "seq": 1, "lines": [] }));
    s.recv();

    let (addr, b, tok) = (srv.addr.clone(), body.clone(), u.clone());
    let req = std::thread::spawn(move || {
        let mut c = TcpStream::connect(addr).unwrap();
        let b = b.to_string();
        write!(
            c,
            "POST /v1/lines HTTP/1.1\r\nHost: t\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
            b.len()
        )
        .unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        let v: Value = serde_json::from_str(out.split_once("\r\n\r\n").unwrap().1).unwrap();
        (out[9..12].to_string(), v)
    });
    let frame = s.recv();
    let cmd = &frame["command"];
    assert_eq!(
        (cmd["kind"].as_str(), cmd["id"].as_str()),
        (Some("start"), Some("fb-1"))
    );
    assert_eq!(cmd["args"]["prompt"], prompt);
    let line_id = cmd["lineId"].as_str().unwrap().to_string();
    assert!(line_id.starts_with("runner-3-"));
    s.send(json!({ "kind": "command_result", "command": { "id": "fb-1", "status": "delivered" } }));
    let (st, line) = req.join().unwrap();
    assert_eq!(st, "202");
    assert_eq!(line["id"], line_id.as_str());
    assert_eq!(
        (line["origin"].as_str(), line["ticketKey"].as_str()),
        (Some("feedback"), Some("AS-9"))
    );

    let (st, again) = srv.http("POST", "/v1/lines", Some(&u), Some(body));
    assert_eq!((st, again["id"].as_str()), (202, Some(line_id.as_str())));
    assert_eq!(
        ids(&srv
            .http("GET", "/v1/lines?owner=feedback-bot", Some(&u), None)
            .1)
        .len(),
        1
    );
    let audit = srv
        .http(
            "GET",
            &format!("/v1/lines/{line_id}/commands"),
            Some(&u),
            None,
        )
        .1;
    assert_eq!(audit[0]["args"]["ticketKey"], "AS-9");
    assert!(audit[0]["args"].get("prompt").is_none());
    assert!(!contains(&srv.stored_bytes(), prompt));
}

#[test]
fn failed_delta_rolls_back_and_asks_for_a_resync() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    s.send(json!({ "kind": "snapshot", "seq": 1, "lines": [line("vm-1", "vm", "alice", "idle", None)] }));
    assert_eq!(s.recv()["seq"], 1);
    srv.db()
        .execute_batch(
            "CREATE TRIGGER block_delete BEFORE DELETE ON lines BEGIN SELECT RAISE(ABORT, 'blocked'); END",
        )
        .unwrap();
    s.send(json!({ "kind": "delta", "seq": 2, "upsert": [], "remove": ["vm-1"] }));
    assert_eq!(s.recv(), json!({ "kind": "ack", "seq": 1, "resync": true }));
    assert_eq!(
        srv.count("SELECT last_seq FROM stations WHERE id = 'vm'"),
        1
    );
    assert_eq!(srv.count("SELECT count(*) FROM lines WHERE id = 'vm-1'"), 1);
    srv.db().execute_batch("DROP TRIGGER block_delete").unwrap();
    s.send(json!({ "kind": "delta", "seq": 2, "upsert": [], "remove": ["vm-1"] }));
    assert_eq!(
        s.recv(),
        json!({ "kind": "ack", "seq": 2, "resync": false })
    );
    assert_eq!(srv.count("SELECT count(*) FROM lines WHERE id = 'vm-1'"), 0);
}

#[test]
fn failed_snapshot_asks_for_a_resync_then_closes_the_connection() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    srv.db()
        .execute_batch(
            "CREATE TRIGGER block_insert BEFORE INSERT ON lines BEGIN SELECT RAISE(ABORT, 'blocked'); END",
        )
        .unwrap();
    s.send(json!({ "kind": "snapshot", "seq": 1, "lines": [line("vm-1", "vm", "alice", "idle", None)] }));
    assert_eq!(s.recv(), json!({ "kind": "ack", "seq": 0, "resync": true }));
    assert!(matches!(s.0.read(), Ok(Message::Close(_)) | Err(_)));
    assert_eq!(srv.count("SELECT count(*) FROM lines"), 0);
    assert_eq!(
        srv.count("SELECT last_seq FROM stations WHERE id = 'vm'"),
        0
    );
}

fn hold(srv: &Srv, token: &str, line: &str, id: &str) -> (u16, Value) {
    srv.http(
        "POST",
        &format!("/v1/lines/{line}/commands"),
        Some(token),
        Some(json!({ "id": id, "kind": "hold" })),
    )
}

fn start_line(srv: &Srv, token: &str, owner: &str, key: &str) -> (u16, Value) {
    srv.http(
        "POST",
        "/v1/lines",
        Some(token),
        Some(json!({
            "owner": owner, "repo": "github.com/acme/webshop", "branch": "b", "agent": "claude",
            "origin": "dev", "prompt": "p", "idempotencyKey": key,
        })),
    )
}

#[test]
fn only_the_station_owner_or_a_listed_requester_may_send_commands() {
    let srv = Srv::start();
    let t = srv.enrol_for("vm", "vm", "alice@example.com");
    let (alice, bob, hub) = (srv.user("alice"), srv.user("bob"), srv.user("hub"));
    let mut s = srv.station("vm", &t).unwrap();
    s.hello_with(
        "vm",
        json!({ "owner": "alice", "trustedRequesters": ["hub"] }),
    );
    s.snapshot(1, json!([line("vm-1", "vm", "alice", "idle", None)]));

    for (i, token) in [&alice, &hub].into_iter().enumerate() {
        let (st, v) = hold(&srv, token, "vm-1", &format!("ok-{i}"));
        assert_eq!(st, 202, "{v}");
        assert_eq!(s.recv()["command"]["id"], format!("ok-{i}"));
    }
    for (token, name) in [(bob.as_str(), "bob"), (ADMIN, "admin")] {
        let (st, v) = hold(&srv, token, "vm-1", &format!("no-{name}"));
        assert_eq!(st, 403, "{v}");
        let e = v["error"].as_str().unwrap();
        for part in [
            "whose owner is \"alice\"",
            "config.json on vm",
            &format!("\"owner\": \"{name}\""),
            &format!("add \"{name}\" to \"trustedRequesters\""),
        ] {
            assert!(e.contains(part), "{part}: {e}");
        }
    }
    assert_eq!(srv.count("SELECT count(*) FROM commands"), 2);

    s.send(json!({ "kind": "heartbeat", "owner": "alice", "trustedRequesters": ["bob"] }));
    assert_eq!(s.recv()["kind"], "stations");
    assert_eq!(hold(&srv, &bob, "vm-1", "ok-bob").0, 202);
    assert_eq!(hold(&srv, &hub, "vm-1", "no-hub").0, 403);
}

#[test]
fn a_station_that_does_not_send_its_list_takes_commands_from_its_enrolled_owner() {
    let srv = Srv::start();
    let t = srv.enrol_for("vm", "vm", "alice");
    let none = srv.enrol_for("old", "vm", "");
    let (alice, bob) = (srv.user("alice"), srv.user("bob"));
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    s.snapshot(1, json!([line("vm-1", "vm", "alice", "idle", None)]));
    assert_eq!(hold(&srv, &alice, "vm-1", "a").0, 202);
    let (st, v) = hold(&srv, &bob, "vm-1", "b");
    assert_eq!(st, 403);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("update overseer on vm"),
        "{v}"
    );

    let mut o = srv.station("old", &none).unwrap();
    let ack = o.hello("old", 0);
    assert_eq!(
        (ack["seq"].as_i64(), ack["resync"].as_bool()),
        (Some(0), Some(true))
    );
    assert!(
        ack["notice"]
            .as_str()
            .unwrap()
            .contains("PATCH /v1/stations/old"),
        "{ack}"
    );
    o.snapshot(1, json!([line("old-1", "old", "bob", "idle", None)]));
    let (st, v) = hold(&srv, &bob, "old-1", "c");
    assert_eq!(st, 403);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("no owner on this api"),
        "{v}"
    );

    let set = |token: &str, station: &str, owner: &str| {
        srv.http(
            "PATCH",
            &format!("/v1/stations/{station}"),
            Some(token),
            Some(json!({ "owner": owner })),
        )
        .0
    };
    assert_eq!(set(&bob, "old", "bob"), 403);
    assert_eq!(set(ADMIN, "nope", "bob"), 404);
    assert_eq!(set(ADMIN, "old", ""), 400);
    assert_eq!(set(ADMIN, "old", "unknown"), 400);
    assert_eq!(set(ADMIN, "old", "bob"), 200);
    assert_eq!(hold(&srv, &bob, "old-1", "d").0, 202);
}

#[test]
fn a_line_is_started_under_the_requesters_name_unless_the_api_lists_it() {
    let srv = Srv::start();
    srv.app.act_for_others(vec!["hub".into()]);
    let t = srv.enrol_for("run", "runner", "alice");
    let (alice, bob, hub) = (srv.user("alice"), srv.user("bob"), srv.user("hub"));
    let mut s = srv.station("run", &t).unwrap();
    s.hello_with(
        "run",
        json!({ "owner": "alice", "trustedRequesters": ["hub"] }),
    );
    s.snapshot(1, json!([]));

    let (st, v) = start_line(&srv, &alice, "bob", "k1");
    assert_eq!(st, 403);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("OVERSEER_API_ACT_FOR_OTHERS"),
        "{v}"
    );
    let (st, v) = start_line(&srv, &bob, "bob", "k2");
    assert_eq!(st, 403);
    assert!(
        v["error"].as_str().unwrap().contains("trustedRequesters"),
        "{v}"
    );
    assert_eq!(srv.count("SELECT count(*) FROM lines"), 0);

    std::thread::scope(|scope| {
        for (token, owner, key) in [(&alice, "alice", "k3"), (&hub, "carol", "k4")] {
            let call = scope.spawn(|| start_line(&srv, token, owner, key));
            let cmd = s.recv();
            assert_eq!(cmd["command"]["args"]["owner"], owner);
            s.send(json!({ "kind": "command_result", "command": { "id": key, "status": "delivered" } }));
            let (st, v) = call.join().unwrap();
            assert_eq!((st, v["owner"].as_str()), (202, Some(owner)), "{v}");
            let id = v["id"].as_str().unwrap();
            s.send(json!({ "kind": "snapshot", "seq": 9, "lines": [line(id, "run", owner, "idle", None)] }));
            s.recv();
            let v = srv
                .http("GET", &format!("/v1/lines/{id}"), Some(&bob), None)
                .1;
            assert_eq!(v["line"]["owner"], owner);
        }
    });
}

#[test]
fn lines_carry_the_owner_the_station_was_enrolled_with() {
    let srv = Srv::start();
    let (a, none) = (
        srv.enrol_for("vm", "vm", "alice"),
        srv.enrol_for("old", "vm", ""),
    );
    let u = srv.user("bob");
    let mut s = srv.station("vm", &a).unwrap();
    s.hello("vm", 0);
    s.snapshot(1, json!([line("vm-1", "vm", "bob", "idle", None)]));
    let mut o = srv.station("old", &none).unwrap();
    o.hello("old", 0);
    o.snapshot(1, json!([line("old-1", "old", "alice", "idle", None)]));

    let owners = || {
        let v = srv.http("GET", "/v1/lines", Some(&u), None).1;
        let mut o: Vec<(String, String)> = v
            .as_array()
            .unwrap()
            .iter()
            .map(|l| {
                let f = |k: &str| l["line"][k].as_str().unwrap().to_string();
                (f("id"), f("owner"))
            })
            .collect();
        o.sort();
        o
    };
    let pair = |i: &str, o: &str| (i.to_string(), o.to_string());
    assert_eq!(owners(), [pair("old-1", "unknown"), pair("vm-1", "alice")]);
    let set = json!({ "owner": "bob" });
    assert_eq!(
        srv.http("PATCH", "/v1/stations/old", Some(ADMIN), Some(set))
            .0,
        200
    );
    assert_eq!(owners(), [pair("old-1", "bob"), pair("vm-1", "alice")]);
    let v = srv.http("GET", "/v1/lines?owner=bob", Some(&u), None).1;
    assert_eq!(ids(&v), ["old-1"]);
}

#[test]
fn lines_stored_by_an_older_api_get_their_owner_on_open() {
    let srv = Srv::start();
    srv.enrol_for("vm", "vm", "alice");
    let db = srv.db();
    for id in ["vm-1", "vm-2"] {
        db.execute(
            "INSERT INTO lines VALUES (?1, 'vm', 'x@example.com', NULL, 'idle', ?2, 1)",
            [
                id,
                &line(id, "vm", "x@example.com", "idle", None).to_string(),
            ],
        )
        .unwrap();
    }
    let start = json!({ "id": "c", "lineId": "vm-2", "kind": "start", "args": { "owner": "feedback-bot" } });
    db.execute(
        "INSERT INTO commands VALUES ('c', 'vm-2', 'vm', 'succeeded', 1, ?1)",
        [start.to_string()],
    )
    .unwrap();
    App::open(&srv.dir.join("api.db"), None, Arc::new(|| T0)).unwrap();
    let owner = |id: &str| {
        db.query_row(
            "SELECT owner, json_extract(body, '$.owner') FROM lines WHERE id = ?1",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap()
    };
    assert_eq!(owner("vm-1"), ("alice".into(), "alice".into()));
    assert_eq!(
        owner("vm-2"),
        ("feedback-bot".into(), "feedback-bot".into())
    );
}

#[test]
fn a_station_receives_only_the_lines_of_its_owner() {
    let srv = Srv::start();
    let mut open: Vec<(String, Station)> = vec![];
    for (id, owner) in [
        ("a1", "alice"),
        ("a2", "alice"),
        ("b1", "bob"),
        ("n1", ""),
        ("gone", "alice"),
    ] {
        let t = srv.enrol_for(id, "vm", owner);
        let mut s = srv.station(id, &t).unwrap();
        s.hello(id, 0);
        s.snapshot(
            1,
            json!([line(&format!("{id}-1"), id, "alice", "idle", None)]),
        );
        open.push((id.into(), s));
    }
    srv.http("DELETE", "/v1/stations/gone/token", Some(ADMIN), None);
    let mut got = std::collections::BTreeMap::new();
    for (id, s) in open.iter_mut().filter(|(id, _)| id != "gone") {
        let f = s.others();
        let ids: Vec<String> = f["stations"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|st| st["lines"].as_array().unwrap())
            .map(|l| l["id"].as_str().unwrap().to_string())
            .collect();
        got.insert(id.clone(), (f["owner"].clone(), ids));
    }
    assert_eq!(got["a1"], (json!("alice"), vec!["a2-1".to_string()]));
    assert_eq!(got["a2"], (json!("alice"), vec!["a1-1".to_string()]));
    assert_eq!(got["b1"], (json!("bob"), vec![]));
    assert_eq!(got["n1"], (Value::Null, vec![]));
}

#[test]
fn a_socket_opened_with_a_replaced_token_is_closed_at_its_next_frame() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let mut old = srv.station("vm", &t).unwrap();
    old.hello("vm", 0);
    srv.db()
        .execute(
            "UPDATE stations SET token_hash = ?1 WHERE id = 'vm'",
            [sha256("new-token")],
        )
        .unwrap();
    old.send(json!({ "kind": "snapshot", "seq": 1, "lines": [line("vm-1", "vm", "alice", "idle", None)] }));
    assert!(old.closed());
    assert_eq!(srv.count("SELECT count(*) FROM lines"), 0);
    let mut new = srv.station("vm", "new-token").unwrap();
    assert_eq!(new.hello("vm", 0)["kind"], "ack");
}

#[test]
fn oversized_and_surplus_lines_are_skipped_with_a_notice() {
    let srv = Srv::start();
    let (a, b) = (srv.enrol("vm", "vm"), srv.enrol("mac", "mac"));
    let mut other = srv.station("mac", &b).unwrap();
    other.hello("mac", 0);
    let mut s = srv.station("vm", &a).unwrap();
    s.hello("vm", 0);
    let mut big = line("vm-big", "vm", "alice", "idle", None);
    big["branch"] = json!("x".repeat(overseer_api::MAX_LINE_BYTES));
    let ack = s.snapshot(1, json!([big, line("vm-1", "vm", "alice", "idle", None)]));
    assert_eq!(ack["seq"], 1);
    assert!(
        ack["notice"].as_str().unwrap().contains("skipped 1 lines"),
        "{ack}"
    );
    assert_eq!(srv.count("SELECT count(*) FROM lines"), 1);

    srv.db()
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 2 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
             INSERT INTO lines SELECT 'vm-' || i, 'vm', 'alice', NULL, 'idle', '{}', 1 FROM n",
            [overseer_api::MAX_LINES],
        )
        .unwrap();
    s.send(json!({ "kind": "delta", "seq": 2, "upsert": [
        line("vm-new", "vm", "alice", "idle", None),
        line("vm-1", "vm", "alice", "held", None),
    ] }));
    let ack = s.recv();
    assert!(
        ack["notice"].as_str().unwrap().contains("skipped 1 lines"),
        "{ack}"
    );
    assert_eq!(
        srv.count("SELECT count(*) FROM lines WHERE id = 'vm-new' OR state = 'held'"),
        1
    );
    assert_eq!(other.others()["kind"], "stations");

    srv.db()
        .execute("UPDATE lines SET state = 'hung-up' WHERE id != 'vm-1'", [])
        .unwrap();
    s.send(json!({ "kind": "delta", "seq": 3, "upsert": [line("vm-new", "vm", "alice", "idle", None)] }));
    assert_eq!(
        s.recv(),
        json!({ "kind": "ack", "seq": 3, "resync": false })
    );
    assert_eq!(
        srv.count("SELECT count(*) FROM lines WHERE id IN ('vm-1', 'vm-new')"),
        2
    );
    assert!(srv.count("SELECT count(*) FROM lines") <= overseer_api::MAX_LINES);
}

#[test]
fn undelivered_commands_end_with_their_requester_their_station_or_time() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let (mut alice, bob) = (srv.user("alice"), srv.user("bob"));
    let policy = json!({ "owner": "alice", "trustedRequesters": ["bob"] });
    let mut s = srv.station("vm", &t).unwrap();
    s.hello_with("vm", policy.clone());
    s.snapshot(1, json!([line("vm-1", "vm", "alice", "idle", None)]));
    let status = |id: &str| -> (String, String) {
        srv.db()
            .query_row(
                "SELECT json_extract(body, '$.status'), COALESCE(json_extract(body, '$.reason'), '') FROM commands WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    };
    let resent = |s: &mut Station| -> Vec<String> {
        s.send(json!({ "kind": "heartbeat", "owner": "alice", "trustedRequesters": ["bob"] }));
        let mut out = vec![];
        loop {
            let v = s.recv();
            match v["kind"].as_str() {
                Some("command") => out.push(v["command"]["id"].as_str().unwrap().to_string()),
                Some("stations") => return out,
                _ => {}
            }
        }
    };

    assert_eq!(hold(&srv, &alice, "vm-1", "fresh").0, 202);
    assert_eq!(hold(&srv, &bob, "vm-1", "of-bob").0, 202);
    srv.http("DELETE", "/v1/users/bob/token", Some(ADMIN), None);
    let (st, reason) = status("of-bob");
    assert_eq!(st, "failed");
    assert!(reason.contains("requester was revoked"), "{reason}");
    drop(s);
    let mut s = srv.station("vm", &t).unwrap();
    s.hello_with("vm", policy.clone());
    assert_eq!(resent(&mut s), ["fresh"]);

    drop(s);
    srv.advance(60_000);
    let mut s = srv.station("vm", &t).unwrap();
    s.hello_with("vm", policy.clone());
    assert_eq!(resent(&mut s), Vec::<String>::new());
    let (st, reason) = status("fresh");
    assert_eq!(st, "failed");
    assert!(reason.contains("did not confirm"), "{reason}");

    assert_eq!(hold(&srv, &alice, "vm-1", "before-revoke").0, 202);
    srv.http("DELETE", "/v1/stations/vm/token", Some(ADMIN), None);
    assert_eq!(status("before-revoke").0, "failed");
    let t = srv.enrol("vm", "vm");
    let mut s = srv.station("vm", &t).unwrap();
    s.hello_with("vm", policy);
    assert_eq!(resent(&mut s), Vec::<String>::new());
    srv.http("DELETE", "/v1/users/alice/token", Some(ADMIN), None);
    alice = srv.user("alice");
    assert_eq!(hold(&srv, &alice, "vm-1", "after").0, 202);
}

#[test]
fn a_command_left_pending_by_a_restart_expires_without_a_reconnect() {
    let srv = Srv::start();
    srv.enrol("vm", "vm");
    let cmd = json!({ "id": "c", "lineId": "vm-1", "kind": "hold", "requestedBy": "alice", "status": "pending" });
    srv.db()
        .execute(
            "INSERT INTO commands VALUES ('c', 'vm-1', 'vm', 'pending', ?1, ?2)",
            (T0, cmd.to_string()),
        )
        .unwrap();
    let u = srv.user("alice");
    let status =
        || srv.http("GET", "/v1/lines/vm-1/commands", Some(&u), None).1[0]["status"].clone();
    srv.app.sweep();
    assert_eq!(status(), "pending");
    srv.advance(60_000);
    srv.app.sweep();
    assert_eq!(status(), "failed");
}

#[test]
fn what_the_station_reports_replaces_an_expiry_or_a_revocation() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let u = srv.user("alice");
    let mut s = srv.station("vm", &t).unwrap();
    s.hello("vm", 0);
    s.snapshot(1, json!([line("vm-1", "vm", "alice", "idle", None)]));
    let audit = || {
        srv.http("GET", "/v1/lines/vm-1/commands", Some(ADMIN), None)
            .1[0]
            .clone()
    };
    assert_eq!(hold(&srv, &u, "vm-1", "c").0, 202);
    srv.http("DELETE", "/v1/users/alice/token", Some(ADMIN), None);
    assert_eq!(audit()["status"], "failed");
    for status in ["delivered", "succeeded", "refused"] {
        s.send(json!({ "kind": "command_result", "command": { "id": "c", "status": status } }));
    }
    wait_for(|| audit()["status"] == "succeeded");
    s.others();
    s.others();
    let c = audit();
    assert_eq!(c["status"], "succeeded");
    assert!(c.get("reason").is_none(), "{c}");
    assert!(c["completedAt"].is_string());
}

#[test]
fn the_owner_notice_names_the_side_that_is_not_an_api_user() {
    let srv = Srv::start();
    let t = srv.enrol_for("vm", "vm", "bob@example.com");
    let notice = |owner: &str| {
        let mut s = srv.station("vm", &t).unwrap();
        s.hello_with("vm", json!({ "owner": owner }))["notice"].clone()
    };
    assert_eq!(notice("bob@example.com"), Value::Null);
    let both = notice("bob").as_str().unwrap().to_string();
    assert!(
        both.contains("in config.json, and ask the api admin"),
        "{both}"
    );
    srv.user("bob");
    let n = notice("bob").as_str().unwrap().to_string();
    assert!(
        n.contains("PATCH /v1/stations/vm {\"owner\": \"bob\"}") && !n.contains("config.json"),
        "{n}"
    );
    srv.http(
        "PATCH",
        "/v1/stations/vm",
        Some(ADMIN),
        Some(json!({ "owner": "bob" })),
    );
    let n = notice("bob@example.com").as_str().unwrap().to_string();
    assert!(n.ends_with("set \"owner\": \"bob\" in config.json"), "{n}");
}

fn first_line(s: &mut TcpStream) -> String {
    let mut out = [0u8; 12];
    s.read_exact(&mut out).unwrap();
    String::from_utf8_lossy(&out).into_owned()
}

fn unfinished_body(srv: &Srv, token: &str) -> TcpStream {
    let mut s = TcpStream::connect(&srv.addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(
        s,
        "POST /v1/stations HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: 100000\r\n\r\n{{"
    )
    .unwrap();
    s
}

#[test]
fn a_request_without_a_valid_token_is_answered_before_its_body() {
    let srv = Srv::start();
    let mut s = unfinished_body(&srv, "nope");
    assert_eq!(first_line(&mut s), "HTTP/1.1 401");
    let (st, v) = srv.http("POST", "/v1/lines", None, None);
    assert_eq!(
        (st, v["error"].as_str()),
        (401, Some("missing or invalid token"))
    );
    assert_eq!(srv.http("GET", "/healthz", None, None).0, 200);
}

#[test]
fn a_body_over_the_limit_is_refused_with_its_size() {
    let srv = Srv::start();
    let mut s = TcpStream::connect(&srv.addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(
        s,
        "POST /v1/users HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer {ADMIN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        MAX_BODY_BYTES + 1
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    assert!(out.starts_with("HTTP/1.1 413"), "{out}");
    assert!(out.contains("request body over 2 MiB"), "{out}");
    let big = "x".repeat(MAX_BODY_BYTES - 100);
    let (st, v) = srv.http("POST", "/v1/users", Some(ADMIN), Some(json!({"name": big})));
    assert_eq!(st, 400, "{v}");
}

#[test]
fn a_connection_that_does_not_finish_its_headers_is_closed() {
    let srv = Srv::limited(Limits {
        head: Duration::from_millis(300),
        ..Limits::default()
    });
    let token = srv.user("bob");
    let mut slow = TcpStream::connect(&srv.addr).unwrap();
    slow.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(slow, "GET /v1/lines HTTP/1.1\r\nHost: t").unwrap();
    let mut out = vec![];
    slow.read_to_end(&mut out).unwrap();
    let mut events = srv.sse(&token, "", None);
    std::thread::sleep(Duration::from_millis(600));
    let station = srv.enrol("vm-1", "vm");
    srv.station("vm-1", &station).unwrap().hello("vm-1", 0);
    assert_eq!(events.next().unwrap().1, "station.online");
}

#[test]
fn a_kept_alive_connection_with_a_token_may_stay_idle_between_requests() {
    let srv = Srv::limited(Limits {
        head: Duration::from_millis(200),
        ..Limits::default()
    });
    let token = srv.user("bob");
    let mut s = TcpStream::connect(&srv.addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    for _ in 0..2 {
        write!(
            s,
            "GET /v1/lines HTTP/1.1\r\nHost: t\r\nAuthorization: Bearer {token}\r\n\r\n"
        )
        .unwrap();
        let mut out = vec![];
        while !out.ends_with(b"[]") {
            let mut b = [0u8; 256];
            let n = s.read(&mut b).unwrap();
            assert!(n > 0, "closed after {:?}", String::from_utf8_lossy(&out));
            out.extend(&b[..n]);
        }
        assert!(out.starts_with(b"HTTP/1.1 200"));
        std::thread::sleep(Duration::from_millis(600));
    }
}

#[test]
fn surplus_connections_without_a_token_make_room_for_clients_with_one() {
    let srv = Srv::limited(Limits {
        waiting: 4,
        grace: Duration::from_millis(50),
        ..Limits::default()
    });
    let user = srv.user("bob");
    let token = srv.enrol("vm-1", "vm");
    let mut events = srv.sse(&user, "", None);
    let mut station = srv.station("vm-1", &token).unwrap();
    station.hello("vm-1", 0);
    let mut idle: Vec<TcpStream> = (0..12)
        .map(|_| TcpStream::connect(&srv.addr).unwrap())
        .collect();
    assert_eq!(srv.http("GET", "/v1/lines", Some(&user), None).0, 200);
    for s in &mut idle[..8] {
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(s.read(&mut [0u8; 1]).unwrap(), 0);
    }
    assert_eq!(station.others()["kind"], "stations");
    assert_eq!(events.next().unwrap().1, "station.online");
}

#[test]
fn a_burst_of_clients_above_the_waiting_limit_is_served() {
    let srv = Srv::limited(Limits {
        waiting: 4,
        ..Limits::default()
    });
    let user = srv.user("bob");
    std::thread::scope(|s| {
        for _ in 0..40 {
            s.spawn(|| assert_eq!(srv.http("GET", "/v1/lines", Some(&user), None).0, 200));
        }
    });
}

#[test]
fn an_admin_lists_users_and_webhooks_without_their_secrets() {
    let srv = Srv::start();
    let bob = srv.user("bob");
    srv.user("eve");
    let (st, hook) = srv.http(
        "POST",
        "/v1/webhooks",
        Some(ADMIN),
        Some(json!({ "url": "http://hub.test/in", "types": ["line.created"] })),
    );
    assert_eq!(st, 201);
    let gone = srv.http("DELETE", "/v1/users/eve/token", Some(ADMIN), None);
    assert_eq!(gone.0, 204);
    let at = "2026-10-26T07:33:20Z";
    let users = srv.http("GET", "/v1/users", Some(ADMIN), None);
    let hooks = srv.http("GET", "/v1/webhooks", Some(ADMIN), None);
    assert_eq!(
        users,
        (
            200,
            json!([
                { "name": "bob", "createdAt": at, "revoked": false },
                { "name": "eve", "createdAt": at, "revoked": true, "revokedAt": at },
            ])
        )
    );
    assert_eq!(
        hooks,
        (
            200,
            json!([{ "id": hook["id"], "url": "http://hub.test/in", "types": ["line.created"], "createdAt": at }])
        )
    );
    for path in ["/v1/users", "/v1/webhooks"] {
        assert_eq!(srv.http("GET", path, Some(&bob), None).0, 403, "{path}");
        assert_eq!(srv.http("GET", path, None, None).0, 401, "{path}");
    }
    srv.advance(60_000);
    srv.user("eve");
    let (_, users) = srv.http("GET", "/v1/users", Some(ADMIN), None);
    assert_eq!(
        users[1],
        json!({ "name": "eve", "createdAt": "2026-10-26T07:34:20Z", "revoked": false })
    );
}

#[test]
fn the_hello_reply_names_the_last_update_that_was_applied() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let hello = || srv.station("vm", &t).unwrap().hello("vm", 0);
    let mut s = srv.station("vm", &t).unwrap();
    assert!(s.hello("vm", 0).get("mark").is_none());
    s.send(json!({ "kind": "snapshot", "seq": 1, "mark": 11, "lines": [] }));
    assert_eq!(s.recv()["seq"], 1);
    s.send(json!({ "kind": "delta", "seq": 2, "mark": 22, "upsert": [] }));
    assert_eq!(s.recv()["seq"], 2);
    s.send(json!({ "kind": "delta", "seq": 2, "mark": 33, "upsert": [] }));
    assert_eq!(s.recv()["seq"], 2);
    let ack = hello();
    assert_eq!((&ack["seq"], &ack["mark"]), (&json!(2), &json!(22)));
    let send = |frame: Value| {
        let mut s = srv.station("vm", &t).unwrap();
        s.hello("vm", 2);
        s.send(frame.clone());
        assert_eq!(s.recv()["seq"], frame["seq"]);
    };
    send(json!({ "kind": "delta", "seq": 3, "upsert": [] }));
    assert!(hello().get("mark").is_none(), "a station that sends none");
    send(json!({ "kind": "snapshot", "seq": 9, "mark": 99, "lines": [] }));
    assert_eq!(hello()["mark"], 99);
    send(json!({ "kind": "snapshot", "seq": 9, "lines": [] }));
    assert!(hello().get("mark").is_none(), "the same seq again");
    send(json!({ "kind": "delta", "seq": 10, "mark": 100, "upsert": [] }));
    assert_eq!(hello()["mark"], 100);
    srv.db()
        .execute("UPDATE stations SET last_seq = 11", [])
        .unwrap();
    assert!(
        hello().get("mark").is_none(),
        "an older api applied one since"
    );
}

#[test]
fn a_result_is_announced_and_confirmed_only_once_it_is_stored() {
    let srv = Srv::start();
    let t = srv.enrol("vm", "vm");
    let u = srv.user("alice");
    let mut s = srv.station("vm", &t).unwrap();
    assert_eq!(s.hello("vm", 0)["resultAcks"], true);
    s.snapshot(1, json!([line("vm-1", "vm", "alice", "idle", None)]));
    assert_eq!(hold(&srv, &u, "vm-1", "c").0, 202);
    assert_eq!(s.recv()["command"]["id"], "c");
    let done = json!({ "kind": "command_result", "ack": true, "command": { "id": "c", "status": "succeeded" } });
    let completed = || srv.count("SELECT count(*) FROM events WHERE type = 'command.completed'");
    for table in ["UPDATE ON commands", "INSERT ON events"] {
        srv.db()
            .execute_batch(&format!(
                "CREATE TRIGGER full BEFORE {table} BEGIN SELECT RAISE(ABORT, 'full'); END"
            ))
            .unwrap();
        s.send(done.clone());
        assert_eq!(s.others()["kind"], "stations");
        assert_eq!(completed(), 0);
        srv.db().execute_batch("DROP TRIGGER full").unwrap();
    }
    s.send(done.clone());
    assert_eq!(s.recv(), json!({ "kind": "command_saved", "id": "c" }));
    s.send(done);
    assert_eq!(s.recv()["kind"], "command_saved");
    assert_eq!(completed(), 1);
    let audit = srv.http("GET", "/v1/lines/vm-1/commands", Some(&u), None).1;
    assert_eq!(audit[0]["status"], "succeeded");
}
