mod common;

use common::{mcp, read_until, App};
use serde_json::{json, Value};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const PNG: &str = "\\211PNG\\r\\n\\032\\n0000";

const TMP: &str = env!("CARGO_TARGET_TMPDIR");

fn media(ext: &str, size: usize) -> Vec<u8> {
    let mut v: Vec<u8> = match ext {
        "png" => b"\x89PNG\r\n\x1a\n".to_vec(),
        "jpg" => vec![0xFF, 0xD8, 0xFF, 0xE0],
        "gif" => b"GIF89a".to_vec(),
        "webp" => b"RIFF\0\0\0\0WEBP".to_vec(),
        "webm" => vec![0x1A, 0x45, 0xDF, 0xA3],
        "mp4" => b"\0\0\0\x20ftypisom".to_vec(),
        _ => panic!("{ext}"),
    };
    v.resize(size, 0);
    v
}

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
            "for a in \"$@\"; do case $a in --screenshot=*) out=${{a#--screenshot=}};; --dump-dom) dom=1;; esac; echo \"$a\" >> \"$0.args\"; done\n[ -n \"$dom\" ] && exit 0\nprintf '{PNG}' > \"$out\""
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
            ("TMPDIR", TMP),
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
    assert!(args.contains("preferredColorScheme=0"), "{args}");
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
fn a_browser_without_a_sandbox_says_how_to_go_on() {
    let d = tempfile_dir("proof-sandbox");
    let (_l, url) = dev_server();
    for (i, line) in [
        "[1:1:FATAL:zygote_host_impl_linux.cc(128)] No usable sandbox! If you are running on Ubuntu",
        "[1:1:ERROR:zygote_host_impl_linux.cc(101)] Running as root without --no-sandbox is not supported. See https://crbug.com/638180.",
        "[1:1:FATAL:setuid_sandbox_host.cc(163)] The SUID sandbox helper binary was found, but is not configured correctly. Rather than run without sandboxing",
    ]
    .iter()
    .enumerate()
    {
        let bin = script(
            &d,
            &format!("root{i}"),
            &format!("echo '{line}' >&2; echo 'Trace/breakpoint trap' >&2; exit 1"),
        );
        let (app, _id, base) = app(&format!("proof-sandbox{i}"), &bin);
        let (code, v) = app.req("POST", &format!("{base}/capture"), json!({"url": url}));
        assert_eq!(code, 502, "{v}");
        let e = v["error"].as_str().unwrap();
        assert!(e.contains("normal user") && e.contains("--no-sandbox"), "{e}");
    }
}

#[test]
fn a_snap_browser_works_in_its_own_folder_and_a_plain_one_in_the_state_directory() {
    let d = tempfile_dir("proof-snap");
    let inner = shooter(&d);
    let refuses_hidden = format!(
        "for a in \"$@\"; do case $a in */state/.*) echo \"Failed to write file $a: Permission denied\" >&2; exit 0;; esac; done\n[ \"$DBUS_SESSION_BUS_ADDRESS\" = disabled: ] && exit 1\nexec {} \"$@\"\n# exec /snap/bin/chromium",
        inner.display()
    );
    let snap = script(&d, "chromium-browser", &refuses_hidden);
    let (app, _id, base) = app("proof-snap", &snap);
    let (_l, url) = dev_server();
    let v = app.ok("POST", &format!("{base}/capture"), json!({"url": url}));
    assert_eq!(v["kind"], "image");
    let args = std::fs::read_to_string(d.join("shoot.args")).unwrap();
    let common = app.fx.base.join("home/snap/chromium/common");
    let shot = args
        .lines()
        .find_map(|l| l.strip_prefix("--screenshot="))
        .unwrap();
    assert!(Path::new(shot).starts_with(&common), "{args}");
    let page = args.lines().find(|l| l.starts_with("file://")).unwrap();
    assert!(page.contains("/snap/chromium/common/"), "{args}");
    assert_eq!(std::fs::read_dir(&common).unwrap().count(), 0);

    let plain = shooter(&d.join("plain"));
    let (app, _id, base) = self::app("proof-plain", &plain);
    app.ok("POST", &format!("{base}/capture"), json!({"url": url}));
    let args = std::fs::read_to_string(d.join("plain/shoot.args")).unwrap();
    assert!(!args.contains("/snap/"), "{args}");
}

