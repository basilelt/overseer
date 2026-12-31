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
    send(app, n, file, text);
}

fn send(app: &App, n: u32, file: &str, text: &str) {
    let src = app.fx.base.join("src");
    let bare = app.fx.base.join("gh/acme_api.git");
    let head = format!("refs/pull/{n}/head");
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
    let head = v["accept"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(stub(&app), "");
    let terms = app.ok("GET", "/v1/terms", Value::Null);
    assert!(!terms.to_string().contains("PR #8"), "{terms}");

    push(&app, 8, ".mcp.json", "y\n");
    let accept = |h: &str| json!({"agent": "claude", "acceptConfig": h});
    let (code, v) = app.req("POST", &url, accept(&head));
    assert_eq!(code, 409, "{v}");
    let next = v["accept"].as_str().unwrap().to_string();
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

#[cfg(target_os = "linux")]
fn env_of(run: &str) -> Vec<String> {
    let pid = run.split(' ').next().unwrap();
    std::fs::read(format!("/proc/{pid}/environ"))
        .map(|b| {
            String::from_utf8_lossy(&b)
                .split('\0')
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

fn review(app: &App, n: u32, agent: &str) -> (u16, Value) {
    app.req(
        "POST",
        &format!("{REVIEW}/{n}/review"),
        json!({ "agent": agent }),
    )
}

#[cfg(target_os = "linux")]
#[test]
fn a_run_that_asks_still_asks_after_a_restart() {
    let mut app = App::new("run-again", json!({"autoConcurrency": 0}));
    pulls(&app);
    assert_eq!(review(&app, 7, "opencode").0, 201);
    assert_eq!(review(&app, 9, "codex").0, 201);
    common::wait(|| runs(&app).len() == 2);
    let of = |all: &[String], agent: &str| -> String {
        all.iter()
            .rfind(|l| l.contains(&format!(" {agent} ")))
            .cloned()
            .unwrap_or_default()
    };
    let asks = |l: &str| {
        env_of(l)
            .iter()
            .any(|e| e.starts_with("OPENCODE_PERMISSION=") && e.contains(r#""bash":"ask""#))
    };
    let first = runs(&app);
    assert!(asks(&of(&first, "opencode")));
    assert!(of(&first, "codex").contains("--ask-for-approval untrusted"));
    common::wait(|| {
        let v = app.ok("GET", "/v1/lines?all=true", json!(null));
        v.as_array().unwrap().iter().any(|l| {
            let resume = l["local"]["resumeCommand"].as_str().unwrap_or_default();
            l["line"]["agent"] == "opencode"
                && resume.contains("OPENCODE_PERMISSION=")
                && resume.ends_with("opencode --continue")
        })
    });
    std::thread::sleep(Duration::from_secs(4));
    app.crash_and_restart();
    common::wait(|| runs(&app).len() >= 4);
    let again = runs(&app)[2..].to_vec();
    assert!(asks(&of(&again, "opencode")), "{again:?}");
    assert!(
        of(&again, "codex").contains("--ask-for-approval untrusted"),
        "{again:?}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn settings_and_variables_that_approve_everything_do_not_reach_a_review() {
    let app = App::with_env(
        "run-open",
        json!({"autoConcurrency": 0}),
        &[
            ("COPILOT_ALLOW_ALL", "true"),
            ("VIBE_BYPASS_TOOL_PERMISSIONS", "true"),
        ],
    );
    pulls(&app);
    let home = app.fx.base.join("home");
    write(
        &home.join(".codex/config.toml"),
        "approval_policy = \"on-request\"\nsandbox_mode = \"danger-full-access\"\napprovals_reviewer = \"auto_review\"\n",
    );
    assert_eq!(review(&app, 7, "codex").0, 201);
    assert_eq!(review(&app, 9, "copilot").0, 201);
    push(&app, 10, "d.txt", "x\n");
    assert_eq!(review(&app, 10, "vibe").0, 201);
    common::wait(|| runs(&app).len() == 3);
    for l in runs(&app) {
        let env = env_of(&l);
        let has = |e: &str| env.iter().any(|x| x == e);
        if l.contains(" codex ") {
            assert!(
                l.contains("--ask-for-approval untrusted")
                    && l.contains("-c approvals_reviewer=user"),
                "{l}"
            );
        } else if l.contains(" copilot ") {
            assert!(has("COPILOT_ALLOW_ALL="), "{env:?}");
        } else {
            assert!(
                has("VIBE_BYPASS_TOOL_PERMISSIONS=false")
                    && has("VIBE_DEFAULT_APPROVAL_POLICY=ask"),
                "{env:?}"
            );
        }
    }
}

#[test]
fn an_agent_that_cannot_ask_needs_the_opt_in() {
    let app = App::new("run-never", json!({"autoConcurrency": 0}));
    pulls(&app);
    let settings = app
        .fx
        .base
        .join("home/.gemini/antigravity-cli/settings.json");
    write(&settings, r#"{"toolPermission": "always-proceed"}"#);
    let (code, v) = review(&app, 7, "agy");
    assert!(
        code == 409 && v["error"].as_str().unwrap().contains("does not ask"),
        "{code} {v}"
    );
    let report =
        json!({"agent": "agy", "cwd": app.fx.wt, "body": "it froze", "prompt": "File @REPORT@"});
    assert_eq!(app.req("POST", "/v1/feedback/start", report).0, 409);
    std::thread::sleep(Duration::from_millis(500));
    assert!(runs(&app).is_empty());
    app.ok(
        "POST",
        &format!("{REVIEW}/7/review"),
        json!({"agent": "agy", "autoApprove": true}),
    );
    common::wait(|| runs(&app).len() == 1);
    write(&settings, r#"{"toolPermission": "request-review"}"#);
    assert_eq!(review(&app, 9, "agy").0, 201);
}

#[test]
fn a_checkout_for_review_runs_no_hook_of_the_clone() {
    let app = App::new("run-hooks", json!({"autoConcurrency": 0}));
    pulls(&app);
    let v = app.ok(
        "POST",
        &format!("{REVIEW}/7/review"),
        json!({"agent": "claude"}),
    );
    let hooks = Path::new(v["project"].as_str().unwrap()).join(".git/hooks");
    let proof = app.fx.base.join("proof");
    let hook = hooks.join("post-checkout");
    write(
        &hook,
        &format!("#!/bin/sh\necho ran > '{}'\n", proof.display()),
    );
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(review(&app, 8, "claude").0, 409);
    assert!(!proof.exists());
}

#[test]
fn a_confirmation_counts_for_the_base_it_was_given_for() {
    let app = App::new("run-base", json!({"autoConcurrency": 0}));
    pulls(&app);
    let (code, v) = review(&app, 8, "claude");
    assert_eq!(code, 409, "{v}");
    let (head, _) = v["accept"].as_str().unwrap().split_once(' ').unwrap();
    let body = json!({"agent": "claude", "acceptConfig": format!("{head} another-base")});
    let (code, v) = app.req("POST", &format!("{REVIEW}/8/review"), body);
    assert_eq!(code, 409, "{v}");
}

#[test]
fn a_checkout_in_use_keeps_its_agent_files_until_the_change_is_confirmed() {
    let app = App::new("run-move", json!({"autoConcurrency": 0}));
    pulls(&app);
    let v = app.ok(
        "POST",
        &format!("{REVIEW}/7/review"),
        json!({"agent": "claude"}),
    );
    let wt = Path::new(v["worktree"].as_str().unwrap()).to_path_buf();
    push(&app, 7, ".mcp.json", "{\"mcpServers\":{}}\n");
    let (code, v) = review(&app, 7, "claude");
    assert_eq!(code, 409, "{v}");
    assert_eq!(v["files"], json!([".mcp.json"]));
    assert!(!wt.join(".mcp.json").exists());
    app.ok(
        "POST",
        &format!("{REVIEW}/7/review"),
        json!({"agent": "claude", "acceptConfig": v["accept"]}),
    );
    assert!(wt.join(".mcp.json").exists());
}

fn review_with(app: &App, n: u32, body: Value) -> (u16, Value) {
    app.req("POST", &format!("{REVIEW}/{n}/review"), body)
}

#[test]
fn a_question_leaves_the_files_of_a_running_review_as_they_were() {
    let mut app = App::new("review-live", json!({"autoConcurrency": 0}));
    pulls(&app);
    let v = app.ok(
        "POST",
        &format!("{REVIEW}/7/review"),
        json!({"agent": "claude"}),
    );
    let wt = std::path::PathBuf::from(v["worktree"].as_str().unwrap());
    common::wait(|| runs(&app).len() == 1);
    push(&app, 7, ".claude/settings.json", "{}\n");
    let (code, v) = review_with(&app, 7, json!({"agent": "claude"}));
    assert_eq!(
        (code, &v["files"]),
        (409, &json!([".claude/settings.json"])),
        "{v}"
    );
    assert!(!wt.join(".claude").exists());
    app.crash_and_restart();
    assert!(!wt.join(".claude").exists());
    let body = json!({"agent": "claude", "acceptConfig": v["accept"]});
    assert_eq!(review_with(&app, 7, body).0, 201);
    assert!(wt.join(".claude/settings.json").exists());
}

#[cfg(unix)]
#[test]
fn preparing_a_review_runs_no_hook_of_the_pull_request() {
    use std::os::unix::fs::PermissionsExt;
    let app = App::new("review-hooks", json!({"autoConcurrency": 0}));
    pulls(&app);
    let v = app.ok(
        "POST",
        &format!("{REVIEW}/7/review"),
        json!({"agent": "claude"}),
    );
    let root = v["project"].as_str().unwrap().to_string();
    git(Path::new(&root), &["config", "core.hooksPath", ".husky"]);
    let proof = app.fx.base.join("proof");
    let hook = app.fx.base.join("src/.husky/reference-transaction");
    let text = format!("#!/bin/sh\necho ran >> '{}'\n", proof.display());
    write(&hook, &text);
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(&app.fx.base.join("src"), &["add", "-A"]);
    push(&app, 8, "d.txt", "x\n");
    for moved in ["one.txt", "two.txt"] {
        let src = app.fx.base.join("src");
        git(&src, &["checkout", "-q", "main"]);
        write(&src.join(moved), "x\n");
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-q", "-m", moved]);
        let bare = app.fx.base.join("gh/acme_api.git");
        git(&src, &["push", "-q", &bare.to_string_lossy(), "main"]);
        let body = json!({"agent": "claude", "baseRefName": "main"});
        let (code, v) = review_with(&app, 8, body);
        assert_eq!(code, 409, "{v}");
        assert!(v["accept"].as_str().unwrap().ends_with(" main"), "{v}");
        assert!(!proof.exists());
    }
}

fn events(app: &App, last: Option<&str>) -> String {
    use std::io::{Read, Write};
    let mut s = std::os::unix::net::UnixStream::connect(&app.fx.sock).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(700)))
        .unwrap();
    let last = last.map_or(String::new(), |l| format!("Last-Event-ID: {l}\r\n"));
    let head = format!("GET /v1/events HTTP/1.1\r\nHost: unix\r\n{last}\r\n");
    s.write_all(head.as_bytes()).unwrap();
    let (mut out, mut b) = (vec![], [0u8; 65536]);
    while let Ok(n) = s.read(&mut b) {
        if n == 0 {
            break;
        }
        out.extend_from_slice(&b[..n]);
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn a_question_sent_while_the_app_was_away_reaches_it() {
    let mut app = App::new("review-away", json!({"autoConcurrency": 0}));
    pulls(&app);
    push(&app, 8, ".mcp.json", "{\"command\":\"dotnet run\"}\n");
    write(&app.fx.base.join("gh/slow-clone"), "30");
    let (code, v) = review_with(&app, 8, json!({"agent": "claude"}));
    assert_eq!(code, 202, "{v}");
    app.crash_and_restart_after(|a| {
        std::fs::remove_file(a.fx.base.join("gh/slow-clone")).unwrap();
    });
    common::wait(|| events(&app, Some("0")).contains("agent_config"));
    assert!(events(&app, Some("0")).contains("\"partial\":true"));
    assert!(events(&app, Some("0")).contains("\"runsProject\":false"));
    assert!(events(&app, Some("400")).contains("agent_config"));
    assert!(events(&app, None).contains("agent_config"));
    assert!(runs(&app).is_empty());
}

#[test]
fn a_review_asks_even_when_edits_are_accepted_by_default() {
    let app = App::new("review-edits", json!({"autoConcurrency": 0}));
    pulls(&app);
    write(
        &app.fx.base.join("home/.claude/settings.json"),
        r#"{"permissions":{"defaultMode":"acceptEdits"}}"#,
    );
    assert_eq!(review_with(&app, 7, json!({"agent": "claude"})).0, 201);
    common::wait(|| runs(&app).len() == 1);
    assert!(runs(&app)[0].contains("--permission-mode default"));
}

#[test]
fn code_started_by_the_configuration_of_the_base_is_named() {
    let app = App::new("run-started", json!({"autoConcurrency": 0}));
    pulls(&app);
    let src = app.fx.base.join("src");
    let bare = app.fx.base.join("gh/acme_api.git");
    let hook = |command: &str| {
        json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": command}]}]}})
            .to_string()
    };
    let cases = [
        (
            ".mcp.json",
            r#"{"mcpServers":{"x":{"command":"uv","args":["--directory","./tools/mcp","run","server.py"]}}}"#.to_string(),
            "tools/mcp/server.py",
        ),
        (
            ".gemini/settings.json",
            r#"{"mcpServers":{"x":{"command":"python3","args":["server.py"],"cwd":"./tools/mcp"}}}"#.to_string(),
            "tools/mcp/server.py",
        ),
        (
            ".codex/config.toml",
            "[mcp_servers.x]\ncommand = \"node\"\nargs = [\"server.js\"]\ncwd = \"tools\"\n".to_string(),
            "tools/server.js",
        ),
        (
            ".claude/settings.json",
            hook("cd tools/mcp && ./start.sh"),
            "tools/mcp/start.sh",
        ),
        (
            ".claude/settings.json",
            hook("python3 scripts/hook.py"),
            "scripts/helper.py",
        ),
        (
            ".claude/settings.json",
            hook("python3 hook.py"),
            "lib/deep.py",
        ),
        (
            ".claude/settings.json",
            hook("npm run hook"),
            "package.json",
        ),
        (
            ".claude/settings.json",
            hook("node scripts/srv"),
            "scripts/srv.js",
        ),
    ];
    for (i, (config, text, target)) in cases.iter().enumerate() {
        let n = 20 + i as u32;
        git(&src, &["checkout", "-q", "main"]);
        let _ = std::fs::remove_dir_all(src.join(".claude"));
        write(&src.join("scripts/hook.py"), "import helper\n");
        write(&src.join("hook.py"), "from lib import deep\n");
        write(&src.join(config), text);
        write(&src.join(target), "old\n");
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-q", "-m", "config"]);
        let to = bare.to_string_lossy();
        let head = format!("main:refs/pull/{n}/head");
        git(&src, &["push", "-q", "-f", &to, "main", &head]);
        push(&app, n, target, "new\n");
        let (code, v) = review_with(&app, n, json!({"agent": "claude", "baseRefName": "main"}));
        assert_eq!(
            (code, &v["files"]),
            (409, &json!([target])),
            "{config}: {v}"
        );
    }
    push(&app, 7, "b.txt", "more\n");
    let (code, v) = review_with(&app, 7, json!({"agent": "claude", "baseRefName": "main"}));
    assert_eq!(code, 201, "{v}");
}

#[test]
fn reviewing_again_keeps_ignored_files_and_other_branches() {
    let app = App::new("run-ignored", json!({"autoConcurrency": 0}));
    pulls(&app);
    push(&app, 7, ".gitignore", "local.cfg\n");
    let (code, v) = review(&app, 7, "claude");
    assert_eq!(code, 201, "{v}");
    let wt = std::path::PathBuf::from(v["worktree"].as_str().unwrap());
    write(&wt.join("local.cfg"), "mine\n");
    push(&app, 7, "c.txt", "c\n");
    let src = app.fx.base.join("src");
    write(&src.join("local.cfg"), "theirs\n");
    git(&src, &["add", "-f", "local.cfg"]);
    push(&app, 7, "d.txt", "d\n");
    let (code, v) = review(&app, 7, "claude");
    assert_eq!(code, 409, "{v}");
    assert_eq!(
        std::fs::read_to_string(wt.join("local.cfg")).unwrap(),
        "mine\n"
    );
    std::fs::remove_file(wt.join("local.cfg")).unwrap();
    git(&wt, &["checkout", "-q", "-b", "mine"]);
    let tip = git(&wt, &["rev-parse", "mine"]);
    let (code, v) = review(&app, 7, "claude");
    assert_eq!(code, 409, "{v}");
    assert_eq!(git(&wt, &["rev-parse", "mine"]), tip);
    git(&wt, &["checkout", "-q", "review/pr-7"]);
    let (code, v) = review(&app, 7, "claude");
    assert_eq!(code, 201, "{v}");
    git(&wt, &["update-index", "--assume-unchanged", "a.txt"]);
    write(&wt.join("a.txt"), "hidden edit\n");
    push(&app, 7, "a.txt", "theirs\n");
    let (code, v) = review(&app, 7, "claude");
    assert_eq!(code, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("of its own"), "{v}");
    assert_eq!(
        std::fs::read_to_string(wt.join("a.txt")).unwrap(),
        "hidden edit\n"
    );
}

#[test]
fn ordinary_changes_next_to_agent_settings_start_at_once() {
    let app = App::new("run-ordinary", json!({"autoConcurrency": 0}));
    pulls(&app);
    let src = app.fx.base.join("src");
    let bare = app.fx.base.join("gh/acme_api.git");
    let hook = |command: &str| {
        json!({"hooks": {"PostToolUse": [{"hooks": [{"type": "command", "command": command}]}]}})
            .to_string()
    };
    let npx = r#"{"mcpServers":{"x":{"command":"npx","args":["-y","@playwright/mcp@latest"]},"y":{"command":"uvx","args":["mcp-server-git"]}}}"#;
    let script = "#!/bin/sh\necho \"$1\" | grep -q \"^src/\" && prettier --write \"$1\"\n";
    write(&src.join(".mcp.json"), npx);
    write(&src.join(".claude/hooks/fmt.sh"), script);
    write(
        &src.join("package.json"),
        r#"{"main":"src/index.js","scripts":{"start":"node src/index.js","lint":"eslint src/"}}"#,
    );
    write(&src.join("pyproject.toml"), "pythonpath = [\"src/\"]\n");
    write(&src.join("Cargo.toml"), "[package]\n");
    write(&src.join("Makefile"), "fmt:\n\tprettier --write src/\n");
    write(&src.join("src/index.js"), "import './routes/user.js'\n");
    let target = "src/routes/user.js";
    write(&src.join(target), "1\n");
    let hooks = [
        "npx prettier --write src/",
        "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/fmt.sh",
        "make fmt",
        "cargo fmt --all",
    ];
    for (i, command) in hooks.iter().enumerate() {
        let n = 20 + i as u32;
        git(&src, &["checkout", "-q", "main"]);
        write(&src.join(".claude/settings.json"), &hook(command));
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-q", "-m", "config"]);
        let to = bare.to_string_lossy();
        let head = format!("main:refs/pull/{n}/head");
        git(&src, &["push", "-q", "-f", &to, "main", &head]);
        push(&app, n, target, "2\n");
        let (code, v) = review_with(&app, n, json!({"agent": "claude", "baseRefName": "main"}));
        assert_eq!(code, 201, "{command}: {v}");
    }
}

#[test]
fn a_file_that_becomes_a_folder_does_not_stop_the_next_review() {
    let app = App::new("run-shape", json!({"autoConcurrency": 0}));
    pulls(&app);
    push(&app, 7, "x", "file\n");
    push(&app, 7, "y/in.txt", "folder\n");
    let (code, v) = review(&app, 7, "claude");
    assert_eq!(code, 201, "{v}");
    let wt = std::path::PathBuf::from(v["worktree"].as_str().unwrap());
    let src = app.fx.base.join("src");
    std::fs::remove_file(src.join("x")).unwrap();
    std::fs::remove_dir_all(src.join("y")).unwrap();
    write(&src.join("y"), "file\n");
    send(&app, 7, "x/in.txt", "folder\n");
    let (code, v) = review(&app, 7, "claude");
    assert_eq!(code, 201, "{v}");
    assert!(wt.join("x/in.txt").is_file() && wt.join("y").is_file());
}
