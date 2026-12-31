#![cfg(unix)]
mod common;

use common::{enc_uri_component, git, App};
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;

fn app(tag: &str) -> App {
    App::new(tag, json!({"autoConcurrency": 0}))
}

fn commit(wt: &Path, msg: &str) {
    git(wt, &["add", "-A"]);
    git(wt, &["commit", "-q", "-m", msg]);
}

fn review(app: &App) -> Value {
    let q = enc_uri_component(&app.fx.wt.to_string_lossy());
    app.ok("GET", &format!("/v1/review?worktree={q}"), Value::Null)
}

fn file<'a>(v: &'a Value, path: &str) -> &'a Value {
    v["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path)
        .unwrap_or_else(|| panic!("{path} is listed: {v}"))
}

#[test]
fn a_viewed_mark_covers_everything_the_file_changed() {
    let app = app("limits-viewed");
    let wt = app.fx.wt.clone();
    let write = |f: &str, b: &[u8]| std::fs::write(wt.join(f), b).unwrap();
    write("run.sh", b"echo\n");
    write("pic.bin", b"\0one");
    symlink("a", wt.join("link")).unwrap();
    write("long.txt", b"x\n");
    commit(&wt, "files");
    let long = |last: &str| format!("{}{last}\n", "line\n".repeat(4000));
    write("run.sh", b"echo hi\n");
    write("pic.bin", b"\0two");
    write("long.txt", long("a").as_bytes());
    write("new.bin", b"\0new");
    write("new.txt", long("a").as_bytes());
    std::fs::remove_file(wt.join("link")).unwrap();
    symlink("b", wt.join("link")).unwrap();
    let all = [
        "run.sh", "pic.bin", "long.txt", "new.bin", "new.txt", "link",
    ];
    let mark = || {
        let v = review(&app);
        for p in all {
            let hash = &file(&v, p)["hash"];
            app.ok(
                "PUT",
                "/v1/review/viewed",
                json!({"worktree": wt, "path": p, "hash": hash, "viewed": true}),
            );
        }
        let v = review(&app);
        assert!(all.iter().all(|p| file(&v, p)["viewed"] == true), "{v}");
    };
    let edits: [(&str, &dyn Fn()); 6] = [
        ("run.sh", &|| {
            std::fs::set_permissions(wt.join("run.sh"), std::fs::Permissions::from_mode(0o755))
                .unwrap()
        }),
        ("pic.bin", &|| write("pic.bin", b"\0two!")),
        ("long.txt", &|| write("long.txt", long("b").as_bytes())),
        ("new.bin", &|| write("new.bin", b"\0NEW")),
        ("new.txt", &|| write("new.txt", long("b").as_bytes())),
        ("link", &|| {
            std::fs::remove_file(wt.join("link")).unwrap();
            symlink("c", wt.join("link")).unwrap();
        }),
    ];
    for (path, edit) in edits {
        mark();
        edit();
        let v = review(&app);
        for p in all {
            assert_eq!(file(&v, p)["viewed"], p != path, "{path} changed, {p}");
        }
    }
    let v = review(&app);
    assert_eq!(
        file(&v, "run.sh")["modes"],
        json!({"from": "100644", "to": "100755"})
    );
    assert!(file(&v, "pic.bin")["modes"].is_null());
}

#[test]
fn links_and_special_files_are_shown_without_being_opened() {
    let app = app("limits-links");
    let wt = app.fx.wt.clone();
    let outside = app.fx.base.join("outside.txt");
    std::fs::write(&outside, "private words\n").unwrap();
    symlink(&outside, wt.join("out")).unwrap();
    let v = review(&app);
    let f = file(&v, "out");
    assert_eq!(f["status"], "untracked");
    assert_eq!(
        f["hunks"][0]["lines"][0]["text"],
        outside.to_string_lossy().as_ref()
    );
    assert!(!v.to_string().contains("private words"));

    std::fs::write(wt.join("a.txt"), "one\ntwo\n").unwrap();
    let t = app.ok(
        "POST",
        "/v1/review/comments",
        json!({"worktree": wt, "path": "a.txt", "line": 2, "body": "```suggestion\nTWO\n```"}),
    );
    std::fs::write(&outside, "one\ntwo\n").unwrap();
    std::fs::remove_file(wt.join("a.txt")).unwrap();
    symlink(&outside, wt.join("a.txt")).unwrap();
    let url = format!("/v1/review/comments/{}/apply", t["id"].as_str().unwrap());
    assert_eq!(app.req("POST", &url, Value::Null).0, 409);
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "one\ntwo\n");
}