#[test]
fn attached_files_are_checked() {
    let d = tempfile_dir("proof-attach");
    let (app, _id, base) = app("proof-attach", &shooter(&d));
    let shot = d.join("run.png");
    std::fs::write(&shot, media("png", 16)).unwrap();
    let v = app.ok("POST", &base, json!({"path": shot, "note": "e2e"}));
    assert_eq!(
        (v["name"].as_str(), v["source"].as_str()),
        (Some("run"), Some("attach"))
    );
    let clip = d.join("run.webm");
    std::fs::write(&clip, media("webm", 16)).unwrap();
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
fn a_proof_comes_from_the_worktree_or_the_temporary_directory_and_holds_what_it_says() {
    let d = tempfile_dir("proof-where");
    let tmp = d.join("tmp");
    let elsewhere = d.join("home");
    for p in [&tmp, &elsewhere] {
        std::fs::create_dir_all(p).unwrap();
    }
    let app = App::with_env(
        "proof-where",
        json!({"autoConcurrency": 0}),
        &[
            ("OVERSEER_PROOF_BROWSER", d.join("absent").to_str().unwrap()),
            ("TMPDIR", tmp.to_str().unwrap()),
        ],
    );
    let wt = app.fx.base.join("proj");
    std::fs::create_dir_all(wt.join("shots")).unwrap();
    git(&wt, &["init", "-q"]);
    let id = app.ok("POST", "/v1/tasks", json!({"title": "t", "project": wt}))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let attach = |p: &Path| {
        let out = mcp(
            &app,
            Some(&id),
            &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": "attach_proof", "arguments": {"path": p}}})],
        );
        let r = &out[0]["result"];
        (
            r["isError"] == false,
            r["content"][0]["text"].as_str().unwrap().to_string(),
        )
    };
    for ext in ["png", "jpg", "gif", "webp", "webm", "mp4"] {
        for dir in [&wt.join("shots"), &tmp] {
            let f = dir.join(format!("a.{ext}"));
            std::fs::write(&f, media(ext, 32)).unwrap();
            let (ok, text) = attach(&f);
            assert!(ok, "{ext}: {text}");
        }
    }

    let out = elsewhere.join("a.png");
    std::fs::write(&out, media("png", 32)).unwrap();
    let link = wt.join("link.png");
    std::os::unix::fs::symlink(&out, &link).unwrap();
    let dotted = wt.join("shots/../../b.png");
    std::fs::write(&dotted, media("png", 32)).unwrap();
    for p in [&out, &link, &dotted] {
        let (ok, text) = attach(p);
        assert!(!ok, "{text}");
        assert!(
            text.contains("403") && text.contains("copy the file into"),
            "{text}"
        );
    }
    let notes = wt.join("notes.png");
    std::fs::write(&notes, "plain text, not a picture").unwrap();
    let (ok, text) = attach(&notes);
    assert!(!ok && text.contains("not png"), "{text}");
}

#[test]
fn the_oldest_proofs_are_evicted_past_twenty() {
    let d = tempfile_dir("proof-evict");
    let (app, _id, base) = app("proof-evict", &shooter(&d));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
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
    std::fs::write(&f, media("png", 16)).unwrap();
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
    std::fs::write(&shot, media("png", 16)).unwrap();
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

fn git(dir: &Path, args: &[&str]) -> String {
    let o = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn app_with_remote(tag: &str, browser: &Path, remote: bool) -> (App, String, String, PathBuf) {
    app_with_gh(tag, browser, remote, None)
}

fn app_with_gh(
    tag: &str,
    browser: &Path,
    remote: bool,
    private: Option<&str>,
) -> (App, String, String, PathBuf) {
    let extra: Vec<(&str, &str)> = private.map(|p| ("SB_GH_PRIVATE", p)).into_iter().collect();
    app_with_env(tag, browser, remote, &extra)
}

fn app_with_env(
    tag: &str,
    browser: &Path,
    remote: bool,
    extra: &[(&str, &str)],
) -> (App, String, String, PathBuf) {
    let d = tempfile_dir(&format!("{tag}-remote"));
    let bare = d.join("remote.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare"]);
    let mut env = vec![
        ("OVERSEER_PROOF_BROWSER", browser.to_str().unwrap()),
        ("OVERSEER_PROOF_RAW_BASE", "https://raw.example/ov"),
        ("TMPDIR", TMP),
    ];
    env.extend_from_slice(extra);
    let app = App::with_env(tag, json!({"autoConcurrency": 0}), &env);
    let wt = app.fx.base.join("proj");
    std::fs::create_dir_all(&wt).unwrap();
    git(&wt, &["init", "-q"]);
    if remote {
        git(&wt, &["remote", "add", "origin", bare.to_str().unwrap()]);
    }
    let id = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Ship it", "project": wt}),
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
    let url = format!("/v1/tasks/{id}/proofs");
    (app, id, url, bare)
}

fn start_in_place(app: &App, id: &str) -> String {
    let t = app.ok(
        "POST",
        &format!("/v1/tasks/{id}/start"),
        json!({"inPlace": true}),
    );
    t["termId"].as_str().unwrap().to_string()
}

fn approve(app: &App, id: &str) {
    let r = app.ok(
        "POST",
        &format!("/v1/tasks/{id}/review"),
        json!({"action": "approve", "approvePr": true, "merge": false}),
    );
    assert_eq!(r["task"]["status"], "completed", "{r}");
}

fn branches(bare: &Path) -> String {
    git(bare, &["branch", "--list"]).trim().to_string()
}

#[test]
fn listing_proofs_publishes_nothing_and_approving_the_pr_does() {
    let d = tempfile_dir("proof-pr-list");
    let (app, id, base, bare) = app_with_remote("proof-pr-list", &shooter(&d), true);
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    let list = || {
        let out = mcp(
            &app,
            Some(&id),
            &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": "list_proofs", "arguments": {}}})],
        );
        out[0]["result"]["structuredContent"].clone()
    };
    let checking = |v: &Value| {
        v["imageError"]
            .as_str()
            .is_some_and(|e| e.contains("still checking"))
    };
    common::wait(|| !checking(&list()));
    let v = list();
    assert!(!v["markdown"].as_str().unwrap().contains("!["), "{v}");
    assert!(
        v["imageError"].as_str().unwrap().contains("approves"),
        "{v}"
    );
    app.ok("GET", &base, Value::Null);
    assert_eq!(branches(&bare), "");

    let review = format!("/v1/tasks/{id}/review");
    let ask = json!({"action": "approve", "approvePr": true, "merge": false});
    assert_eq!(app.req("POST", &review, ask).0, 409);
    assert_eq!(branches(&bare), "");

    let term = start_in_place(&app, &id);
    let mut ws = app.ws(&term);
    read_until(&mut ws, "❯");
    approve(&app, &id);
    read_until(&mut ws, "call list_proofs");
    assert_ne!(branches(&bare), "");
    let v = list();
    assert!(v["markdown"].as_str().unwrap().contains("![home]("), "{v}");
    assert!(v.get("imageError").is_none(), "{v}");

    app.ok("POST", &base, json!({"path": f, "name": "later"}));
    let v = list();
    assert_eq!(v["markdown"].as_str().unwrap().matches("![").count(), 1);
    assert!(v["imageError"].is_string(), "{v}");
    assert_eq!(
        git(&bare, &["rev-list", "--count", "overseer-proofs"]).trim(),
        "1"
    );
}

#[test]
fn a_file_swapped_while_it_is_attached_is_never_read_from_elsewhere() {
    let d = tempfile_dir("proof-swap");
    let app = App::with_env(
        "proof-swap",
        json!({"autoConcurrency": 0}),
        &[
            ("OVERSEER_PROOF_BROWSER", d.join("absent").to_str().unwrap()),
            ("TMPDIR", d.to_str().unwrap()),
        ],
    );
    let wt = app.fx.base.join("proj");
    std::fs::create_dir_all(&wt).unwrap();
    git(&wt, &["init", "-q"]);
    let t = app.ok("POST", "/v1/tasks", json!({"title": "t", "project": wt}));
    let base = format!("/v1/tasks/{}/proofs", t["id"].as_str().unwrap());
    let shot = wt.join("shot.png");
    let good = media("png", 32);
    let mut other = media("png", 32);
    other[31] = 1;
    let outside = app.fx.base.join("outside.png");
    std::fs::write(&outside, &other).unwrap();
    let place = |n: usize| {
        let next = wt.join("next");
        match n % 4 {
            1 => std::os::unix::fs::symlink(&outside, &next).unwrap(),
            3 => {
                let ok = std::process::Command::new("mkfifo").arg(&next).status();
                assert!(ok.unwrap().success());
            }
            _ => std::fs::write(&next, &good).unwrap(),
        }
        std::fs::rename(&next, &shot).unwrap();
    };
    for (n, code) in [(1, 403), (3, 400), (0, 201)] {
        place(n);
        assert_eq!(app.req("POST", &base, json!({"path": shot})).0, code);
    }
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            for n in 0.. {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                place(n);
            }
        });
        let end = std::time::Instant::now() + Duration::from_secs(4);
        while std::time::Instant::now() < end {
            let (code, v) = app.req("POST", &base, json!({"path": shot}));
            if code == 201 {
                let dir = app
                    .fx
                    .state
                    .join("proofs")
                    .join(v["taskId"].as_str().unwrap());
                let kept = std::fs::read(dir.join(v["file"].as_str().unwrap())).unwrap();
                assert!(kept == good);
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
}

#[test]
fn publishing_reads_no_old_image_and_leaves_the_repository_as_it_was() {
    let d = tempfile_dir("proof-pr-light");
    script(
        &d.join("bin"),
        "git",
        "case \" $* \" in *\" fetch \"*overseer-proofs*) /usr/bin/git \"$@\"; r=$?; du -sk \"$GIT_DIR/objects\" | cut -f1 >> \"$0.size\"; exit $r;; esac\nexec /usr/bin/git \"$@\"",
    );
    let path = format!(
        "{}:{}/tests/stubs:/usr/bin:/bin",
        d.join("bin").display(),
        env!("CARGO_MANIFEST_DIR")
    );
    let (app, id, base, bare) =
        app_with_env("proof-pr-light", &shooter(&d), true, &[("PATH", &path)]);
    git(&bare, &["config", "uploadpack.allowFilter", "true"]);
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    start_in_place(&app, &id);
    let big = d.join("big.png");
    let mut bytes = media("png", 16);
    bytes.extend(noise_png(1200, 800));
    assert!(bytes.len() > 2_000_000, "{}", bytes.len());
    std::fs::write(&big, bytes).unwrap();
    app.ok("POST", &base, json!({"path": big, "name": "big"}));
    let proj = app.fx.base.join("proj");
    let state = || {
        [
            git(&proj, &["config", "--local", "--list"]),
            git(&proj, &["count-objects", "-v"]),
            git(&proj, &["for-each-ref"]),
            git(&proj, &["rev-parse", "--is-shallow-repository"]),
        ]
    };
    let before = state();
    approve(&app, &id);
    let small = d.join("small.png");
    std::fs::write(&small, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": small, "name": "small"}));
    approve(&app, &id);
    assert_eq!(state(), before);
    let sizes = std::fs::read_to_string(d.join("bin/git.size")).unwrap();
    let last: u64 = sizes.lines().last().unwrap().parse().unwrap();
    assert!(last < 500, "{sizes}");
    let v = app.ok("GET", &format!("{base}?pr=1"), Value::Null);
    assert_eq!(v["markdown"].as_str().unwrap().matches("![").count(), 2);
    let tree = git(&bare, &["ls-tree", "-r", "--name-only", "overseer-proofs"]);
    assert_eq!(tree.lines().count(), 2, "{tree}");
    git(&bare, &["fsck", "--strict"]);
}

#[test]
fn a_failed_publication_is_explained_until_one_succeeds() {
    let d = tempfile_dir("proof-pr-fail");
    let (app, id, base, bare) = app_with_remote("proof-pr-fail", &shooter(&d), true);
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    start_in_place(&app, &id);
    let hidden = "refs/heads/overseer-proofs";
    git(&bare, &["config", "receive.hideRefs", hidden]);
    let review = || {
        app.ok(
            "POST",
            &format!("/v1/tasks/{id}/review"),
            json!({"action": "approve", "approvePr": true, "merge": false}),
        )
    };
    let listed = || app.ok("GET", &format!("{base}?pr=1"), Value::Null);
    let r = review();
    assert_eq!(r["task"]["status"], "completed");
    for v in [&r, &listed()] {
        let said = v["imageError"].as_str().unwrap();
        assert!(said.contains("hidden ref"), "{said}");
        assert!(!said.contains("when the reviewer approves"), "{said}");
    }
    git(&bare, &["config", "--unset", "receive.hideRefs"]);
    assert!(review().get("imageError").is_none());
    assert!(listed().get("imageError").is_none());
}

#[test]
fn an_approval_gives_up_on_a_slow_publication_and_refuses_a_second_one_meanwhile() {
    let d = tempfile_dir("proof-slow-git");
    script(
        &d.join("bin"),
        "git",
        "case \" $* \" in\n*\" fetch \"*overseer-proofs*) echo $$ >> \"$0.pids\"; exec sleep 6;;\n*\" push \"*) echo $$ >> \"$0.pids\"; exec sleep 300;;\nesac\nexec /usr/bin/git \"$@\"",
    );
    let path = format!(
        "{}:{}/tests/stubs:/usr/bin:/bin",
        d.join("bin").display(),
        env!("CARGO_MANIFEST_DIR")
    );
    let (app, id, base, bare) = app_with_env(
        "proof-slow-git",
        &shooter(&d),
        true,
        &[("PATH", &path), ("SB_GH_PRIVATE", "false")],
    );
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    let term = start_in_place(&app, &id);
    let mut ws = app.ws(&term);
    read_until(&mut ws, "❯");
    let pids = || std::fs::read_to_string(d.join("bin/git.pids")).unwrap_or_default();
    let t = std::time::Instant::now();
    std::thread::scope(|s| {
        let first = s.spawn(|| approve(&app, &id));
        common::wait(|| !pids().is_empty());
        for body in [
            json!({"action": "approve", "approvePr": true, "merge": false}),
            json!({"action": "reject", "message": "not yet"}),
        ] {
            let (code, v) = app.req("POST", &format!("/v1/tasks/{id}/review"), body);
            assert_eq!(
                (code, v["error"].as_str().unwrap()),
                (
                    409,
                    "another review of this task is still running; try again in a moment"
                )
            );
        }
        first.join().unwrap();
    });
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
    read_until(&mut ws, "longer than 15 s");
    let pids = pids();
    assert_eq!(pids.lines().count(), 2, "{pids}");
    for p in pids.lines() {
        assert!(!Path::new("/proc").join(p).exists(), "{p} still runs");
    }
    assert_eq!(branches(&bare), "");
    let v = app.ok("GET", &format!("{base}?pr=1"), Value::Null);
    let said = v["imageError"].as_str().unwrap();
    assert!(said.contains("longer than 15 s"), "{said}");
}

fn publishing_slowly(tag: &str) -> (App, String, PathBuf) {
    let d = tempfile_dir(tag);
    script(
        &d.join("bin"),
        "git",
        "case \" $* \" in\n*\" fetch \"*overseer-proofs*) touch \"$0.on\"; sleep 3;;\nesac\nexec /usr/bin/git \"$@\"",
    );
    let path = format!(
        "{}:{}/tests/stubs:/usr/bin:/bin",
        d.join("bin").display(),
        env!("CARGO_MANIFEST_DIR")
    );
    let (app, id, base, _bare) = app_with_env(
        tag,
        &shooter(&d),
        true,
        &[("PATH", &path), ("SB_GH_PRIVATE", "false")],
    );
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    start_in_place(&app, &id);
    set_status(&app, &id, "in_testing");
    (app, id, d)
}

fn set_status(app: &App, id: &str, status: &str) {
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{id}"),
        json!({"status": status}),
    );
}

#[test]
fn a_task_moved_while_its_images_are_published_is_not_approved() {
    for (to, why) in [("completed", "ended while"), ("pending", "was moved while")] {
        let (app, id, d) = publishing_slowly(&format!("proof-{to}"));
        std::thread::scope(|s| {
            let first = s.spawn(|| {
                app.req(
                    "POST",
                    &format!("/v1/tasks/{id}/review"),
                    json!({"action": "approve", "approvePr": true, "merge": false}),
                )
            });
            common::wait(|| d.join("bin/git.on").exists());
            set_status(&app, &id, to);
            let (code, v) = first.join().unwrap();
            assert_eq!(code, 409, "{v}");
            assert!(v["error"].as_str().unwrap().contains(why), "{v}");
        });
        assert_eq!(app.task(&id)["status"], to);
    }
}

#[test]
fn changes_requested_during_an_approval_are_refused_and_stay_pending() {
    changes_requested_during_an_approval("proof-changes", "in_testing");
}

#[test]
fn changes_requested_during_the_approval_of_a_working_task_are_refused_too() {
    changes_requested_during_an_approval("proof-changes-busy", "in_progress");
}

fn changes_requested_during_an_approval(name: &str, status: &str) {
    let (app, id, d) = publishing_slowly(name);
    set_status(&app, &id, status);
    let wt = app.fx.base.join("proj").canonicalize().unwrap();
    let changes = json!({"worktree": wt, "kind": "request_changes", "body": "fix this first"});
    std::thread::scope(|s| {
        let first = s.spawn(|| {
            app.req(
                "POST",
                &format!("/v1/tasks/{id}/review"),
                json!({"action": "approve", "approvePr": true, "merge": false}),
            )
        });
        common::wait(|| d.join("bin/git.on").exists());
        let (code, v) = app.req("POST", "/v1/review/submit", changes);
        assert_eq!(code, 409, "{v}");
        assert!(
            v["error"].as_str().unwrap().contains("still running"),
            "{v}"
        );
        let (code, v) = first.join().unwrap();
        assert_eq!(code, 200, "{v}");
    });
    assert_eq!(app.task(&id)["status"], "completed");
}

#[test]
fn a_task_moved_during_its_commit_stays_where_it_was_moved() {
    let (app, id, d) = publishing_slowly("proof-commit");
    let proj = app.fx.base.join("proj");
    git(&proj, &["config", "user.email", "a@b.c"]);
    git(&proj, &["config", "user.name", "n"]);
    let on = d.join("hook-on");
    script(
        &proj.join(".git/hooks"),
        "pre-commit",
        &format!("touch {}; sleep 3", on.display()),
    );
    std::fs::write(proj.join("x"), "x").unwrap();
    std::thread::scope(|s| {
        let commit = s.spawn(|| {
            app.req(
                "POST",
                &format!("/v1/tasks/{id}/review"),
                json!({"action": "commit"}),
            )
        });
        common::wait(|| on.exists() || commit.is_finished());
        set_status(&app, &id, "pending");
        let (code, v) = commit.join().unwrap();
        assert_eq!(code, 200, "{v}");
        assert!(v["commit"].is_string(), "{v}");
        assert_eq!(v["task"]["status"], "pending");
    });
    assert_eq!(app.task(&id)["status"], "pending");
}

#[test]
fn approving_without_a_pull_request_step_publishes_nothing() {
    let d = tempfile_dir("proof-pr-plain");
    let (app, id, base, bare) = app_with_remote("proof-pr-plain", &shooter(&d), true);
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    app.ok(
        "POST",
        &format!("/v1/tasks/{id}/review"),
        json!({"action": "approve", "approvePr": false, "merge": false}),
    );
    assert_eq!(branches(&bare), "");
}

#[test]
fn proof_images_stay_off_the_forge_until_the_user_opts_in() {
    let d = tempfile_dir("proof-pr-off");
    let (app, id, base, bare) = app_with_remote("proof-pr-off", &shooter(&d), true);
    assert_eq!(
        app.ok("GET", "/v1/proofs/pr-images", Value::Null)["value"],
        false
    );
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    start_in_place(&app, &id);
    approve(&app, &id);
    let v = app.ok("GET", &format!("{base}?pr=1"), Value::Null);
    assert!(!v["markdown"].as_str().unwrap().contains("!["), "{v}");
    assert!(v["proofs"][0].get("rawUrl").is_none());
    assert!(git(&bare, &["branch", "--list"]).trim().is_empty());
}

#[test]
fn opted_in_proof_images_are_pushed_to_the_orphan_branch_and_embedded() {
    let d = tempfile_dir("proof-pr-on");
    let (app, id, base, bare) = app_with_remote("proof-pr-on", &shooter(&d), true);
    let (c, v) = app.req("PUT", "/v1/proofs/pr-images", json!({"value": "yes"}));
    assert_eq!(
        (c, v["error"].as_str()),
        (400, Some("value must be a boolean"))
    );
    assert_eq!(
        app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}))["value"],
        true
    );
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    let first = app.ok("POST", &base, json!({"path": f, "name": "home"}));
    start_in_place(&app, &id);
    approve(&app, &id);
    let plain = app.ok("GET", &base, Value::Null);
    assert!(!plain["markdown"].as_str().unwrap().contains("!["));
    let v = app.ok("GET", &format!("{base}?pr=1"), Value::Null);
    let file = first["file"].as_str().unwrap();
    let raw = format!("https://raw.example/ov/{id}/{file}");
    assert!(
        v["markdown"]
            .as_str()
            .unwrap()
            .contains(&format!("![home]({raw})")),
        "{v}"
    );
    assert!(v.get("imageError").is_none(), "{v}");
    assert!(
        git(&bare, &["ls-tree", "-r", "--name-only", "overseer-proofs"])
            .lines()
            .any(|l| l == format!("{id}/{file}"))
    );
    assert_eq!(
        git(&bare, &["rev-list", "--count", "overseer-proofs"]).trim(),
        "1"
    );
    assert_eq!(
        git(&bare, &["log", "-1", "--format=%P", "overseer-proofs"]).trim(),
        ""
    );

    approve(&app, &id);
    assert_eq!(
        git(&bare, &["rev-list", "--count", "overseer-proofs"]).trim(),
        "1"
    );

    let second = app.ok("POST", &base, json!({"path": f, "name": "again"}));
    approve(&app, &id);
    assert_eq!(
        git(&bare, &["rev-list", "--count", "overseer-proofs"]).trim(),
        "2"
    );
    let tree = git(&bare, &["ls-tree", "-r", "--name-only", "overseer-proofs"]);
    assert!(
        tree.contains(file) && tree.contains(second["file"].as_str().unwrap()),
        "{tree}"
    );
}

