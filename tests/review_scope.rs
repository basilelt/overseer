mod common;

use common::{enc_uri_component, git, App, Fx};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const KEPT: &str = "kept 1\nkept 2\nkept 3\n";

fn write(dir: &Path, f: &str, text: &str) {
    let p = dir.join(f);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn repo(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.email", "dev@example.com"]);
    git(dir, &["config", "user.name", "Dev"]);
    write(dir, "lib.rs", "pub fn lib() {}\n");
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "init"]);
    dir.canonicalize().unwrap()
}

fn script(p: &Path, body: &str) {
    std::fs::write(p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn monitored(dir: &Path, base: &Path, name: &str) -> PathBuf {
    let (hook, mark) = (
        base.join(format!("{name}.sh")),
        base.join(format!("{name}.ran")),
    );
    script(&hook, &format!("echo ran >> '{}'", mark.display()));
    git(dir, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
    mark
}

fn get(fx: &Fx, path: &str, dir: &Path) -> (u16, Value) {
    let q = enc_uri_component(&dir.to_string_lossy());
    let (code, body) = fx.req("GET", &format!("{path}?worktree={q}"), "");
    (code, serde_json::from_str(&body).unwrap_or(Value::Null))
}

fn paths(v: &Value) -> Vec<&str> {
    v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect()
}

fn regions(v: &Value) -> Vec<&str> {
    v["regions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["worktree"].as_str().unwrap())
        .collect()
}

fn add_submodule(sup: &Path, src: &Path, at: &str) {
    git(
        sup,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            src.to_str().unwrap(),
            at,
        ],
    );
}

#[test]
fn a_file_monitor_set_in_a_repository_is_not_started_by_the_views() {
    let fx = Fx::new("scope-mon", 0);
    write(&fx.wt, "a.txt", "one\ntwo\n");
    let mark = monitored(&fx.wt, &fx.base, "monitor");
    let ran = fx.base.join("hook.ran");
    let hooks =
        PathBuf::from(git(&fx.wt, &["rev-parse", "--absolute-git-dir"]).trim()).join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    script(
        &hooks.join("post-index-change"),
        &format!("echo ran >> '{}'", ran.display()),
    );
    let touched = fx.wt.join("same.txt");
    write(&fx.wt, "same.txt", "same\n");
    git(&fx.wt, &["add", "same.txt"]);
    git(&fx.wt, &["commit", "-q", "-m", "same"]);
    let _ = std::fs::remove_file(&ran);
    let _ = std::fs::remove_file(&mark);
    let touch = || {
        let f = std::fs::File::options().write(true).open(&touched).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000))
            .unwrap();
    };
    touch();
    let _d = fx.daemon(false);
    let (code, v) = get(&fx, "/v1/review", &fx.wt);
    assert_eq!((code, paths(&v)), (200, vec!["a.txt"]), "{v}");
    for p in [
        "/v1/git/status",
        "/v1/review/map",
        "/v1/review/graph",
        "/v1/review/worktrees",
    ] {
        let (code, v) = get(&fx, p, &fx.wt);
        assert_eq!(code, 200, "{p}: {v}");
    }
    assert!(!mark.exists());
    assert!(!ran.exists());
}

#[test]
fn only_checked_out_submodules_are_opened() {
    let fx = Fx::new("scope-sub", 0);
    let lib = repo(&fx.base.join("lib-src"));
    add_submodule(&fx.wt, &lib, "vendor/lib");
    add_submodule(&fx.wt, &lib, "vendor/link");
    git(&fx.wt, &["commit", "-q", "-am", "submodules"]);
    let outside = repo(&fx.base.join("outside"));
    std::fs::remove_dir_all(fx.wt.join("vendor/link")).unwrap();
    std::os::unix::fs::symlink(&outside, fx.wt.join("vendor/link")).unwrap();
    let nested = repo(&fx.wt.join("tools/nested"));
    let mut marks = vec![
        monitored(&outside, &fx.base, "outside"),
        monitored(&nested, &fx.base, "nested"),
    ];
    marks.push(monitored(&fx.wt.join("vendor/lib"), &fx.base, "lib"));
    let mut modules = std::fs::read_to_string(fx.wt.join(".gitmodules")).unwrap();
    for (name, path) in [("nested", "tools/nested"), ("up", "../outside")] {
        modules.push_str(&format!(
            "[submodule \"{name}\"]\n\tpath = {path}\n\turl = ./{name}\n"
        ));
    }
    std::fs::write(fx.wt.join(".gitmodules"), modules).unwrap();
    write(&fx.wt, "vendor/lib/lib.rs", "pub fn lib() { more() }\n");
    write(&nested, "lib.rs", "pub fn lib() { nested() }\n");
    write(&outside, "lib.rs", "pub fn lib() { outside() }\n");
    let _d = fx.daemon(false);

    let own = fx.wt.to_string_lossy().into_owned();
    let sub = format!("{own}/vendor/lib");
    let (code, map) = get(&fx, "/v1/review/map", &fx.wt);
    assert_eq!(code, 200, "{map}");
    assert_eq!(regions(&map), [own.as_str(), sub.as_str()]);
    let (code, v) = get(&fx, "/v1/review", &fx.wt);
    assert_eq!(code, 409, "{v}");
    std::fs::remove_file(fx.wt.join("vendor/link")).unwrap();
    let (code, v) = get(&fx, "/v1/review", &fx.wt);
    assert_eq!(code, 200, "{v}");
    let files = paths(&v);
    assert!(files.contains(&"vendor/link"), "{files:?}");
    assert!(
        !files.iter().any(|f| f.starts_with("vendor/link/")),
        "{files:?}"
    );
    let (_, status) = get(&fx, "/v1/git/status", &fx.wt);
    assert_eq!(
        status["submodules"],
        json!([{"path": "vendor/lib", "worktree": sub}]),
        "{status}"
    );
    assert!(marks.iter().all(|m| !m.exists()), "{marks:?}");
}

#[test]
fn a_worktree_of_a_bare_repository_is_reviewed_with_its_submodule() {
    let fx = Fx::new("scope-bare", 0);
    let lib = repo(&fx.base.join("lib-src"));
    let src = repo(&fx.base.join("src"));
    add_submodule(&src, &lib, "vendor/lib");
    git(&src, &["commit", "-q", "-m", "submodule"]);
    let bare = fx.base.join("main.git");
    let s = |p: &Path| p.to_string_lossy().into_owned();
    git(&fx.base, &["clone", "-q", "--bare", &s(&src), &s(&bare)]);
    let wt = fx.base.join("bare-wt");
    git(
        &bare,
        &["worktree", "add", "-q", "-b", "feat/x", &s(&wt), "main"],
    );
    git(
        &wt,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "-q",
            "--init",
        ],
    );
    let wt = wt.canonicalize().unwrap();
    git(
        &wt.join("vendor/lib"),
        &["checkout", "-q", "-b", "feat/lib"],
    );
    write(&wt, "lib.rs", "pub fn lib() { more() }\n");
    write(&wt, "vendor/lib/lib.rs", "pub fn lib() { deep() }\n");
    let sub = wt.join("vendor/lib");
    git(
        &sub,
        &[
            "-c",
            "user.name=Dev",
            "-c",
            "user.email=dev@example.com",
            "commit",
            "-q",
            "-am",
            "deep",
        ],
    );
    let _d = fx.daemon(false);
    let (code, v) = get(&fx, "/v1/review", &wt);
    assert_eq!(code, 200, "{v}");
    assert_eq!(v["base"], "main");
    assert_eq!(paths(&v), ["lib.rs", "vendor/lib", "vendor/lib/lib.rs"]);
    let (code, map) = get(&fx, "/v1/review/map", &wt);
    assert_eq!((code, regions(&map).len()), (200, 2), "{map}");
    let (code, st) = get(&fx, "/v1/git/status", &wt);
    assert_eq!(
        (code, st["submodules"].as_array().map(Vec::len)),
        (200, Some(1))
    );
}

