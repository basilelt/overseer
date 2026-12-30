mod common;

use common::{bin, App};
use serde_json::{json, Value};

fn flood(n: usize, tag: &str) -> (usize, usize, u64) {
    let _ = bin();
    let app = App::new(tag, json!({"autoConcurrency": 0}));
    let cwd = app.fx.wt.to_string_lossy().into_owned();
    let v = app.ok(
        "POST",
        "/v1/acp/sessions",
        json!({"agent": "goose", "cwd": cwd}),
    );
    let id = v["id"].as_str().unwrap().to_string();
    common::wait(|| {
        app.ok("GET", &format!("/v1/acp/sessions/{id}"), Value::Null)["state"] == "ready"
    });
    let end = app.ok(
        "POST",
        &format!("/v1/acp/sessions/{id}/prompt?wait=true&timeout=60000"),
        json!({"text": format!("flood {n}")}),
    );
    assert_eq!(end["end"]["stopReason"], "end_turn");
    let mut after = 0u64;
    let mut seen = 0usize;
    let mut biggest_page = 0usize;
    loop {
        let page = app.ok(
            "GET",
            &format!("/v1/acp/sessions/{id}/events?after={after}"),
            Value::Null,
        );
        let evs = page["events"].as_array().unwrap();
        if evs.is_empty() {
            break;
        }
        biggest_page = biggest_page.max(evs.len());
        seen += evs.len();
        after = page["next"].as_u64().unwrap();
    }
    let text = end["end"]["text"].as_str().unwrap().len();
    (seen, biggest_page, text as u64)
}

#[test]
fn event_paging_and_memory_stay_bounded_as_the_stream_grows() {
    let (seen1, page1, _) = flood(300, "perf-acp-1");
    let (seen10, page10, _) = flood(6000, "perf-acp-10");
    assert!(seen1 > 300);
    assert!(page1 <= 500 && page10 <= 500);
    assert_eq!(seen10, 4000, "the log keeps a bounded tail");
}
