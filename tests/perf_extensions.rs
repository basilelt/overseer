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
    std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        .map(|c| c.split_whitespace().count())
        .unwrap_or(0)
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

#[test]
fn without_extensions_the_daemon_adds_no_thread_and_no_process() {
    let app = App::new("perf-ext-none", json!({"autoConcurrency": 0}));
    let pid = app.daemon_pid();
    let (t0, c0) = (threads(pid).len(), children(pid));
    for _ in 0..20 {
        app.ok("GET", "/v1/extensions", Value::Null);
        app.ok("GET", "/v1/extensions/tools", Value::Null);
    }
    assert_eq!(ext_threads(pid), 0);
    assert_eq!(children(pid), c0);
    assert!(
        threads(pid).len() <= t0 + 2,
        "{} -> {}",
        t0,
        threads(pid).len()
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
        ext_threads(pid) <= events + 3,
        "reader, writer and idle timer only"
    );
    wait(|| children(pid) == 0);
    wait(|| ext_threads(pid) == events);
}

#[test]
fn a_burst_of_unrelated_events_does_not_wake_an_extension() {
    let app = App::new("perf-ext-events", json!({"autoConcurrency": 0}));
    let pid = app.daemon_pid();
    install(&app);
    app.ok("POST", "/v1/extensions/hello/enable", Value::Null);
    let dir = app.fx.base.join("w");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..20 {
        app.ok("POST", "/v1/projects", json!({"path": dir, "n": i}));
    }
    assert_eq!(children(pid), 0);
}