#[test]
fn publishing_again_after_a_lost_marker_succeeds_and_concurrent_calls_agree() {
    let d = tempfile_dir("proof-pr-again");
    let (app, id, base, bare) = app_with_remote("proof-pr-again", &shooter(&d), true);
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    let p = app.ok("POST", &base, json!({"path": f, "name": "home"}));
    let meta = app
        .fx
        .state
        .join("proofs")
        .join(&id)
        .join(format!("{}.json", p["id"].as_str().unwrap()));
    let url = format!("{base}?pr=1");
    start_in_place(&app, &id);
    approve(&app, &id);
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&meta).unwrap()).unwrap();
    m.as_object_mut().unwrap().remove("published");
    std::fs::write(&meta, m.to_string()).unwrap();
    approve(&app, &id);
    let v = app.ok("GET", &url, Value::Null);
    assert!(v.get("imageError").is_none(), "{v}");
    assert!(v["markdown"].as_str().unwrap().contains("!["));
    assert_eq!(
        git(&bare, &["rev-list", "--count", "overseer-proofs"]).trim(),
        "1"
    );

    app.ok("POST", &base, json!({"path": f, "name": "next"}));
    let codes = std::thread::scope(|s| {
        let ask = || {
            app.req(
                "POST",
                &format!("/v1/tasks/{id}/review"),
                json!({"action": "approve", "approvePr": true, "merge": false}),
            )
            .0
        };
        [s.spawn(ask), s.spawn(ask)].map(|h| h.join().unwrap())
    });
    assert!(
        codes.contains(&200) && codes.iter().all(|c| [200, 409].contains(c)),
        "{codes:?}"
    );
    let v = app.ok("GET", &url, Value::Null);
    assert!(v.get("imageError").is_none(), "{v}");
    assert_eq!(v["markdown"].as_str().unwrap().matches("![").count(), 2);
    assert_eq!(
        git(&bare, &["rev-list", "--count", "overseer-proofs"]).trim(),
        "2"
    );
}

