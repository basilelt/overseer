mod common;

use common::{enc_uri_component, git, js, Fx, Reap};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

struct G {
    fx: Fx,
    _d: Reap,
    work: PathBuf,
    other: PathBuf,
}

fn ident(dir: &Path) {
    git(dir, &["config", "user.email", "dev@example.com"]);
    git(dir, &["config", "user.name", "Dev"]);
}

fn write(dir: &Path, f: &str, text: &str) {
    std::fs::write(dir.join(f), text).unwrap();
}

fn commit(dir: &Path, f: &str, text: &str, msg: &str) -> String {
    write(dir, f, text);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"]).trim().to_string()
}

fn setup(tag: &str) -> G {
    setup_with(tag, |fx| fx.daemon(false))
}

fn setup_with(tag: &str, daemon: impl FnOnce(&Fx) -> Reap) -> G {
    let fx = Fx::new(tag, 0);
    let origin = fx.base.join("origin.git");
    git(
        &fx.base,
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            origin.to_str().unwrap(),
        ],
    );
    let work = fx.base.join("work");
    let other = fx.base.join("other");
    for d in [&work, &other] {
        git(
            &fx.base,
            &["clone", "-q", origin.to_str().unwrap(), d.to_str().unwrap()],
        );
        ident(d);
    }
    git(&work, &["checkout", "-q", "-b", "main"]);
    commit(&work, "a.txt", "one\n", "init");
    write(&work, "r.txt", "rename me\n");
    write(&work, "b.txt", "bee\n");
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "more"]);
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    git(&other, &["fetch", "-q"]);
    git(&other, &["checkout", "-q", "-B", "main", "origin/main"]);
    let d = daemon(&fx);
    G {
        fx,
        _d: d,
        work,
        other,
    }
}

impl G {
    fn wt(&self) -> String {
        self.work.to_str().unwrap().to_string()
    }

    fn status_of(&self, wt: &str) -> (u16, Value) {
        let (c, b) = self.fx.req(
            "GET",
            &format!("/v1/git/status?worktree={}", enc_uri_component(wt)),
            "",
        );
        (c, js(&b))
    }

    fn status(&self) -> Value {
        let (c, v) = self.status_of(&self.wt());
        assert_eq!(c, 200, "{v}");
        assert!(v.get("error").is_none(), "{v}");
        v
    }

    fn post_to(&self, wt: &str, route: &str, extra: Value) -> (u16, Value) {
        let mut body = json!({ "worktree": wt });
        for (k, v) in extra.as_object().unwrap() {
            body[k] = v.clone();
        }
        let (c, b) = self
            .fx
            .req("POST", &format!("/v1/git/{route}"), &body.to_string());
        (c, js(&b))
    }

    fn post(&self, route: &str, extra: Value) -> (u16, Value) {
        self.post_to(&self.wt(), route, extra)
    }

    fn ok(&self, route: &str, extra: Value) -> Value {
        let (c, v) = self.post(route, extra);
        assert_eq!(c, 200, "{route}: {v}");
        assert!(v.get("error").is_none(), "{route}: {v}");
        v
    }

    fn fails(&self, route: &str, extra: Value, code: u16, err: &str) {
        let (c, v) = self.post(route, extra);
        assert_eq!(
            (c, v["error"].as_str().unwrap_or_default()),
            (code, err),
            "{route}: {v}"
        );
    }
}

fn paths(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|f| {
            format!(
                "{}{}",
                f["status"].as_str().unwrap(),
                f["path"].as_str().unwrap()
            )
        })
        .collect()
}

#[test]
fn status_lists_staged_changes_untracked_and_renames() {
    let g = setup("gitops-status");
    write(&g.work, "a.txt", "two\n");
    git(&g.work, &["add", "a.txt"]);
    write(&g.work, "b.txt", "changed\n");
    write(&g.work, "n.txt", "new\n");
    git(&g.work, &["mv", "r.txt", "r2.txt"]);
    let s = g.status();
    assert_eq!(s["worktree"], json!(g.wt()));
    assert_eq!(s["project"], json!(g.wt()));
    assert_eq!(s["branch"], "main");
    assert_eq!(s["upstream"], "origin/main");
    assert_eq!(s["base"], "main");
    assert_eq!(s["operation"], Value::Null);
    assert_eq!(s["stashes"], 0);
    assert_eq!(s["branches"], json!(["main"]));
    assert_eq!(paths(&s["staged"]), vec!["Ma.txt", "Rr2.txt"]);
    assert_eq!(s["staged"][1]["oldPath"], "r.txt");
    assert_eq!(paths(&s["changes"]), vec!["Mb.txt", "?n.txt"]);
    assert_eq!(s["conflicts"], json!([]));
    assert_eq!(
        (s["ahead"].as_u64(), s["behind"].as_u64()),
        (Some(0), Some(0))
    );
}

#[test]
fn stage_unstage_and_discard_files() {
    let g = setup("gitops-index");
    write(&g.work, "b.txt", "changed\n");
    write(&g.work, "n.txt", "new\n");
    let v = g.ok("stage", json!({"files": ["b.txt"]}));
    assert_eq!(paths(&v["status"]["staged"]), vec!["Mb.txt"]);
    assert_eq!(paths(&v["status"]["changes"]), vec!["?n.txt"]);
    let v = g.ok("unstage", json!({"files": ["b.txt"]}));
    assert_eq!(v["status"]["staged"], json!([]));
    let v = g.ok("stage", json!({"files": "all"}));
    assert_eq!(paths(&v["status"]["staged"]), vec!["Mb.txt", "An.txt"]);
    let v = g.ok("unstage", json!({"files": "all"}));
    assert_eq!(paths(&v["status"]["changes"]), vec!["Mb.txt", "?n.txt"]);
    let v = g.ok("discard", json!({"files": ["n.txt"]}));
    assert!(!g.work.join("n.txt").exists());
    assert_eq!(paths(&v["status"]["changes"]), vec!["Mb.txt"]);
    let v = g.ok("discard", json!({"files": ["b.txt"]}));
    assert_eq!(
        std::fs::read_to_string(g.work.join("b.txt")).unwrap(),
        "bee\n"
    );
    assert_eq!(v["status"]["changes"], json!([]));
    git(&g.work, &["mv", "r.txt", "r2.txt"]);
    let v = g.ok("discard", json!({"files": ["r2.txt"]}));
    assert!(g.work.join("r.txt").exists() && !g.work.join("r2.txt").exists());
    assert_eq!(v["status"]["staged"], json!([]));
    write(&g.work, "a.txt", "x\n");
    git(&g.work, &["add", "a.txt"]);
    write(&g.work, "b.txt", "y\n");
    write(&g.work, "z.txt", "z\n");
    let v = g.ok("discard", json!({"files": "all"}));
    assert_eq!(
        (&v["status"]["staged"], &v["status"]["changes"]),
        (&json!([]), &json!([]))
    );
    assert!(!g.work.join("z.txt").exists());
}

