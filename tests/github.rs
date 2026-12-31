use overseer::github;
use overseer::procs::{Probe, ProcInfo};
use overseer::{Config, Ctx};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Once;

static INIT: Once = Once::new();
static N: AtomicUsize = AtomicUsize::new(0);

fn answers(d: &Path, clone_from: &Path) -> String {
    let head = git(&d.join("origin.git"), &["rev-parse", "refs/pull/7/head"]);
    script(
        d,
        &format!(
            "case \"$1 $2\" in \"repo clone\") exec git clone -q {} \"$4\" ;; \"pr view\") echo '{{\"headRefOid\":\"{head}\"}}' ;; *) exit 9 ;; esac",
            clone_from.display()
        ),
    )
}

fn pull(head: Option<&str>) -> github::Pull<'_> {
    github::Pull {
        repo: "acme/api",
        number: 7,
        head,
    }
}

fn tmp() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("gh-{}", std::process::id()))
}

fn setup() -> PathBuf {
    INIT.call_once(|| {
        let _ = std::fs::remove_dir_all(tmp());
        std::fs::create_dir_all(tmp().join("home")).unwrap();
        std::env::set_var("HOME", tmp().join("home"));
        std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_CEILING_DIRECTORIES", tmp().canonicalize().unwrap());
    });
    let d = tmp().join(format!("t{}", N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

struct Nobody;

impl Probe for Nobody {
    fn info(&self, _: u32) -> Option<ProcInfo> {
        None
    }
    fn list(&self) -> Vec<(u32, Vec<String>)> {
        vec![]
    }
    fn cwd(&self, _: u32) -> Option<String> {
        None
    }
}

fn ctx<'a>(base: &Path, probe: &'a Nobody) -> Ctx<'a> {
    Ctx {
        claude_dir: base.join("claude"),
        codex_dir: base.join("codex"),
        gemini_dir: base.join("gemini"),
        vibe_dir: base.join("vibe"),
        state_dir: base.join("state"),
        snapshot: base.join("snapshot.json"),
        now_ms: overseer::util::now_ms(),
        probe,
        tmux: None,
        config: Config {
            station_id: "test".into(),
            owner: "t@example.com".into(),
            roots: vec![],
            idle_after_ms: 600_000,
            mcp_hints: vec![],
            accept_remote_commands: false,
            ssh: Default::default(),
            remote_command: "overseer".into(),
            repos: Default::default(),
            worktree_dir: base.join("store"),
            start_args: vec![],
            memory_policy: None,
            auto_concurrency: 0,
            auto_organize: false,
            worktree_fetch: false,
            worktree_stale_days: 14,
            session_tasks_days: 7,
            discover_roots: vec![],
        },
    }
}

fn script(dir: &Path, body: &str) -> String {
    let p = dir.join("gh");
    let src = dir.join("gh.src");
    std::fs::write(&src, format!("#!/bin/sh\n{body}\n")).unwrap();
    // Written by a child process: a write fd held here leaks into git children forked by
    // parallel tests, and exec of the script then fails with ETXTBSY ("Text file busy").
    assert!(Command::new("cp")
        .arg(&src)
        .arg(&p)
        .status()
        .unwrap()
        .success());
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_string_lossy().into_owned()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn origin(base: &Path) -> (PathBuf, String) {
    let src = base.join("src");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q"]);
    git(&src, &["config", "user.email", "t@example.com"]);
    git(&src, &["config", "user.name", "t"]);
    std::fs::write(src.join("a.txt"), "one\n").unwrap();
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "first"]);
    git(&src, &["switch", "-q", "-c", "feature"]);
    std::fs::write(src.join("b.txt"), "two\n").unwrap();
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "feature"]);
    let head = git(&src, &["rev-parse", "HEAD"]);
    git(&src, &["switch", "-q", "main"]);
    let bare = base.join("origin.git");
    git(
        base,
        &[
            "clone",
            "-q",
            "--bare",
            src.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );
    git(&bare, &["update-ref", "refs/pull/7/head", &head]);
    git(&bare, &["branch", "-D", "feature"]);
    (bare, head)
}

const SEARCH: &str = r#"{"data":{"viewer":{"login":"me"},"search":{"nodes":[
 {"number":7,"title":"Fix login","url":"https://github.com/acme/api/pull/7","isDraft":false,"updatedAt":"2026-10-29T10:00:00Z","headRefName":"fix/login","baseRefName":"main","additions":12,"deletions":3,"changedFiles":2,"reviewDecision":"REVIEW_REQUIRED","author":{"login":"bob"},"repository":{"nameWithOwner":"acme/api"},"reviews":{"nodes":[{"author":{"login":"me"},"state":"COMMENTED"},{"author":{"login":"me"},"state":"PENDING"}]}},
 {"number":9,"title":"WIP","url":"https://github.com/acme/web/pull/9","isDraft":true,"updatedAt":"2026-10-28T10:00:00Z","headRefName":"wip","baseRefName":"main","additions":1,"deletions":0,"changedFiles":1,"reviewDecision":null,"author":{"login":"eve"},"repository":{"nameWithOwner":"acme/web"},"reviews":{"nodes":[{"author":{"login":"bob"},"state":"APPROVED"}]}},
 {}
]}}}"#;

#[test]
fn lists_review_requests_from_gh_graphql() {
    let d = setup();
    std::fs::write(d.join("out.json"), SEARCH).unwrap();
    let gh = script(
        &d,
        &format!(
            "[ \"$1 $2\" = \"api graphql\" ] || exit 9\necho \"$@\" > {log}\ncat {out}",
            log = d.join("args").display(),
            out = d.join("out.json").display()
        ),
    );
    let v = github::fetch(&gh).unwrap();
    let args = std::fs::read_to_string(d.join("args")).unwrap();
    assert!(args.contains("review-requested:@me"), "{args}");
    assert_eq!(v["login"], "me");
    let prs = v["prs"].as_array().unwrap();
    assert_eq!(prs.len(), 2);
    assert_eq!(prs[0]["repo"], "acme/api");
    assert_eq!(prs[0]["author"], "bob");
    assert_eq!(prs[0]["reviewed"], true);
    assert_eq!(prs[0]["myState"], "COMMENTED");
    assert_eq!(prs[0]["additions"], 12);
    assert_eq!(prs[1]["isDraft"], true);
    assert_eq!(prs[1]["reviewed"], false);
    assert_eq!(prs[1]["reviewDecision"], json!(null));
}

