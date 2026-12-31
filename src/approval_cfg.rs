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

struct Line<'a> {
    /// The line without its comment.
    text: &'a str,
    /// How many more lists it opens than it closes.
    opened: i32,
    /// The quotes of a string that goes on after the line.
    string: Option<&'a str>,
}

fn read_line(line: &str) -> Line<'_> {
    let mut opened = 0;
    let mut i = 0;
    while let Some(c) = line[i..].chars().next() {
        match c {
            '#' => break,
            '[' => opened += 1,
            ']' => opened -= 1,
            '"' | '\'' => {
                let run = line[i..].chars().take(3).take_while(|x| *x == c).count();
                let quotes = &line[i..i + if run >= 3 { 3 } else { 1 }];
                match end_of_string(&line[i + quotes.len()..], quotes) {
                    Some(n) => i += quotes.len() + n,
                    None => {
                        return Line {
                            text: line,
                            opened,
                            string: Some(quotes),
                        }
                    }
                }
                continue;
            }
            _ => {}
        }
        i += c.len_utf8();
    }
    Line {
        text: &line[..i],
        opened,
        string: None,
    }
}

/// Where the string that `rest` is in ends, after its quotes.
fn end_of_string(rest: &str, quotes: &str) -> Option<usize> {
    let mut i = 0;
    while let Some(c) = rest[i..].chars().next() {
        if rest[i..].starts_with(quotes) {
            let more = |s: &str| {
                s.chars()
                    .take(5)
                    .take_while(|x| quotes.starts_with(*x))
                    .count()
            };
            let own = if quotes.len() == 3 {
                more(&rest[i..])
            } else {
                1
            };
            return Some(i + own);
        }
        i += c.len_utf8();
        if c == '\\' && quotes.starts_with('"') {
            i += rest[i..].chars().next().map_or(0, char::len_utf8);
        }
    }
    None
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

/// The value of a key, or `{}` for a table, as far as this reader can follow the file.
fn toml_get(text: &str, wanted: &str) -> Found {
    let mut table = String::new();
    let mut out = Found::Missing;
    let mut string = None;
    let mut lists = 0;
    for raw in text.lines() {
        if let Some(quotes) = string {
            if end_of_string(raw, quotes).is_some() {
                string = None;
            }
            continue;
        }
        let read = read_line(raw);
        let line = read.text.trim();
        if lists > 0 {
            if read.string.is_some() {
                return Found::Unsure;
            }
            lists += read.opened;
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let inside = |name: &str| {
            name.strip_prefix(wanted)
                .is_some_and(|r| r.is_empty() || r.starts_with('.'))
        };
        if let Some(h) = line.strip_prefix('[') {
            let name = h.trim_start_matches('[').split(']').next().unwrap_or("");
            table = path_of("", name);
            if line.starts_with("[[") && wanted.starts_with(&format!("{table}.")) {
                return Found::Unsure;
            }
            if inside(&table) {
                out = Found::Value("{}".into());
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
        string = read.string;
        if string.is_some_and(|q| q.len() < 3 || read.opened != 0 || !v.starts_with(q)) {
            return Found::Unsure;
        }
        lists = read.opened;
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
        } else if inside(&full) {
            out = Found::Value("{}".into());
        } else if wanted.starts_with(&format!("{full}.")) {
            return Found::Unsure;
        }
    }
    match lists > 0 || string.is_some() {
        true => Found::Unsure,
        false => out,
    }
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

/// The settings of Codex's own files: the user's, then the project's.
pub struct CodexConfig {
    texts: Vec<String>,
    users: usize,
}

fn lookup(texts: &[String], key: &str) -> Found {
    let mut out = Found::Missing;
    for t in texts {
        match toml_get(t, key) {
            Found::Missing => {}
            f => out = f,
        }
    }
    out
}

fn of_profile(texts: &[String], profile: &str, key: &str) -> Found {
    if !profile.is_empty() {
        match lookup(texts, &format!("profiles.{profile}.{key}")) {
            Found::Missing => {}
            f => return f,
        }
    }
    lookup(texts, key)
}

/// Stands for a file that is there but can't be read: every key in it is `Unsure`.
const UNREADABLE: &str = "?";

impl CodexConfig {
    pub fn read(cwd: &Path, home: &Path) -> CodexConfig {
        let text = |f: &Path| read(f).unwrap_or(Some(UNREADABLE.into()));
        let mut texts: Vec<_> = text(&home.join("config.toml")).into_iter().collect();
        let users = texts.len();
        let project = ancestors_with(cwd, ".codex/config.toml");
        texts.extend(project.iter().filter_map(|f| text(f)));
        CodexConfig { texts, users }
    }

    fn user(&self) -> &[String] {
        &self.texts[..self.users]
    }

    /// Whether a value read from a process lets a session do no more than it would without it. An agent
    /// can write the project's settings, so they never count for more than the user's own, also when
    /// they can't be read.
    pub fn allows_value(&self, key: &str, value: &str) -> bool {
        let user = default_rank(self.user(), key).unwrap_or(0);
        let all = default_rank(&self.texts, key).or(codex_rank(key, &Found::Missing));
        let then = codex_rank(key, &Found::Value(value.into()));
        then.is_some_and(|v| v <= user) && then <= all
    }

    pub fn allows_profile(&self, profile: &str) -> bool {
        let no_more = |key: &str| {
            let then = |texts| codex_rank(key, &of_profile(texts, profile, key));
            let widest = then(self.user())?.max(then(&self.texts)?);
            Some(widest <= self.strictest(key)?)
        };
        matches!(self.defines(profile), Found::Value(_)) && RANKED.map(no_more) == [Some(true); 2]
    }

    fn strictest(&self, key: &str) -> Option<usize> {
        Some(default_rank(self.user(), key)?.min(default_rank(&self.texts, key)?))
    }

    /// Whether a recorded value still keeps a session from doing more. Only the user's own settings
    /// count, and when they can't be read, every value but the widest does.
    pub fn keeps_value(&self, key: &str, value: &str) -> bool {
        let value = codex_rank(key, &Found::Value(value.into()));
        let now = default_rank(self.user(), key).unwrap_or(order(key).len() - 2);
        value.is_some_and(|v| v <= now)
    }

    pub fn keeps_profile(&self, profile: &str) -> bool {
        let compare = |key: &str| {
            let then = codex_rank(key, &of_profile(self.user(), profile, key))?;
            Some(then.cmp(&default_rank(self.user(), key)?))
        };
        match (self.defines(profile), RANKED.map(compare)) {
            (Found::Missing, _) => false,
            (Found::Value(_), [Some(a), Some(b)]) => a.is_le() && b.is_le() && a.min(b).is_lt(),
            _ => true,
        }
    }

    fn defines(&self, profile: &str) -> Found {
        lookup(self.user(), &format!("profiles.{profile}"))
    }
}

const RANKED: [&str; 2] = ["approval_policy", "sandbox_mode"];

/// The values of a setting, from the one that asks most to the one that does most.
fn order(key: &str) -> &'static [&'static str] {
    match key {
        "approval_policy" => &["untrusted", "on-request", "on-failure", "never"],
        _ => &["read-only", "workspace-write", "danger-full-access"],
    }
}

fn codex_rank(key: &str, value: &Found) -> Option<usize> {
    match value {
        Found::Missing => Some(usize::from(key == "approval_policy")),
        Found::Unsure => None,
        Found::Value(v) => order(key).iter().position(|o| o.eq_ignore_ascii_case(v)),
    }
}

/// What a session does without asking when it is started without options.
fn default_rank(texts: &[String], key: &str) -> Option<usize> {
    let profile = match lookup(texts, "profile") {
        Found::Value(p) => p,
        Found::Missing => String::new(),
        Found::Unsure => return None,
    };
    codex_rank(key, &of_profile(texts, &profile, key))
}

fn codex(args: &[String], cwd: &Path, home: &Path) -> Option<Level> {
    let config = CodexConfig::read(cwd, home);
    if config.texts.iter().any(|t| t == UNREADABLE) {
        return None;
    }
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
        None => match lookup(&config.texts, "profile") {
            Found::Value(p) => p,
            Found::Missing => String::new(),
            Found::Unsure => return None,
        },
    };
    match of_profile(&config.texts, &profile, "approval_policy") {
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
        let strip_comment = |line| read_line(line).text;
        assert_eq!(strip_comment("a = \"x#y\" # c"), "a = \"x#y\" ");
        assert_eq!(strip_comment(r##"a = "\"#y" # c"##), r##"a = "\"#y" "##);
    }

    #[test]
    fn a_value_over_several_lines_does_not_hide_the_other_keys() {
        for value in [
            "[ # [\n  \"a]\", \"\\\"]\",\n  [\n    'approval_policy = \"never\"', # don't\n  ],\n]",
            "[\n  \"\"\"a]\"b\"\"\"\", ''']''',\n]",
            "{ a = [\n  \"b\",\n] }",
            "\"\"\"\n''' ]\napproval_policy = \"never\"\n\"\"\"",
            "''' \"\"\"\napproval_policy = \"never\"\n'''",
        ] {
            for t in [
                format!("sandbox_mode = \"read-only\"\nx = {value}\n"),
                format!("x = {value}\nsandbox_mode = \"read-only\"\n"),
            ] {
                let read_only = Found::Value("read-only".into());
                assert_eq!(toml_get(&t, "sandbox_mode"), read_only, "{t}");
                assert_eq!(toml_get(&t, "approval_policy"), Found::Missing, "{t}");
            }
        }
        for t in [
            "x = [\n\"a\"\n",
            "x = \"\"\"\na\n",
            "x = \"a\nsandbox_mode = \"read-only\"",
            "x = [\n\"\"\"\n]\nsandbox_mode = \"read-only\"\n\"\"\"]",
        ] {
            assert_eq!(toml_get(t, "sandbox_mode"), Found::Unsure, "{t}");
        }
    }

    #[test]
    fn a_line_with_many_quotes_is_read_in_one_go() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for quote in ["\"", "'"] {
                let text = format!("x = {}\n", quote.repeat(1_000_000));
                let _ = tx.send(toml_get(&text, "sandbox_mode"));
            }
        });
        for _ in 0..2 {
            let found = rx.recv_timeout(std::time::Duration::from_secs(60));
            assert!(
                found.is_ok(),
                "the time must not grow with the square of the length"
            );
        }
    }

    #[test]
    fn a_table_is_found_by_its_name() {
        let t = "[profiles.calm]\nmodel = \"o3\"\n[profiles.\"my p\".tools]\nx = 1\n[profiles]\ndot.model = \"o3\"\n";
        for (name, there) in [
            ("dot", true),
            ("calm", true),
            ("my p", true),
            ("cal", false),
            ("o3", false),
        ] {
            let found = toml_get(t, &format!("profiles.{name}"));
            assert_eq!(found != Found::Missing, there, "{name}");
        }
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