#[test]
fn a_proof_deleted_during_a_publish_stays_deleted() {
    let d = tempfile_dir("proof-pr-race");
    let (app, id, base, bare) = app_with_remote("proof-pr-race", &shooter(&d), true);
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, b"x").unwrap();
    let gone = app.ok("POST", &base, json!({"path": f, "name": "gone"}));
    let kept = app.ok("POST", &base, json!({"path": f, "name": "kept"}));
    let gone = gone["id"].as_str().unwrap();
    let started = d.join("started");
    let go = d.join("go");
    script(
        &bare.join("hooks"),
        "pre-receive",
        &format!(
            "touch {}; while [ ! -e {} ]; do sleep 0.05; done",
            started.display(),
            go.display()
        ),
    );
    std::thread::scope(|s| {
        let publish = s.spawn(|| app.ok("GET", &format!("{base}?pr=1"), Value::Null));
        while !started.exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        app.ok("DELETE", &format!("{base}/{gone}"), Value::Null);
        std::fs::write(&go, "").unwrap();
        let v = publish.join().unwrap();
        assert_eq!(v["proofs"].as_array().unwrap().len(), 1, "{v}");
        assert!(!v["markdown"].as_str().unwrap().contains("gone"), "{v}");
    });
    let list = app.ok("GET", &base, Value::Null);
    assert_eq!(list["proofs"].as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list["proofs"][0]["id"], kept["id"]);
    let dir = app.fx.state.join("proofs").join(&id);
    assert!(!dir.join(format!("{gone}.json")).exists());
}