#[test]
fn bad_requests_are_rejected() {
    let g = setup("gitops-bad");
    g.fails(
        "stage",
        json!({"files": ["../x"]}),
        400,
        "invalid path ../x",
    );
    g.fails(
        "stage",
        json!({"files": ["/etc/passwd"]}),
        400,
        "invalid path /etc/passwd",
    );
    g.fails("stage", json!({}), 400, "files required");
    g.fails("discard", json!({"files": []}), 400, "files required");
    let (c, b) = g.fx.req(
        "POST",
        "/v1/git/stage",
        &json!({"files": "all"}).to_string(),
    );
    assert_eq!(
        (c, js(&b)["error"].clone()),
        (400, json!("worktree or lineId required"))
    );
    let (c, b) = g.fx.req("GET", "/v1/git/status", "");
    assert_eq!(
        (c, js(&b)["error"].clone()),
        (400, json!("worktree or lineId required"))
    );
    let (c, v) = g.status_of("relative/dir");
    assert_eq!(
        (c, v["error"].clone()),
        (400, json!("relative/dir is not an absolute path"))
    );
    let gone = g.fx.base.join("gone");
    let (c, _) = g.status_of(gone.to_str().unwrap());
    assert_eq!(c, 410);
    let (c, _) = g.fx.req("GET", "/v1/git/nope", "");
    assert_eq!(c, 404);
}

#[test]
fn commit_amend_and_push() {
    let g = setup("gitops-commit");
    g.fails(
        "commit",
        json!({"message": "  "}),
        400,
        "commit message required",
    );
    g.fails("commit", json!({"message": "x"}), 409, "nothing to commit");
    write(&g.work, "b.txt", "changed\n");
    write(&g.work, "n.txt", "new\n");
    let v = g.ok("commit", json!({"message": "feat: all", "all": true}));
    let sha = v["commit"].as_str().unwrap().to_string();
    assert_eq!(sha.len(), 40);
    let s = &v["status"];
    assert_eq!((&s["staged"], &s["changes"]), (&json!([]), &json!([])));
    assert_eq!(s["ahead"], 1);
    assert_eq!(
        s["outgoing"][0],
        json!({"sha": sha, "subject": "feat: all"})
    );
    let v = g.ok("commit", json!({"message": "feat: amended", "amend": true}));
    assert_ne!(v["commit"], json!(sha));
    assert_eq!(v["status"]["outgoing"][0]["subject"], "feat: amended");
    let v = g.ok("push", json!({}));
    assert_eq!(
        (
            v["status"]["ahead"].as_u64(),
            v["status"]["outgoing"].clone()
        ),
        (Some(0), json!([]))
    );
    let v = g.ok("switch", json!({"branch": "feat/x", "create": true}));
    assert_eq!(
        (
            v["status"]["branch"].clone(),
            v["status"]["upstream"].clone()
        ),
        (json!("feat/x"), Value::Null)
    );
    write(&g.work, "c.txt", "c\n");
    g.ok("stage", json!({"files": ["c.txt"]}));
    let v = g.ok("commit", json!({"message": "feat: c", "push": true}));
    assert_eq!(v["status"]["upstream"], "origin/feat/x");
    assert_eq!(v["status"]["ahead"], 0);
    let remote = git(&g.other, &["ls-remote", "origin", "feat/x"]);
    assert!(
        remote.starts_with(v["commit"].as_str().unwrap()),
        "{remote}"
    );
}

#[test]
fn push_and_fetch_without_remote_or_branch_fail() {
    let g = setup("gitops-noremote");
    let lone = g.fx.base.join("lone");
    std::fs::create_dir_all(&lone).unwrap();
    git(&lone, &["init", "-q", "-b", "main"]);
    ident(&lone);
    commit(&lone, "a", "a\n", "init");
    let l = lone.to_str().unwrap();
    let (c, v) = g.post_to(l, "push", json!({}));
    assert_eq!(
        (c, v["error"].clone()),
        (409, json!("no remote configured"))
    );
    let (c, v) = g.post_to(l, "fetch", json!({}));
    assert_eq!(
        (c, v["error"].clone()),
        (409, json!("no remote configured"))
    );
    let (c, v) = g.post_to(l, "pull", json!({}));
    assert_eq!(
        (c, v["error"].clone()),
        (409, json!("main has no upstream branch"))
    );
    write(&lone, "b", "b\n");
    let (c, v) = g.post_to(
        l,
        "commit",
        json!({"message": "b", "all": true, "push": true}),
    );
    assert_eq!(c, 409);
    let e = v["error"].as_str().unwrap();
    assert!(
        e.starts_with("committed ") && e.ends_with("but the push failed: no remote configured"),
        "{e}"
    );
    git(&lone, &["checkout", "-q", "--detach"]);
    let (c, v) = g.post_to(l, "push", json!({}));
    assert_eq!((c, v["error"].clone()), (409, json!("HEAD is detached")));
    let (c, v) = g.post_to(l, "pull", json!({}));
    assert_eq!((c, v["error"].clone()), (409, json!("HEAD is detached")));
    let (c, v) = g.status_of(l);
    assert_eq!((c, v["branch"].clone()), (200, Value::Null));
}

#[test]
fn fetch_and_pull_bring_incoming_commits_and_abort_conflicts() {
    let g = setup("gitops-pull");
    commit(&g.other, "o.txt", "o\n", "feat: other");
    git(&g.other, &["push", "-q", "origin", "main"]);
    let v = g.ok("fetch", json!({}));
    assert_eq!(v["status"]["behind"], 1);
    assert_eq!(v["status"]["incoming"][0]["subject"], "feat: other");
    let v = g.ok("pull", json!({}));
    assert_eq!(
        (
            v["status"]["behind"].as_u64(),
            v["status"]["incoming"].clone()
        ),
        (Some(0), json!([]))
    );
    assert!(g.work.join("o.txt").exists());
    commit(&g.other, "a.txt", "theirs\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main"]);
    commit(&g.work, "a.txt", "mine\n", "mine");
    g.fails(
        "pull",
        json!({}),
        409,
        "merge conflicts in a.txt; the pull was aborted",
    );
    let s = g.status();
    assert_eq!(
        (s["operation"].clone(), s["conflicts"].clone()),
        (Value::Null, json!([]))
    );
    assert_eq!(
        std::fs::read_to_string(g.work.join("a.txt")).unwrap(),
        "mine\n"
    );
}