#[test]
fn staging_and_discarding_touch_only_the_named_file() {
    let app = app("limits-names");
    let wt = app.fx.wt.clone();
    let odd = [
        "*",
        ":(glob)**",
        "-n",
        ":!x",
        "[ab]",
        "with space",
        "two\nlines",
        "q\"uote",
    ];
    for f in odd.iter().chain(&["a", "b", "x"]) {
        std::fs::write(wt.join(f), "old\n").unwrap();
    }
    commit(&wt, "names");
    let edit = |text: &str| {
        for f in odd.iter().chain(&["a", "b", "x"]) {
            std::fs::write(wt.join(f), text).unwrap();
        }
    };
    let q = enc_uri_component(&wt.to_string_lossy());
    let status = || app.ok("GET", &format!("/v1/git/status?worktree={q}"), Value::Null);
    let names = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect()
    };
    for f in odd {
        edit("new\n");
        let body = json!({"worktree": wt, "files": [f]});
        app.ok("POST", "/v1/git/stage", body.clone());
        assert_eq!(names(&status()["staged"]), [f]);
        app.ok("POST", "/v1/git/unstage", body.clone());
        assert!(names(&status()["staged"]).is_empty(), "{f}");
        app.ok("POST", "/v1/git/discard", body.clone());
        let left = names(&status()["changes"]);
        assert!(
            left.len() == odd.len() + 2 && !left.iter().any(|p| p == f),
            "{f}: {left:?}"
        );
        assert_eq!(std::fs::read_to_string(wt.join(f)).unwrap(), "old\n");
        git(&wt, &["checkout", "-q", "HEAD", "--", "."]);
        std::fs::write(wt.join(format!("{f} loose")), "u\n").unwrap();
        std::fs::write(wt.join("loose"), "u\n").unwrap();
        app.ok(
            "POST",
            "/v1/git/discard",
            json!({"worktree": wt, "files": [format!("{f} loose")]}),
        );
        assert_eq!(names(&status()["changes"]), ["loose"], "{f}");
        std::fs::remove_file(wt.join("loose")).unwrap();
    }
    let raw = wt.join(OsStr::from_bytes(b"caf\xe9"));
    if std::fs::write(&raw, "u\n").is_err() {
        return;
    }
    let shown = names(&status()["changes"]);
    assert_eq!(shown, ["caf\u{fffd}"]);
    for act in ["stage", "discard"] {
        let (code, v) = app.req(
            "POST",
            &format!("/v1/git/{act}"),
            json!({"worktree": wt, "files": shown}),
        );
        assert_eq!(code, 409, "{v}");
        assert!(v["error"].as_str().unwrap().contains("UTF-8"), "{v}");
    }
    assert!(raw.exists());
    assert_eq!(file(&review(&app), "caf\u{fffd}")["status"], "untracked");
    commit(&wt, "raw");
    let from = OsStr::from_bytes(b"caf\xe9");
    let moved = std::process::Command::new("git")
        .current_dir(&wt)
        .args(["mv".as_ref(), from, "plain".as_ref()])
        .status();
    assert!(moved.unwrap().success());
    let body = json!({"worktree": wt, "files": ["plain"]});
    let (code, v) = app.req("POST", "/v1/git/discard", body);
    assert_eq!(code, 409, "{v}");
    assert!(wt.join("plain").exists());
}