#[test]
fn reports_missing_and_logged_out_gh() {
    let d = setup();
    let e = github::fetch(d.join("nope").to_str().unwrap()).unwrap_err();
    assert_eq!((e.0, e.2), (424, "missing"));
    let gh = script(
        &d,
        "echo 'To get started with GitHub CLI, please run:  gh auth login' >&2\nexit 4",
    );
    let e = github::fetch(&gh).unwrap_err();
    assert_eq!((e.0, e.2), (424, "auth"), "{}", e.1);
    let gh = script(
        &d,
        "[ \"$1\" = auth ] && exit 0\necho 'HTTP 502: Bad gateway' >&2\nexit 1",
    );
    let e = github::fetch(&gh).unwrap_err();
    assert_eq!((e.0, e.2), (502, "failed"));
    assert!(e.1.contains("Bad gateway"), "{}", e.1);
}

#[test]
fn offline_with_a_stored_token_is_a_network_error_not_a_logout() {
    let d = setup();
    let gh = script(
        &d,
        "case \"$1 $2\" in\n\"auth status\") echo 'The token in ~/.config/gh/hosts.yml is invalid' >&2; exit 1;;\n\"auth token\") echo gho_x; exit 0;;\nesac\necho 'Post \"https://api.github.com/graphql\": proxyconnect tcp: connection refused' >&2\nexit 1",
    );
    let e = github::fetch(&gh).unwrap_err();
    assert_eq!((e.0, e.2), (502, "failed"), "{}", e.1);
    assert!(e.1.starts_with("GitHub could not be reached"), "{}", e.1);
    assert!(e.1.contains("connection refused"), "{}", e.1);
    assert!(!e.1.contains("not logged in"), "{}", e.1);
}

#[test]
fn logged_out_gh_is_still_reported_as_auth() {
    let d = setup();
    let gh = script(&d, "echo 'no oauth token found' >&2\nexit 1");
    let e = github::fetch(&gh).unwrap_err();
    assert_eq!((e.0, e.2), (424, "auth"), "{}", e.1);
    assert_eq!(e.1, "gh is not logged in on this host");
}