#[test]
fn switch_merge_stash_and_revert() {
    let g = setup("gitops-ops");
    g.fails(
        "switch",
        json!({"branch": "bad..name"}),
        400,
        "invalid branch name bad..name",
    );
    g.fails(
        "switch",
        json!({"branch": "-f"}),
        400,
        "invalid branch name -f",
    );
    g.ok("switch", json!({"branch": "feat/y", "create": true}));
    let f = commit(&g.work, "y.txt", "y\n", "feat: y");
    let v = g.ok("switch", json!({"branch": "main"}));
    assert_eq!(v["status"]["branch"], "main");
    assert_eq!(v["status"]["branches"], json!(["feat/y", "main"]));
    g.fails("merge", json!({"rev": "-x"}), 400, "invalid revision -x");
    g.fails(
        "merge",
        json!({"rev": "nope"}),
        404,
        "unknown revision nope",
    );
    write(&g.work, "a.txt", "dirty\n");
    g.fails(
        "merge",
        json!({"rev": "feat/y"}),
        409,
        "1 uncommitted change(s): commit or stash them first",
    );
    let v = g.ok("stash", json!({}));
    assert_eq!(
        (
            v["status"]["stashes"].as_u64(),
            v["status"]["changes"].clone()
        ),
        (Some(1), json!([]))
    );
    g.fails("stash", json!({}), 409, "nothing to stash");
    let v = g.ok("merge", json!({"rev": "feat/y"}));
    assert_eq!(v["status"]["head"], json!(f));
    let v = g.ok("stash", json!({"pop": true}));
    assert_eq!(
        (
            v["status"]["stashes"].as_u64(),
            paths(&v["status"]["changes"])
        ),
        (Some(0), vec!["Ma.txt".to_string()])
    );
    g.fails("stash", json!({"pop": true}), 409, "no stash to pop");
    g.ok("discard", json!({"files": "all"}));
    g.ok("switch", json!({"branch": "feat/y"}));
    commit(&g.work, "a.txt", "feat side\n", "feat a");
    g.ok("switch", json!({"branch": "main"}));
    commit(&g.work, "a.txt", "main side\n", "main a");
    g.fails(
        "merge",
        json!({"rev": "feat/y"}),
        409,
        "merge conflicts in a.txt; the merge was aborted",
    );
    assert_eq!(g.status()["operation"], Value::Null);
    g.fails(
        "revert",
        json!({"sha": "zz"}),
        400,
        "sha must be 4-64 hex digits",
    );
    g.fails(
        "revert",
        json!({"sha": "deadbeef"}),
        404,
        "unknown commit deadbeef",
    );
    let v = g.ok("revert", json!({"sha": &f[..8]}));
    assert_eq!(v["commit"], v["status"]["head"]);
    assert!(!g.work.join("y.txt").exists());
}

#[test]
fn status_reads_while_an_agent_holds_the_index_lock() {
    let g = setup("gitops-lock");
    write(&g.work, "a.txt", "changed\n");
    let lock = g.work.join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    let s = g.status();
    assert_eq!(paths(&s["changes"]), vec!["Ma.txt"]);
    assert!(lock.exists());
    std::fs::remove_file(lock).unwrap();
}

fn with_submodule(g: &G) -> PathBuf {
    let lib = g.fx.base.join("lib-src");
    git(
        &g.fx.base,
        &["init", "-q", "-b", "main", lib.to_str().unwrap()],
    );
    ident(&lib);
    commit(&lib, "f.txt", "one\n", "lib init");
    git(
        &g.work,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            lib.to_str().unwrap(),
            "lib",
        ],
    );
    git(&g.work, &["commit", "-q", "-m", "add lib"]);
    let inner = g.work.join("lib");
    ident(&inner);
    inner
}

#[test]
fn submodules_are_flagged_and_dirty_inside_cannot_be_staged() {
    let g = setup("gitops-sub");
    let inner = with_submodule(&g);
    let top = std::fs::canonicalize(&inner).unwrap();
    write(&inner, "f.txt", "dirty\n");
    let s = g.status();
    assert_eq!(paths(&s["changes"]), vec!["Mlib"]);
    assert_eq!(
        s["changes"][0]["submodule"],
        json!({"commit": false, "modified": true, "untracked": false})
    );
    assert_eq!(
        s["submodules"],
        json!([{"path": "lib", "worktree": top.to_str().unwrap()}])
    );
    g.fails(
        "stage",
        json!({"files": ["lib"]}),
        409,
        "lib is a submodule with uncommitted changes inside: commit them in the submodule first",
    );
    let (c, inside) = g.status_of(top.to_str().unwrap());
    assert_eq!(c, 200, "{inside}");
    assert!(inside.get("error").is_none(), "{inside}");
    assert_eq!(paths(&inside["changes"]), vec!["Mf.txt"]);

    git(&inner, &["commit", "-q", "-am", "inner"]);
    let s = g.status();
    assert_eq!(
        s["changes"][0]["submodule"],
        json!({"commit": true, "modified": false, "untracked": false})
    );
    let v = g.ok("stage", json!({"files": ["lib"]}));
    assert_eq!(paths(&v["status"]["staged"]), vec!["Mlib"]);
    assert!(v["status"]["staged"][0]["submodule"].is_object(), "{v}");
    let v = g.ok("commit", json!({"message": "bump lib"}));
    assert!(v["commit"].as_str().is_some_and(|c| c.len() == 40), "{v}");
    assert_eq!(v["status"]["changes"], json!([]));
    assert_eq!(v["status"]["staged"], json!([]));
    g.fails(
        "push",
        json!({}),
        409,
        "lib has commits that are not pushed: push the submodule first",
    );
}