#[test]
fn publishing_uses_the_git_config_of_the_task_repository() {
    let d = tempfile_dir("proof-pr-cfg");
    let (app, id, base, bare) = app_with_remote("proof-pr-cfg", &shooter(&d), true);
    let proj = app.fx.base.join("proj");
    git(
        &proj,
        &["remote", "set-url", "origin", "fake://remote/x.git"],
    );
    git(
        &proj,
        &[
            "config",
            &format!("url.{}.insteadOf", bare.display()),
            "fake://remote/x.git",
        ],
    );
    git(&proj, &["config", "init.defaultObjectFormat", "sha256"]);
    git(&proj, &["config", "core.splitIndex", "true"]);
    git(&proj, &["config", "feature.manyFiles", "true"]);
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    start_in_place(&app, &id);
    approve(&app, &id);
    let v = app.ok("GET", &format!("{base}?pr=1"), Value::Null);
    assert!(v.get("imageError").is_none(), "{v}");
    assert_eq!(
        git(&bare, &["rev-list", "--count", "overseer-proofs"]).trim(),
        "1"
    );
    let files = git(&bare, &["ls-tree", "-r", "--name-only", "overseer-proofs"]);
    assert_eq!(files.lines().count(), 1, "{files}");
    assert!(git(&proj, &["for-each-ref", "refs/overseer"])
        .trim()
        .is_empty());
}

#[test]
fn a_remote_that_cannot_host_images_leaves_a_text_only_markdown_and_says_why() {
    let d = tempfile_dir("proof-pr-bad");
    let (app, id, base, _bare) = app_with_remote("proof-pr-bad", &shooter(&d), false);
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    let term = start_in_place(&app, &id);
    let mut ws = app.ws(&term);
    read_until(&mut ws, "❯");
    approve(&app, &id);
    read_until(&mut ws, "no origin remote");
    let v = app.ok("GET", &format!("{base}?pr=1"), Value::Null);
    assert!(v["imageError"].is_string(), "{v}");
    assert!(v["markdown"].as_str().unwrap().contains("- **home**"));
    assert!(!v["markdown"].as_str().unwrap().contains("!["));
}