#[test]
fn clones_and_checks_out_the_pr_head_in_a_worktree() {
    let d = setup();
    let (bare, head) = origin(&d);
    let gh = answers(&d, &bare);
    let probe = Nobody;
    let c = ctx(&d, &probe);
    let clones = d.join("reviews");
    let p = github::prepare(&c, &gh, &clones, None, &pull(None), &|_, _| Ok(())).unwrap();
    assert_eq!(
        Path::new(&p.root),
        clones.join("acme/api").canonicalize().unwrap()
    );
    assert_eq!(p.branch, "review/pr-7");
    assert!(p.worktree.starts_with(d.join("store").to_str().unwrap()));
    assert_eq!(git(Path::new(&p.worktree), &["rev-parse", "HEAD"]), head);
    assert!(Path::new(&p.worktree).join("b.txt").exists());

    git(
        Path::new(&p.root),
        &["config", "core.hooksPath", ".githooks"],
    );
    let hooks = Path::new(&p.worktree).join(".githooks");
    let ran = d.join("hook.ran");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(
        hooks.join("post-merge"),
        format!("#!/bin/sh\necho ran > '{}'\n", ran.display()),
    )
    .unwrap();
    std::fs::set_permissions(
        hooks.join("post-merge"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    git(Path::new(&p.worktree), &["reset", "-q", "--hard", "HEAD~1"]);
    let again = github::prepare(&c, &gh, &clones, None, &pull(None), &|_, _| Ok(())).unwrap();
    assert_eq!(again.worktree, p.worktree);
    assert_eq!(git(Path::new(&p.worktree), &["rev-parse", "HEAD"]), head);
    assert!(!ran.exists());

    git(
        Path::new(&p.root),
        &["worktree", "remove", "--force", &p.worktree],
    );
    git(Path::new(&p.root), &["branch", "-f", "review/pr-7", "main"]);
    let third = github::prepare(&c, &gh, &clones, None, &pull(None), &|_, _| Ok(())).unwrap();
    assert_eq!(
        git(Path::new(&third.worktree), &["rev-parse", "HEAD"]),
        head
    );
}

#[test]
fn an_existing_checkout_follows_the_pull_request_or_says_why_not() {
    let d = setup();
    let (bare, first) = origin(&d);
    let gh = script(
        &d,
        &format!(
            "case \"$1 $2\" in \"repo clone\") exec git clone -q {0} \"$4\" ;; \"pr view\") printf '{{\"headRefOid\":\"%s\"}}' \"$(cat {1}/now)\" ;; *) exit 9 ;; esac",
            bare.display(),
            d.display()
        ),
    );
    let probe = Nobody;
    let c = ctx(&d, &probe);
    let clones = d.join("reviews");
    let prepare =
        |want: Option<&str>| github::prepare(&c, &gh, &clones, None, &pull(want), &|_, _| Ok(()));
    let src = d.join("src");
    let push = |file: &str, from: &str| {
        git(&src, &["checkout", "-q", "--detach", from]);
        std::fs::write(src.join(file), "x\n").unwrap();
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-q", "-m", file]);
        let spec = "+HEAD:refs/pull/7/head";
        git(&src, &["push", "-q", bare.to_str().unwrap(), spec]);
        let sha = git(&src, &["rev-parse", "HEAD"]);
        std::fs::write(d.join("now"), &sha).unwrap();
        sha
    };
    std::fs::write(d.join("now"), &first).unwrap();
    let p = prepare(Some(&first)).unwrap();
    let wt = Path::new(&p.worktree).to_path_buf();
    let at = || git(&wt, &["rev-parse", "HEAD"]);

    let forced = push("forced.txt", "main");
    prepare(Some(&first)).unwrap();
    assert_eq!(at(), forced);

    let wrong = "e".repeat(40);
    std::fs::write(d.join("now"), &wrong).unwrap();
    let e = prepare(Some(&wrong)).err().unwrap();
    assert!(e.0 == 409 && e.1.contains("does not have"), "{e:?}");
    let e = prepare(None).err().unwrap();
    assert!(e.0 == 409 && e.1.contains("does not have"), "{e:?}");
    std::fs::write(d.join("now"), &forced).unwrap();

    std::fs::write(wt.join("notes.txt"), "mine\n").unwrap();
    std::fs::write(wt.join("a.txt"), "mine\n").unwrap();
    prepare(None).unwrap();
    let next = push("next.txt", &forced);
    let e = prepare(None).err().unwrap();
    assert!(e.0 == 409 && e.1.contains("changes of its own"), "{e:?}");
    assert_eq!(at(), forced);
    git(&wt, &["checkout", "-q", "a.txt"]);
    prepare(None).unwrap();
    assert_eq!(at(), next);
    assert!(wt.join("notes.txt").exists());

    let id = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
    let empty = ["commit", "-q", "--allow-empty", "-m", "mine"];
    git(&wt, &[&id[..], &empty[..]].concat());
    let own = at();
    prepare(None).unwrap();
    assert_eq!(at(), own);
    push("again.txt", "main");
    let e = prepare(None).err().unwrap();
    assert!(e.0 == 409 && e.1.contains("commits of its own"), "{e:?}");
    assert_eq!(at(), own);

    git(&wt, &["reset", "-q", "--hard", &next]);
    std::fs::rename(&bare, d.join("away.git")).unwrap();
    prepare(Some(&next)).unwrap();
    assert!(prepare(Some(&own)).is_err());
}

#[test]
fn reuses_a_known_local_clone() {
    let d = setup();
    let (bare, head) = origin(&d);
    let local = d.join("local");
    git(
        &d,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            local.to_str().unwrap(),
        ],
    );
    let gh = answers(&d, &d.join("no-clone"));
    let probe = Nobody;
    let c = ctx(&d, &probe);
    let p = github::prepare(
        &c,
        &gh,
        &d.join("reviews"),
        Some(local.to_string_lossy().into_owned()),
        &pull(None),
        &|_, _| Ok(()),
    )
    .unwrap();
    assert_eq!(Path::new(&p.root), local);
    assert!(!d.join("reviews").exists());
    assert_eq!(git(Path::new(&p.worktree), &["rev-parse", "HEAD"]), head);
}

#[test]
fn a_head_github_does_not_confirm_is_not_reviewed() {
    let d = setup();
    let (bare, _) = origin(&d);
    let probe = Nobody;
    let c = ctx(&d, &probe);
    for (i, answer) in ["exit 1", "echo '{}'", "echo '{\"headRefOid\":\"beef\"}'"]
        .iter()
        .enumerate()
    {
        let gh = script(
            &d,
            &format!(
                "[ \"$1 $2\" = \"pr view\" ] && {{ {answer}; exit; }}\nexec git clone -q {} \"$4\"",
                bare.display()
            ),
        );
        let clones = d.join(format!("reviews{i}"));
        let made = github::prepare(&c, &gh, &clones, None, &pull(None), &|_, _| Ok(()));
        assert!(made.is_err(), "{answer}");
    }
}

#[test]
fn a_failed_clone_leaves_nothing_that_looks_like_a_repo() {
    let d = setup();
    let (bare, head) = origin(&d);
    let bad = script(&d, "mkdir -p \"$4/.git\"\nexit 1");
    let probe = Nobody;
    let c = ctx(&d, &probe);
    let clones = d.join("reviews");
    assert!(github::prepare(&c, &bad, &clones, None, &pull(None), &|_, _| Ok(())).is_err());
    assert!(!clones.join("acme/api").exists());
    assert!(!clones.join("acme/api.partial").exists());
    let gh = answers(&d, &bare);
    let p = github::prepare(&c, &gh, &clones, None, &pull(None), &|_, _| Ok(())).unwrap();
    assert_eq!(git(Path::new(&p.worktree), &["rev-parse", "HEAD"]), head);
    assert!(!clones.join("acme/api.partial").exists());
}

#[test]
fn agent_configuration_changed_by_a_pull_request_is_named() {
    let d = setup();
    let (bare, _) = origin(&d);
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let work = d.join("work");
    git(&d, &["clone", "-q", &s(&bare), &s(&work)]);
    git(&work, &["config", "user.email", "t@example.com"]);
    git(&work, &["config", "user.name", "t"]);
    let write = |p: &str, text: &str| {
        let f = work.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    };
    let commit = || {
        git(&work, &["add", "-A", "-f"]);
        git(&work, &["commit", "-q", "-m", "c"]);
    };
    let found = |base: Option<&str>| {
        overseer::agent_files::agent_config(&s(&work), base, "HEAD")
            .unwrap()
            .files
    };

    write("docs/rules.md", "one\n");
    write(".claude/settings.json", "{}\n");
    std::os::unix::fs::symlink("../docs/rules.md", work.join(".claude/rules.md")).unwrap();
    commit();
    git(&work, &["push", "-q", "origin", "main"]);

    git(&work, &["switch", "-q", "-c", "pr"]);
    write("src/a.txt", "code\n");
    commit();
    assert!(found(Some("main")).is_empty());
    assert!(found(None).is_empty());
    let clean = git(&work, &["rev-parse", "HEAD"]);

    for p in overseer::agents::REPO_CONFIG {
        for at in [format!("{p}/x"), p.to_string(), format!("sub/dir/{p}")] {
            if at == ".claude" {
                continue;
            }
            git(&work, &["reset", "-q", "--hard", &clean]);
            write(&at, "changed\n");
            commit();
            assert_eq!(found(Some("main")), [at]);
        }
    }

    git(&work, &["reset", "-q", "--hard", &clean]);
    write(".CLAUDE/hooks.json", "x\n");
    commit();
    assert_eq!(found(Some("main")), [".CLAUDE/hooks.json"]);

    git(&work, &["reset", "-q", "--hard", &clean]);
    write("docs/rules.md", "two\n");
    commit();
    assert_eq!(found(Some("main")), ["docs/rules.md"]);

    git(&work, &["reset", "-q", "--hard", &clean]);
    git(&work, &["rm", "-q", ".claude/settings.json"]);
    git(&work, &["commit", "-q", "-m", "gone"]);
    assert_eq!(found(Some("main")), [".claude/settings.json"]);

    for p in [
        ".github/extensions/x/extension.mjs",
        ".github/skills/x/SKILL.md",
        ".github/lsp.json",
        ".claude/skills/x/run.sh",
        ".mcp.json",
        "opencode.json",
        "pkg/AGENTS.md",
    ] {
        git(&work, &["reset", "-q", "--hard", &clean]);
        write(p, "x\n");
        commit();
        assert_eq!(found(Some("main")), [p]);
    }

    git(&work, &["reset", "-q", "--hard", &clean]);
    let other = d.join("other");
    git(&d, &["clone", "-q", &s(&bare), &s(&other)]);
    git(&other, &["config", "user.email", "t@example.com"]);
    git(&other, &["config", "user.name", "t"]);
    std::fs::write(other.join("AGENTS.md"), "base\n").unwrap();
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "base moves"]);
    git(&other, &["push", "-q", "origin", "main"]);
    git(&work, &["pull", "-q", "--no-rebase", "origin", "main"]);
    git(&work, &["update-ref", "refs/remotes/origin/main", "HEAD~1"]);
    assert!(found(Some("main")).is_empty());

    assert_eq!(
        found(Some("no-such-branch")),
        [
            ".claude/rules.md",
            ".claude/settings.json",
            "AGENTS.md",
            "docs/rules.md"
        ]
    );
}

