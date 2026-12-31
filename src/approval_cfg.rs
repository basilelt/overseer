use crate::agents::Level;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
enum Found {
    Missing,
    Value(String),
    Unsure,
}

fn read(path: &Path) -> Result<Option<String>, ()> {
    match crate::util::read_small(path, 4 << 20) {
        Ok(s) => Ok(Some(s.trim_start_matches('\u{feff}').to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '#') => return &line[..i],
            _ => {}
        }
    }
    line
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches(['"', '\'']).to_string()
}

fn path_of(table: &str, key: &str) -> String {
    let key = key.split('.').map(unquote).collect::<Vec<_>>().join(".");
    if table.is_empty() {
        key
    } else {
        format!("{table}.{key}")
    }
}

fn toml_get(text: &str, wanted: &str) -> Found {
    let mut table = String::new();
    let mut out = Found::Missing;
    let mut multiline = false;
    for raw in text.lines() {
        if multiline {
            if raw.contains("\"\"\"") || raw.contains("'''") {
                multiline = false;
            }
            continue;
        }
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(h) = line.strip_prefix('[') {
            let name = h.trim_start_matches('[').split(']').next().unwrap_or("");
            table = path_of("", name);
            if line.starts_with("[[") && wanted.starts_with(&format!("{table}.")) {
                return Found::Unsure;
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Found::Unsure;
        };
        if k.contains('\\') {
            return Found::Unsure;
        }
        let full = path_of(&table, k.trim());
        let v = v.trim();
        if v.starts_with("\"\"\"") || v.starts_with("'''") {
            let rest = &v[3..];
            if !(rest.contains("\"\"\"") || rest.contains("'''")) {
                multiline = true;
            }
        }
        if full == wanted {
            if v.contains('\\') {
                return Found::Unsure;
            }
            out = Found::Value(if v.starts_with('{') || v.starts_with('[') {
                "{}".into()
            } else if let Some(q) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) {
                v[1..].split(q).next().unwrap_or("").to_string()
            } else {
                v.split_whitespace().next().unwrap_or("").to_string()
            });
        } else if wanted.starts_with(&format!("{full}.")) {
            return Found::Unsure;
        }
    }
    out
}

fn dot_get<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |v, k| v.get(k))
}

fn json_file(path: &Path) -> Result<Option<Value>, ()> {
    match read(path)? {
        None => Ok(None),
        Some(t) if t.trim().is_empty() => Ok(None),
        Some(t) => serde_json::from_str(&t).map(Some).map_err(|_| ()),
    }
}

fn flag_values(args: &[String], names: &[&str]) -> Vec<String> {
    let mut out = vec![];
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some((n, v)) = a.split_once('=') {
            if names.contains(&n) {
                out.push(v.to_string());
            }
        } else if names.contains(&a.as_str()) {
            if let Some(v) = args.get(i + 1) {
                out.push(v.clone());
                i += 1;
            }
        }
        i += 1;
    }
    out
}

fn ancestors_with(cwd: &Path, rel: &str) -> Vec<PathBuf> {
    let mut v = vec![];
    for d in cwd.ancestors().take(16) {
        v.push(d.join(rel));
        if d.join(".git").exists() {
            break;
        }
    }
    v.reverse();
    v
}

fn codex(args: &[String], cwd: &Path, home: &Path) -> Option<Level> {
    let mut files = vec![home.join("config.toml")];
    files.extend(ancestors_with(cwd, ".codex/config.toml"));
    let mut texts = vec![];
    for f in files {
        texts.push(read(&f).ok()?);
    }
    let lookup = |key: &str| -> Found {
        let mut out = Found::Missing;
        for t in texts.iter().flatten() {
            match toml_get(t, key) {
                Found::Missing => {}
                f => out = f,
            }
        }
        out
    };
    let mut cfg = flag_values(args, &["-c", "--config"]);
    for a in args {
        if let Some(v) = a
            .strip_prefix("-c")
            .filter(|v| !v.is_empty() && !v.starts_with('-'))
        {
            cfg.push(v.trim_start_matches('=').to_string());
        }
    }
    if cfg.iter().any(|c| c.trim_start().starts_with("profiles.")) {
        return None;
    }
    let via_config = cfg
        .iter()
        .filter_map(|c| c.split_once('='))
        .filter(|(k, _)| k.trim() == "profile")
        .map(|(_, v)| unquote(v))
        .next_back();
    let profile = match flag_values(args, &["-p", "--profile"]).pop().or(via_config) {
        Some(p) => p,
        None => match lookup("profile") {
            Found::Value(p) => p,
            Found::Missing => String::new(),
            Found::Unsure => return None,
        },
    };
    let mut policy = lookup("approval_policy");
    if !profile.is_empty() {
        match lookup(&format!("profiles.{profile}.approval_policy")) {
            Found::Missing => {}
            f => policy = f,
        }
    }
    match policy {
        Found::Unsure => None,
        Found::Missing => Some(Level::Ask),
        Found::Value(v) if v.eq_ignore_ascii_case("never") => Some(Level::Permissive),
        Found::Value(_) => Some(Level::Ask),
    }
}