#[test]
fn log_records_keep_their_borders_whatever_the_message_says() {
    let app = app("limits-log");
    let wt = app.fx.wt.clone();
    std::fs::write(wt.join("a.rs"), "fn a() {}\n").unwrap();
    commit(&wt, "before");
    git(&wt, &["checkout", "-q", "-b", "feat/log"]);
    std::fs::write(wt.join("a.rs"), "fn a() { b() }\n").unwrap();
    std::fs::write(wt.join("two\nlines.rs"), "fn c() {}\n").unwrap();
    let fake = "f".repeat(40);
    commit(
        &wt,
        &format!("odd\u{1e}{fake}\u{1f}\u{1f}Eve\u{1f}e@x\u{1f}1\u{1f}fake"),
    );
    std::fs::write(wt.join("a.rs"), "fn a() { c() }\n").unwrap();
    std::fs::write(wt.join("two\nlines.rs"), "fn c() { a() }\n").unwrap();
    commit(&wt, "after");
    let q = enc_uri_component(&wt.to_string_lossy());
    let v = app.ok("GET", &format!("/v1/projects/{q}/graph"), Value::Null);
    let list = v["commits"].as_array().unwrap();
    assert!(list.iter().all(|c| c["sha"] != fake.as_str()), "{v}");
    assert_eq!(list[0]["subject"], "after");
    assert!(list[1]["subject"].as_str().unwrap().starts_with("odd"));
    assert_eq!(list[2]["subject"], "before");
    let odd = list[1]["sha"].as_str().unwrap();
    let c = app.ok(
        "GET",
        &format!("/v1/projects/{q}/commits/{odd}"),
        Value::Null,
    );
    assert_eq!(c["author"], list[0]["author"]);
    let v = review(&app);
    let subjects: Vec<&str> = v["recent"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["subject"].as_str().unwrap())
        .collect();
    assert_eq!((subjects[0], subjects[2]), ("after", "before"), "{v}");
    std::fs::write(wt.join("a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(wt.join("two\nlines.rs"), "fn c() {}\n").unwrap();
    let g = app.ok(
        "GET",
        &format!("/v1/review/graph?worktree={q}"),
        Value::Null,
    );
    assert!(g["nodes"].to_string().contains("a.rs"), "{g}");
}

#[test]
fn a_very_large_file_leaves_the_rest_of_the_review() {
    let app = app("limits-large");
    let wt = &app.fx.wt;
    std::fs::write(wt.join("small.txt"), "small\n").unwrap();
    std::fs::write(wt.join("pic.bin"), [0u8, 1, 2]).unwrap();
    std::fs::write(wt.join("big.txt"), "0123456789abcde\n".repeat(5 << 20)).unwrap();
    git(wt, &["add", "-A"]);
    let v = review(&app);
    assert_eq!(file(&v, "small.txt")["additions"], 1);
    assert_eq!(file(&v, "small.txt")["truncated"], false);
    assert_eq!(file(&v, "pic.bin")["binary"], true);
    let big = file(&v, "big.txt");
    assert_eq!(
        (&big["truncated"], &big["binary"]),
        (&json!(true), &json!(false))
    );
}

#[test]
fn a_viewed_mark_sees_bytes_that_do_not_show() {
    let app = app("limits-bytes");
    let wt = &app.fx.wt;
    std::fs::write(wt.join("t.txt"), "a\n").unwrap();
    commit(wt, "t");
    let hash = |name: &str, bytes: &[u8]| {
        std::fs::write(wt.join(name), bytes).unwrap();
        file(&review(&app), name)["hash"].clone()
    };
    for name in ["t.txt", "new.txt"] {
        let seen = [
            hash(name, b"b \xe9\n"),
            hash(name, b"b \xe8\n"),
            hash(name, b"b\n"),
            hash(name, b"b\r\n"),
            hash(name, b"b"),
        ];
        for (i, h) in seen.iter().enumerate() {
            assert!(!seen[..i].contains(h), "{name} {i}");
        }
    }
}