#[test]
fn thumbnails_are_small_and_the_strip_never_loads_a_full_file() {
    let d = tempfile_dir("proof-thumb");
    let (app, _id, base) = app("proof-thumb", &shooter(&d));
    let big = d.join("big.png");
    std::fs::write(&big, media("png", 1024 * 1024)).unwrap();
    let mut thumbs = 0usize;
    for i in 0..5 {
        let v = app.ok("POST", &base, json!({"path": big, "name": format!("p{i}")}));
        assert_eq!(v["thumb"], true, "{v}");
        let pid = v["id"].as_str().unwrap();
        let t = app.ok("GET", &format!("{base}/{pid}/thumb"), Value::Null);
        assert_eq!(t["mime"], "image/png");
        thumbs += t["data"].as_str().unwrap().len();
    }
    assert!(thumbs < 5 * 2048, "thumbnails cost {thumbs} bytes");
    assert!(
        thumbs * 100 < 5 * 1024 * 1024,
        "strip transfers {thumbs} bytes"
    );
}

fn dom_shooter(dir: &Path, reply: &str) -> PathBuf {
    script(
        dir,
        "dom",
        &format!(
            "for a in \"$@\"; do case $a in --dump-dom) echo '{reply}'; exit 0;; esac; done\nexit 1"
        ),
    )
}

#[test]
fn a_thumbnail_is_a_small_jpeg_the_browser_drew() {
    let d = tempfile_dir("proof-thumb-jpg");
    let reply = "<html><body><pre id=\"o\">OVERSEER-THUMB:data:image/jpeg;base64,/9j/4AAQSkZJRgABAQ==</pre></body></html>";
    let (app, id, base) = app("proof-thumb-jpg", &dom_shooter(&d, reply));
    let big = d.join("big.png");
    std::fs::write(&big, media("png", 1024 * 1024)).unwrap();
    let v = app.ok("POST", &base, json!({"path": big, "name": "p"}));
    assert_eq!(v["thumb"], true, "{v}");
    let pid = v["id"].as_str().unwrap();
    let t = app.ok("GET", &format!("{base}/{pid}/thumb"), Value::Null);
    assert_eq!(t["mime"], "image/jpeg", "{t}");
    assert!(t["data"].as_str().unwrap().starts_with("/9j/"));
    let dir = app.fx.state.join("proofs").join(&id);
    assert!(dir.join(format!("{pid}.thumb.jpg")).is_file());
    assert!(!dir.join(format!("{pid}.thumb.png")).exists());
    app.ok("DELETE", &format!("{base}/{pid}"), Value::Null);
    assert!(!dir.join(format!("{pid}.thumb.jpg")).exists());
}