#[test]
fn files_that_agent_configuration_reaches_are_named_too() {
    let d = setup();
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let (bare, work) = (d.join("origin.git"), d.join("work"));
    git(&d, &["init", "-q", "--bare", "-b", "main", &s(&bare)]);
    git(&d, &["clone", "-q", &s(&bare), &s(&work)]);
    git(&work, &["config", "user.email", "t@example.com"]);
    git(&work, &["config", "user.name", "t"]);
    let write = |p: &str, text: &str| {
        std::fs::create_dir_all(work.join(p).parent().unwrap()).unwrap();
        std::fs::write(work.join(p), text).unwrap();
    };
    let commit = || {
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "c"]);
    };
    write("real/settings.json", "{}\n");
    std::fs::create_dir_all(work.join("mid")).unwrap();
    std::os::unix::fs::symlink("../real", work.join("mid/link")).unwrap();
    std::os::unix::fs::symlink("mid/link", work.join(".gemini")).unwrap();
    std::os::unix::fs::symlink("loop-b", work.join(".cursor")).unwrap();
    std::os::unix::fs::symlink(".cursor", work.join("loop-b")).unwrap();
    write(
        ".claude/settings.json",
        r#"{"hooks": {"Stop": [{"command": "\"$CLAUDE_PROJECT_DIR\"/scripts/check.sh --fast"}]}}"#,
    );
    write("scripts/check.sh", ". ./scripts/lib.sh\n");
    write("scripts/lib.sh", "true\n");
    write(
        "CLAUDE.md",
        "See @docs/rules.md. Plain mention of docs/notes.md\n",
    );
    write("sub/AGENTS.md", "@../docs/more.md and @local.md\n");
    for p in [
        "docs/rules.md",
        "docs/notes.md",
        "docs/more.md",
        "sub/local.md",
        "src/a.txt",
    ] {
        write(p, "one\n");
    }
    commit();
    git(&work, &["branch", "-M", "main"]);
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    git(&work, &["switch", "-q", "-c", "pr"]);
    let clean = git(&work, &["rev-parse", "HEAD"]);
    let found = |p: &str| {
        git(&work, &["reset", "-q", "--hard", &clean]);
        write(p, "changed\n");
        commit();
        overseer::agent_files::agent_config(&s(&work), Some("main"), "HEAD")
            .unwrap()
            .files
    };
    for p in [
        "real/settings.json",
        "scripts/check.sh",
        "scripts/lib.sh",
        "docs/rules.md",
        "docs/more.md",
        "sub/local.md",
    ] {
        assert_eq!(found(p), [p], "{p}");
    }
    for p in ["docs/notes.md", "src/a.txt"] {
        assert!(found(p).is_empty(), "{p}");
    }
    git(&work, &["reset", "-q", "--hard", &clean]);
    git(&work, &["rm", "-q", "scripts/lib.sh"]);
    git(&work, &["commit", "-q", "-m", "gone"]);
    let gone = overseer::agent_files::agent_config(&s(&work), Some("main"), "HEAD").unwrap();
    assert!(
        gone.files.is_empty(),
        "a removed script adds nothing to run"
    );
}

#[test]
fn agent_files_are_followed_through_links_folders_globs_and_other_spellings() {
    let d = setup();
    let (bare, _) = origin(&d);
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let work = d.join("work");
    git(&d, &["clone", "-q", &s(&bare), &s(&work)]);
    git(&work, &["config", "user.email", "t@example.com"]);
    git(&work, &["config", "user.name", "t"]);
    let write = |p: &str, text: &str| {
        std::fs::create_dir_all(work.join(p).parent().unwrap()).unwrap();
        std::fs::write(work.join(p), text).unwrap();
    };
    let link = |to: &str, p: &str| {
        std::fs::create_dir_all(work.join(p).parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(to, work.join(p)).unwrap();
    };
    let commit = || {
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "c"]);
    };
    link("../skills", ".claude/skills");
    link("../shared/foo", "skills/foo");
    write("CLAUDE.md", "@docs/rules.md\n");
    link("../policy/rules.md", "docs/rules.md");
    write(
        ".mcp.json",
        r#"{"command": "node", "args": ["./tools/server"]}"#,
    );
    write("opencode.json", r#"{"instructions": ["guides/*.md"]}"#);
    write(
        ".opencode/plugin/p.ts",
        "import { x } from \"../../lib/helper\";\n",
    );
    write(
        ".claude/settings.json",
        r#"{"command": "powershell -File .\\win\\check.ps1", "allow": "Edit(src/**)"}"#,
    );
    let reached = [
        "shared/foo/SKILL.md",
        "policy/rules.md",
        "tools/server/index.js",
        "guides/a.md",
        "lib/helper.ts",
        "win/check.ps1",
    ];
    for p in reached.iter().chain(&["src/a.ts", "tools/server/util.js"]) {
        write(p, "one\n");
    }
    commit();
    git(&work, &["push", "-q", "origin", "main"]);
    let clean = git(&work, &["rev-parse", "HEAD"]);
    let found = |p: &str| {
        git(&work, &["checkout", "-q", "--detach", &clean]);
        write(p, "two\n");
        commit();
        let tip = git(&work, &["rev-parse", "HEAD"]);
        git(&work, &["checkout", "-q", "--detach", &clean]);
        overseer::agent_files::agent_config(&s(&work), Some("main"), tip.trim())
            .unwrap()
            .files
    };
    for p in reached {
        assert_eq!(found(p), [p], "{p}");
    }
    for p in ["src/a.ts", "tools/server/util.js"] {
        assert!(found(p).is_empty(), "{p}");
    }
}