#[test]
fn filters_of_the_user_still_apply() {
    let app = App::with_env(
        "scope-filter",
        json!({"autoConcurrency": 0}),
        &[
            ("GIT_CONFIG_COUNT", "2"),
            ("GIT_CONFIG_KEY_0", "filter.upper.clean"),
            ("GIT_CONFIG_VALUE_0", "tr a-z A-Z"),
            ("GIT_CONFIG_KEY_1", "filter.upper.smudge"),
            ("GIT_CONFIG_VALUE_1", "tr A-Z a-z"),
        ],
    );
    let wt = &app.fx.wt;
    write(wt, ".gitattributes", "*.big filter=upper\n");
    write(wt, "x.big", "HELLO\n");
    git(wt, &["add", "-A"]);
    git(wt, &["commit", "-q", "-m", "stored"]);
    write(wt, "x.big", "hello\n");
    let (_, v) = get(&app.fx, "/v1/review", wt);
    assert!(paths(&v).is_empty(), "{v}");
    write(wt, "x.big", "hello world\n");
    let (_, v) = get(&app.fx, "/v1/review", wt);
    assert_eq!(v["files"][0]["hunks"][0]["lines"][1]["text"], "HELLO WORLD");
}

#[test]
fn every_file_keeps_its_own_changes_next_to_a_type_change() {
    let fx = Fx::new("scope-pairs", 0);
    for f in ["b", "c", "d", "e f", "q\"t", "z"] {
        write(&fx.wt, f, &format!("{f}\n{KEPT}"));
    }
    git(&fx.wt, &["add", "-A"]);
    git(&fx.wt, &["commit", "-q", "-m", "files"]);
    std::fs::remove_file(fx.wt.join("b")).unwrap();
    std::os::unix::fs::symlink("target", fx.wt.join("b")).unwrap();
    for f in ["c", "d", "e f", "q\"t", "z"] {
        write(&fx.wt, f, &format!("{f}\n{KEPT}new in {f}\n"));
    }
    git(&fx.wt, &["mv", "d", "renamed d"]);
    let _d = fx.daemon(false);
    let (code, v) = get(&fx, "/v1/review", &fx.wt);
    assert_eq!(code, 200, "{v}");
    assert_eq!(paths(&v), ["b", "c", "e f", "q\"t", "renamed d", "z"]);
    let added = |f: &Value| -> Vec<String> {
        f["hunks"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|h| h["lines"].as_array().unwrap())
            .filter(|l| l["kind"] == "add")
            .map(|l| l["text"].as_str().unwrap().to_string())
            .collect()
    };
    let files = v["files"].as_array().unwrap();
    assert_eq!(added(&files[0]), ["target"]);
    assert_eq!(files[0]["deletions"], 4);
    for f in &files[1..] {
        let path = f["path"].as_str().unwrap();
        let name = path.strip_prefix("renamed ").unwrap_or(path);
        assert!(added(f).contains(&format!("new in {name}")), "{f}");
    }
}

