#![cfg(target_os = "linux")]
mod common;

use common::{wait, App};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

fn script_ext(app: &App, body: &str, edit: impl Fn(&mut Value)) {
    let src = app.fx.base.join("src-script");
    std::fs::create_dir_all(&src).unwrap();
    let mut m = json!({
        "id": "script", "name": "Script", "version": "0.1.0", "api": 1,
        "runtime": "native", "entry": "run.sh", "capabilities": ["lines.read", "notify"],
        "commands": [{"id": "go", "title": "Go"}],
    });
    edit(&mut m);
    std::fs::write(src.join("overseer-extension.json"), m.to_string()).unwrap();
    let bin = src.join("run.sh");
    std::fs::write(&bin, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    app.ok("POST", "/v1/extensions/script/enable", Value::Null);
}

fn children(pid: u32) -> Vec<u32> {
    let mut out = vec![];
    for t in std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .flatten()
    {
        if let Ok(c) = std::fs::read_to_string(t.path().join("children")) {
            out.extend(c.split_whitespace().filter_map(|p| p.parse::<u32>().ok()));
        }
    }
    out
}

fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|s| !s.rsplit(") ").next().unwrap_or("").starts_with('Z'))
        .unwrap_or(false)
}

#[test]
fn killing_the_daemon_with_kill_9_leaves_no_extension_process() {
    let mut app = App::new("ext-orphan", json!({"autoConcurrency": 0}));
    script_ext(
        &app,
        "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}'\nexec sleep 300\n",
        |m| m["events"] = json!([]),
    );
    app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let pid = app.daemon_pid();
    let kids = children(pid);
    assert_eq!(kids.len(), 1, "{kids:?}");
    let child = kids[0];
    assert!(alive(child));
    app.crash_and_restart();
    wait(|| !alive(child));
}

#[test]
fn an_event_extension_with_a_slow_steady_rhythm_is_not_respawned_for_every_event() {
    let app = App::with_env(
        "ext-churn",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_EXT_IDLE_MS", "600")],
    );
    script_ext(
        &app,
        "echo s >> \"$OVERSEER_EXT_DATA/starts\"\nwhile read l; do case \"$l\" in *'\"method\":\"initialize\"'*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}';; *shutdown*) exit 0;; esac; done\n",
        |m| m["events"] = json!(["workspace.deleted"]),
    );
    let dir = app.fx.base.join("w");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..8 {
        let w = app.ok(
            "POST",
            "/v1/workspaces",
            json!({"name": format!("w{i}"), "path": dir}),
        );
        let id = w["id"].as_str().unwrap().to_string();
        app.ok("DELETE", &format!("/v1/workspaces/{id}"), Value::Null);
        std::thread::sleep(Duration::from_millis(1000));
    }
    let starts = std::fs::read_to_string(app.fx.state.join("extension-data/script/starts"))
        .unwrap_or_default()
        .lines()
        .count();
    assert!((1..=3).contains(&starts), "{starts} starts for 8 events");
}

#[test]
fn an_extension_hammering_host_lines_is_rate_limited_with_a_clear_error() {
    let app = App::new("ext-rate", json!({"autoConcurrency": 0}));
    script_ext(
        &app,
        "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\ni=0\nwhile [ $i -lt 30 ]; do echo \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":$((100+i)),\\\"method\\\":\\\"host/lines\\\",\\\"params\\\":{}}\"; i=$((i+1)); done\nlimited=0\ni=0\nwhile [ $i -lt 30 ]; do read r; case \"$r\" in *'rate limit'*) limited=$((limited+1));; esac; i=$((i+1)); done\necho \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":2,\\\"result\\\":{\\\"limited\\\":$limited}}\"\n",
        |m| m["events"] = json!([]),
    );
    let v = app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let limited = v["result"]["limited"].as_u64().unwrap();
    assert!(limited >= 15, "{v}");
    assert!(limited < 30, "the first calls go through: {v}");
}

const RATE_SCRIPT: &str = "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\ni=0\nwhile [ $i -lt 30 ]; do echo \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":$((100+i)),\\\"method\\\":\\\"host/lines\\\",\\\"params\\\":{}}\"; i=$((i+1)); done\nlimited=0\ni=0\nwhile [ $i -lt 30 ]; do read r; case \"$r\" in *'rate limit'*) limited=$((limited+1));; esac; i=$((i+1)); done\necho \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":2,\\\"result\\\":{\\\"limited\\\":$limited}}\"\nexit 0\n";

#[test]
fn a_respawned_extension_does_not_get_a_fresh_rate_limit() {
    let app = App::new("ext-rate-respawn", json!({"autoConcurrency": 0}));
    script_ext(&app, RATE_SCRIPT, |m| m["events"] = json!([]));
    let first = app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    assert!(first["result"]["limited"].as_u64().unwrap() < 30);
    std::thread::sleep(Duration::from_millis(300));
    let second = app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    assert_eq!(second["result"]["limited"], 30, "{second}");
}

const FORKING: &str = "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\nsleep 7777 </dev/null &\necho $! > \"$OVERSEER_EXT_DATA/gc\"\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}'\nwhile read l; do case \"$l\" in *shutdown*) exit 0;; esac; done\n";