#[test]
fn reviewing_again_keeps_commits_made_on_the_review_branch() {
    let d = setup();
    let (bare, _) = origin(&d);
    let local = d.join("local");
    git(
        &d,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            local.to_str().unwrap(),
        ],
    );
    let gh = answers(&d, &d.join("no-clone"));
    let probe = Nobody;
    let c = ctx(&d, &probe);
    let l = Some(local.to_string_lossy().into_owned());
    let p = github::prepare(
        &c,
        &gh,
        &d.join("reviews"),
        l.clone(),
        &pull(None),
        &|_, _| Ok(()),
    )
    .unwrap();
    let wt = Path::new(&p.worktree);
    std::fs::write(wt.join("fix.txt"), "fix\n").unwrap();
    git(wt, &["add", "-A"]);
    git(
        wt,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "-m",
            "local fix",
        ],
    );
    let mine = git(wt, &["rev-parse", "HEAD"]);
    std::fs::remove_dir_all(wt).unwrap();
    overseer::worktrees::cleanup(&c, &p.worktree, false, Some(local.to_str().unwrap())).unwrap();
    assert_eq!(git(&local, &["rev-parse", "review/pr-7"]), mine);
    let e = github::prepare(&c, &gh, &d.join("reviews"), l, &pull(None), &|_, _| Ok(()))
        .err()
        .unwrap();
    assert!(e.0 == 409 && e.1.contains("commits of its own"), "{e:?}");
    assert_eq!(git(&local, &["rev-parse", "review/pr-7"]), mine);
}

#[test]
fn a_configuration_too_long_to_follow_names_every_changed_file() {
    let d = setup();
    let (bare, _) = origin(&d);
    let work = d.join("work");
    git(
        &d,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            work.to_str().unwrap(),
        ],
    );
    git(&work, &["config", "user.email", "t@example.com"]);
    git(&work, &["config", "user.name", "t"]);
    std::fs::create_dir_all(work.join(".claude")).unwrap();
    let mut hook = String::new();
    for i in 0..100 {
        std::fs::create_dir_all(work.join(format!("d{i}"))).unwrap();
        std::fs::write(work.join(format!("d{i}/f.txt")), "1\n").unwrap();
        hook.push_str(&format!("cd d{i} "));
    }
    (0..8_000).for_each(|i| hook.push_str(&format!("word{i} ")));
    let commit = || {
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "c"]);
    };
    std::fs::write(work.join(".claude/settings.json"), hook).unwrap();
    commit();
    git(&work, &["push", "-q", "origin", "main"]);
    std::fs::write(work.join("plain.txt"), "1\n").unwrap();
    commit();
    let found =
        overseer::agent_files::agent_config(work.to_str().unwrap(), Some("main"), "HEAD").unwrap();
    assert_eq!(found.files, ["plain.txt"]);
    assert!(!found.complete);
}

fn found_after(files: &[(&str, &str)], changed: &[&str]) -> overseer::agent_files::AgentConfig {
    let d = setup();
    git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["config", "user.email", "t@example.com"]);
    git(&d, &["config", "user.name", "t"]);
    let commit = |files: &[(&str, &str)]| {
        for (p, text) in files {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), text).unwrap();
        }
        git(&d, &["add", "-A"]);
        git(&d, &["commit", "-q", "-m", "c"]);
    };
    commit(files);
    git(&d, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let next: Vec<(&str, String)> = changed
        .iter()
        .map(|p| {
            let old = files.iter().find(|(f, _)| f == p).map_or("", |(_, t)| t);
            (*p, format!("{old}\n\n"))
        })
        .collect();
    let next: Vec<(&str, &str)> = next.iter().map(|(p, t)| (*p, t.as_str())).collect();
    commit(&next);
    overseer::agent_files::agent_config(d.to_str().unwrap(), Some("main"), "HEAD").unwrap()
}

