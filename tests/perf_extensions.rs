#![cfg(target_os = "linux")]
mod common;

use common::{wait, App};
use serde_json::{json, Value};
use std::path::Path;

fn threads(pid: u32) -> Vec<String> {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .flatten()
        .filter_map(|t| std::fs::read_to_string(t.path().join("comm")).ok())
        .map(|c| c.trim().to_string())
        .collect()
}

fn ext_threads(pid: u32) -> usize {
    threads(pid)
        .iter()
        .filter(|t| t.starts_with("ext-"))
        .count()
}

fn children(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .flatten()
        .filter(|t| {
            t.file_name().to_string_lossy() == pid.to_string()
                || std::fs::read_to_string(t.path().join("comm"))
                    .is_ok_and(|c| c.trim() == "ovx-spawn")
        })
        .filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok())
        .map(|c| c.split_whitespace().count())
        .sum()
}

fn fds(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .unwrap()
        .count()
}

fn install_with(app: &App, edit: impl Fn(&mut Value)) {
    install(app);
    let path = app
        .fx
        .base
        .join("home/.overseer/extensions/hello/overseer-extension.json");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    edit(&mut m);
    std::fs::write(path, m.to_string()).unwrap();
}

fn install(app: &App) {
    let src = app.fx.base.join("src-hello");
    std::fs::create_dir_all(&src).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::copy(
        root.join("ext/examples/hello/overseer-extension.json"),
        src.join("overseer-extension.json"),
    )
    .unwrap();
    let exe = Path::new(env!("CARGO_BIN_EXE_overseer"));
    let bin = exe.parent().unwrap().join("examples/hello_extension");
    if !bin.is_file() {
        assert!(std::process::Command::new(env!("CARGO"))
            .args(["build", "--offline", "--example", "hello_extension"])
            .current_dir(root)
            .status()
            .unwrap()
            .success());
    }
    std::fs::copy(bin, src.join("hello")).unwrap();
    app.ok("POST", "/v1/extensions/install", json!({"path": src}));
}

const STARTUP_THREADS: [&str; 7] = [
    "transcripts",
    "gitgraph",
    "review-watch",
    "ports",
    "vibe-leases",
    "log-rotate",
    "notify-rs inoti",
];

fn request_threads(pid: u32) -> usize {
    threads(pid)
        .iter()
        .filter(|t| !STARTUP_THREADS.contains(&t.as_str()))
        .count()
}

#[test]
fn without_extensions_the_daemon_adds_no_thread_and_no_process() {
    let app = App::new("perf-ext-none", json!({"autoConcurrency": 0}));
    let pid = app.daemon_pid();
    wait(|| threads(pid).iter().any(|t| t == "log-rotate"));
    let (t0, c0) = (request_threads(pid), children(pid));
    for _ in 0..20 {
        app.ok("GET", "/v1/extensions", Value::Null);
        app.ok("GET", "/v1/extensions/tools", Value::Null);
    }
    assert_eq!(ext_threads(pid), 0);
    assert_eq!(children(pid), c0);
    assert!(
        request_threads(pid) <= t0 + 2,
        "{} -> {}",
        t0,
        request_threads(pid)
    );
}