fn claude_mode(v: &Value) -> Option<Level> {
    let m = v.as_str()?.trim().to_ascii_lowercase();
    Some(match m.as_str() {
        "plan" => Level::ReadOnly,
        "auto" | "bypasspermissions" => Level::Permissive,
        "default" | "acceptedits" | "dontask" => Level::Ask,
        _ => return None,
    })
}

fn claude(args: &[String], cwd: &Path, home: &Path) -> Option<Level> {
    let mut sources: Vec<Value> = vec![];
    let mut paths = vec![home.join("settings.json")];
    paths.extend(
        ancestors_with(cwd, ".claude/settings.json")
            .into_iter()
            .rev()
            .take(1),
    );
    paths.extend(
        ancestors_with(cwd, ".claude/settings.local.json")
            .into_iter()
            .rev()
            .take(1),
    );
    for p in paths {
        if let Some(v) = json_file(&p).ok()? {
            sources.push(v);
        }
    }
    for s in flag_values(args, &["--settings"]) {
        let t = s.trim();
        let v = if t.starts_with('{') {
            serde_json::from_str(t).ok()?
        } else {
            json_file(Path::new(t)).ok()??
        };
        sources.push(v);
    }
    let mut level = Level::Ask;
    for v in &sources {
        for key in ["permissions.defaultMode", "defaultMode"] {
            if let Some(m) = dot_get(v, key) {
                level = claude_mode(m)?;
            }
        }
    }
    Some(level)
}

fn gemini(cwd: &Path, home: &Path) -> Option<Level> {
    let mut paths = vec![home.join("settings.json")];
    paths.extend(
        ancestors_with(cwd, ".gemini/settings.json")
            .into_iter()
            .rev()
            .take(1),
    );
    let mut level = Level::Ask;
    for p in paths {
        let Some(v) = json_file(&p).ok()? else {
            continue;
        };
        for key in [
            "general.defaultApprovalMode",
            "tools.approvalMode",
            "approvalMode",
        ] {
            if let Some(m) = dot_get(&v, key) {
                level = match m.as_str()?.trim().to_ascii_lowercase().as_str() {
                    "plan" => Level::ReadOnly,
                    "yolo" => Level::Permissive,
                    "default" | "auto_edit" => Level::Ask,
                    _ => return None,
                };
            }
        }
    }
    Some(level)
}

pub fn effective(id: &str, args: &[String], cwd: &Path) -> Option<Level> {
    effective_in(id, args, cwd, &crate::agents::config_dir(id))
}

fn effective_in(id: &str, args: &[String], cwd: &Path, home: &Path) -> Option<Level> {
    if let Some(l) = crate::agents::explicit_level(id, args) {
        return Some(l);
    }
    match id {
        "codex" => codex(args, cwd, home),
        "claude" => claude(args, cwd, home),
        "gemini" => gemini(cwd, home),
        _ => None,
    }
}

pub fn can_ask(id: &str) -> bool {
    !ask_args(id).is_empty() || crate::agents::asks_by_env(id)
}

fn ask_args(id: &str) -> &'static [&'static str] {
    match id {
        "codex" => &["--ask-for-approval", "on-request"],
        "claude" => &["--permission-mode", "default"],
        "gemini" => &["--approval-mode=default"],
        "vibe" => &["--approval-policy", "ask"],
        _ => &[],
    }
}

pub fn enforce_ask(id: &str, args: &[String], cwd: &Path) -> Vec<String> {
    match effective(id, args, cwd) {
        Some(l) if l <= Level::Ask => vec![],
        _ => ask_args(id).iter().map(|a| (*a).to_string()).collect(),
    }
}