#[test]
fn applying_uses_the_suggestion_the_user_clicked() {
    let app = App::new("scope-apply", json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    write(&app.fx.wt, "a.txt", "one\ntwo\n");
    let fence = |s: &str| format!("```suggestion\n{s}\n```");
    let t = app.ok(
        "POST",
        "/v1/review/comments",
        json!({"worktree": wt, "path": "a.txt", "line": 2, "body": fence("FIRST")}),
    );
    let id = t["id"].as_str().unwrap().to_string();
    let first = t["comments"][0]["id"].as_str().unwrap().to_string();
    let t = app.ok(
        "POST",
        "/v1/review/comments",
        json!({"threadId": id, "body": format!("{}\n{}", fence("SECOND"), fence("THIRD"))}),
    );
    let second = t["comments"][1]["id"].as_str().unwrap().to_string();
    app.ok(
        "POST",
        "/v1/review/submit",
        json!({"worktree": wt, "kind": "comment"}),
    );
    let t = app.ok(
        "PATCH",
        &format!("/v1/review/comments/{id}"),
        json!({"status": "addressed", "note": fence("AGENT")}),
    );
    let agent = t["comments"][2]["id"].as_str().unwrap().to_string();
    let url = format!("/v1/review/comments/{id}/apply");
    for (body, code, says) in [
        (
            json!({"commentId": "rc-none", "lines": ["x"]}),
            404,
            "no comment",
        ),
        (
            json!({"commentId": agent, "lines": ["AGENT"]}),
            409,
            "your own",
        ),
        (
            json!({"commentId": first, "lines": ["AGENT"]}),
            409,
            "changed",
        ),
        (json!({"commentId": second}), 409, "several"),
        (Value::Null, 409, "several"),
    ] {
        let (c, v) = app.req("POST", &url, body.clone());
        assert_eq!(c, code, "{body}: {v}");
        assert!(v["error"].as_str().unwrap().contains(says), "{v}");
    }
    let read = || std::fs::read_to_string(app.fx.wt.join("a.txt")).unwrap();
    assert_eq!(read(), "one\ntwo\n");
    let v = app.ok(
        "POST",
        &url,
        json!({"commentId": second, "lines": ["SECOND"]}),
    );
    assert_eq!(v["status"], "resolved");
    assert_eq!(read(), "one\nSECOND\n");
}

#[test]
fn pull_requests_are_asked_only_on_hosts_the_user_logged_in_to() {
    let fx = Fx::new("scope-hosts", 0);
    write(
        &fx.base,
        "home/.config/gh/hosts.yml",
        "github.com:\n    user: me\nghe.acme.example:\n    user: me\n",
    );
    let _d = fx.daemon(false);
    for host in ["github.com", "ghe.acme.example", "code.other.example"] {
        let (code, _) = fx.req("GET", &format!("/v1/pr?repo={host}%2Fo%2Fr&branch=x"), "");
        assert_eq!(code, 200);
    }
    let log = std::fs::read_to_string(fx.base.join("gh.log")).unwrap();
    assert_eq!(log, "github.com/o/r x\nghe.acme.example/o/r x\n");
}

#[test]
fn a_gitlab_source_needs_a_known_host() {
    let fx = Fx::new("scope-glab", 0);
    write(
        &fx.base,
        "home/.config/glab-cli/config.yml",
        "hosts:\n    code.acme.example:\n        user: me\n",
    );
    let _d = fx.daemon(false);
    let sources = |url: &str| -> Value {
        git(&fx.wt, &["remote", "set-url", "origin", url]);
        let q = enc_uri_component(&fx.wt.to_string_lossy());
        let (code, b) = fx.req("GET", &format!("/v1/projects/sources?project={q}"), "");
        assert_eq!(code, 200, "{b}");
        serde_json::from_str(&b).unwrap()
    };
    assert_eq!(
        sources("git@code.acme.example:g/w.git")[0]["target"],
        "https://code.acme.example/g/w"
    );
    assert_eq!(sources("git@gitlab.other.example:g/w.git"), json!([]));
    assert_eq!(sources("git@gitlab.com:g/w.git")[0]["target"], "g/w");
    let body =
        json!({"project": fx.wt, "kind": "gitlab", "target": "https://gitlab.other.example/g/w"});
    let (code, b) = fx.req("POST", "/v1/projects/sources", &body.to_string());
    assert_eq!(code, 201, "{b}");
    let q = enc_uri_component(&fx.wt.to_string_lossy());
    let (_, b) = fx.req("GET", &format!("/v1/projects/items?project={q}"), "");
    assert!(b.contains("not logged in to gitlab.other.example"), "{b}");
}