fn grandchild(app: &App) -> u32 {
    std::fs::read_to_string(app.fx.state.join("extension-data/script/gc"))
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[test]
fn a_process_the_extension_started_dies_with_it_after_kill_9_and_a_restart() {
    let mut app = App::new("ext-grandchild", json!({"autoConcurrency": 0}));
    script_ext(&app, FORKING, |m| m["events"] = json!([]));
    app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let gc = grandchild(&app);
    assert!(alive(gc));
    app.crash_and_restart();
    wait(|| !alive(gc));
}

#[test]
fn stopping_an_extension_also_stops_what_it_started_even_if_that_holds_stdout() {
    let app = App::new("ext-grandchild-stop", json!({"autoConcurrency": 0}));
    script_ext(&app, FORKING, |m| m["events"] = json!([]));
    app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let gc = grandchild(&app);
    app.ok("POST", "/v1/extensions/script/disable", Value::Null);
    wait(|| !alive(gc));
}

fn real_wasmtime() -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("wasmtime"))
        .find(|p| p.is_file())
}

fn build_wasm_hello() -> Option<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = root.join("target/wasi-hello");
    let ok = std::process::Command::new(env!("CARGO"))
        .args([
            "build",
            "--offline",
            "--release",
            "--target",
            "wasm32-wasip1",
            "--manifest-path",
        ])
        .arg(root.join("ext/examples/hello/Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .output()
        .ok()?
        .status
        .success();
    ok.then(|| target.join("wasm32-wasip1/release/hello.wasm"))
}

#[test]
fn the_hello_example_runs_sandboxed_under_the_real_wasmtime() {
    let Some(wasmtime) = real_wasmtime() else {
        eprintln!("skipped: no wasmtime on PATH");
        return;
    };
    let Some(wasm) = build_wasm_hello() else {
        eprintln!("skipped: the wasm32-wasip1 target is not installed");
        return;
    };
    let path = format!("{}:/usr/bin:/bin", wasmtime.parent().unwrap().display());
    let app = App::with_env(
        "ext-wasi-real",
        json!({"autoConcurrency": 0}),
        &[("PATH", path.as_str())],
    );
    let src = app.fx.base.join("src-wasi");
    std::fs::create_dir_all(&src).unwrap();
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("ext/examples/hello/overseer-extension.json");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(manifest).unwrap()).unwrap();
    m["runtime"] = json!("wasi");
    m["entry"] = json!("hello.wasm");
    std::fs::write(src.join("overseer-extension.json"), m.to_string()).unwrap();
    std::fs::copy(wasm, src.join("hello.wasm")).unwrap();
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let v = app.ok("POST", "/v1/extensions/hello/commands/greet", json!({}));
    assert_eq!(v["result"]["greeted"], true);
    let v = app.ok(
        "POST",
        "/v1/extensions/hello/tools/echo",
        json!({"arguments": {"text": "wasi"}}),
    );
    assert_eq!(v["text"], "WASI", "{v}");
    let v = app.ok(
        "POST",
        "/v1/extensions/hello/panels/main/action",
        json!({"action": "add", "inputs": {"note": "sandboxed"}}),
    );
    assert_eq!(v["ui"]["children"][3]["items"], json!(["sandboxed"]));
}

const GRACEFUL: &str = "read l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}'\nwhile read l; do :; done\necho bye > \"$OVERSEER_EXT_DATA/graceful\"\nexit 0\n";

const STUBBORN: &str = "trap '' TERM HUP\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}'\nwhile :; do sleep 1; done\n";

#[test]
fn a_hot_upgrade_lets_an_extension_exit_gracefully_and_kills_only_stragglers() {
    let app = App::new("ext-upgrade", json!({"autoConcurrency": 0}));
    script_ext(&app, GRACEFUL, |m| m["events"] = json!([]));
    app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let pid = app.daemon_pid();
    let kids = children(pid);
    assert_eq!(kids.len(), 1, "{kids:?}");
    let (code, r) = app.req(
        "POST",
        "/v1/upgrade",
        json!({"path": common::bin(), "force": true}),
    );
    assert_eq!(code, 202, "{r}");
    wait(|| !alive(kids[0]));
    let marker = app.fx.state.join("extension-data/script/graceful");
    assert!(marker.exists(), "extension was killed instead of stopped");
}

#[test]
fn a_hot_upgrade_kills_an_extension_that_ignores_the_stop_after_a_bounded_wait() {
    let app = App::new("ext-upgrade-stuck", json!({"autoConcurrency": 0}));
    script_ext(&app, STUBBORN, |m| m["events"] = json!([]));
    app.ok("POST", "/v1/extensions/script/commands/go", json!({}));
    let kids = children(app.daemon_pid());
    assert_eq!(kids.len(), 1, "{kids:?}");
    let start = std::time::Instant::now();
    let (code, r) = app.req(
        "POST",
        "/v1/upgrade",
        json!({"path": common::bin(), "force": true}),
    );
    assert_eq!(code, 202, "{r}");
    wait(|| !alive(kids[0]));
    assert!(start.elapsed() < Duration::from_secs(10));
}