fn reviews_by_itself(cwd: &Path, home: &Path) -> bool {
    let mut files = vec![home.join("config.toml")];
    files.extend(ancestors_with(cwd, ".codex/config.toml"));
    files.iter().any(|f| match read(f) {
        Ok(t) => t.is_some_and(|t| t.contains("approvals_reviewer")),
        Err(()) => true,
    })
}

pub fn ask_first(id: &str, args: &[String], cwd: &Path) -> Vec<String> {
    ask_first_in(id, args, cwd, &crate::agents::config_dir(id))
}

fn ask_first_in(id: &str, args: &[String], cwd: &Path, home: &Path) -> Vec<String> {
    if effective_in(id, args, cwd, home) == Some(Level::ReadOnly) {
        return vec![];
    }
    if id != crate::agents::CODEX {
        return ask_args(id).iter().map(|a| (*a).to_string()).collect();
    }
    let mut out = vec!["--ask-for-approval".to_string(), "untrusted".to_string()];
    if reviews_by_itself(cwd, home) {
        out.extend(["-c".to_string(), "approvals_reviewer=user".to_string()]);
    }
    out
}

pub fn keep_asking(id: &str, cmd: &[String], cwd: &Path) -> Vec<String> {
    keep_asking_in(id, cmd, cwd, &crate::agents::config_dir(id))
}

fn keep_asking_in(id: &str, cmd: &[String], cwd: &Path, home: &Path) -> Vec<String> {
    let mut out = cmd.to_vec();
    if cmd.is_empty() {
        return out;
    }
    if crate::agents::explicit_level(id, &cmd[1..]).is_none() {
        out.extend(ask_first_in(id, &cmd[1..], cwd, home));
    }
    let named = out.iter().any(|a| a.contains("approvals_reviewer"));
    if id == crate::agents::CODEX && !named && reviews_by_itself(cwd, home) {
        out.extend(["-c".to_string(), "approvals_reviewer=user".to_string()]);
    }
    out
}

pub fn never_asks(id: &str) -> bool {
    match id {
        crate::agents::AMP => true,
        crate::agents::CURSOR => {
            let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
            let dir = var("CURSOR_CONFIG_DIR")
                .map(PathBuf::from)
                .or_else(|| var("XDG_CONFIG_HOME").map(|v| Path::new(&v).join("cursor")))
                .unwrap_or_else(|| crate::agents::config_dir(id));
            !asks_in(&dir.join("cli-config.json"), "approvalMode", &["allowlist"])
        }
        "agy" => {
            let file = crate::home().join(".gemini/antigravity-cli/settings.json");
            !asks_in(&file, "toolPermission", &["request-review", "strict"])
        }
        _ => false,
    }
}

fn asks_in(file: &Path, key: &str, asking: &[&str]) -> bool {
    match json_file(file) {
        Ok(None) => true,
        Ok(Some(v)) => match &v[key] {
            Value::Null => true,
            Value::String(s) => asking.contains(&s.as_str()),
            _ => false,
        },
        Err(()) => false,
    }
}

