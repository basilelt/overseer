mod common;

use common::{read_until, App};
use serde_json::{json, Value};

const SCRIPT: &str = r#"stty raw -echo min 0 time 10; sleep 1; printf '\033[c\033[0c\033[>c\033[5n\033[>q\033[6n'; sleep 1; dd bs=4096 count=1 2>/dev/null | od -An -c | tr -d ' \n'; echo; echo answered; sleep 30"#;

fn start(app: &App) -> String {
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let t = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["/bin/sh", "-c", SCRIPT], "cols": 80, "rows": 24}),
    );
    t["id"].as_str().unwrap().to_string()
}

const WANT: &str = r"033[?62;22c033[?62;22c033[>1;10;0c033[0n033P>|overseer033\";

#[test]
fn the_daemon_answers_each_query_exactly_once_with_nobody_attached() {
    let app = App::new("replies-detached", Value::Null);
    let tid = start(&app);
    std::thread::sleep(std::time::Duration::from_millis(3500));
    let mut ws = app.ws(&tid);
    let out = read_until(&mut ws, "answered");
    assert!(out.contains(WANT), "{out}");
    assert_eq!(out.matches("22c").count(), 2, "{out}");
}

#[test]
fn the_daemon_answers_each_query_exactly_once_for_an_attached_client() {
    let app = App::new("replies-attached", Value::Null);
    let tid = start(&app);
    let mut first = app.ws(&tid);
    let mut second = app.ws(&tid);
    let out = read_until(&mut first, "answered");
    assert!(out.contains(WANT), "{out}");
    let again = read_until(&mut second, "answered");
    assert!(again.contains(WANT), "{again}");
    assert_eq!(out.matches("22c").count(), 2, "{out}");
}

#[test]
fn the_same_cursor_report_from_two_attached_clients_reaches_the_shell_once() {
    let app = App::new("replies-twin", Value::Null);
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let script = r#"stty raw -echo min 0 time 10; echo ready; sleep 2; dd bs=64 count=1 2>/dev/null | od -An -c | tr -d ' \n'; echo; echo answered; sleep 30"#;
    let t = app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": wt, "cmd": ["/bin/sh", "-c", script], "cols": 80, "rows": 24}),
    );
    let tid = t["id"].as_str().unwrap().to_string();
    let mut first = app.ws(&tid);
    let mut second = app.ws(&tid);
    read_until(&mut first, "ready");
    common::send(&mut first, "\x1b[3;4R");
    common::send(&mut second, "\x1b[3;4R");
    let out = read_until(&mut first, "answered");
    assert_eq!(out.matches(r"033[3;4R").count(), 1, "{out}");
}