#[test]
fn a_garbled_browser_reply_falls_back_to_a_png_thumbnail() {
    let d = tempfile_dir("proof-thumb-fallback");
    let png = "\\211PNG\\r\\n\\032\\n0000";
    let b = script(
        &d,
        "mixed",
        &format!(
            "for a in \"$@\"; do case $a in --dump-dom) echo 'nothing here'; exit 0;; --screenshot=*) out=${{a#--screenshot=}};; esac; last=$a; done\ncp \"${{last#file://}}\" \"$0.page\"\nprintf '{png}' > \"$out\""
        ),
    );
    let (app, _id, base) = app("proof-thumb-fallback", &b);
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    let v = app.ok("POST", &base, json!({"path": f, "name": "p"}));
    assert_eq!(v["thumb"], true, "{v}");
    let t = app.ok(
        "GET",
        &format!("{base}/{}/thumb", v["id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(t["mime"], "image/png", "{t}");
    let page = std::fs::read_to_string(d.join("mixed.page")).unwrap();
    assert!(page.contains("<img src=\"file://"), "{page}");
    assert!(!page.contains("canvas"), "{page}");
}

#[test]
fn a_failing_browser_is_launched_once_and_leaves_no_thumbnail() {
    let d = tempfile_dir("proof-thumb-once");
    let b = script(&d, "boom", "echo x >> \"$0.count\"\nexit 1");
    let (app, id, base) = app("proof-thumb-once", &b);
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    let v = app.ok("POST", &base, json!({"path": f, "name": "p"}));
    assert!(v.get("thumb").is_none(), "{v}");
    let n = std::fs::read_to_string(d.join("boom.count")).unwrap();
    assert_eq!(n.lines().count(), 1, "{n}");
    let dir = app.fx.state.join("proofs").join(&id);
    let pid = v["id"].as_str().unwrap();
    assert!(!dir.join(format!("{pid}.thumb.jpg")).exists());
    assert!(!dir.join(format!("{pid}.thumb.png")).exists());
}

#[test]
fn a_thumbnail_made_before_jpeg_thumbnails_is_still_served() {
    let d = tempfile_dir("proof-thumb-legacy");
    let (app, id, base) = app("proof-thumb-legacy", &shooter(&d));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    let v = app.ok("POST", &base, json!({"path": f, "name": "p"}));
    let pid = v["id"].as_str().unwrap();
    let dir = app.fx.state.join("proofs").join(&id);
    assert!(dir.join(format!("{pid}.thumb.png")).is_file());
    let t = app.ok("GET", &format!("{base}/{pid}/thumb"), Value::Null);
    assert_eq!(t["mime"], "image/png");
    assert!(t["data"].as_str().unwrap().starts_with("iVBOR"));
}

#[test]
fn without_a_thumbnail_small_files_serve_themselves_and_big_ones_have_none() {
    let d = tempfile_dir("proof-nothumb");
    let (app, _id, base) = app("proof-nothumb", &d.join("absent"));
    let small = d.join("s.png");
    std::fs::write(&small, media("png", 12)).unwrap();
    let big = d.join("b.png");
    std::fs::write(&big, media("png", 200 * 1024)).unwrap();
    let clip = d.join("c.webm");
    std::fs::write(&clip, media("webm", 16)).unwrap();
    let s = app.ok("POST", &base, json!({"path": small}));
    let b = app.ok("POST", &base, json!({"path": big}));
    let c = app.ok("POST", &base, json!({"path": clip}));
    assert!(s.get("thumb").is_none());
    let t = app.ok(
        "GET",
        &format!("{base}/{}/thumb", s["id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(t["data"], "iVBORw0KGgoAAAAA");
    for p in [&b, &c] {
        let t = app.ok(
            "GET",
            &format!("{base}/{}/thumb", p["id"].as_str().unwrap()),
            Value::Null,
        );
        assert_eq!(t["none"], true);
        assert!(t.get("data").is_none());
    }
    assert_eq!(
        app.req("GET", &format!("{base}/nope/thumb"), Value::Null).0,
        404
    );
    let pid = s["id"].as_str().unwrap();
    app.ok("DELETE", &format!("{base}/{pid}"), Value::Null);
    assert_eq!(
        app.req("GET", &format!("{base}/{pid}/thumb"), Value::Null)
            .0,
        404
    );
}

#[test]
fn the_sweep_keeps_the_proofs_of_live_tasks_however_old() {
    let d = tempfile_dir("proof-sweep");
    let (app, id, base) = app("proof-sweep", &shooter(&d));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f}));
    let root = app.fx.state.join("proofs");
    let orphan = root.join("gone-task");
    std::fs::create_dir_all(&orphan).unwrap();
    let year = std::time::SystemTime::now() + std::time::Duration::from_secs(400 * 24 * 3600);
    overseer::proof::sweep(&app.fx.state, year);
    assert!(root.join(&id).join("..").join(&id).is_dir());
    assert_eq!(
        app.ok("GET", &base, Value::Null)["proofs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!orphan.exists());
}

#[test]
fn every_task_deletion_goes_through_the_shared_helper_that_purges_files() {
    let mut hits = vec![];
    for e in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))
        .unwrap()
        .flatten()
    {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "rs") {
            let body = std::fs::read_to_string(&p).unwrap();
            let sql = body.matches("DELETE FROM tasks WHERE").count();
            if sql > 0 {
                hits.push((p.file_name().unwrap().to_string_lossy().into_owned(), sql));
            }
        }
    }
    assert_eq!(hits, vec![("tasks.rs".to_string(), 1)], "{hits:?}");
}

#[test]
fn the_daemon_rejects_every_shared_validation_case_with_the_exact_message() {
    let d = tempfile_dir("proof-fixture");
    let (app, _id, base) = app("proof-fixture", &shooter(&d));
    let cases: Value =
        serde_json::from_str(include_str!("fixtures/proof-validation.json")).unwrap();
    for (route, target) in [
        ("attach", base.clone()),
        ("capture", format!("{base}/capture")),
    ] {
        for c in cases[route].as_array().unwrap() {
            let (code, v) = app.req("POST", &target, c["body"].clone());
            assert_eq!(
                code,
                c["status"].as_u64().unwrap() as u16,
                "{route} {c}: {v}"
            );
            assert_eq!(v["error"], c["error"], "{route} {c}");
        }
    }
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
            for s in l2.incoming().flatten().take(16) {
                let mut s = s;
                let mut b = [0u8; 1024];
                let _ = s.read(&mut b);
                let body = "<html><style>:root{color-scheme:light dark}body{background:#fff}@media(prefers-color-scheme:dark){body{background:#000}}</style><body></body></html>";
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
    assert_eq!(v["thumb"], true, "{v}");
    let t = app.ok(
        "GET",
        &format!("/v1/tasks/{id}/proofs/{}/thumb", v["id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(t["mime"], "image/jpeg", "{t}");
    assert!(t["data"].as_str().unwrap().starts_with("/9j/"));
    assert!(t["data"].as_str().unwrap().len() < 60_000);

    let shot = |theme: Option<&str>| {
        let mut body = json!({"url": url, "width": 400, "height": 300});
        if let Some(t) = theme {
            body["theme"] = json!(t);
        }
        let v = app.ok("POST", &format!("/v1/tasks/{id}/proofs/capture"), body);
        let f = app.ok(
            "GET",
            &format!("/v1/tasks/{id}/proofs/{}", v["id"].as_str().unwrap()),
            Value::Null,
        );
        f["data"].clone()
    };
    let (light, dark) = (shot(Some("light")), shot(Some("dark")));
    assert_ne!(light, dark);
    assert_eq!(shot(None), light);
    assert_eq!(first_pixel(&light), 255);
    assert_eq!(first_pixel(&dark), 0);
}

fn first_pixel(data: &Value) -> u8 {
    const READ: &str = "import sys,base64,zlib,struct
b=base64.b64decode(sys.argv[1]);z=b'';i=8
while i<len(b):
    n=struct.unpack('>I',b[i:i+4])[0]
    if b[i+4:i+8]==b'IDAT': z+=b[i+8:i+8+n]
    i+=n+12
print(zlib.decompress(z)[1])";
    let out = std::process::Command::new("python3")
        .args(["-Ic", READ, data.as_str().unwrap()])
        .output()
        .unwrap();
    String::from_utf8(out.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

fn publish_with(tag: &str, private: Option<&str>, opted_in: bool) -> (Value, Value, PathBuf) {
    let d = tempfile_dir(tag);
    let (app, id, base, bare) = app_with_gh(tag, &shooter(&d), true, private);
    if opted_in {
        app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    }
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    start_in_place(&app, &id);
    approve(&app, &id);
    let pr = app.ok("GET", &format!("{base}?pr=1"), Value::Null);
    let plain = app.ok("GET", &base, Value::Null);
    (plain, pr, bare)
}

#[test]
fn a_private_repository_is_never_published_to_and_the_ui_is_told() {
    let (plain, pr, bare) = publish_with("proof-private", Some("true"), true);
    assert_eq!(plain["privateRepo"], true, "{plain}");
    assert_eq!(pr["privateRepo"], true, "{pr}");
    assert!(
        pr["imageError"].as_str().unwrap().contains("private"),
        "{pr}"
    );
    assert!(!pr["markdown"].as_str().unwrap().contains("!["));
    assert!(pr["markdown"].as_str().unwrap().contains("- **home**"));
    assert!(pr["proofs"][0].get("rawUrl").is_none());
    assert!(git(&bare, &["branch", "--list"]).trim().is_empty());
}

#[test]
fn a_public_repository_or_an_unreadable_answer_still_publishes() {
    for (tag, private) in [
        ("proof-public", Some("false")),
        ("proof-garbage", Some("garbage")),
        ("proof-nogh", None),
    ] {
        let (plain, pr, bare) = publish_with(tag, private, true);
        assert!(plain.get("privateRepo").is_none(), "{tag} {plain}");
        assert!(pr.get("privateRepo").is_none(), "{tag} {pr}");
        assert!(pr.get("imageError").is_none(), "{tag} {pr}");
        assert!(pr["markdown"].as_str().unwrap().contains("!["), "{tag}");
        assert!(
            !git(&bare, &["branch", "--list"]).trim().is_empty(),
            "{tag}"
        );
    }
}

#[test]
fn the_privacy_warning_waits_for_the_opt_in() {
    let (plain, pr, _bare) = publish_with("proof-private-off", Some("true"), false);
    assert!(plain.get("privateRepo").is_none(), "{plain}");
    assert!(pr.get("privateRepo").is_none(), "{pr}");
    assert!(pr.get("imageError").is_none(), "{pr}");
}

#[test]
fn an_organizer_that_cannot_start_leaves_no_task_and_no_files_behind() {
    let d = tempfile_dir("proof-organize");
    let (app, id, base) = app("proof-organize", &shooter(&d));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "keep"}));
    let gone = std::env::temp_dir().join(format!("proof-org-gone-{}", std::process::id()));
    std::fs::create_dir_all(&gone).unwrap();
    git(&gone, &["init", "-q"]);
    let other = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Other", "project": gone}),
    );
    let project = other["project"].as_str().unwrap().to_string();
    std::fs::remove_dir_all(&gone).unwrap();
    let before = app.ok("GET", "/v1/tasks", Value::Null);
    let (code, v) = app.req("POST", "/v1/tasks/organize", json!({"project": project}));
    assert!(code >= 400, "{code} {v}");
    let after = app.ok("GET", "/v1/tasks", Value::Null);
    assert_eq!(
        before.as_array().unwrap().len(),
        after.as_array().unwrap().len(),
        "{after}"
    );
    let dirs: Vec<String> = std::fs::read_dir(app.fx.state.join("proofs"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(dirs, vec![id.clone()], "{dirs:?}");
    assert_eq!(
        app.ok("GET", &base, Value::Null)["proofs"][0]["name"],
        "keep"
    );
}

#[test]
fn listing_proofs_never_waits_for_gh_and_learns_the_answer_in_the_background() {
    let d = tempfile_dir("proof-slow-gh");
    let (app, _id, base, _bare) = app_with_env(
        "proof-slow-gh",
        &shooter(&d),
        true,
        &[("SB_GH_PRIVATE", "true"), ("SB_GH_SLOW", "2")],
    );
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.png");
    std::fs::write(&f, media("png", 16)).unwrap();
    app.ok("POST", &base, json!({"path": f, "name": "home"}));
    let t = std::time::Instant::now();
    let first = app.ok("GET", &base, Value::Null);
    assert!(
        t.elapsed() < Duration::from_millis(1500),
        "{:?}",
        t.elapsed()
    );
    assert!(first.get("privateRepo").is_none(), "{first}");
    let pr = format!("{base}?pr=1");
    let waiting = app.ok("GET", &pr, Value::Null);
    let said = waiting["imageError"].as_str().unwrap();
    assert!(
        said.contains("still checking") && !said.contains("approves"),
        "{said}"
    );
    let mut seen = false;
    for _ in 0..60 {
        if app.ok("GET", &base, Value::Null)["privateRepo"] == true {
            seen = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(seen, "the answer never arrived");
    let after = app.ok("GET", &pr, Value::Null);
    assert!(
        after["imageError"].as_str().unwrap().contains("private,"),
        "{after}"
    );
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn noise_png(w: u32, h: u32) -> Vec<u8> {
    let mut raw = Vec::new();
    let mut x = 0x1234_5678u32;
    for _ in 0..h {
        raw.resize(raw.len() + 1, 0);
        for _ in 0..w * 3 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            raw.push((x >> 8) as u8);
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(c) = chunks.next() {
        z.push(u8::from(chunks.peek().is_none()));
        z.extend_from_slice(&(c.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &v in &raw {
        a = (a + v as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&(b << 16 | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut t = kind.to_vec();
        t.extend_from_slice(body);
        out.extend_from_slice(&t);
        out.extend_from_slice(&crc32(&t).to_be_bytes());
    };
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

#[test]
fn a_real_browser_keeps_the_thumbnail_of_a_worst_case_image_under_60_kb() {
    let Some(root) = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".cache/ms-playwright")))
        .filter(|p| p.is_dir())
    else {
        return;
    };
    if !std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("chromium-"))
    {
        return;
    }
    let app = App::with_env(
        "proof-noise",
        json!({"autoConcurrency": 0}),
        &[("PLAYWRIGHT_BROWSERS_PATH", root.to_str().unwrap())],
    );
    let wt = app.fx.base.join("p");
    std::fs::create_dir_all(&wt).unwrap();
    git(&wt, &["init", "-q"]);
    let id = app.ok("POST", "/v1/tasks", json!({"title": "t", "project": wt}))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let f = wt.join("noise.png");
    std::fs::write(&f, noise_png(480, 304)).unwrap();
    let base = format!("/v1/tasks/{id}/proofs");
    let v = app.ok("POST", &base, json!({"path": f, "name": "noise"}));
    assert_eq!(v["thumb"], true, "{v}");
    let t = app.ok(
        "GET",
        &format!("{base}/{}/thumb", v["id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(t["mime"], "image/jpeg", "{t}");
    let bytes = t["data"].as_str().unwrap().len() / 4 * 3;
    assert!(bytes > 1000 && bytes < 60_000, "{bytes}");
}

#[test]
fn publishing_images_leaves_the_hooks_and_filters_of_the_repository_alone() {
    let d = tempfile_dir("proof-pr-hooks");
    let (app, id, base, bare) = app_with_remote("proof-pr-hooks", &shooter(&d), true);
    let proj = app.fx.base.join("proj");
    let mark = d.join("ran");
    for hook in ["pre-push", "reference-transaction"] {
        let p = proj.join(".git/hooks").join(hook);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, format!("#!/bin/sh\necho ran >> '{}'\n", mark.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(&proj, &["config", "filter.other.clean", "tr a-z A-Z"]);
    std::fs::write(proj.join(".gitattributes"), "*.gif filter=other\n").unwrap();
    app.ok("PUT", "/v1/proofs/pr-images", json!({"value": true}));
    let f = d.join("a.gif");
    std::fs::write(&f, b"GIF89a pixels").unwrap();
    let p = app.ok("POST", &base, json!({"path": f, "name": "home"}));
    start_in_place(&app, &id);
    approve(&app, &id);
    let v = app.ok("GET", &format!("{base}?pr=1"), Value::Null);
    assert!(v.get("imageError").is_none(), "{v}");
    let blob = format!("overseer-proofs:{id}/{}", p["file"].as_str().unwrap());
    assert_eq!(git(&bare, &["show", &blob]), "GIF89a pixels");
    assert!(!mark.exists());
}