pub fn config_read_only(id: &str, args: &[String], cwd: &Path) -> bool {
    effective(id, args, cwd) == Some(Level::ReadOnly)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_reads_top_level_and_profile_tables() {
        let t = "approval_policy = \"never\" # loose\nprofile = 'fast'\n[profiles.fast]\napproval_policy = \"untrusted\"\n[profiles.\"my p\"]\napproval_policy=\"never\"\n";
        assert_eq!(toml_get(t, "approval_policy"), Found::Value("never".into()));
        assert_eq!(toml_get(t, "profile"), Found::Value("fast".into()));
        assert_eq!(
            toml_get(t, "profiles.fast.approval_policy"),
            Found::Value("untrusted".into())
        );
        assert_eq!(
            toml_get(t, "profiles.my p.approval_policy"),
            Found::Value("never".into())
        );
        assert_eq!(toml_get(t, "profiles.none.approval_policy"), Found::Missing);
    }

    #[test]
    fn toml_reads_dotted_keys_and_flags_what_it_cannot_follow() {
        assert_eq!(
            toml_get(
                "profiles.a.approval_policy = \"never\"",
                "profiles.a.approval_policy"
            ),
            Found::Value("never".into())
        );
        assert_eq!(
            toml_get(
                "profiles = { a = { approval_policy = \"never\" } }",
                "profiles.a.approval_policy"
            ),
            Found::Unsure
        );
        assert_eq!(toml_get("garbage line", "approval_policy"), Found::Unsure);
        assert_eq!(
            toml_get(
                "x = \"\"\"\napproval_policy = \"never\"\n\"\"\"\n",
                "approval_policy"
            ),
            Found::Missing
        );
        assert_eq!(
            toml_get("approval_policy = { granular = true }", "approval_policy"),
            Found::Value("{}".into())
        );
    }

    #[test]
    fn a_hash_inside_a_string_is_not_a_comment() {
        assert_eq!(strip_comment("a = \"x#y\" # c"), "a = \"x#y\" ");
    }

    #[test]
    fn flag_values_take_every_spelling() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            flag_values(
                &a(&["-p", "a", "--profile=b", "-m", "x"]),
                &["-p", "--profile"]
            ),
            a(&["a", "b"])
        );
        assert!(flag_values(&a(&["-p"]), &["-p"]).is_empty());
    }

    #[test]
    fn claude_modes_map_to_levels() {
        assert_eq!(claude_mode(&Value::from("plan")), Some(Level::ReadOnly));
        assert_eq!(
            claude_mode(&Value::from("bypassPermissions")),
            Some(Level::Permissive)
        );
        assert_eq!(claude_mode(&Value::from("acceptEdits")), Some(Level::Ask));
        assert_eq!(claude_mode(&Value::from("mystery")), None);
        assert_eq!(claude_mode(&Value::from(3)), None);
    }

    #[test]
    fn ancestors_stop_at_the_repository_root_and_list_the_outermost_first() {
        let root = std::env::temp_dir().join(format!("approval-cfg-anc-{}", std::process::id()));
        let deep = root.join("repo/pkg");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(root.join("repo/.git")).unwrap();
        let v = ancestors_with(&deep, "x");
        assert_eq!(v, vec![root.join("repo/x"), deep.join("x")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("approval-cfg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("cfg")).unwrap();
        std::fs::create_dir_all(d.join("repo/.git")).unwrap();
        d
    }

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_codex_profile_named_on_the_command_line_wins_over_the_default() {
        let d = dir("profile");
        std::fs::write(
            d.join("cfg/config.toml"),
            "approval_policy = \"on-request\"\n[profiles.yolo]\napproval_policy = \"never\"\n[profiles.calm]\napproval_policy = \"untrusted\"\n",
        )
        .unwrap();
        let (cfg, repo) = (d.join("cfg"), d.join("repo"));
        let level = |args: &[&str]| effective_in("codex", &a(args), &repo, &cfg);
        assert_eq!(level(&[]), Some(Level::Ask));
        assert_eq!(level(&["-p", "yolo"]), Some(Level::Permissive));
        assert_eq!(level(&["--profile=yolo"]), Some(Level::Permissive));
        assert_eq!(level(&["--profile", "calm"]), Some(Level::Ask));
        assert_eq!(level(&["-p", "missing"]), Some(Level::Ask));
        std::fs::write(
            d.join("cfg/config.toml"),
            "profiles = { yolo = { approval_policy = \"never\" } }",
        )
        .unwrap();
        assert_eq!(level(&["-p", "yolo"]), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_project_codex_config_overrides_the_user_one() {
        let d = dir("project");
        std::fs::write(
            d.join("cfg/config.toml"),
            "approval_policy = \"on-request\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(d.join("repo/.codex")).unwrap();
        std::fs::write(
            d.join("repo/.codex/config.toml"),
            "approval_policy = \"never\"\n",
        )
        .unwrap();
        let level = effective_in("codex", &[], &d.join("repo"), &d.join("cfg"));
        assert_eq!(level, Some(Level::Permissive));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_explicit_flag_decides_before_any_file() {
        let d = dir("flag");
        std::fs::write(d.join("cfg/config.toml"), "approval_policy = \"never\"\n").unwrap();
        let level = effective_in(
            "codex",
            &a(&["--ask-for-approval", "untrusted"]),
            &d.join("repo"),
            &d.join("cfg"),
        );
        assert_eq!(level, Some(Level::Ask));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn claude_settings_are_layered_and_a_later_source_wins() {
        let d = dir("claude");
        std::fs::write(
            d.join("cfg/settings.json"),
            r#"{"permissions":{"defaultMode":"plan"}}"#,
        )
        .unwrap();
        let (cfg, repo) = (d.join("cfg"), d.join("repo"));
        assert_eq!(
            effective_in("claude", &[], &repo, &cfg),
            Some(Level::ReadOnly)
        );
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        std::fs::write(
            repo.join(".claude/settings.local.json"),
            r#"{"permissions":{"defaultMode":"bypassPermissions"}}"#,
        )
        .unwrap();
        assert_eq!(
            effective_in("claude", &[], &repo, &cfg),
            Some(Level::Permissive)
        );
        let inline = a(&["--settings", r#"{"permissions":{"defaultMode":"default"}}"#]);
        assert_eq!(
            effective_in("claude", &inline, &repo, &cfg),
            Some(Level::Ask)
        );
        assert_eq!(
            effective_in("claude", &a(&["--settings", "/nope.json"]), &repo, &cfg),
            None
        );
        assert_eq!(
            effective_in("claude", &a(&["--settings", "{bad"]), &repo, &cfg),
            None
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn gemini_settings_map_the_default_approval_mode() {
        let d = dir("gemini");
        let (cfg, repo) = (d.join("cfg"), d.join("repo"));
        assert_eq!(gemini(&repo, &cfg), Some(Level::Ask));
        std::fs::write(
            cfg.join("settings.json"),
            r#"{"general":{"defaultApprovalMode":"yolo"}}"#,
        )
        .unwrap();
        assert_eq!(gemini(&repo, &cfg), Some(Level::Permissive));
        std::fs::write(
            cfg.join("settings.json"),
            r#"{"general":{"defaultApprovalMode":"plan"}}"#,
        )
        .unwrap();
        assert_eq!(gemini(&repo, &cfg), Some(Level::ReadOnly));
        std::fs::write(
            cfg.join("settings.json"),
            r#"{"general":{"defaultApprovalMode":"odd"}}"#,
        )
        .unwrap();
        assert_eq!(gemini(&repo, &cfg), None);
        std::fs::write(cfg.join("settings.json"), "// c\n{}").unwrap();
        assert_eq!(gemini(&repo, &cfg), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_agent_whose_config_is_not_read_is_told_to_ask_when_it_can_be() {
        let tmp = std::env::temp_dir().join("approval-cfg-none");
        let _ = std::fs::create_dir_all(&tmp);
        assert!(enforce_ask("copilot", &[], &tmp).is_empty());
        assert_eq!(enforce_ask("vibe", &[], &tmp), ["--approval-policy", "ask"]);
        assert_eq!(ask_args("codex"), ["--ask-for-approval", "on-request"]);
    }

    #[test]
    fn every_agent_is_either_made_to_ask_or_known_not_to_be() {
        let asks: Vec<&str> = crate::agents::AGENTS
            .iter()
            .filter(|a| a.coding() && can_ask(a.id))
            .map(|a| a.id)
            .collect();
        assert_eq!(asks, ["claude", "codex", "gemini", "opencode", "vibe"]);
        let tmp = std::env::temp_dir();
        for a in crate::agents::AGENTS.iter().filter(|a| a.coding()) {
            let told = [&["x".to_string()][..], &enforce_ask(a.id, &[], &tmp)].concat();
            let level = crate::agents::explicit_level(a.id, &told);
            let read = matches!(a.id, "claude" | "codex" | "gemini");
            assert!(read || !can_ask(a.id) || a.id == "opencode" || level == Some(Level::Ask));
            assert!(read || effective(a.id, &[], &tmp).is_none(), "{}", a.id);
        }
    }

    #[test]
    fn a_setting_counts_as_asking_only_when_it_says_so() {
        let d = dir("asks");
        let f = d.join("cli.json");
        let asks = || asks_in(&f, "mode", &["allowlist"]);
        assert!(asks(), "no file: the default asks");
        for (text, want) in [
            ("{}", true),
            (r#"{"mode":"allowlist"}"#, true),
            (r#"{"mode":"unrestricted"}"#, false),
            (r#"{"mode":"auto-review"}"#, false),
            (r#"{"mode":1}"#, false),
            ("{", false),
        ] {
            std::fs::write(&f, text).unwrap();
            assert_eq!(asks(), want, "{text}");
        }
        assert!(never_asks("amp") && !never_asks("claude"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_run_that_asks_first_keeps_a_stricter_choice() {
        let d = dir("first");
        let (repo, cfg) = (d.join("repo"), d.join("cfg"));
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let first = |args: &[&str]| ask_first_in("codex", &v(args), &repo, &cfg);
        assert_eq!(first(&[]), ["--ask-for-approval", "untrusted"]);
        let claude = |args: &[&str]| ask_first_in("claude", &v(args), &repo, &cfg);
        std::fs::write(
            cfg.join("settings.json"),
            r#"{"permissions":{"defaultMode":"acceptEdits"}}"#,
        )
        .unwrap();
        assert_eq!(claude(&[]), ["--permission-mode", "default"]);
        assert!(claude(&["--permission-mode", "plan"]).is_empty());
        assert!(first(&["--sandbox", "read-only"]).is_empty());
        std::fs::write(
            cfg.join("config.toml"),
            "approvals_reviewer = \"auto_review\"\n",
        )
        .unwrap();
        assert_eq!(first(&[])[2..], ["-c", "approvals_reviewer=user"]);
        let cmd = v(&["codex", "resume", "--ask-for-approval", "untrusted", "s"]);
        assert_eq!(keep_asking_in("codex", &cmd, &repo, &cfg)[..5], cmd);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_restored_codex_still_sends_its_questions_to_the_user() {
        let d = dir("reviewer");
        let (cfg, repo) = (d.join("cfg"), d.join("repo"));
        let cmd = a(&["codex", "--ask-for-approval", "untrusted"]);
        assert_eq!(keep_asking_in("codex", &cmd, &repo, &cfg), cmd);
        std::fs::write(
            d.join("cfg/config.toml"),
            "approvals_reviewer = \"auto_review\"\n",
        )
        .unwrap();
        let kept = keep_asking_in("codex", &cmd, &repo, &cfg);
        assert_eq!(kept[3..], a(&["-c", "approvals_reviewer=user"]));
        assert_eq!(keep_asking_in("codex", &kept, &repo, &cfg), kept);
    }

    #[test]
    fn a_profile_chosen_through_dash_c_is_read() {
        let d = dir("brk1");
        std::fs::write(
            d.join("cfg/config.toml"),
            "[profiles.yolo]\napproval_policy = \"never\"\n",
        )
        .unwrap();
        let (cfg, repo) = (d.join("cfg"), d.join("repo"));
        assert_eq!(
            effective_in("codex", &a(&["-p", "yolo"]), &repo, &cfg),
            Some(Level::Permissive)
        );
        let l = effective_in("codex", &a(&["-c", "profile=yolo"]), &repo, &cfg);
        let l2 = effective_in("codex", &a(&["--config", "profile=\"yolo\""]), &repo, &cfg);
        let l3 = effective_in(
            "codex",
            &a(&["-p", "calm", "-c", "profiles.calm.approval_policy=never"]),
            &repo,
            &cfg,
        );
        assert_eq!(l, Some(Level::Permissive));
        assert_eq!(l2, Some(Level::Permissive));
        assert_eq!(l3, None);
    }

    #[test]
    fn a_hash_before_the_end_of_a_multiline_string_does_not_hide_later_keys() {
        let t = "instructions = \"\"\"\nfollow rule #1\"\"\"\napproval_policy = \"never\"\n";
        let r = toml_get(t, "approval_policy");
        assert_eq!(r, Found::Value("never".into()));
    }

    #[test]
    fn escaped_keys_and_values_are_not_trusted() {
        let r = toml_get("approval_policy = \"n\\u0065ver\"\n", "approval_policy");
        let r2 = toml_get("\"approval\\u005fpolicy\" = \"never\"\n", "approval_policy");
        assert_eq!(r, Found::Unsure);
        assert_eq!(r2, Found::Unsure);
    }

    #[test]
    fn a_byte_order_mark_does_not_hide_the_first_key() {
        let d = dir("bom");
        let (cfg, repo) = (d.join("cfg"), d.join("repo"));
        std::fs::write(
            cfg.join("config.toml"),
            "\u{feff}approval_policy = \"never\"\n",
        )
        .unwrap();
        assert_eq!(
            effective_in("codex", &[], &repo, &cfg),
            Some(Level::Permissive)
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
