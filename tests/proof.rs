mod common;

use common::{mcp, App};
use serde_json::{json, Value};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const PNG: &str = "\\211PNG\\r\\n\\032\\n0000";

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn shooter(dir: &Path) -> PathBuf {
    script(
        dir,
        "shoot",
        &format!(
            "for a in \"$@\"; do case $a in --screenshot=*) out=${{a#--screenshot=}};; esac; echo \"$a\" >> \"$0.args\"; done\nprintf '{PNG}' > \"$out\""
        ),
    )
}

fn app(tag: &str, browser: &Path) -> (App, String, String) {
    let app = App::with_env(
        tag,
        json!({"autoConcurrency": 0}),
        &[
            ("OVERSEER_PROOF_BROWSER", browser.to_str().unwrap()),
            ("OVERSEER_PROOF_TIMEOUT_MS", "2000"),
        ],
    );
    let wt = app.fx.base.join("proj");
    std::fs::create_dir_all(&wt).unwrap();
    let id = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Ship it", "project": wt}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    let url = format!("/v1/tasks/{id}/proofs");
    (app, id, url)
}

fn dev_server() -> (TcpListener, String) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}/", l.local_addr().unwrap().port());
    (l, url)
}

#[test]
fn a_capture_is_stored_listed_served_and_deleted() {
    let d = tempfile_dir("proof-ok");
    let (app, _id, base) = app("proof-ok", &shooter(&d));
    let (_l, url) = dev_server();
    let v = app.ok(
        "POST",
        &format!("{base}/capture"),
        json!({"url": url, "name": "home", "note": "the new button", "width": 900, "height": 600, "theme": "dark"}),
    );
    assert_eq!(v["name"], "home");
    assert_eq!(v["kind"], "image");
    assert_eq!(v["source"], "capture");
    assert_eq!(v["note"], "the new button");
    let args = std::fs::read_to_string(d.join("shoot.args")).unwrap();
    assert!(args.contains("--window-size=900,600"), "{args}");
    assert!(args.contains("preferredColorScheme=1"), "{args}");
    assert!(args.contains("--headless"), "{args}");

    let list = app.ok("GET", &base, Value::Null);
    assert_eq!(list["proofs"].as_array().unwrap().len(), 1);
    assert!(list["markdown"].as_str().unwrap().contains("- **home**"));

    let pid = v["id"].as_str().unwrap();
    let f = app.ok("GET", &format!("{base}/{pid}"), Value::Null);
    assert_eq!(f["mime"], "image/png");
    assert!(f["data"].as_str().unwrap().starts_with("iVBORw0KGgo"));

    app.ok("DELETE", &format!("{base}/{pid}"), Value::Null);
    assert_eq!(
        app.ok("GET", &base, Value::Null)["proofs"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let (code, _) = app.req("GET", &format!("{base}/{pid}"), Value::Null);
    assert_eq!(code, 404);
}

#[test]
fn capture_errors_say_what_to_do() {
    let d = tempfile_dir("proof-err");
    let (app, _id, base) = app("proof-err", &shooter(&d));
    let cap = format!("{base}/capture");
    let (_l, url) = dev_server();
    let cases = [
        (json!({}), 400, "url required"),
        (json!({"url": "http://example.com"}), 400, "localhost url"),
        (json!({"url": "file:///etc/passwd"}), 400, "http"),
        (
            json!({"url": url, "width": 5}),
            400,
            "width must be between",
        ),
        (json!({"url": url, "theme": "pink"}), 400, "theme must be"),
    ];
    for (body, want, msg) in cases {
        let (code, v) = app.req("POST", &cap, body.clone());
        assert_eq!(code, want, "{body}: {v}");
        assert!(v["error"].as_str().unwrap().contains(msg), "{v}");
    }
    let free = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://127.0.0.1:{}/", l.local_addr().unwrap().port())
    };
    let (code, v) = app.req("POST", &cap, json!({"url": free}));
    assert_eq!(code, 424, "{v}");
    assert!(v["error"]
        .as_str()
        .unwrap()
        .contains("start the dev server"));
    let (code, _) = app.req("POST", "/v1/tasks/nope/proofs/capture", json!({"url": url}));
    assert_eq!(code, 404);
}

#[test]
fn a_missing_slow_or_failing_browser_is_reported() {
    let d = tempfile_dir("proof-browser");
    let (_l, url) = dev_server();
    let (app, _id, base) = app("proof-nobrowser", &d.join("absent"));
    let (code, v) = app.req("POST", &format!("{base}/capture"), json!({"url": url}));
    assert_eq!(code, 500, "{v}");

    let bin = d.join("bare-bin");
    std::fs::create_dir_all(&bin).unwrap();
    for tool in ["git", "sh", "env"] {
        for dir in ["/usr/bin", "/bin"] {
            let src = Path::new(dir).join(tool);
            if src.exists() {
                let _ = std::os::unix::fs::symlink(&src, bin.join(tool));
                break;
            }
        }
    }
    let bare = App::with_env(
        "proof-nobrowser-path",
        json!({"autoConcurrency": 0}),
        &[
            ("OVERSEER_PROOF_BROWSER", ""),
            ("PATH", bin.to_str().unwrap()),
            ("PLAYWRIGHT_BROWSERS_PATH", d.to_str().unwrap()),
        ],
    );
    let wt = bare.fx.base.join("p");
    std::fs::create_dir_all(&wt).unwrap();
    let id = bare.ok("POST", "/v1/tasks", json!({"title": "t", "project": wt}))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (code, v) = bare.req(
        "POST",
        &format!("/v1/tasks/{id}/proofs/capture"),
        json!({"url": url}),
    );
    assert_eq!(code, 424, "{v}");
    assert!(v["error"].as_str().unwrap().contains("Chromium"));

    let slow = script(&d, "slow", "sleep 30");
    let (app, _id, base) = self::app("proof-slow", &slow);
    let (code, v) = app.req("POST", &format!("{base}/capture"), json!({"url": url}));
    assert_eq!(code, 504, "{v}");

    let broken = script(&d, "broken", "echo 'boom: no display' >&2; exit 1");
    let (app, _id, base) = self::app("proof-broken", &broken);
    let (code, v) = app.req("POST", &format!("{base}/capture"), json!({"url": url}));
    assert_eq!(code, 502, "{v}");
    assert!(v["error"].as_str().unwrap().contains("boom"));
    assert_eq!(
        app.ok("GET", &base, Value::Null)["proofs"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn attached_files_are_checked() {
    let d = tempfile_dir("proof-attach");
    let (app, _id, base) = app("proof-attach", &shooter(&d));
    let shot = d.join("run.png");
    std::fs::write(&shot, b"png-bytes").unwrap();
    let v = app.ok("POST", &base, json!({"path": shot, "note": "e2e"}));
    assert_eq!(
        (v["name"].as_str(), v["source"].as_str()),
        (Some("run"), Some("attach"))
    );
    let clip = d.join("run.webm");
    std::fs::write(&clip, b"webm").unwrap();
    assert_eq!(
        app.ok("POST", &base, json!({"path": clip}))["kind"],
        "video"
    );

    let big = d.join("big.png");
    std::fs::write(&big, vec![0u8; 8 * 1024 * 1024 + 1]).unwrap();
    let empty = d.join("empty.png");
    std::fs::write(&empty, b"").unwrap();
    let exe = d.join("x.exe");
    std::fs::write(&exe, b"x").unwrap();
    for (p, code) in [
        (big.to_str().unwrap(), 413),
        (empty.to_str().unwrap(), 400),
        (exe.to_str().unwrap(), 400),
        ("relative.png", 400),
        ("/nope/missing.png", 400),
    ] {
        let (c, v) = app.req("POST", &base, json!({"path": p}));
        assert_eq!(c, code, "{p}: {v}");
    }
    let (c, _) = app.req("POST", &base, json!({}));
    assert_eq!(c, 400);
}

#[test]
fn the_oldest_proofs_are_evicted_past_twenty() {
    let d = tempfile_dir("proof-evict");
    let (app, _id, base) = app("proof-evict", &shooter(&d));
    let f = d.join("a.png");
    std::fs::write(&f, b"x").unwrap();
    let mut first = String::new();
    for i in 0..22 {
        let v = app.ok("POST", &base, json!({"path": f, "name": format!("n{i}")}));
        if i == 0 {
            first = v["id"].as_str().unwrap().to_string();
        }
    }
    let list = app.ok("GET", &base, Value::Null);
    let names: Vec<_> = list["proofs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names.len(), 20);
    assert_eq!(names[0], "n2");
    assert_eq!(
        app.req("GET", &format!("{base}/{first}"), Value::Null).0,
        404
    );
}

#[test]
fn deleting_a_task_removes_its_proofs_and_they_survive_a_restart() {
    let d = tempfile_dir("proof-life");
    let (mut app, id, base) = app("proof-life", &shooter(&d));
    let f = d.join("a.png");
    std::fs::write(&f, b"x").unwrap();
    let pid = app.ok("POST", &base, json!({"path": f}))["id"]
        .as_str()
        .unwrap()
        .to_string();
    app.crash_and_restart();
    assert_eq!(
        app.ok("GET", &base, Value::Null)["proofs"][0]["id"],
        json!(pid)
    );
    let dir = app.fx.state.join("proofs").join(&id);
    assert!(dir.is_dir());
    app.ok("DELETE", &format!("/v1/tasks/{id}"), Value::Null);
    assert!(!dir.exists());
}

#[test]
fn agents_capture_through_mcp_and_approval_asks_for_the_markdown() {
    let d = tempfile_dir("proof-mcp");
    let (app, id, _base) = app("proof-mcp", &shooter(&d));
    let (_l, url) = dev_server();
    let call = |name: &str, args: Value| {
        let out = mcp(
            &app,
            Some(&id),
            &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": name, "arguments": args}})],
        );
        out[0]["result"].clone()
    };
    let r = call(
        "capture_proof",
        json!({"url": url, "name": "login", "width": 800}),
    );
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(r["structuredContent"]["name"], "login");
    let r = call("capture_proof", json!({"url": "http://example.com"}));
    assert_eq!(r["isError"], true);
    let shot = d.join("s.png");
    std::fs::write(&shot, b"x").unwrap();
    let r = call("attach_proof", json!({"path": shot, "name": "unit"}));
    assert_eq!(r["isError"], false, "{r}");
    let r = call("list_proofs", json!({}));
    assert_eq!(
        r["structuredContent"]["proofs"].as_array().unwrap().len(),
        2
    );
    assert!(r["structuredContent"]["markdown"]
        .as_str()
        .unwrap()
        .contains("**login**"));
}

fn tempfile_dir(tag: &str) -> PathBuf {
    let p = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn a_real_browser_captures_the_page_when_one_is_installed() {
    let Some(root) = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".cache/ms-playwright")))
        .filter(|p| p.is_dir())
    else {
        return;
    };
    let found = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("chromium-"));
    if !found {
        return;
    }
    let app = App::with_env(
        "proof-real",
        json!({"autoConcurrency": 0}),
        &[("PLAYWRIGHT_BROWSERS_PATH", root.to_str().unwrap())],
    );
    let wt = app.fx.base.join("p");
    std::fs::create_dir_all(&wt).unwrap();
    let id = app.ok("POST", "/v1/tasks", json!({"title": "t", "project": wt}))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (_l, url) = dev_server();
    let l2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = {
        let _ = url;
        let port = l2.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for s in l2.incoming().flatten().take(8) {
                let mut s = s;
                let mut b = [0u8; 1024];
                let _ = s.read(&mut b);
                let body = "<html><body><h1>proof</h1></body></html>";
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://127.0.0.1:{port}/")
    };
    let v = app.ok(
        "POST",
        &format!("/v1/tasks/{id}/proofs/capture"),
        json!({"url": url, "width": 400, "height": 300}),
    );
    assert!(v["size"].as_u64().unwrap() > 200, "{v}");
}