fn unreliable_git(fx: &Fx) -> Reap {
    use std::os::unix::fs::PermissionsExt;
    let bin = fx.base.join("shim");
    std::fs::create_dir_all(&bin).unwrap();
    let fail = fx.base.join("fail");
    std::fs::write(
        bin.join("git"),
        format!(
            "#!/bin/sh\nif [ -f '{0}' ]; then while read -r p; do case \" $* \" in *\" $p \"*) echo 'no answer' >&2; exit 128;; esac; done < '{0}'; fi\nPATH=/usr/bin:/bin exec git \"$@\"\n",
            fail.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_overseer"));
    fx.env(&mut c);
    let path = fx.vars().into_iter().find(|(k, _)| *k == "PATH").unwrap().1;
    let path = format!("{}:{}", bin.display(), path.to_string_lossy());
    c.env("PATH", path).args(["daemon", "--interval", "1"]);
    let r = Reap::spawn(c.stderr(std::process::Stdio::null()));
    common::wait(|| std::os::unix::net::UnixStream::connect(&fx.sock).is_ok());
    r
}

fn read(dir: &Path, f: &str) -> String {
    std::fs::read_to_string(dir.join(f)).unwrap()
}

fn half_resolved(g: &G) {
    for (d, text) in [(&g.other, "theirs\n"), (&g.work, "mine\n")] {
        write(d, "b.txt", text);
        commit(d, "a.txt", text, "both");
    }
    git(&g.other, &["push", "-q", "origin", "main"]);
    git(&g.work, &["fetch", "-q"]);
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&g.work)
        .args(["merge", "-q", "origin/main"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    write(&g.work, "a.txt", "resolved by hand\n");
    git(&g.work, &["add", "a.txt"]);
}

#[test]
fn a_merge_that_is_being_resolved_is_left_alone() {
    let g = setup("gitops-unfinished");
    half_resolved(&g);
    let busy = "a merge is in progress in this worktree: finish or abort it first";
    let sha = git(&g.work, &["rev-parse", "HEAD"]).trim().to_string();
    let intact = || {
        assert_eq!(read(&g.work, "a.txt"), "resolved by hand\n");
        assert_eq!(g.status()["operation"], "merge");
    };
    g.fails("pull", json!({}), 409, busy);
    intact();
    g.fails("discard", json!({"files": "all"}), 409, busy);
    intact();
    for (route, body) in [
        ("merge", json!({"rev": "origin/main"})),
        ("revert", json!({"sha": sha})),
        ("stash", json!({})),
    ] {
        assert_eq!(g.post(route, body).0, 409, "{route}");
        intact();
    }
    write(&g.work, "b.txt", "resolved too\n");
    git(&g.work, &["add", "b.txt"]);
    g.fails("stash", json!({}), 409, busy);
    g.fails("pull", json!({}), 409, busy);
    intact();
    g.ok("unstage", json!({"files": "all"}));
    intact();
    assert_eq!(read(&g.work, "b.txt"), "resolved too\n");

    git(&g.work, &["add", "-A"]);
    git(&g.work, &["commit", "-q", "-m", "merged by hand"]);
    git(&g.work, &["checkout", "-q", "-b", "side", "HEAD~1"]);
    commit(&g.work, "side.txt", "s\n", "side");
    git(&g.work, &["checkout", "-q", "main"]);
    git(
        &g.work,
        &[
            "merge",
            "-q",
            "--no-commit",
            "--no-ff",
            "-s",
            "ours",
            "side",
        ],
    );
    let s = g.status();
    assert_eq!(
        (&s["staged"], &s["operation"]),
        (&json!([]), &json!("merge"))
    );
    g.fails("merge", json!({"rev": "side"}), 409, busy);
    g.fails("revert", json!({"sha": sha}), 409, busy);
    g.fails("pull", json!({}), 409, busy);
    assert_eq!(g.status()["operation"], "merge");
}

#[test]
fn a_git_failure_never_reads_as_nothing_to_lose() {
    let g = setup_with("gitops-unsure", unreliable_git);
    let fail = g.fx.base.join("fail");
    write(&g.work, "a.txt", "changed\n");
    std::fs::write(&fail, "cat-file\nls-tree\n").unwrap();
    let (c, v) = g.post("discard", json!({"files": ["a.txt"]}));
    assert_eq!(c, 409, "{v}");
    assert_eq!(read(&g.work, "a.txt"), "changed\n");
    std::fs::write(&fail, "--verify HEAD\n").unwrap();
    for route in ["discard", "unstage"] {
        let (c, v) = g.post(route, json!({"files": "all"}));
        assert_eq!(c, 409, "{route}: {v}");
        assert_eq!(read(&g.work, "a.txt"), "changed\n");
        assert!(git(&g.work, &["ls-files"]).contains("b.txt"));
    }
    std::fs::remove_file(&fail).unwrap();
    g.ok("discard", json!({"files": "all"}));
    assert_eq!(read(&g.work, "a.txt"), "one\n");

    git(&g.work, &["checkout", "-q", "-b", "side"]);
    commit(&g.work, "a.txt", "side\n", "side");
    git(&g.work, &["checkout", "-q", "main"]);
    commit(&g.work, "a.txt", "main\n", "main");
    std::fs::write(&fail, "--abort\n").unwrap();
    let (c, v) = g.post("merge", json!({"rev": "side"}));
    let e = v["error"].as_str().unwrap();
    assert!(
        c == 409 && e.contains("could not be aborted") && e.contains("merge conflicts in a.txt"),
        "{e}"
    );
    assert_eq!(g.status()["operation"], "merge");
}

fn raw(dir: &Path, args: &[&str]) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn a_pull_of_two_heads_whose_first_is_already_in_is_aborted_on_conflict() {
    let g = setup("gitops-two-heads");
    git(&g.other, &["checkout", "-q", "-b", "side"]);
    commit(&g.other, "a.txt", "side\n", "side");
    git(&g.other, &["push", "-q", "origin", "side"]);
    commit(&g.work, "a.txt", "mine\n", "mine");
    git(
        &g.work,
        &["config", "--add", "branch.main.merge", "refs/heads/side"],
    );
    let (c, v) = g.post("pull", json!({}));
    assert_eq!(c, 409);
    let s = g.status();
    assert!(
        s["operation"].is_null() && s["conflicts"] == json!([]),
        "{v} {s}"
    );
}

fn gate(g: &G) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let started = g.fx.base.join("fetching");
    let resolved = g.fx.base.join("resolved");
    let up = g.fx.base.join("slow-upload-pack");
    std::fs::write(
        &up,
        format!(
            "#!/bin/sh\n: > '{}'\nwhile [ ! -e '{}' ]; do sleep 0.1; done\nexec git-upload-pack \"$@\"\n",
            started.display(),
            resolved.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&up, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &g.work,
        &["config", "remote.origin.uploadpack", up.to_str().unwrap()],
    );
    (started, resolved)
}

#[test]
fn a_merge_the_user_starts_while_the_pull_fetches_is_left_alone() {
    let g = setup("gitops-race");
    for (d, text) in [(&g.other, "theirs\n"), (&g.work, "mine\n")] {
        write(d, "b.txt", text);
        commit(d, "a.txt", text, "both");
    }
    git(&g.other, &["push", "-q", "origin", "main"]);
    git(&g.work, &["fetch", "-q"]);
    let (started, resolved) = gate(&g);
    let (c, v) = std::thread::scope(|s| {
        let h = s.spawn(|| g.post("pull", json!({})));
        common::wait(|| started.exists());
        assert!(!raw(&g.work, &["merge", "-q", "origin/main"]));
        write(&g.work, "a.txt", "resolved by hand\n");
        git(&g.work, &["add", "a.txt"]);
        std::fs::write(&resolved, "").unwrap();
        h.join().unwrap()
    });
    assert_eq!(c, 409);
    assert_eq!(read(&g.work, "a.txt"), "resolved by hand\n", "{v}");
    assert_eq!(g.status()["operation"], "merge");
}

#[test]
fn merging_orig_head_with_conflicts_is_aborted() {
    let g = setup("gitops-orig-head");
    git(&g.work, &["checkout", "-q", "-b", "side"]);
    let side = commit(&g.work, "a.txt", "side\n", "side");
    git(&g.work, &["checkout", "-q", "main"]);
    commit(&g.work, "a.txt", "main\n", "main");
    git(&g.work, &["update-ref", "ORIG_HEAD", &side]);
    let (c, v) = g.post("merge", json!({"rev": "ORIG_HEAD"}));
    assert_eq!(c, 409);
    assert!(g.status()["operation"].is_null(), "{v}");
}

#[test]
fn a_branch_ref_git_cannot_read_is_not_an_unborn_branch() {
    let g = setup("gitops-broken-ref");
    write(&g.work, ".git/refs/heads/main", "");
    let (c, v) = g.post("discard", json!({"files": "all"}));
    assert_eq!(c, 409, "{v}");
    assert!(
        g.work.join("b.txt").exists(),
        "committed files deleted: {c}"
    );
}

#[test]
fn a_revert_that_cannot_be_committed_says_what_is_left() {
    let g = setup("gitops-revert-sign");
    let sha = commit(&g.work, "a.txt", "two\n", "two");
    git(&g.work, &["config", "commit.gpgsign", "true"]);
    git(&g.work, &["config", "gpg.program", "/bin/false"]);
    let (c, v) = g.post("revert", json!({"sha": sha}));
    assert_eq!(c, 409);
    let e = v["error"].as_str().unwrap();
    assert!(
        e.contains("the changes of the revert are still staged"),
        "{e}"
    );
}

#[test]
fn a_pull_follows_the_fast_forward_and_squash_settings_of_the_user() {
    let g = setup("gitops-pull-config");
    commit(&g.other, "a.txt", "theirs\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main"]);
    let mine = commit(&g.work, "a.txt", "mine\n", "mine");
    git(&g.work, &["config", "branch.main.mergeOptions", "--squash"]);
    write(&g.work, "b.txt", "kept edit\n");
    let (c, v) = g.post("pull", json!({}));
    let e = v["error"].as_str().unwrap();
    assert!(
        c == 409 && e.ends_with("merge conflicts in a.txt; the pull was aborted"),
        "{e}"
    );
    assert_eq!(read(&g.work, "a.txt"), "mine\n");
    assert_eq!(read(&g.work, "b.txt"), "kept edit\n");
    assert_eq!(git(&g.work, &["rev-parse", "HEAD"]).trim(), mine.trim());
}

fn hook(g: &G, name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let (a, b) = (g.fx.base.join("hook-on"), g.fx.base.join("hook-go"));
    let h = g.work.join(".git/hooks").join(name);
    std::fs::create_dir_all(h.parent().unwrap()).unwrap();
    std::fs::write(
        &h,
        format!(
            "#!/bin/sh\n: > '{}'\nwhile [ ! -e '{}' ]; do sleep 0.1; done\nexit 1\n",
            a.display(),
            b.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&h, std::fs::Permissions::from_mode(0o755)).unwrap();
    (a, b)
}
fn diverge(g: &G) {
    commit(&g.other, "theirs.txt", "t\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main"]);
    git(&g.work, &["checkout", "-q", "-b", "feature"]);
    commit(&g.work, "a.txt", "feature\n", "feature");
    git(&g.work, &["checkout", "-q", "main"]);
    commit(&g.work, "a.txt", "mine\n", "mine");
}

#[test]
fn a_merge_the_user_starts_while_a_hook_of_the_pull_runs_is_left_alone() {
    let g = setup("gitops-hook-merge");
    diverge(&g);
    let (on, go) = hook(&g, "pre-merge-commit");
    let (c, v) = std::thread::scope(|s| {
        let h = s.spawn(|| g.post("pull", json!({})));
        common::wait(|| on.exists());
        git(&g.work, &["reset", "-q", "--hard"]);
        assert!(!raw(&g.work, &["merge", "feature"]));
        write(&g.work, "a.txt", "resolved by hand\n");
        git(&g.work, &["add", "a.txt"]);
        std::fs::write(&go, "").unwrap();
        h.join().unwrap()
    });
    assert_eq!(read(&g.work, "a.txt"), "resolved by hand\n");
    assert!(
        c == 409 && v["error"].as_str().unwrap().contains("finish or abort it"),
        "{v}"
    );
}

#[test]
fn an_edit_staged_while_a_hook_of_the_pull_runs_is_kept() {
    let g = setup("gitops-hook-stage");
    diverge(&g);
    let (on, go) = hook(&g, "pre-merge-commit");
    let (c, v) = std::thread::scope(|s| {
        let h = s.spawn(|| g.post("pull", json!({})));
        common::wait(|| on.exists());
        write(&g.work, "b.txt", "new work\n");
        git(&g.work, &["add", "b.txt"]);
        std::fs::write(&go, "").unwrap();
        h.join().unwrap()
    });
    assert_eq!(read(&g.work, "b.txt"), "new work\n");
    assert!(
        c == 409 && v["error"].as_str().unwrap().contains("finish or abort it"),
        "{v}"
    );
}

#[test]
fn a_merge_that_stops_partway_names_the_files_it_left() {
    let g = setup("gitops-smudge");
    write(&g.other, ".gitattributes", "*.z filter=x\n");
    write(&g.other, "q.z", "z\n");
    commit(&g.other, "a.txt", "theirs\n", "z");
    git(&g.other, &["push", "-q", "origin", "main"]);
    commit(&g.work, "n.txt", "n\n", "n");
    for (k, x) in [
        ("filter.x.required", "true"),
        ("filter.x.smudge", "false"),
        ("filter.x.clean", "cat"),
    ] {
        git(&g.work, &["config", k, x]);
    }
    let (c, v) = g.post("pull", json!({}));
    let e = v["error"].as_str().unwrap();
    assert!(
        c == 409 && e.contains("left changes in a.txt, .gitattributes"),
        "{e}"
    );
}

#[test]
fn a_pull_whose_upstream_branch_is_gone_fails() {
    let g = setup("gitops-gone");
    git(&g.work, &["push", "-q", "origin", "main:side"]);
    git(&g.work, &["fetch", "-q"]);
    git(&g.work, &["branch", "-q", "-u", "origin/side"]);
    git(&g.other, &["push", "-q", "origin", ":side"]);
    let (c, v) = g.post("pull", json!({}));
    assert_eq!(c, 409, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("origin/side is no longer on the remote"),
        "{v}"
    );
}

#[test]
fn pull_ff_takes_any_git_boolean_and_wins_over_merge_ff() {
    for (pull, merge, parents) in [("no", "true", 2), ("0", "true", 2), ("true", "false", 1)] {
        let g = setup(&format!("gitops-ff-{pull}"));
        commit(&g.other, "a.txt", "theirs\n", "theirs");
        git(&g.other, &["push", "-q", "origin", "main"]);
        git(&g.work, &["config", "pull.ff", pull]);
        git(&g.work, &["config", "merge.ff", merge]);
        g.ok("pull", json!({}));
        let line = git(&g.work, &["rev-list", "--parents", "-n1", "HEAD"]);
        assert_eq!(line.split_whitespace().count(), parents + 1, "{pull}");
    }
}

#[test]
fn a_pull_with_autostash_puts_the_edit_back_on_conflict() {
    for squash in [false, true] {
        let g = setup(if squash { "gitops-asq" } else { "gitops-as" });
        commit(&g.other, "a.txt", "theirs\n", "theirs");
        git(&g.other, &["push", "-q", "origin", "main"]);
        commit(&g.work, "a.txt", "mine\n", "mine");
        git(&g.work, &["config", "merge.autostash", "true"]);
        if squash {
            git(&g.work, &["config", "branch.main.mergeOptions", "--squash"]);
        }
        write(&g.work, "b.txt", "edit\n");
        let (c, _) = g.post("pull", json!({}));
        assert_eq!(c, 409);
        assert_eq!(git(&g.work, &["stash", "list"]).trim(), "");
        assert_eq!(read(&g.work, "b.txt"), "edit\n", "squash {squash}");
    }
}

#[test]
fn a_pull_works_when_the_fetch_would_write_to_local_branches() {
    let g = setup("gitops-mirror");
    commit(&g.other, "a.txt", "theirs\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main"]);
    commit(&g.work, "n.txt", "n\n", "mine");
    git(
        &g.work,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/heads/*",
        ],
    );
    g.ok("pull", json!({}));
    assert_eq!(read(&g.work, "a.txt"), "theirs\n");
    assert_eq!(read(&g.work, "n.txt"), "n\n");
    assert_eq!(git(&g.work, &["status", "--porcelain"]), "");
}

#[test]
fn a_revert_stopped_by_a_hook_keeps_what_was_staged_meanwhile() {
    let g = setup("gitops-revert-hook");
    let sha = commit(&g.work, "a.txt", "two\n", "two");
    let (on, go) = hook(&g, "prepare-commit-msg");
    let (c, v) = std::thread::scope(|s| {
        let h = s.spawn(|| g.post("revert", json!({ "sha": sha })));
        common::wait(|| on.exists());
        write(&g.work, "b.txt", "new work\n");
        git(&g.work, &["add", "b.txt"]);
        std::fs::write(&go, "").unwrap();
        h.join().unwrap()
    });
    assert_eq!(c, 409, "{v}");
    assert_eq!(read(&g.work, "b.txt"), "new work\n");
}

#[test]
fn errors_git_prints_on_stdout_reach_the_user() {
    let g = setup("gitops-stdout");
    let sha = commit(&g.work, "a.txt", "two\n", "two");
    g.ok("revert", json!({ "sha": sha }));
    let (c, v) = g.post("revert", json!({ "sha": sha }));
    assert!(
        c == 409 && v["error"].as_str().unwrap().contains("nothing to commit"),
        "{v}"
    );
    assert!(g.status()["operation"].is_null());
    write(&g.work, "a.txt", "stashed\n");
    g.ok("stash", json!({}));
    commit(&g.work, "a.txt", "three\n", "three");
    g.fails(
        "stash",
        json!({"pop": true}),
        409,
        "conflicts in a.txt; the stash is kept",
    );
    assert_eq!(g.status()["stashes"], 1);
}

#[test]
fn counts_git_cannot_give_are_unknown() {
    let g = setup("gitops-unknown");
    assert_eq!(g.status()["ahead"], 0);
    let tip = commit(&g.other, "a.txt", "theirs\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main"]);
    git(&g.work, &["fetch", "-q"]);
    let object = g.work.join(".git/objects").join(&tip[..2]).join(&tip[2..]);
    std::fs::remove_file(&object).unwrap();
    let s = g.status();
    assert!(s["ahead"].is_null() && s["behind"].is_null(), "{s}");
}

#[test]
fn a_pull_merges_a_diverged_branch_whatever_pull_ff_says() {
    let g = setup("gitops-ff-only");
    commit(&g.other, "a.txt", "theirs\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main"]);
    commit(&g.work, "n.txt", "mine\n", "mine");
    git(&g.work, &["config", "pull.ff", "only"]);
    g.ok("pull", json!({}));
    assert_eq!(read(&g.work, "a.txt"), "theirs\n");
}

#[test]
fn a_pull_works_in_a_worktree_of_a_mirror() {
    let g = setup("gitops-mirror-clone");
    let bare = g.fx.base.join("mirror.git");
    let origin = g.fx.base.join("origin.git");
    let s = |p: &Path| p.to_str().unwrap().to_string();
    git(
        &g.fx.base,
        &["clone", "-q", "--mirror", &s(&origin), &s(&bare)],
    );
    ident(&bare);
    let wt = g.fx.base.join("linked");
    git(&bare, &["worktree", "add", "-q", &s(&wt), "main"]);
    git(&bare, &["config", "branch.main.remote", "origin"]);
    git(&bare, &["config", "branch.main.merge", "refs/heads/main"]);
    commit(&g.other, "a.txt", "theirs\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main"]);
    let (c, v) = g.post_to(&s(&wt), "pull", json!({}));
    assert_eq!(c, 200, "{v}");
    assert_eq!(read(&wt, "a.txt"), "theirs\n");
}

#[test]
fn a_conflict_with_an_annotated_tag_or_a_remembered_resolution_is_undone() {
    let g = setup("gitops-tag");
    git(&g.work, &["checkout", "-q", "-b", "side"]);
    commit(&g.work, "a.txt", "side\n", "side");
    git(&g.work, &["tag", "-a", "-m", "v1", "v1"]);
    git(&g.work, &["checkout", "-q", "main"]);
    commit(&g.work, "a.txt", "mine\n", "mine");
    let undone = || {
        let (c, v) = g.post("merge", json!({"rev": "v1"}));
        let e = v["error"].as_str().unwrap();
        assert!(
            c == 409 && e.ends_with("in a.txt; the merge was aborted"),
            "{e}"
        );
        assert_eq!(git(&g.work, &["status", "--porcelain"]), "");
    };
    undone();
    git(&g.work, &["config", "rerere.enabled", "true"]);
    git(&g.work, &["config", "rerere.autoupdate", "true"]);
    raw(&g.work, &["merge", "v1"]);
    write(&g.work, "a.txt", "both\n");
    git(&g.work, &["add", "a.txt"]);
    git(&g.work, &["commit", "-q", "-m", "both"]);
    git(&g.work, &["reset", "-q", "--hard", "HEAD~1"]);
    undone();
}

#[test]
fn a_pull_stops_when_the_branch_changes_while_it_fetches() {
    let g = setup("gitops-switched");
    commit(&g.other, "a.txt", "theirs\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main"]);
    let (started, go) = gate(&g);
    let (c, v) = std::thread::scope(|s| {
        let h = s.spawn(|| g.post("pull", json!({})));
        common::wait(|| started.exists());
        git(&g.work, &["checkout", "-q", "-b", "elsewhere"]);
        std::fs::write(&go, "").unwrap();
        h.join().unwrap()
    });
    assert_eq!(c, 409, "{v}");
    assert_eq!(read(&g.work, "a.txt"), "one\n");
}

#[test]
fn a_merge_blocked_by_a_lock_says_how_to_get_rid_of_it() {
    let g = setup("gitops-left-lock");
    git(&g.work, &["checkout", "-q", "-b", "side"]);
    commit(&g.work, "n.txt", "side\n", "side");
    git(&g.work, &["checkout", "-q", "main"]);
    commit(&g.work, "a.txt", "mine\n", "mine");
    write(&g.work, ".git/index.lock", "");
    let (c, v) = g.post("merge", json!({"rev": "side"}));
    let e = v["error"].as_str().unwrap();
    assert!(
        c == 409 && e.contains("index.lock exists: delete it when"),
        "{e}"
    );
}

#[test]
fn a_checkout_git_cannot_read_never_stands_for_the_repository_around_it() {
    let g = setup("gitops-enclosing");
    let inner = g.work.join("inner");
    git(
        &g.work,
        &["init", "-q", "-b", "main", inner.to_str().unwrap()],
    );
    ident(&inner);
    commit(&inner, "i.txt", "inner\n", "inner");
    write(&g.work, "a.txt", "outer edit\n");
    write(&g.work, "loose.txt", "outer\n");
    let head = inner.join(".git/HEAD");
    let refuse = || {
        for (route, body) in [
            ("discard", json!({"files": "all"})),
            ("stash", json!({})),
            ("stage", json!({"files": "all"})),
            ("commit", json!({"message": "m", "all": true})),
        ] {
            let (c, v) = g.post_to(inner.to_str().unwrap(), route, body);
            assert_eq!(c, 409, "{route}: {v}");
        }
        assert_eq!(read(&g.work, "a.txt"), "outer edit\n");
        assert_eq!(read(&g.work, "loose.txt"), "outer\n");
        assert_eq!(read(&inner, "i.txt"), "inner\n");
        assert_eq!(git(&g.work, &["diff", "--cached", "--name-only"]), "");
    };
    std::fs::write(&head, "").unwrap();
    refuse();
    assert_eq!(g.status_of(inner.to_str().unwrap()).0, 409);
    std::fs::rename(inner.join(".git"), g.fx.base.join("moved")).unwrap();
    refuse();
}

#[test]
fn a_session_in_a_checkout_git_cannot_read_never_acts_around_it() {
    let app = common::App::new("gitops-line", json!({"autoConcurrency": 0}));
    let outer = app.fx.base.join("outer");
    let inner = outer.join("inner");
    for d in [&outer, &inner] {
        git(
            &app.fx.base,
            &["init", "-q", "-b", "main", d.to_str().unwrap()],
        );
        ident(d);
        write(d, "a.txt", "old\n");
        git(d, &["add", "a.txt"]);
        git(d, &["commit", "-q", "-m", "a"]);
    }
    write(&outer, "a.txt", "outer edit\n");
    write(&outer, "loose.txt", "outer\n");
    app.ok(
        "POST",
        "/v1/terms",
        json!({"cwd": inner, "agent": "claude"}),
    );
    let line = || {
        let v = app.ok("GET", "/v1/lines", Value::Null);
        let l = v
            .as_array()?
            .iter()
            .find(|l| l.to_string().contains("inner"))?;
        let id = l["id"].as_str().or(l["line"]["id"].as_str())?;
        Some(id.to_string())
    };
    common::wait(|| line().is_some());
    let id = line().unwrap();
    std::fs::write(inner.join(".git/HEAD"), "").unwrap();
    for _ in 0..4 {
        for (url, body) in [
            (
                "/v1/git/discard".to_string(),
                json!({"lineId": id, "files": "all"}),
            ),
            ("/v1/git/stash".to_string(), json!({"lineId": id})),
            (format!("/v1/lines/{id}/stash?dryRun=false"), json!({})),
        ] {
            let (c, v) = app.req("POST", &url, body);
            assert!(c >= 400, "{url}: {c} {v}");
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    assert_eq!(read(&outer, "a.txt"), "outer edit\n");
    assert_eq!(read(&outer, "loose.txt"), "outer\n");
    assert_eq!(git(&outer, &["stash", "list"]), "");
}

#[test]
fn a_pull_never_merges_what_another_fetch_brought() {
    let g = setup("gitops-two-fetches");
    git(&g.other, &["push", "-q", "origin", "main:side"]);
    let theirs = commit(&g.other, "a.txt", "theirs\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main"]);
    git(&g.work, &["fetch", "-q"]);
    git(
        &g.work,
        &["checkout", "-q", "-b", "feat", "--track", "origin/side"],
    );
    let before = git(&g.work, &["rev-parse", "HEAD"]);
    let (started, go) = gate(&g);
    let (c, v) = std::thread::scope(|s| {
        let h = s.spawn(|| g.post("pull", json!({})));
        common::wait(|| started.exists());
        let line = format!("{}\t\tbranch 'main' of x\n", theirs.trim());
        std::fs::write(&go, "").unwrap();
        for _ in 0..200 {
            let f = g.work.join(".git/FETCH_HEAD");
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            if !text.contains("'main' of x") {
                std::fs::write(&f, format!("{text}{line}")).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        h.join().unwrap()
    });
    assert!(
        c == 409 || git(&g.work, &["rev-parse", "HEAD"]) == before,
        "{c} {v}"
    );
    assert_eq!(read(&g.work, "a.txt"), "one\n");
}

#[test]
fn a_pull_brings_the_first_commits_of_an_empty_branch() {
    let g = setup("gitops-unborn");
    let empty = g.fx.base.join("empty");
    let s = |p: &Path| p.to_str().unwrap().to_string();
    git(&g.fx.base, &["init", "-q", "-b", "main", &s(&empty)]);
    git(
        &empty,
        &["remote", "add", "origin", &s(&g.fx.base.join("origin.git"))],
    );
    git(&empty, &["fetch", "-q"]);
    git(&empty, &["config", "branch.main.remote", "origin"]);
    git(&empty, &["config", "branch.main.merge", "refs/heads/main"]);
    git(&empty, &["config", "pull.ff", "false"]);
    let (c, v) = g.post_to(&s(&empty), "pull", json!({}));
    assert_eq!(c, 200, "{v}");
    assert_eq!(read(&empty, "a.txt"), "one\n");
}

#[test]
fn a_pull_updates_the_remote_branches_next_to_other_local_refspecs() {
    let g = setup("gitops-mixed");
    commit(&g.other, "a.txt", "theirs\n", "theirs");
    git(&g.other, &["push", "-q", "origin", "main", "main:pr/1"]);
    let spec = "+refs/heads/pr/*:refs/heads/pr/*";
    git(&g.work, &["config", "--add", "remote.origin.fetch", spec]);
    commit(&g.work, "n.txt", "n\n", "mine");
    g.ok("pull", json!({}));
    let s = g.status();
    assert_eq!((&s["ahead"], &s["behind"]), (&json!(2), &json!(0)));
    let subject = git(&g.work, &["log", "-1", "--format=%s"]);
    assert!(subject.starts_with("Merge branch 'main' of"), "{subject}");
}

#[test]
fn a_pull_writes_the_message_git_pull_writes() {
    for option in ["", "merge.log", "mergeOptions"] {
        let g = setup(&format!("gitops-message-{option}"));
        commit(&g.other, "a.txt", "theirs\n", "theirs");
        git(&g.other, &["push", "-q", "origin", "main"]);
        commit(&g.work, "n.txt", "n\n", "mine");
        match option {
            "merge.log" => git(&g.work, &["config", "merge.log", "true"]),
            "mergeOptions" => git(&g.work, &["config", "branch.main.mergeOptions", "--log"]),
            _ => String::new(),
        };
        let twin = g.fx.base.join("twin");
        let s = |p: &Path| p.to_str().unwrap().to_string();
        assert!(std::process::Command::new("cp")
            .args(["-a", &s(&g.work), &s(&twin)])
            .status()
            .unwrap()
            .success());
        git(&twin, &["pull", "-q", "--no-rebase", "--no-edit"]);
        g.ok("pull", json!({}));
        let message = |d: &Path| git(d, &["log", "-1", "--format=%B"]);
        assert_eq!(message(&g.work), message(&twin), "{option}");
    }
}

#[test]
fn a_pull_never_merges_the_same_branch_of_another_remote() {
    let g = setup("gitops-fork-fetch");
    let work = g.work.to_str().unwrap();
    let sha = git(&g.work, &["rev-parse", "HEAD"]);
    let fetched = |url: &str| {
        let line = format!("{}\t\tbranch 'main' of {url}\n", sha.trim());
        std::fs::write(g.work.join(".git/FETCH_HEAD"), line).unwrap();
        overseer::git::fetched(work, "origin", &["refs/heads/main"], None).map(|f| f.heads.len())
    };
    let url = |name: &str, url: &str| {
        git(&g.work, &["config", &format!("remote.{name}.url"), url]);
    };
    url("origin", "https://me:secret@example.com/a/repo.git/");
    url("fork", "git@example.com:b/repo.git");
    assert_eq!(fetched("https://example.com/a/repo"), Ok(1));
    assert!(fetched("example.com:b/repo").is_err());
    assert_eq!(fetched("https://elsewhere.example/a/repo"), Ok(1));
    url("fork", "https://example.com/a/repo");
    assert_eq!(fetched("https://example.com/a/repo"), Ok(1));
    git(&g.work, &["config", "remote.origin.promisor", "true"]);
    let filter = "remote.origin.partialclonefilter";
    git(&g.work, &["config", filter, "blob:none"]);
    assert_eq!(fetched("https://example.com/a/repo"), Ok(1));
    url("origin", "/x of o");
    url("fork", "o");
    assert_eq!(fetched("/x of o"), Ok(1));
    url("fork", ".");
    let line = format!("{}\t\tbranch 'main' of .\n", sha.trim());
    std::fs::write(g.work.join(".git/FETCH_HEAD"), line).unwrap();
    assert!(overseer::git::fetched(work, ".", &["refs/heads/main"], None).is_ok());
}