#[test]
fn an_enabled_idle_extension_costs_no_process_and_a_used_one_is_bounded_and_goes_away() {
    let app = App::with_env(
        "perf-ext-one",
        json!({"autoConcurrency": 0}),
        &[("OVERSEER_EXT_IDLE_MS", "700")],
    );
    let pid = app.daemon_pid();
    install(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let base_children = children(pid);
    assert_eq!(base_children, 0);
    wait(|| ext_threads(pid) == 1);
    let events = 1;
    for _ in 0..30 {
        app.ok(
            "POST",
            "/v1/extensions/hello/tools/echo",
            json!({"arguments": {"text": "x"}}),
        );
    }
    assert_eq!(children(pid), 1, "one process however many calls");
    assert!(
        ext_threads(pid) <= events + 4,
        "reader, writer, log and idle timer only"
    );
    wait(|| children(pid) == 0);
    wait(|| ext_threads(pid) == events);
}

#[test]
fn a_burst_of_unrelated_events_does_not_wake_an_extension() {
    let app = App::new("perf-ext-events", json!({"autoConcurrency": 0}));
    let pid = app.daemon_pid();
    install_with(&app, |m| m["events"] = json!(["nothing.*"]));
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let dir = app.fx.base.join("w");
    std::fs::create_dir_all(&dir).unwrap();
    common::git(&dir, &["init", "-q", "-b", "main"]);
    for i in 0..20 {
        app.ok("POST", "/v1/projects", json!({"path": dir, "n": i}));
    }
    assert_eq!(children(pid), 0);
}

#[test]
fn crashing_extensions_leak_neither_threads_nor_descriptors() {
    let app = App::new("perf-ext-crash", json!({"autoConcurrency": 0}));
    let pid = app.daemon_pid();
    install_with(&app, |m| {
        m["commands"] = json!([{"id": "greet", "title": "G"}, {"id": "die", "title": "D"}]);
        m["events"] = json!([]);
    });
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    app.ok(
        "POST",
        "/v1/extensions/hello/tools/echo",
        json!({"arguments": {"text": "x"}}),
    );
    wait(|| children(pid) == 1);
    let base_fds = fds(pid);
    for _ in 0..12 {
        let (code, _) = app.req("POST", "/v1/extensions/hello/commands/die", json!({}));
        assert_eq!(code, 502);
        app.ok(
            "POST",
            "/v1/extensions/hello/tools/echo",
            json!({"arguments": {"text": "x"}}),
        );
    }
    app.ok("POST", "/v1/extensions/hello/disable", Value::Null);
    wait(|| ext_threads(pid) == 0);
    wait(|| children(pid) == 0);
    assert!(fds(pid) <= base_fds, "{} -> {}", base_fds, fds(pid));
}

#[test]
fn an_extension_that_cannot_start_is_not_respawned_for_every_event() {
    let app = App::new("perf-ext-nostart", json!({"autoConcurrency": 0}));
    let pid = app.daemon_pid();
    install_with(&app, |m| m["entry"] = json!("hello"));
    std::fs::write(
        app.fx.base.join("home/.overseer/extensions/hello/hello"),
        "#!/bin/sh\nexit 1\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(
        app.fx.base.join("home/.overseer/extensions/hello/hello"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let dir = app.fx.base.join("w");
    std::fs::create_dir_all(&dir).unwrap();
    let before = fds(pid);
    for i in 0..12 {
        app.ok(
            "POST",
            "/v1/workspaces",
            json!({"name": format!("w{i}"), "path": dir}),
        );
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    wait(|| ext_threads(pid) <= 1);
    assert!(fds(pid) <= before + 6, "{} -> {}", before, fds(pid));
}

#[test]
fn a_log_never_grows_past_its_cap() {
    let app = App::new("perf-ext-log", json!({"autoConcurrency": 0}));
    install_with(&app, |m| m["events"] = json!([]));
    let bin = app.fx.base.join("home/.overseer/extensions/hello/hello");
    std::fs::write(
        &bin,
        "#!/bin/sh\nread l\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"api\":1}}'\nyes xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx | head -c 3000000 >&2\nsleep 5\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let _ = app.req("POST", "/v1/extensions/hello/commands/greet", json!({}));
    let log = app.fx.state.join("extension-logs/hello.log");
    wait(|| {
        std::fs::metadata(&log)
            .map(|m| m.len() > 1000)
            .unwrap_or(false)
    });
    std::thread::sleep(std::time::Duration::from_millis(800));
    assert!(std::fs::metadata(&log).unwrap().len() <= 256 * 1024);
    let v = app.ok("GET", "/v1/extensions/hello/log", Value::Null);
    assert!(v["log"].as_str().unwrap().len() <= 200 * 2001);
}

fn wakeups(pid: u32, thread: &str) -> u64 {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .flatten()
        .filter(|t| {
            std::fs::read_to_string(t.path().join("comm")).is_ok_and(|c| c.trim() == thread)
        })
        .filter_map(|t| std::fs::read_to_string(t.path().join("status")).ok())
        .filter_map(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"))
                .and_then(|n| n.trim().parse::<u64>().ok())
        })
        .sum()
}

#[test]
fn an_extension_that_listens_to_events_does_not_keep_an_unwatched_daemon_awake() {
    let app = App::new("perf-ext-idle", json!({"autoConcurrency": 0}));
    let pid = app.daemon_pid();
    install_with(&app, |m| m["events"] = json!(["nothing.*"]));
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    wait(|| ext_threads(pid) == 1);
    let wt = app.fx.wt.to_string_lossy().into_owned();
    app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "agent": "claude", "cols": 100, "rows": 30}),
    );
    wait(|| {
        !app.ok("GET", "/v1/lines", Value::Null)
            .as_array()
            .unwrap()
            .is_empty()
    });
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let before = wakeups(pid, "transcripts");
    assert!(before > 0);
    std::thread::sleep(std::time::Duration::from_secs(4));
    let n = wakeups(pid, "transcripts") - before;
    assert!(n <= 8, "{n} wakeups in 4 s with nobody watching");
}
