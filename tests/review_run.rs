mod common;

use common::{git, App};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

const REVIEW: &str = "/v1/github/review-requests/acme/api";

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn pulls(app: &App) {
    let src = app.fx.base.join("src");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    git(&src, &["config", "user.email", "dev@example.com"]);
    git(&src, &["config", "user.name", "Dev"]);
    write(&src.join("a.txt"), "one\n");
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "first"]);
    let bare = app.fx.base.join("gh/acme_api.git");
    let s = |p: &Path| p.to_string_lossy().into_owned();
    git(&src, &["clone", "-q", "--bare", &s(&src), &s(&bare)]);
    for (n, file) in [(7, "b.txt"), (8, ".mcp.json"), (9, "c.txt")] {
        push(app, n, file, "x\n");
    }
}

fn push(app: &App, n: u32, file: &str, text: &str) {
    let src = app.fx.base.join("src");
    let bare = app.fx.base.join("gh/acme_api.git");
    let head = format!("refs/pull/{n}/head");
    let from = git(&bare, &["for-each-ref", "--format=%(objectname)", &head]);
    let from = from.lines().next().unwrap_or("main");
    git(&src, &["checkout", "-q", "--detach", from]);
    write(&src.join(file), text);
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "change"]);
    git(
        &src,
        &[
            "push",
            "-q",
            &bare.to_string_lossy(),
            &format!("HEAD:{head}"),
        ],
    );
}

fn stub(app: &App) -> String {
    std::fs::read_to_string(app.fx.base.join("stub.log")).unwrap_or_default()
}

fn runs(app: &App) -> Vec<String> {
    stub(app)
        .lines()
        .filter(|l| {
            let pid = l.split(' ').next().unwrap_or("");
            !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit())
        })
        .map(String::from)
        .collect()
}

fn auto_everywhere(app: &App) {
    write(
        &app.fx.base.join("home/.claude/settings.json"),
        r#"{"permissions":{"defaultMode":"auto"}}"#,
    );
}

#[test]
fn a_pull_request_that_changes_agent_files_waits_for_a_confirmation() {
    let app = App::new("run-config", json!({"autoConcurrency": 0}));
    pulls(&app);
    let url = format!("{REVIEW}/8/review");
    let (code, v) = app.req("POST", &url, json!({"agent": "claude"}));
    assert_eq!(
        (code, &v["code"], &v["files"]),
        (409, &json!("agent_config"), &json!([".mcp.json"])),
        "{v}"
    );
    let head = v["head"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(stub(&app), "");
    let terms = app.ok("GET", "/v1/terms", Value::Null);
    assert!(!terms.to_string().contains("PR #8"), "{terms}");

    push(&app, 8, ".mcp.json", "y\n");
    let accept = |h: &str| json!({"agent": "claude", "acceptConfig": h});
    let (code, v) = app.req("POST", &url, accept(&head));
    assert_eq!(code, 409, "{v}");
    let next = v["head"].as_str().unwrap().to_string();
    assert_ne!(next, head);
    let v = app.ok("POST", &url, accept(&next));
    assert_eq!(v["branch"], "review/pr-8");
    common::wait(|| stub(&app).contains("pull request #8"));

    let v = app.ok(
        "POST",
        &format!("{REVIEW}/7/review"),
        json!({"agent": "claude"}),
    );
    assert_eq!(v["branch"], "review/pr-7");
    common::wait(|| stub(&app).contains("pull request #7"));
}

#[test]
fn review_and_feedback_agents_ask_unless_the_run_opts_in() {
    let app = App::new(
        "run-ask",
        json!({"autoConcurrency": 0, "startArgs": ["--dangerously-skip-permissions", "--verbose"]}),
    );
    pulls(&app);
    auto_everywhere(&app);
    let feedback = |extra: Value| {
        let mut b = json!({"agent": "claude", "cwd": app.fx.wt, "body": "it froze", "prompt": "File @REPORT@"});
        b.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        app.ok("POST", "/v1/feedback/start", b);
    };
    app.ok(
        "POST",
        &format!("{REVIEW}/7/review"),
        json!({"agent": "claude"}),
    );
    feedback(json!({}));
    common::wait(|| runs(&app).len() == 2);
    for l in runs(&app) {
        assert!(l.contains("--permission-mode default"), "{l}");
        assert!(
            l.contains("--verbose") && !l.contains("--dangerously"),
            "{l}"
        );
    }
    app.ok(
        "POST",
        &format!("{REVIEW}/9/review"),
        json!({"agent": "claude", "autoApprove": true}),
    );
    feedback(json!({"autoApprove": true}));
    common::wait(|| runs(&app).len() == 4);
    for l in runs(&app).iter().skip(2) {
        assert!(l.contains("--dangerously-skip-permissions"), "{l}");
        assert!(!l.contains("--permission-mode default"), "{l}");
    }
}