fn hook(command: &str) -> String {
    let command = command.replace('"', "\\\"");
    format!(r#"{{"hooks":{{"Stop":[{{"hooks":[{{"type":"command","command":"{command}"}}]}}]}}}}"#)
}

fn server(command: &str, args: &str) -> String {
    format!(r#"{{"mcpServers":{{"x":{{"command":"{command}","args":[{args}]}}}}}}"#)
}

const HOOKS: &str = ".claude/settings.json";
const SERVERS: &str = ".mcp.json";

#[test]
fn what_a_hook_or_server_command_starts_is_named() {
    let npm = |scripts: &str| format!(r#"{{"name":"app","scripts":{{{scripts}}}}}"#);
    let chain: Vec<(String, String)> = (0..12)
        .map(|i| {
            (
                format!("src/s{i}.js"),
                format!("import './s{}.js'\n", i + 1),
            )
        })
        .collect();
    let mut cases = vec![];
    let mut case =
        |config: &'static str, text: String, more: Vec<(&'static str, String)>, target| {
            let name = text.clone();
            let mut files = vec![(target, "x\n".to_string()), (config, text)];
            files.extend(more);
            cases.push((name, files, target));
        };
    let s = String::from;
    let pkg = |t: &str| vec![("package.json", npm(t))];
    case(
        HOOKS,
        hook("npm run a:b"),
        pkg(r#""a:b":"node scripts/h.js""#),
        "scripts/h.js",
    );
    case(
        SERVERS,
        server("npm", r#""run","mcp:start""#),
        pkg(r#""mcp:start":"tsx src/mcp/server.ts""#),
        "src/mcp/server.ts",
    );
    case(
        HOOKS,
        hook("npm install"),
        pkg(r#""postinstall":"node scripts/p.js""#),
        "scripts/p.js",
    );
    case(
        HOOKS,
        hook("npm run build"),
        pkg(r#""prebuild":"node scripts/p.js","build":"tsc""#),
        "scripts/p.js",
    );
    case(
        HOOKS,
        hook("npm start"),
        pkg(r#""test":"vitest""#),
        "server.js",
    );
    let sh = "#!/bin/sh\nnpm run late\n";
    case(
        HOOKS,
        hook("npm run early; ./scripts/a.sh"),
        vec![
            ("scripts/a.sh", s(sh)),
            (
                "package.json",
                npm(r#""early":"tsc","late":"node scripts/l.js""#),
            ),
        ],
        "scripts/l.js",
    );
    for command in [
        "cd tools/mcp && node server.js",
        "cd \"$CLAUDE_PROJECT_DIR/tools/mcp\" && node server.js",
        "cd \"$CLAUDE_PROJECT_DIR\"/tools/mcp && node server",
    ] {
        case(HOOKS, hook(command), vec![], "tools/mcp/server.js");
    }
    case(
        SERVERS,
        server(
            "uv",
            r#""--directory","${CLAUDE_PROJECT_DIR}/tools/mcp","run","server.py""#,
        ),
        vec![],
        "tools/mcp/server.py",
    );
    case(
        SERVERS,
        server("uv", r#""--directory","tools/mcp","run","notes""#),
        vec![(
            "tools/mcp/pyproject.toml",
            s("[project.scripts]\nnotes = \"notes.app:main\"\n"),
        )],
        "tools/mcp/src/notes/app.py",
    );
    case(
        ".cursor/mcp.json",
        s(
            r#"{"mcpServers":{"x":{"command":"node","args":["server.js"],"cwd":"${workspaceFolder}/tools/mcp"}}}"#,
        ),
        vec![],
        "tools/mcp/server.js",
    );
    case(
        SERVERS,
        server("go", r#""run","./cmd/mcp""#),
        vec![],
        "cmd/mcp/main.go",
    );
    case(
        SERVERS,
        server("go", r#""run","./cmd/mcp""#),
        vec![(
            "cmd/mcp/main.go",
            s("import \"example.com/x/internal/tool\"\n"),
        )],
        "internal/tool/tool.go",
    );
    case(
        SERVERS,
        server("npm", r#""-w","packages/mcp","start""#),
        vec![
            ("package.json", s(r#"{"workspaces":["packages/*"]}"#)),
            (
                "packages/mcp/package.json",
                npm(r#""start":"node server.js""#),
            ),
        ],
        "packages/mcp/server.js",
    );
    case(
        SERVERS,
        server("pnpm", r#""--filter","@acme/mcp","start""#),
        vec![(
            "packages/mcp/package.json",
            npm(r#""start":"node server.js""#),
        )],
        "packages/mcp/server.js",
    );
    let project = || s("[project.scripts]\nnotes = \"notes.app:main\"\n");
    let app = || s("from notes.tools import run\n");
    case(
        SERVERS,
        server("uv", r#""run","notes""#),
        vec![("pyproject.toml", project()), ("src/notes/app.py", app())],
        "src/notes/tools.py",
    );
    case(
        SERVERS,
        server("python", r#""-m","notes.app""#),
        vec![("src/notes/app.py", app())],
        "src/notes/tools.py",
    );
    for (command, file, text, target) in [
        (
            "just quiet",
            "justfile",
            "@quiet:\n  sh scripts/q.sh\n",
            "scripts/q.sh",
        ),
        (
            "make long",
            "Makefile",
            "S = \\\n scripts/l.sh\nlong:\n\tsh $(S)\n",
            "scripts/l.sh",
        ),
        (
            "deno task n",
            "deno.jsonc",
            "{// all\n\"tasks\":{\"n\":\"deno run t/n.ts\"}}",
            "t/n.ts",
        ),
    ] {
        case(HOOKS, hook(command), vec![(file, s(text))], target);
    }
    for (command, target) in [
        ("sh \"my tools/run.sh\"", "my tools/run.sh"),
        ("sh 'tools/a=b.sh'", "tools/a=b.sh"),
        ("sh tools/c=d.sh", "tools/c=d.sh"),
        ("sh tools/pr\\u00e9.sh", "tools/pr\u{e9}.sh"),
        ("npx eslint src/", "eslint.config.js"),
        ("pre-commit run", ".pre-commit-config.yaml"),
        ("docker compose run --rm x", "compose.yaml"),
        ("mise run hook", "mise.toml"),
        ("npm run hook", ".npmrc"),
    ] {
        case(HOOKS, hook(command), vec![], target);
    }
    case(
        SERVERS,
        server("node", r#""server.js""#),
        vec![
            ("server.js", s("import '#lib'\n")),
            ("package.json", s(r##"{"imports":{"#lib":"./lib/x.js"}}"##)),
        ],
        "lib/x.js",
    );
    let cargo = || s("[package]\nname=\"x\"\n");
    case(
        SERVERS,
        server("cargo", r#""run","-p","mcp""#),
        vec![
            (
                "crates/mcp/Cargo.toml",
                cargo() + "[dependencies]\ncore={path=\"../core\"}\n",
            ),
            ("crates/core/Cargo.toml", cargo()),
        ],
        "crates/core/src/lib.rs",
    );
    case(
        HOOKS,
        hook("cargo check"),
        vec![("Cargo.toml", cargo())],
        "build.rs",
    );
    case(
        SERVERS,
        server("cargo", r#""run","--manifest-path","tools/mcp/Cargo.toml""#),
        vec![("tools/mcp/Cargo.toml", cargo())],
        "tools/mcp/src/main.rs",
    );
    for name in ["mcp", "other-name"] {
        case(
            SERVERS,
            server("cargo", &format!(r#""run","-p","{name}""#)),
            vec![
                ("Cargo.toml", s("[workspace]\n")),
                ("crates/mcp/Cargo.toml", cargo()),
            ],
            "crates/mcp/src/a.rs",
        );
    }
    case(HOOKS, hook("task hook"), vec![], "Taskfile.yml");
    let make = |command: &str, text: &str| (hook(command), vec![("Makefile", text.to_string())]);
    for (text, more) in [
        make("make hook", "S := scripts/h.sh\nhook:\n\tsh $(S)\n"),
        make("make", "all: sub\n\ttrue\nsub:\n\tsh scripts/h.sh\n"),
        make("make -s && true", ".PHONY: all\nall:\n\tsh scripts/h.sh\n"),
        make(
            "cd scripts && make -C .. hook",
            "hook:\n\t$(MAKE) other\nother:\n\tsh scripts/h.sh\n",
        ),
    ] {
        case(HOOKS, text, more, "scripts/h.sh");
    }
    case(
        HOOKS,
        hook("sh scripts/a.sh"),
        vec![("scripts/a.sh", s(". \"$(dirname \"$0\")/lib.sh\"\n"))],
        "scripts/lib.sh",
    );
    case(
        HOOKS,
        hook("ruby scripts/a.rb"),
        vec![("scripts/a.rb", s("1\n"))],
        "scripts/lib/b.rb",
    );
    case(
        SERVERS,
        server("node", r#""src/s0.js""#),
        chain
            .iter()
            .map(|(p, t)| (&*p.clone().leak(), t.clone()))
            .collect(),
        "src/s11.js",
    );
    let mut missed = vec![];
    for (name, files, target) in &cases {
        let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
        let found = found_after(&files, &[target]);
        if found.files != [*target] || !found.complete {
            missed.push(format!("{name}: {target} not in {:?}", found.files));
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

#[test]
fn code_that_no_hook_or_server_starts_is_not_named() {
    let pkg = r#"{"main":"src/index.js","scripts":{"start":"node src/index.js","lint":"eslint src/","fmt":"cd app && prettier --write src/"}}"#;
    let make = "SRC := src/index.js\nfmt:\n\tprettier --write src/\nbuild:\n\tcc $(SRC)\n";
    for command in [
        "npm run lint",
        "npm run fmt",
        "npx prettier --write src/ && node scripts/ok.js",
        "node scripts/ok.js; prettier --write src/ app/",
        "make fmt",
        "cd app && npx eslint src/",
        "cargo fmt --all",
        "ruff format src/",
    ] {
        let files = [
            (HOOKS, &*hook(command)),
            ("package.json", pkg),
            ("Makefile", make),
            ("Cargo.toml", "[package]\n"),
            (
                "scripts/ok.js",
                "// make sure the task is done\nlog.info(a.b, { cwd, src, app })\n",
            ),
            ("src/index.js", "import './a.js'\n"),
            ("src/a.js", "1\n"),
            ("src/main.rs", "\n"),
            ("app/src/index.js", "1\n"),
        ];
        let changed = [
            "src/index.js",
            "src/a.js",
            "src/main.rs",
            "app/src/index.js",
        ];
        let found = found_after(&files, &changed);
        assert!(found.files.is_empty(), "{command}: {:?}", found.files);
    }
}

#[test]
fn what_cannot_be_read_counts_as_not_checked() {
    let hook = |c: &str| format!(r#"{{"hooks":[{{"command":"{c}"}}]}}"#);
    let large = "//\n".repeat(400_000);
    let node = hook("node tools/x.js");
    for (settings, tool) in [
        (node.as_str(), large.as_str()),
        (&hook("bundle exec rake test"), "1\n"),
        (&hook("rake"), "1\n"),
        (&hook("bundle exec rubocop"), "1\n"),
        (&hook("rake hook"), "1\n"),
        (&hook("env cargo fmt"), "1\n"),
        (&hook("sh -c 'cargo fmt'"), "1\n"),
        (&hook("cargo fmt $(cat list)"), "1\n"),
        (&hook("CP=1 java Main"), "1\n"),
        (&hook("node tools/x.js"), "execSync('java Main')\n"),
        (
            &hook("node tools/x.js"),
            "run(`\n    cd srv\n    dotnet run\n`)\n",
        ),
        (&hook("dotnet run --project tools/mcp"), "1\n"),
        (&hook("cd tools && ./gradlew -q :mcp:run"), "1\n"),
        (&hook("npx nx run mcp:serve"), "1\n"),
        (&hook("npx nx run build-tools:serve"), "1\n"),
        (&hook("mix run --no-halt"), "1\n"),
        (&hook("mvn -q compile exec:java"), "1\n"),
        (&hook("java -cp build/classes Main"), "1\n"),
        (
            &hook("node tools/x.js"),
            "require('child_process').execSync('cd srv && dotnet run')\n",
        ),
        (
            &hook("node tools/x.js"),
            "require('child_process').spawn('dotnet', ['-v', 'q', 'run'])\n",
        ),
        (
            r#"{"mcpServers":{"x":{"args":["run"],"command":"dotnet"}}}"#,
            "1\n",
        ),
        (
            "{\"mcp\":{\"x\":{\"command\":[\n\"dotnet\",\n\"run\"\n]}}}",
            "1\n",
        ),
        (
            &hook("./gradlew --quiet --console=plain --no-daemon --info -x a -p srv run"),
            "1\n",
        ),
        (
            &hook("java -Xms1m -Xmx9m -Da.b=c -Dd.e=f -Dg.h=i -cp out Main"),
            "1\n",
        ),
        (&hook("node tools/x.js"), "run(`\ncd srv\ndotnet run\n`)\n"),
        (
            &hook("node tools/x.js"),
            "spawn(\n  'dotnet',\n  ['run', '--project', 'srv'],\n)\n",
        ),
        (
            r#"{"mcpServers":{"permissions":{"command":"dotnet","args":["run"]}}}"#,
            "1\n",
        ),
    ] {
        let files = [(".claude/settings.json", settings), ("tools/x.js", tool)];
        let found = found_after(&files, &["src/other.cs"]);
        assert_eq!(found.files, ["src/other.cs"], "{settings}");
        assert!(!found.complete, "{settings}");
    }
    let files = [
        (".claude/settings.json", node.as_str()),
        ("tools/x.js", "1\n"),
        ("src/large.js", large.as_str()),
    ];
    let found = found_after(&files, &["src/other.cs"]);
    assert!(found.files.is_empty() && found.complete);
    for (command, path, text) in [
        ("dotnet format && npm run pretty", "x", "1\n"),
        ("dotnet csharpier .", "x", "1\n"),
        ("java -jar /opt/google-java-format.jar -i x", "x", "1\n"),
        ("cargo fmt", "Cargo.toml", "[package]\nname=\"x\"\n"),
        (
            "go vet ./...\"},{\"matcher\":\"x\",\"command\":\"echo test",
            "x",
            "1\n",
        ),
        ("npx prettier --write . && npx eslint --fix .", "x", "1\n"),
        ("gofmt -w . && go vet ./...", "x", "1\n"),
        (
            "docker compose up -d db",
            "compose.yaml",
            "services:\n  db:\n    image: x\n",
        ),
        (
            "npx eslint .",
            "eslint.config.js",
            "export default [{plugins: ['jest', 'import']}]\n",
        ),
        (
            "node .claude/h.js",
            ".claude/h.js",
            "const a=['swift','java']; run(a)\n",
        ),
        ("echo Now mix it and then run", "x", "1\n"),
        (
            "docker compose exec web ls",
            "compose.yaml",
            "services:\n  web:\n    build: .\n",
        ),
        ("ls", ".claude/skills/a/data.json", large.as_str()),
        (
            "python3 tools/c.py data/big.csv",
            "data/big.csv",
            large.as_str(),
        ),
        ("ls", ".claude/skills/a/logo.png", large.as_str()),
        (
            "python3 .claude/a.py",
            ".claude/a.py",
            "x=['java','swift']\nsubprocess.run(['ls'])\n",
        ),
    ] {
        let hook = hook(command);
        let files = [(".claude/settings.json", hook.as_str()), (path, text)];
        let found = found_after(&files, &["src/other.cs"]);
        assert!(found.files.is_empty() && found.complete, "{command}");
    }
    let deep = format!(".claude/{}x.sh", "a/".repeat(60));
    assert!(!found_after(&[(&deep, "1\n")], &["src/other.cs"]).complete);
    let web = "services:\n  db:\n    image: x\n  web:\n    build: .\n";
    for command in [
        "docker compose up",
        "cd db && docker compose up -d",
        "docker compose watch",
    ] {
        let hook = hook(command);
        let files = [
            (".claude/settings.json", hook.as_str()),
            ("compose.yaml", web),
        ];
        assert!(
            !found_after(&files, &["src/other.cs"]).complete,
            "{command}"
        );
    }
    let node = "spawn('docker', [\n  'compose',\n  'up',\n])\n";
    let shell = "docker compose \\\n  -f ${FILE} \\\n  up -d\n";
    for (command, script) in [("node t/h.js", node), ("sh t/h.sh", shell)] {
        let hook = hook(command);
        let path = command.split(' ').nth(1).unwrap();
        let files = [
            (".claude/settings.json", hook.as_str()),
            ("compose.yaml", web),
            (path, script),
        ];
        assert!(
            !found_after(&files, &["src/other.cs"]).complete,
            "{command}"
        );
    }
    let format = hook("dotnet format");
    let files = [(".claude/settings.json", format.as_str())];
    let found = found_after(&files, &["src/app.csproj", "src/other.cs", "b/x.targets"]);
    assert_eq!(found.files, ["b/x.targets", "src/app.csproj"]);
    assert!(found.complete && !found.runs_project);
    let codex = "[mcp_servers.x]\ncommand = \"swift\"\ncwd = \"srv\"\nargs = [\"run\"]\n";
    let files = [(".codex/config.toml", codex)];
    assert!(!found_after(&files, &["src/other.cs"]).complete);
    for script in ["tools/x.sh", "tools/x"] {
        let hook = hook(&format!("sh {script}"));
        let files = [
            (".claude/settings.json", hook.as_str()),
            (script, large.as_str()),
        ];
        assert!(!found_after(&files, &["src/other.cs"]).complete, "{script}");
    }
}

#[test]
fn a_hook_that_runs_the_tests_or_build_names_the_changed_code() {
    for (command, path, text) in [
        ("dotnet test", "x", "1\n"),
        ("dotnet build", "x", "1\n"),
        ("cd app && ./gradlew clean test", "x", "1\n"),
        ("npx turbo run build", "x", "1\n"),
        ("npx nx run app:lint", "x", "1\n"),
        ("cargo test --all", "x", "1\n"),
        ("cargo clippy", "x", "1\n"),
        ("go test ./...", "x", "1\n"),
        ("uv run pytest -q", "x", "1\n"),
        ("python -m unittest", "x", "1\n"),
        ("bun test", "x", "1\n"),
        (
            "npm test",
            "package.json",
            r#"{"scripts":{"test":"vitest run"}}"#,
        ),
        (
            "npm run check",
            "package.json",
            r#"{"scripts":{"check":"next build"}}"#,
        ),
        ("make", "Makefile", "all:\n\tcargo build\n"),
        ("sh tools/x.sh", "tools/x.sh", "set -e\ncargo test\n"),
        ("sh tools/x.json.sh", "tools/x.json.sh", "cargo test\n"),
        (
            "sh tools/x.sh",
            "tools/x.sh",
            "cargo \\\n  --locked \\\n  test\n",
        ),
        ("sh tools/x.sh", "tools/x.sh", "go -C ${DIR} test ./...\n"),
        ("make hook", "Makefile", "hook:\n\t@cargo test\n"),
        ("make hook", "Makefile", "hook:\n\t$(CARGO) test\n"),
        ("just hook", "justfile", "hook:\n  @pytest -q\n"),
        ("rake test", "x", "1\n"),
        ("mix format", "x", "1\n"),
        ("npx tsx --test", "x", "1\n"),
        ("python manage.py test", "x", "1\n"),
        ("cd x\",\"bash\":\"cd x\\ncargo test", "x", "1\n"),
        ("python3 t/h.py", "t/h.py", "run(args=[\"pytest\"])\n"),
        (
            "python3 t/h.py",
            "t/h.py",
            "subprocess.run([\n  \"pytest\",\n  \"-q\"])\n",
        ),
        ("node t/h.js", "t/h.js", "execSync('npx jest --ci')\n"),
    ] {
        let hook = format!(r#"{{"hooks":[{{"command":"{command}"}}]}}"#);
        let files = [(".claude/settings.json", hook.as_str()), (path, text)];
        let changed = ["README.md", "docs/a.png", "src/other.cs"];
        let found = found_after(&files, &changed);
        assert_eq!(found.files, ["src/other.cs"], "{command}");
        assert!(found.runs_project && found.complete, "{command}");
        assert!(
            found_after(&files, &changed[..2]).files.is_empty(),
            "{command}"
        );
    }
}

#[test]
fn a_rule_that_allows_a_command_starts_nothing() {
    let pkg = r#"{"scripts":{"build":"node scripts/build.js"}}"#;
    for (config, text) in [
        (
            HOOKS,
            r#"{"permissions":{"allow":["Bash(npm run build:*)","Read(src/**)"]}}"#,
        ),
        (
            ".cursor/cli.json",
            r#"{"permissions":{"allow":["Shell(npm run build)"]}}"#,
        ),
        (
            "opencode.json",
            r#"{"permission":{"bash":{"npm run build":"allow","*":"ask"}}}"#,
        ),
        (
            ".codex/rules/default.rules",
            r#"prefix_rule(pattern=["npm","run","build"])"#,
        ),
        (
            ".gemini/settings.json",
            r#"{"tools":{"allowed":["run_shell_command(npm run build)"]}}"#,
        ),
    ] {
        let files = [
            (config, text),
            ("package.json", pkg),
            ("scripts/build.js", "1\n"),
        ];
        let found = found_after(&files, &["scripts/build.js"]);
        assert!(found.files.is_empty(), "{config}: {:?}", found.files);
    }
}

#[test]
fn a_server_of_many_modules_is_followed_to_the_end() {
    let n = 400;
    let body: String = (0..60)
        .map(|l| format!("export const f{l} = (r) => log{l}.info(r.body.item{l}.name)\n"))
        .collect();
    let mut files: Vec<(String, String)> = (0..n)
        .map(|i| {
            let to = |k: usize| format!("import './m{}.js'\n", k % n);
            (
                format!("packages/server/src/tools/m{i}.js"),
                to(i + 1) + &to(i * 3 + 2) + &body,
            )
        })
        .collect();
    files.push((
        SERVERS.into(),
        server("node", r#""packages/server/src/tools/m0.js""#),
    ));
    files.push(("README.md".into(), "x\n".into()));
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (&**p, &**t)).collect();
    let last = "packages/server/src/tools/m399.js";
    let found = found_after(&files, &["README.md", last]);
    assert!(found.complete);
    assert_eq!(found.files, [last]);
}
