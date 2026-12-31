mod common;

use common::{exchange, git, js, wait, Fx};
use overseer::util::percent_encode as enc;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn now_ms() -> i64 {
    overseer::util::now_ms()
}

fn sse_client(sock: &Path, tx: mpsc::Sender<String>) {
    let mut s = UnixStream::connect(sock).unwrap();
    write!(s, "GET /v1/events HTTP/1.1\r\nHost: unix\r\n\r\n").unwrap();
    std::thread::spawn(move || {
        for l in BufReader::new(s).lines() {
            let Ok(l) = l else { return };
            if let Some(ev) = l.strip_prefix("event: ") {
                if tx.send(ev.to_string()).is_err() {
                    return;
                }
            }
        }
    });
}

#[test]
fn board_end_to_end() {
    let fx = Fx::new("e2e", 3);
    fx.station("vm-b", 4, now_ms(), "idle");
    fx.station("mac-c", 2, now_ms() - 3_600_000, "held");
    let _d = fx.daemon(true);

    let (code, html) = fx.req("GET", "/board", "");
    assert_eq!(code, 200);
    assert!(html.contains("/board/board.js"));
    assert_eq!(fx.req("GET", "/board/board.js", "").0, 200);

    let (code, b) = fx.req("GET", "/v1/board", "");
    assert_eq!(code, 200, "{b}");
    let b = js(&b);
    assert_eq!(b["lines"].as_array().unwrap().len(), 9);
    assert_eq!(b["stations"].as_array().unwrap().len(), 3);
    assert_eq!(b["yardUrl"], "http://127.0.0.1:7070");
    let off = b["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["line"]["stationId"] == "mac-c")
        .unwrap();
    assert_eq!(
        (off["online"].as_bool(), off["actionable"].as_bool()),
        (Some(false), Some(false))
    );
    assert!(off["reason"].as_str().unwrap().contains("offline since"));
    let local = b["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["line"]["stationId"] == "vm-local")
        .unwrap();
    assert_eq!(local["actionable"], true);
    let id = local["line"]["id"].as_str().unwrap().to_string();
    assert_eq!(local["line"]["ticketKey"], "AS-42");

    let url = js(&std::fs::read_to_string(fx.state.join("board.json")).unwrap())["url"]
        .as_str()
        .unwrap()
        .to_string();
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &std::fs::metadata(fx.state.join("board.json"))
            .unwrap()
            .permissions(),
    );
    assert_eq!(mode & 0o777, 0o600);
    let hostport = url
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let tok = url.split("token=").nth(1).unwrap().to_string();
    let tcp = |target: &str, host: &str| {
        exchange(
            std::net::TcpStream::connect(&hostport).unwrap(),
            "GET",
            target,
            "",
            host,
        )
        .0
    };
    assert_eq!(tcp("/board", &hostport), 403);
    assert_eq!(tcp("/v1/board?token=nope", &hostport), 403);
    assert_eq!(tcp(&format!("/board?token={tok}"), &hostport), 200);
    assert_eq!(tcp(&format!("/v1/board?token={tok}"), &hostport), 200);
    assert_eq!(tcp(&format!("/v1/board?token={tok}"), "evil.example"), 403);
    assert_eq!(tcp("/board/board.css", &hostport), 200);

    let out = fx.sb(&["board"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains(&url));

    std::fs::write(
        fx.base.join("gh/github_com_Acme_board_feature_AS_42_board.json"),
        r#"[{"number":7,"url":"https://github.com/Acme/board/pull/7","state":"OPEN","isDraft":true,"title":"t","statusCheckRollup":[{"status":"COMPLETED","conclusion":"FAILURE"}]}]"#,
    )
    .unwrap();
    let pr = "/v1/pr?repo=github.com%2FAcme%2Fboard&branch=feature%2FAS-42-board";
    let (code, v) = fx.req("GET", pr, "");
    let v = js(&v);
    assert_eq!(
        (code, v["pr"]["number"].as_u64(), v["pr"]["ci"].as_str()),
        (200, Some(7), Some("failure"))
    );
    fx.req("GET", pr, "");
    assert_eq!(
        std::fs::read_to_string(fx.base.join("gh.log"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    let (_, v) = fx.req(
        "GET",
        "/v1/pr?repo=github.com%2FAcme%2Fboard&branch=other",
        "",
    );
    assert_eq!(js(&v)["pr"], Value::Null);

    let (tx, rx) = mpsc::channel();
    for _ in 0..5 {
        sse_client(&fx.sock, tx.clone());
    }
    std::thread::sleep(Duration::from_millis(300));
    fx.station("vm-b", 4, now_ms(), "active");
    let start = Instant::now();
    let mut got = 0;
    while got < 5 * 4 {
        let ev = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("state change events");
        if ev == "line.state_changed" {
            got += 1;
        }
    }
    eprintln!("sse: 5 clients x 4 state changes in {:?}", start.elapsed());
    fx.station("vm-b", 4, now_ms() - 3_600_000, "active");
    wait(|| rx.try_iter().any(|e| e == "station.offline"));

    std::fs::write(fx.wt.join("a.txt"), "two\n").unwrap();
    let (code, v) = fx.req("GET", &format!("/v1/lines/{id}/diff"), "");
    let v = js(&v);
    assert_eq!(code, 200, "{v}");
    assert!(v["diff"].as_str().unwrap().contains("+two"));
    assert!(v["status"].as_str().unwrap().contains("a.txt"));
    assert_eq!(fx.req("GET", "/v1/lines/vm-b-01/diff", "").0, 404);
    assert_eq!(
        fx.req(
            "POST",
            &format!("/v1/lines/{id}/commit"),
            r#"{"message":" "}"#
        )
        .0,
        400
    );
    let (code, v) = fx.req(
        "POST",
        &format!("/v1/lines/{id}/commit"),
        r#"{"message":"wip"}"#,
    );
    let v = js(&v);
    assert_eq!((code, v["dryRun"].as_bool()), (200, Some(true)), "{v}");
    assert_eq!(git(&fx.wt, &["rev-list", "--count", "HEAD"]).trim(), "1");
    let (code, v) = fx.req(
        "POST",
        &format!("/v1/lines/{id}/commit?dryRun=false"),
        r#"{"message":"wip"}"#,
    );
    let v = js(&v);
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        v["commit"].as_str().unwrap(),
        git(&fx.wt, &["rev-parse", "HEAD"]).trim()
    );
    assert_eq!(fx.req("POST", &format!("/v1/lines/{id}/stash"), "").0, 409);
    std::fs::write(fx.wt.join("b.txt"), "new\n").unwrap();
    let (code, v) = fx.req("POST", &format!("/v1/lines/{id}/stash?dryRun=false"), "");
    assert_eq!(code, 200, "{v}");
    assert!(js(&v)["stash"].as_str().unwrap().contains("overseer"));
    assert!(git(&fx.wt, &["status", "--porcelain"]).is_empty());
    let log = std::fs::read_to_string(fx.state.join("actions.log")).unwrap();
    assert!(log.contains("\"commit\"") && log.contains("\"stash\""));

    let (code, v) = fx.req(
        "POST",
        &format!("/v1/lines/{id}/link"),
        r#"{"ticketKey":"AS-77"}"#,
    );
    assert_eq!(code, 200, "{v}");
    let (code, _) = fx.req("PUT", &format!("/v1/lines/{id}/pin"), r#"{"pinned":true}"#);
    assert_eq!(code, 200);
    let (code, v) = fx.req("POST", &format!("/v1/lines/{id}/hold"), "");
    assert_eq!(code, 409, "{v}");
    let (code, v) = fx.req("POST", &format!("/v1/lines/{id}/close"), "");
    assert_eq!(
        (code, js(&v)["action"].as_str()),
        (200, Some("would-close")),
        "{v}"
    );
    let (code, v) = fx.req("POST", &format!("/v1/lines/{id}/resume"), "");
    assert_eq!(code, 200, "{v}");
    assert_eq!(js(&v)["cwd"].as_str().unwrap(), fx.wt.to_str().unwrap());
    wait(|| {
        js(&fx.req("GET", "/v1/board", "").1)["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["line"]["ticketKey"] == "AS-77" && l["local"]["pinned"] == true)
    });
    let _ = std::fs::remove_file(&fx.sock);
}

#[test]
fn pinning_a_line_announces_the_pin_in_the_line_update() {
    let fx = Fx::new("pinevent", 1);
    let _d = fx.daemon(false);
    let mut s = UnixStream::connect(&fx.sock).unwrap();
    write!(s, "GET /v1/events HTTP/1.1\r\nHost: unix\r\n\r\n").unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(s).lines() {
            let Ok(l) = l else { return };
            if let Some(d) = l.strip_prefix("data: ") {
                if tx.send(js(d)).is_err() {
                    return;
                }
            }
        }
    });
    let id = js(&fx.req("GET", "/v1/lines", "").1)[0]["line"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, v) = fx.req("PUT", &format!("/v1/lines/{id}/pin"), r#"{"pinned":true}"#);
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        js(&fx.req("GET", "/v1/lines", "").1)[0]["local"]["pinned"],
        true
    );
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let ev = rx
            .recv_timeout(Duration::from_millis(200))
            .unwrap_or(Value::Null);
        if ev["type"] == "line.updated" && ev["data"]["local"]["pinned"] == true {
            break;
        }
        assert!(Instant::now() < end, "no line.updated carrying the pin");
    }
}

#[test]
fn line_updates_carry_the_same_local_as_the_line_list() {
    let fx = Fx::new("evlocal", 1);
    let _d = fx.daemon(false);
    let mut s = UnixStream::connect(&fx.sock).unwrap();
    write!(s, "GET /v1/events HTTP/1.1\r\nHost: unix\r\n\r\n").unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for l in BufReader::new(s).lines() {
            let Ok(l) = l else { return };
            if let Some(d) = l.strip_prefix("data: ") {
                if tx.send(js(d)).is_err() {
                    return;
                }
            }
        }
    });
    let id = js(&fx.req("GET", "/v1/lines", "").1)[0]["line"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    for pinned in [true, false] {
        fx.req(
            "PUT",
            &format!("/v1/lines/{id}/pin"),
            &format!(r#"{{"pinned":{pinned}}}"#),
        );
        let end = Instant::now() + Duration::from_secs(10);
        let ev = loop {
            let ev = rx
                .recv_timeout(Duration::from_millis(200))
                .unwrap_or(Value::Null);
            if ev["data"]["line"]["id"] == id.as_str() && ev["data"]["local"]["pinned"] == pinned {
                break ev["data"]["local"].clone();
            }
            assert!(Instant::now() < end, "no line event with pinned={pinned}");
        };
        let served = js(&fx.req("GET", "/v1/lines", "").1)[0]["local"].clone();
        assert_eq!(served["heldReason"], "lost", "{served}");
        for k in [
            "heldReason",
            "heldAt",
            "holdPending",
            "subagents",
            "tasks",
            "resumeCommand",
            "cwd",
        ] {
            assert_eq!(ev[k], served[k], "{k}: {ev} vs {served}");
        }
    }
}

#[test]
fn line_title_rename_answers_with_a_body_for_a_very_long_title() {
    let fx = Fx::new("title-long", 1);
    let _d = fx.daemon(false);
    let lines = js(&fx.req("GET", "/v1/lines", "").1);
    let id = lines[0]["line"]["id"].as_str().unwrap().to_string();
    let path = format!("/v1/lines/{id}/title");
    let long = "Long title ".repeat(30_000);
    let body = json!({ "title": long }).to_string();
    let (code, raw) = fx.req("PUT", &path, &body);
    assert_eq!(code, 200, "{raw}");
    let v = js(&raw);
    assert_eq!(v["lineId"], id);
    let set = v["titleOverride"].as_str().expect("a string title back");
    assert!(!set.is_empty() && set.len() < 1000, "{}", set.len());
    assert!(long.starts_with(set));
}

#[test]
fn line_title_override_is_set_shared_and_cleared() {
    let fx = Fx::new("title", 1);
    let _d = fx.daemon(false);
    let (tx, rx) = mpsc::channel();
    sse_client(&fx.sock, tx);
    let lines = js(&fx.req("GET", "/v1/lines", "").1);
    let id = lines[0]["line"]["id"].as_str().unwrap().to_string();
    let auto = lines[0]["local"]["title"].clone();
    let path = format!("/v1/lines/{id}/title");
    assert_eq!(fx.req("PUT", &path, "{}").0, 400);
    assert_eq!(
        fx.req("PUT", "/v1/lines/nope/title", r#"{"title":"x"}"#).0,
        404
    );
    let (code, v) = fx.req("PUT", &path, r#"{"title":"  Payments refactor  "}"#);
    assert_eq!(code, 200, "{v}");
    assert_eq!(js(&v)["titleOverride"], "Payments refactor");
    let end = Instant::now() + Duration::from_secs(10);
    while rx.recv_timeout(Duration::from_millis(200)).ok().as_deref() != Some("line.updated") {
        assert!(Instant::now() < end, "no line.updated after rename");
    }
    let local = |id: &str| {
        js(&fx.req("GET", "/v1/lines", "").1)
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["line"]["id"] == id)
            .unwrap()["local"]
            .clone()
    };
    assert_eq!(local(&id)["titleOverride"], "Payments refactor");
    assert_eq!(local(&id)["title"], auto);
    let (code, v) = fx.req("PUT", &path, r#"{"title":null}"#);
    assert_eq!((code, js(&v)["titleOverride"].clone()), (200, Value::Null));
    wait(|| local(&id)["titleOverride"] == Value::Null);
    fx.req("PUT", &path, r#"{"title":"x"}"#);
    wait(|| local(&id)["titleOverride"] == "x");
    let (code, _) = fx.req("PUT", &path, r#"{"title":"   "}"#);
    assert_eq!(code, 200);
    wait(|| local(&id)["titleOverride"] == Value::Null);
}

#[test]
fn line_notes_are_added_edited_removed_and_survive_a_restart() {
    let fx = Fx::new("notes", 1);
    let d = fx.daemon(false);
    let (tx, rx) = mpsc::channel();
    sse_client(&fx.sock, tx);
    let lines = js(&fx.req("GET", "/v1/lines", "").1);
    let id = lines[0]["line"]["id"].as_str().unwrap().to_string();
    assert_eq!(lines[0]["local"]["notes"], serde_json::json!([]));
    let path = format!("/v1/lines/{}/notes", enc(&id));
    let (code, v) = fx.req("POST", &path, "{}");
    assert_eq!(
        (code, js(&v)["error"].clone()),
        (400, "text (string) required".into())
    );
    let (code, v) = fx.req("POST", &path, r#"{"text":"  \n "}"#);
    assert_eq!(
        (code, js(&v)["error"].clone()),
        (400, "note text required".into())
    );
    assert_eq!(
        fx.req("POST", "/v1/lines/nope/notes", r#"{"text":"x"}"#).0,
        404
    );
    let (code, v) = fx.req(
        "POST",
        &path,
        r#"{"text":"  check the flaky test\nbefore merge  "}"#,
    );
    assert_eq!(code, 200, "{v}");
    let v = js(&v);
    assert_eq!(v["note"]["text"], "check the flaky test\nbefore merge");
    let note = v["note"]["id"].as_str().unwrap().to_string();
    let end = Instant::now() + Duration::from_secs(10);
    while rx.recv_timeout(Duration::from_millis(200)).ok().as_deref() != Some("line.updated") {
        assert!(Instant::now() < end, "no line.updated after adding a note");
    }
    let notes = |fx: &Fx| {
        js(&fx.req("GET", "/v1/lines", "").1)
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["line"]["id"] == id.as_str())
            .unwrap()["local"]["notes"]
            .clone()
    };
    wait(|| notes(&fx)[0]["id"] == note.as_str());
    let one = format!("{path}/{}", enc(&note));
    let (code, v) = fx.req("PUT", &one, r#"{"text":"ask about CI"}"#);
    assert_eq!(
        (code, js(&v)["note"]["text"].clone()),
        (200, "ask about CI".into())
    );
    assert_eq!(
        fx.req("PUT", &format!("{path}/nope"), r#"{"text":"x"}"#).0,
        404
    );
    assert_eq!(fx.req("PUT", &one, r#"{"text":""}"#).0, 400);
    fx.req("POST", &path, r#"{"text":"second"}"#);
    drop(d);
    let d = fx.daemon(false);
    wait(|| notes(&fx).as_array().is_some_and(|a| a.len() == 2));
    assert_eq!(notes(&fx)[0]["text"], "ask about CI");
    let (code, v) = fx.req("DELETE", &one, "");
    assert_eq!(code, 200, "{v}");
    assert_eq!(js(&v)["notes"].as_array().unwrap().len(), 1);
    assert_eq!(fx.req("DELETE", &one, "").0, 404);
    drop(d);
}

#[test]
fn http_refuses_non_loopback() {
    let fx = Fx::new("nolo", 0);
    let mut c = Command::new(env!("CARGO_BIN_EXE_overseer"));
    fx.env(&mut c);
    let out = common::output(c.args(["daemon", "--once", "--http", "0.0.0.0:0"]), None);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("loopback"));
    let _ = std::fs::remove_file(&fx.sock);
}

#[test]
fn a_daemon_start_closes_the_state_dir_and_logs_the_board_without_its_token() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fx::new("private-start", 0);
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    std::fs::set_permissions(&fx.state, std::fs::Permissions::from_mode(0o755)).unwrap();
    let log = fx.base.join("raw.log");
    let mut c = Command::new("/bin/sh");
    fx.env(&mut c);
    c.args([
        "-c",
        "umask 022; exec \"$0\" daemon --interval 1 --http 127.0.0.1:0",
        common::bin(),
    ]);
    let _d = common::Reap::spawn(c.stderr(std::fs::File::create(&log).unwrap()));
    wait(|| {
        std::fs::read_to_string(&log)
            .unwrap()
            .contains("board on http://127.0.0.1:")
    });
    assert_eq!(mode(&fx.state), 0o700);
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(!text.contains("token="), "{text}");
    assert!(text.contains("`overseer board`"), "{text}");
    let board = String::from_utf8(fx.sb(&["board"]).stdout).unwrap();
    assert!(board.contains("/board?token="), "{board}");

    wait(|| UnixStream::connect(&fx.sock).is_ok());
    let made = fx.wt.join("made-by-a-shell");
    let (code, t) = fx.req(
        "POST",
        "/v1/terms",
        &json!({"cwd": fx.wt, "cmd": ["/bin/sh", "-c", "touch made-by-a-shell; sleep 5"], "cols": 80, "rows": 24})
            .to_string(),
    );
    assert_eq!(code, 201, "{t}");
    wait(|| made.exists());
    assert_eq!(mode(&made), 0o644);
}

#[cfg(target_os = "linux")]
#[test]
fn idle_connections_are_closed_for_new_ones_and_open_streams_are_kept() {
    use std::io::Read;
    use std::net::TcpStream;
    let fx = Fx::new("idle-conns", 1);
    let d = fx.daemon(true);
    let info = js(&std::fs::read_to_string(fx.state.join("board.json")).unwrap());
    let url = info["url"].as_str().unwrap().to_string();
    let (addr, token) = url
        .strip_prefix("http://")
        .unwrap()
        .split_once("/board?token=")
        .unwrap();
    let mut events = TcpStream::connect(addr).unwrap();
    write!(
        events,
        "GET /v1/events?token={token} HTTP/1.1\r\nHost: {addr}\r\n\r\n"
    )
    .unwrap();
    events
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let mut first = [0u8; 12];
    events.read_exact(&mut first).unwrap();
    assert_eq!(&first, b"HTTP/1.1 200");

    let before = common::threads(d.0.id());
    let mut idle: Vec<TcpStream> = (0..100)
        .map(|_| TcpStream::connect(addr).unwrap())
        .collect();
    let version = format!("/v1/version?token={token}");
    let s = TcpStream::connect(addr).unwrap();
    assert_eq!(exchange(s, "GET", &version, "", addr).0, 200);
    let during = common::threads(d.0.id());
    assert!(during < before + 80, "{before} threads, then {during}");
    let mut b = [0u8; 256];
    idle[0]
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    while matches!(idle[0].read(&mut b), Ok(1..)) {}
    drop(idle);
    wait(|| common::threads(d.0.id()) <= before + 3);

    fx.station("vm-new", 1, now_ms(), "idle");
    events
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let e = events.read(&mut b);
    assert!(!matches!(e, Ok(0)), "the open event stream was closed");
}

#[test]
fn line_filters_arrive_url_encoded() {
    let fx = Fx::new("lines-decode", 1);
    let _d = fx.daemon(false);
    let n = |q: &str| {
        let (code, raw) = fx.req("GET", &format!("/v1/lines?{q}"), "");
        assert_eq!(code, 200, "{raw}");
        js(&raw).as_array().unwrap().len()
    };
    assert_eq!(n("repo=Acme%2Fboard"), 1);
    assert_eq!(n("ticketKey=AS%2D42"), 1);
    assert_eq!(n("repo=Acme%2Fother"), 0);
}
