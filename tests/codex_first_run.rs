mod common;

use common::{read_until, send, App};
use serde_json::json;
use std::time::Duration;

#[test]
fn the_first_prompt_waits_for_a_fresh_codex_to_get_past_its_trust_screen() {
    let app = App::with_env("codex-first", json!({}), &[("SB_STUB_TRUST", "1")]);
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let t = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "hello there", "description": "", "project": wt, "agent": "codex"}),
    );
    let s = app.ok(
        "POST",
        &format!("/v1/tasks/{}/start", t["id"].as_str().unwrap()),
        json!({}),
    );
    let term = s["termId"].as_str().unwrap().to_string();
    let mut ws = app.ws(&term);
    read_until(&mut ws, "Trust and continue");
    std::thread::sleep(Duration::from_secs(9));
    send(&mut ws, "\r");
    let screen = read_until(&mut ws, "got: hello there");
    assert!(screen.contains("got: hello there"), "{screen}");
}
