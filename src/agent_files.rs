use crate::exec::run_stdin;
use crate::github::{git, Res};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(120);
const MAX_LINKS: usize = 40;
const MAX_TEXT: u64 = 1 << 20;
const MAX_BATCH: u64 = 16 << 20;
const MAX_DEPTH: usize = 40;
const MAX_WORK: usize = 10_000_000;
const MAX_HOPS: usize = 64;
const MAX_TIME: Duration = Duration::from_secs(10);
const SCRIPTS: [&str; 8] = ["ts", "js", "mts", "mjs", "cts", "cjs", "tsx", "jsx"];
type Runner = (&'static [&'static str], &'static [&'static str]);
const RUNNERS: &[Runner] = &[
    (
        &["npm", "pnpm", "yarn", "bun"],
        &[
            "package.json",
            ".npmrc",
            ".pnpmfile.cjs",
            ".yarnrc.yml",
            ".pnp.cjs",
            "bunfig.toml",
        ],
    ),
    (&["make", "MAKE"], &["Makefile", "makefile", "GNUmakefile"]),
    (&["just"], &["justfile", "Justfile", ".justfile"]),
    (&["task"], &["Taskfile.yml", "Taskfile.yaml"]),
    (&["deno"], &["deno.json", "deno.jsonc"]),
    (&["rake"], &["Rakefile", "rakefile", "Rakefile.rb"]),
    (&["bundle", "rubocop"], &["Gemfile", ".rubocop.yml"]),
    (&["mix"], &["mix.exs", ".formatter.exs"]),
    (&["dotnet"], &[".config/dotnet-tools.json"]),
    (&["mise"], &["mise.toml", ".mise.toml", ".config/mise.toml"]),
    (&["pre-commit"], &[".pre-commit-config.yaml"]),
    (&["lefthook"], &["lefthook.yml", ".lefthook.yml"]),
    (&["pytest", "tox"], &["conftest.py", "tox.ini"]),
    (
        &["compose", "docker-compose", "podman-compose"],
        &[
            "compose.yaml",
            "compose.yml",
            "docker-compose.yml",
            "docker-compose.yaml",
        ],
    ),
    (
        &["eslint"],
        &["eslint.config", ".eslintrc", ".eslintrc.json"],
    ),
    (
        &["prettier"],
        &["prettier.config", ".prettierrc", ".prettierrc.json"],
    ),
    (&["stylelint"], &["stylelint.config", ".stylelintrc"]),
    (&["vite", "vitest"], &["vite.config", "vitest.config"]),
    (&["jest"], &["jest.config"]),
    (&["webpack"], &["webpack.config"]),
    (&["rollup"], &["rollup.config"]),
    (&["playwright"], &["playwright.config"]),
];
const CARGO: [&str; 13] = [
    "run", "r", "build", "b", "check", "c", "test", "t", "clippy", "bench", "doc", "install",
    "nextest",
];
const GO: [&str; 4] = ["run", "build", "install", "generate"];
const MANIFESTS: [&str; 3] = ["package.json", "Cargo.toml", "pyproject.toml"];
const OF_PACKAGE: [&str; 6] = ["-w", "--workspace", "--filter", "-F", "-p", "--package"];
const WORK_IN: [&str; 6] = [
    "cwd",
    "--directory",
    "--project",
    "workdir",
    "workingDirectory",
    "working_directory",
];
const UNREAD: [&str; 4] = ["rb", "pl", "php", "lua"];
// Tools whose projects are not followed: what they start counts as not checked.
const UNREAD_TOOLS: [&str; 25] = [
    "dotnet", "gradle", "gradlew", "mvn", "mvnw", "java", "kotlin", "scala", "sbt", "swift", "mix",
    "bazel", "dart", "zig", "cabal", "stack", "nx", "turbo", "nix", "bundle", "hatch", "cmake",
    "meson", "ninja", "rake",
];
// What these do with a listed tool starts no code of the project, apart from the files in RUNNERS.
const HARMLESS: [(&str, &[&str]); 7] = [
    ("dotnet", &["format", "csharpier"]),
    ("swift", &["format"]),
    ("dart", &["format"]),
    ("mix", &["format"]),
    ("zig", &["fmt"]),
    ("hatch", &["fmt"]),
    ("bundle", &["rubocop", "standardrb"]),
];
// Plain words too: they count only where a command stands.
const WORDS: [&str; 8] = [
    "swift", "mix", "dart", "stack", "bundle", "java", "nix", "ninja",
];
const PROJECT: [&str; 12] = [
    "pytest", "jest", "vitest", "mocha", "tox", "nox", "rspec", "phpunit", "karma", "ctest",
    "cypress", "unittest",
];
const OF_PROJECT: [(&[&str], &[&str]); 8] = [
    (&["go"], &["test", "generate"]),
    (&["bun", "deno", "playwright"], &["test"]),
    (&["node", "tsx"], &["--test"]),
    (
        &["next", "nuxt", "astro", "gatsby"],
        &["build", "dev", "start"],
    ),
    (&["docker", "podman", "buildx"], &["build", "bake"]),
    (&["manage.py"], &["test", "runserver"]),
    (&["rails"], &["test", "server", "runner"]),
    (
        &["cargo"],
        &[
            "build", "b", "check", "c", "test", "t", "clippy", "bench", "doc", "install", "nextest",
        ],
    ),
];
const STARTS: [&str; 9] = [
    "exec",
    "execSync",
    "spawn",
    "spawnSync",
    "system",
    "run",
    "Popen",
    "call",
    "check_output",
];
const VERBS: [&str; 14] = [
    "test",
    "tests",
    "lint",
    "build",
    "check",
    "typecheck",
    "compile",
    "package",
    "verify",
    "install",
    "publish",
    "restore",
    "clean",
    "format",
];
const RUNS: [&str; 6] = ["run", "exec", "exec:java", "serve", "start", "dev"];
const ASSETS: [&str; 30] = [
    "png",
    "jpg",
    "jpeg",
    "gif",
    "webp",
    "avif",
    "ico",
    "bmp",
    "pdf",
    "mp3",
    "mp4",
    "mov",
    "webm",
    "wav",
    "woff",
    "woff2",
    "ttf",
    "otf",
    "zip",
    "gz",
    "tgz",
    "psd",
    "onnx",
    "gguf",
    "safetensors",
    "pt",
    "npy",
    "npz",
    "wasm",
    "bin",
];
const DATA: [&str; 18] = [
    "json", "jsonl", "ndjson", "csv", "tsv", "xml", "txt", "md", "log", "lock", "svg", "html",
    "css", "map", "db", "sqlite", "parquet", "snap",
];
const INTERPRETERS: [&str; 9] = [
    "node", "nodejs", "bun", "deno", "tsx", "ts-node", "python", "python3", "ruby",
];
const PACKAGE_RUNNERS: [&str; 5] = ["npx", "bunx", "pnpx", "uvx", "uv"];
const ENTRIES: [&str; 5] = ["index", "main", "mod", "__main__", "__init__"];
const PROGRAMS: [&str; 7] = ["py", "go", "rs", "rb", "php", "lua", "sh"];

#[derive(Debug, PartialEq)]
pub struct AgentConfig {
    pub head: String,
    pub files: Vec<String>,
    pub complete: bool,
    pub runs_project: bool,
}

#[derive(Default)]
struct Tree {
    files: BTreeMap<String, String>,
    links: HashMap<String, String>,
    modules: HashSet<String>,
    work: Cell<usize>,
    until: Option<Instant>,
    unread: Cell<bool>,
    project: Cell<bool>,
    entered: RefCell<HashSet<String>>,
}

fn blobs(t: &Tree, wt: &str, shas: &[String]) -> Res<HashMap<String, String>> {
    let batch = |args: &[&str], shas: &[&str]| {
        let mut cmd = crate::git::command("git", wt, &["cat-file"]);
        crate::git::git_read_env(cmd.arg("cat-file").args(args));
        let out = run_stdin(&mut cmd, (shas.join("\n") + "\n").into_bytes(), LIMIT)
            .map_err(|e| (502, format!("git cat-file: {e}"), "failed"))?;
        if !out.status.success() {
            return Err((502, "git cat-file failed".to_string(), "failed"));
        }
        Ok(out.stdout)
    };
    let mut found = HashMap::new();
    if shas.is_empty() {
        return Ok(found);
    }
    let all: Vec<&str> = shas.iter().map(String::as_str).collect();
    let sizes = batch(&["--batch-check=%(objectname) %(objectsize)"], &all)?;
    let mut groups: Vec<(u64, Vec<&str>)> = vec![(0, vec![])];
    let sizes = String::from_utf8_lossy(&sizes);
    for l in sizes.lines() {
        let Some((sha, size)) = l.split_once(' ') else {
            continue;
        };
        let size = size
            .parse::<u64>()
            .map_err(|_| (502, format!("git cat-file: {l}"), "failed"))?;
        if size > MAX_TEXT || !t.spend(size as usize / 4) {
            continue;
        }
        let last = groups.last_mut().filter(|(n, _)| n + size <= MAX_BATCH);
        match last {
            Some((n, g)) => {
                *n += size;
                g.push(sha);
            }
            None => groups.push((size, vec![sha])),
        }
    }
    for (_, group) in groups.iter().filter(|(_, g)| !g.is_empty()) {
        let out = batch(&["--batch=%(objectname) %(objectsize)"], group)?;
        let mut rest = out.as_slice();
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            let head = String::from_utf8_lossy(&rest[..end]).into_owned();
            let parsed = head.split_once(' ');
            let size = parsed.and_then(|(_, n)| n.parse::<usize>().ok());
            let (Some((sha, _)), Some(size)) = (parsed, size) else {
                return Err((502, format!("git cat-file: {head}"), "failed"));
            };
            let body = rest.get(end + 1..end + 1 + size).unwrap_or_default();
            found.insert(sha.into(), String::from_utf8_lossy(body).into_owned());
            rest = rest.get(end + 2 + size..).unwrap_or_default();
        }
    }
    Ok(found)
}

fn names(wt: &str, args: &[&str]) -> Res<Vec<String>> {
    let out = git(wt, args, LIMIT)?;
    let names = out.split('\0').filter(|p| !p.is_empty());
    Ok(names.map(String::from).collect())
}

fn parents(file: &str) -> Vec<&str> {
    let (mut dirs, mut dir) = (vec![], file);
    while let Some((d, _)) = dir.rsplit_once('/') {
        dirs.push(d);
        dir = d;
    }
    dirs
}

// A folder that a command names is often its data (`eslint src/`): it is started
// only when an interpreter or a package runner takes it as its program.
fn run_folders<'a>(tokens: &[&'a str]) -> HashSet<&'a str> {
    let mut out = HashSet::new();
    let (mut left, mut runner, mut flag) = (0, false, false);
    for t in tokens.iter().filter(|t| t.contains(char::is_alphanumeric)) {
        let skipped = t.starts_with('-') || *t == "args" || *t == "run";
        if INTERPRETERS.contains(t) {
            left = 8;
        } else if left > 0 || runner {
            out.insert(*t);
            let program = !flag && t.contains(['/', '.']);
            left = if program { 0 } else { left.max(1) - 1 };
        }
        runner = PACKAGE_RUNNERS.contains(t) || (runner && skipped);
        flag = t.starts_with('-');
    }
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || "_-./@+*".contains(c)
}

fn is_code(ext: &str) -> bool {
    let others = [
        "py", "go", "rs", "svelte", "vue", "astro", "html", "css", "scss", "svg",
    ];
    others.contains(&ext) || SCRIPTS.contains(&ext)
}

// Each token, and whether it opens a string.
fn tokens(text: &str) -> impl Iterator<Item = (&str, bool)> {
    let start = text.as_ptr() as usize;
    let split = text.split(|c| !is_word(c)).filter(|t| !t.is_empty());
    split.map(move |t| {
        let at = t.as_ptr() as usize - start;
        (t, text[..at].ends_with(['"', '\'', '`']))
    })
}

fn after(tokens: &[&str], tool: &str, reach: usize, any: &[&str]) -> bool {
    let next = |i: usize| tokens[i + 1..].iter().take(reach);
    (0..tokens.len()).any(|i| tokens[i] == tool && next(i).any(|t| any.contains(t)))
}

// `make` without a target runs the first one.
fn runs_default(text: &str, tool: &str) -> bool {
    text.match_indices(tool).any(|(i, _)| {
        let rest = &text[i + tool.len()..];
        if text[..i].ends_with(is_word) || rest.starts_with(is_word) {
            return false;
        }
        let rest = &rest[..rest.floor_char_boundary(200)];
        let end = rest.find(['\n', '"', '\'', '`', '\\', ';', '&', '|', ')']);
        let mut args = rest[..end.unwrap_or(rest.len())].split_whitespace();
        let mut value = false;
        args.all(|a| {
            let plain = !value && !a.starts_with('-') && !a.contains('=');
            value = ["-C", "-f", "-j"].contains(&a);
            !plain
        })
    })
}

fn tails(token: &str) -> impl Iterator<Item = &str> {
    let short = token.bytes().filter(|b| *b == b'/').count() <= MAX_DEPTH;
    let mut rest = short.then_some(token);
    std::iter::from_fn(move || {
        let t = rest?;
        rest = t.split_once('/').map(|(_, r)| r);
        Some(t)
    })
}

fn references(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let opens = |w: &[u8]| [b"$(", b"${", b"{{"].iter().any(|o| w == *o);
        let at = rest.as_bytes().windows(2).position(opens)?;
        rest = &rest[at + 2..];
        let name = rest.trim_start();
        let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'));
        Some(&name[..end.unwrap_or(name.len())])
    })
}

fn followed_scripts(text: &str, words: &HashSet<String>, entered: bool) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return text.to_string();
    };
    let entries = ["main", "module", "bin", "exports", "imports"];
    let entries = entries.iter().filter(|k| entered && !v[**k].is_null());
    let mut out: Vec<String> = entries.map(|k| format!("node {}", v[*k])).collect();
    let all = [&v["scripts"], &v["tasks"]];
    let all = all.iter().filter_map(|s| s.as_object()).flatten();
    let scripts: HashMap<&str, String> = all.map(|(k, v)| (k.as_str(), v.to_string())).collect();
    let mut todo: Vec<String> = words.iter().cloned().collect();
    if words.contains("start") && !scripts.contains_key("start") {
        out.push("node server.js".into());
    }
    if ["install", "i", "ci", "add", "update"]
        .iter()
        .any(|w| words.contains(*w))
    {
        todo.extend(["install", "prepare"].map(String::from));
    }
    let mut seen = HashSet::new();
    while let Some(name) = todo.pop() {
        for k in [&format!("pre{name}"), &name, &format!("post{name}")] {
            let Some(script) = scripts.get(k.as_str()).filter(|_| seen.insert(k.clone())) else {
                continue;
            };
            todo.extend(command_words(script).map(String::from));
            out.push(script.clone());
        }
    }
    out.join("\n")
}

fn followed_targets(text: &str, words: &HashSet<String>) -> String {
    let mut vars: HashMap<&str, &str> = HashMap::new();
    let mut rules: Vec<(&str, Vec<&str>)> = vec![];
    let mut out = String::new();
    let mut open = false;
    let text = text.replace("\\\n", " ");
    for l in text.lines() {
        let word = l.split_whitespace().next().unwrap_or_default();
        if l.starts_with([' ', '\t']) || l.is_empty() {
            if let Some((_, body)) = rules.last_mut().filter(|_| open) {
                body.push(l);
            }
        } else if ["include", "-include", "import", "mod"].contains(&word) {
            out.push_str(&format!("{l}\n"));
        } else if let Some((name, _)) = l.split_once('=').filter(|(n, _)| {
            n.trim_end_matches([':', '?', '+', '!'])
                .split_whitespace()
                .count()
                == 1
        }) {
            let name = name.trim_end_matches([':', '?', '+', '!']).trim();
            vars.insert(name, l);
            open = false;
        } else if l.contains(':') && !l.starts_with('#') {
            rules.push((l, vec![]));
            open = true;
        }
    }
    let targets = |l: &str| {
        let names = l.split(':').next().unwrap_or_default();
        names
            .split_whitespace()
            .map(|t| t.trim_start_matches('@').to_string())
            .collect::<Vec<_>>()
    };
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, (l, _)) in rules.iter().enumerate() {
        targets(l)
            .into_iter()
            .for_each(|t| by_name.entry(t).or_default().push(i));
    }
    let mut todo: Vec<String> = words.iter().cloned().collect();
    if words.contains(DEFAULT) {
        let first = rules.iter().find(|(l, _)| !l.starts_with('.'));
        todo.extend(first.iter().flat_map(|(l, _)| targets(l)));
    }
    let mut seen = HashSet::new();
    while let Some(t) = todo.pop() {
        for i in by_name.remove(&t).unwrap_or_default() {
            if !seen.insert(i) {
                continue;
            }
            let (l, body) = &rules[i];
            let needs = l.split_once(':').map_or("", |(_, n)| n);
            todo.extend(needs.split_whitespace().map(String::from));
            for l in std::iter::once(l).chain(body) {
                out.push_str(&format!("{l}\n"));
            }
        }
    }
    let mut todo: Vec<String> = references(&out).map(String::from).collect();
    while let Some(name) = todo.pop() {
        if let Some(l) = vars.remove(name.as_str()) {
            todo.extend(references(l).map(String::from));
            out.push_str(&format!("{l}\n"));
        }
    }
    out
}

const DEFAULT: &str = "(default)";

fn command_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_whitespace() || "\"'`,;&|()[]{}<>\\".contains(c))
        .filter(|w| !w.is_empty())
}

// A manifest names most of a project: only the parts that were asked for are followed.
fn followed(path: &str, text: &str, words: &HashSet<String>, entered: bool) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    let lines = |keep: &dyn Fn(&str) -> Option<String>| {
        let kept: Vec<String> = text.lines().filter_map(keep).collect();
        kept.join("\n")
    };
    match name.to_ascii_lowercase().as_str() {
        "package.json" | "deno.json" | "deno.jsonc" => followed_scripts(text, words, entered),
        "makefile" | "gnumakefile" | "justfile" | ".justfile" => followed_targets(text, words),
        "cargo.toml" => {
            let runs = words.contains("run") || words.contains("r");
            let path = |l: &str| l.contains("path") && (runs || !l.contains(".rs"));
            lines(&|l| (path(l) || l.contains("proc-macro")).then(|| l.to_string()))
        }
        "pyproject.toml" => lines(&|l| {
            let (key, at) = l.split_once('=')?;
            let (module, _) = at.trim().trim_matches(['"', '\'']).split_once(':')?;
            let asked = words.contains(key.trim().trim_matches('"'));
            asked.then(|| format!("src -m {module}"))
        }),
        "uv.lock" | "poetry.lock" => String::new(),
        n if n.ends_with(".toml") => {
            let kept = lines(&|l| (!l.trim_start().starts_with('#')).then(|| l.to_string()));
            let one = |s: &str| match s.contains("command") {
                true => s.replace('\n', " "),
                false => s.to_string(),
            };
            let tables: Vec<String> = kept.split("\n[").map(one).collect();
            tables.join("\n[")
        }
        n if n.ends_with(".rules") => String::new(),
        n if n.contains(".json") => {
            let mut out = unescaped(text);
            match serde_json::from_str(text) {
                Ok(v) => commands(&v, &mut out),
                Err(_) => out = out.replace('\n', " "),
            }
            out
        }
        _ => text.to_string(),
    }
}

// `${DIR}` and `{{dir}}` stand for a word, and do not end the command.
fn without_variables(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        let (before, after) = rest.split_at(at);
        let inner = &after[..after.floor_char_boundary(80)];
        let end = match (before.ends_with('$'), inner.starts_with("{{")) {
            (true, _) => inner.find('}').map(|e| e + 1),
            (_, true) => inner.find("}}").map(|e| e + 2),
            _ => None,
        };
        out.push_str(before);
        out.push(if end.is_some() { ' ' } else { '{' });
        rest = &after[end.unwrap_or(1)..];
    }
    out + rest
}

fn is_verb(target: &str) -> bool {
    let known = |p: &str| {
        let first = p.split('-').next().unwrap_or(p);
        VERBS.contains(&p) || ["test", "lint", "check", "type"].contains(&first)
    };
    target.split(':').any(known)
}

#[derive(Default, Debug, PartialEq)]
struct Started {
    unread: bool,
    project: bool,
}

// Judges each command in `text` on its own. In doubt a listed tool starts something.
// `CP=out exec java Main`
fn leads(word: &str) -> bool {
    let before = ["env", "exec", "time", "nice", "timeout", "sudo"];
    word.contains('=') || before.contains(&word) || word.starts_with(|c: char| c.is_ascii_digit())
}

fn started_by(text: &str, code: bool) -> Started {
    let quote = |c: char| "\"'`".contains(c);
    let ends = |c: char| ";|&{}".contains(c) || (c == '\n' && !code);
    let at = |t: &str| t.as_ptr() as usize - text.as_ptr() as usize;
    let in_text = |t: &str| {
        let before = text[..at(t)].bytes().rev().take(300);
        let mut line = before.take_while(|b| *b != b'\n').peekable();
        let mut blank = true;
        line.peek().is_none()
            || line.any(|b| {
                blank &= b == b' ' || b == b'\t';
                b"\"'`".contains(&b)
            })
            || (blank && text[at(t) + t.len()..].starts_with(' '))
    };
    // `spawn('jest'`, `run(["jest"` or `'jest --ci'`, and not one name in a list.
    let called = |t: &str, next: Option<&&str>| {
        let (before, after) = (&text[..at(t)], &text[at(t) + t.len()..]);
        let words = after.starts_with(' ') && in_text(t);
        let option = next.is_some_and(|n| n.starts_with('-') || is_verb(n) || RUNS.contains(n));
        let call = before.strip_suffix(quote).map(str::trim_end);
        let call = call.map(|b| b.strip_suffix('[').unwrap_or(b).trim_end());
        let call = call.filter(|b| !b.ends_with("require(") && !b.ends_with("import("));
        let call = call.map(|b| b.strip_suffix("args=").unwrap_or(b));
        words || (option && in_text(t)) || call.is_some_and(|b| b.ends_with('('))
    };
    let started = |t: &str| {
        let before = text[..at(t)].strip_suffix(quote).map(str::trim_end);
        let before = before.and_then(|b| b.strip_suffix('['));
        let before = before.or_else(|| text[..at(t)].strip_suffix(quote));
        let call = before.and_then(|b| b.trim_end().strip_suffix('('));
        call.is_some_and(|b| STARTS.iter().any(|s| b.ends_with(s)))
    };
    let mut out = Started::default();
    for command in text.split(ends) {
        let words = command.split(|c: char| !is_word(c) && c != ':');
        let words = words.filter(|t| !t.is_empty() && ![":", "args"].contains(t));
        let words: Vec<&str> = words.collect();
        for (i, first) in words.iter().enumerate() {
            let tool = first.rsplit('/').next().unwrap_or(first);
            let tool = tool.strip_suffix(".bat").unwrap_or(tool);
            let tool = tool.trim_start_matches(['@', '-', '+']);
            // `$(CARGO) test` in a Makefile.
            let shouted = !tool.chars().any(char::is_lowercase);
            let tool = &if shouted {
                tool.to_ascii_lowercase()
            } else {
                tool.into()
            };
            let tool = tool.as_str();
            let reach = if code { 8 } else { 64 };
            let rest = &words[i + 1..words.len().min(i + 1 + reach)];
            let next = rest.first();
            let known = OF_PROJECT.iter().filter(|(tools, _)| tools.contains(&tool));
            if known
                .flat_map(|(_, v)| v.iter())
                .any(|v| rest.iter().take(6).any(|t| t == v))
            {
                out.project |= !code || called(first, next);
            }
            if PROJECT.contains(&tool) {
                out.project |= !code || called(first, next);
            }
            if !UNREAD_TOOLS.contains(&tool) || (code && !in_text(first)) {
                continue;
            }
            let does = next.is_some_and(|n| n.starts_with('-') || is_verb(n) || RUNS.contains(n));
            let lead = || command[..at(first) - at(command)].split_whitespace();
            let stands = match code {
                true => started(first),
                false => words[..i].last() == Some(&"command") || lead().all(leads),
            };
            if WORDS.contains(&tool) && !does && !stands {
                continue;
            }
            let mut said = rest.iter().filter(|t| !t.starts_with('-') && **t != "exec");
            let said = said.next();
            let harmless = HARMLESS.iter().filter(|(t, _)| *t == tool);
            let mut harmless = harmless.flat_map(|(_, w)| w.iter());
            let version = ["--version", "-version", "-jar"];
            if harmless.any(|w| Some(w) == said) || next.is_some_and(|n| version.contains(n)) {
                continue;
            }
            let runs = rest
                .iter()
                .position(|t| RUNS.contains(t) || t.ends_with(":run"));
            let target = runs.map(|r| rest.get(r + 1).is_some_and(|t| is_verb(t)));
            let builds = target.unwrap_or_else(|| rest.iter().any(|t| is_verb(t)));
            out.project |= builds;
            out.unread |= !builds;
        }
    }
    out
}

const COMPOSE: &str = "compose\0";

fn composes(text: &str, code: bool) -> bool {
    let commands = text.split(|c: char| ";|&{}".contains(c) || (c == '\n' && !code));
    commands.filter(|c| c.contains("compose")).any(|c| {
        let mut words = c.split(|c: char| !is_word(c));
        words.any(|t| ["up", "run", "watch", "create", "build"].contains(&t))
    })
}

// `args` may stand before `command` or far behind it.
fn commands(v: &serde_json::Value, out: &mut String) {
    let list = |v: &serde_json::Value| {
        let all = v.as_array().into_iter().flatten();
        let all = all.chain(v.is_string().then_some(v));
        let all: Vec<&str> = all.filter_map(|a| a.as_str()).collect();
        all.join(" ")
    };
    for key in ["command", "bash", "powershell"] {
        let command = list(&v[key]);
        if !command.is_empty() {
            out.push_str(&format!("\n{command} {}", list(&v["args"])));
        }
    }
    let inner = v.as_object().into_iter().flat_map(|o| o.values());
    let inner = inner.chain(v.as_array().into_iter().flatten());
    inner.for_each(|v| commands(v, out));
}

// A file too large to read matters unless it is plain data that no agent loads.
fn may_start(path: &str) -> bool {
    let ext = ext(path);
    let loaded = is_config(path) && !(ext != "md" && path.contains("/skills/"));
    let data = DATA.contains(&ext.as_str()) && !loaded && !is_manifest(path);
    !data && !ASSETS.contains(&ext.as_str())
}

fn is_manifest(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    let listed = RUNNERS.iter().flat_map(|(_, files)| files.iter());
    listed.chain(&MANIFESTS).any(|f| *f == name)
}

fn ext(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    ext.to_ascii_lowercase()
}

// `Bash(npm run test:*)` allows a command, it does not run one.
fn without_rules(text: &str) -> String {
    let rules = [
        "Bash",
        "Read",
        "Edit",
        "MultiEdit",
        "Write",
        "Glob",
        "Grep",
        "WebFetch",
        "Skill",
        "Shell",
        "ShellTool",
        "run_shell_command",
    ];
    let text = ["permission", "permissions"]
        .iter()
        .fold(text.to_string(), |t, k| without_key(&t, k));
    rules.iter().fold(text, |t, r| without_rule(&t, r))
}

fn without_key(text: &str, key: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    let key = format!("\"{key}\"");
    while let Some((before, after)) = rest.split_once(&key) {
        out.push_str(before);
        rest = after;
        let value = after.trim_start().strip_prefix(':').map(str::trim_start);
        let Some(value) = value.filter(|v| v.starts_with(['{', '['])) else {
            continue;
        };
        let (mut depth, mut quoted, mut escaped) = (0, false, false);
        let end = value.bytes().position(|b| {
            match b {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => quoted = !quoted,
                b'{' | b'[' if !quoted => depth += 1,
                b'}' | b']' if !quoted => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        let section = end.map_or(value, |e| &value[..=e]);
        if section.contains("\"command\"") {
            out.push_str(section);
        }
        rest = &value[section.len()..];
    }
    out + rest
}

// JSON may write any letter of a name as `\u00e9`.
fn unescaped(text: &str) -> String {
    let mut parts = text.split("\\u");
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        let code = p.get(..4).and_then(|h| u32::from_str_radix(h, 16).ok());
        match code.and_then(char::from_u32) {
            Some(c) => {
                out.push(c);
                out.push_str(&p[4..]);
            }
            None => {
                out.push_str("\\u");
                out.push_str(p);
            }
        }
    }
    out
}

// Names with a space, `=` or another separator, as they stand between quotes.
fn odd_names(text: &str) -> impl Iterator<Item = &str> {
    let split = text.split(['"', '\'', '`', '\n', '\\']);
    let odd = |s: &&str| s.len() < 300 && s.contains('/') && !s.chars().all(is_word);
    split.map(str::trim).chain(command_words(text)).filter(odd)
}

fn without_rule(text: &str, rule: &str) -> String {
    let open = format!("\"{rule}(");
    let mut parts = text.split(&open);
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        out.push_str(p.split_once(")\"").map_or("", |(_, rest)| rest));
    }
    out
}

fn is_config(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let parts: Vec<&str> = path.split('/').collect();
    crate::agents::REPO_CONFIG.iter().any(|p| {
        let p = p.to_ascii_lowercase();
        let wanted: Vec<&str> = p.split('/').collect();
        parts.windows(wanted.len()).any(|w| w == wanted)
    })
}

fn glob(pattern: &str, path: &str) -> bool {
    let path = path.as_bytes();
    let mut at = vec![false; path.len() + 1];
    at[0] = true;
    let mut rest = pattern.as_bytes();
    while let Some(c) = rest.first() {
        let deep = rest.starts_with(b"**/");
        rest = &rest[if deep { 3 } else { 1 }..];
        let mut next = vec![false; at.len()];
        let mut before = false;
        for (i, here) in at.iter().enumerate() {
            next[i] = match c {
                _ if deep => *here || (before && path[i - 1] == b'/'),
                b'*' => *here || (i > 0 && next[i - 1] && path[i - 1] != b'/'),
                _ => i > 0 && at[i - 1] && path[i - 1] == *c,
            };
            before |= here;
        }
        at = next;
    }
    at[path.len()]
}

impl Tree {
    fn read(wt: &str, at: &str) -> Res<Tree> {
        let mut t = Tree::default();
        let mut links = vec![];
        for e in names(wt, &["ls-tree", "-r", "-z", "--full-tree", at])? {
            let Some((meta, path)) = e.split_once('\t') else {
                continue;
            };
            let sha = meta.rsplit(' ').next().unwrap_or_default().to_string();
            match meta.split(' ').next() {
                Some("120000") => links.push((path.to_string(), sha)),
                Some("160000") => {
                    t.modules.insert(path.into());
                }
                _ => {
                    t.files.insert(path.into(), sha);
                }
            }
        }
        let shas: Vec<String> = links.iter().map(|(_, sha)| sha.clone()).collect();
        let targets = blobs(&t, wt, &shas)?;
        for (path, sha) in links {
            let to = targets.get(&sha).cloned().unwrap_or_default();
            t.links.insert(path, to);
        }
        Ok(t)
    }

    fn spend(&self, n: usize) -> bool {
        self.work.set(self.work.get().saturating_add(n));
        self.work.get() < MAX_WORK && self.until.is_none_or(|t| Instant::now() < t)
    }

    fn under<'a>(&'a self, dir: &str) -> impl Iterator<Item = &'a String> {
        let dir = format!("{dir}/");
        self.files
            .range(dir.clone()..)
            .map(|(p, _)| p)
            .take_while(move |p| p.starts_with(&dir) && self.spend(1))
    }

    fn resolve(&self, path: &str) -> (Vec<String>, Option<String>) {
        let depth = path.bytes().filter(|b| *b == b'/').count();
        if !self.spend(path.len() * (1 + depth / 4)) {
            return (vec![], None);
        }
        let parts = |p: &str| p.split('/').rev().map(String::from).collect::<Vec<_>>();
        let (mut todo, mut at, mut seen) = (parts(path), Vec::<String>::new(), vec![]);
        while let Some(c) = todo.pop() {
            match c.as_str() {
                "" | "." => continue,
                ".." => {
                    if at.pop().is_none() {
                        return (seen, None);
                    }
                    continue;
                }
                _ => at.push(c),
            }
            let here = at.join("/");
            if self.modules.contains(&here) {
                return (seen, Some(here));
            }
            let Some(target) = self.links.get(&here) else {
                continue;
            };
            seen.push(here);
            if target.starts_with('/') || seen.len() > MAX_LINKS {
                return (seen, None);
            }
            at.pop();
            todo.extend(parts(target));
        }
        (seen, Some(at.join("/")))
    }

    fn exists(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.modules.contains(path)
    }

    fn folder(&self, path: &str) -> Option<String> {
        let end = self.resolve(path).1.filter(|e| !e.is_empty())?;
        let there = !self.exists(&end) && self.under(&end).next().is_some();
        there.then_some(end)
    }

    // The folders in which the names of a command can be looked up.
    fn bases(
        &self,
        file: &str,
        all: &[&str],
        quoted: &HashSet<&str>,
        dirs: &mut HashSet<String>,
    ) -> HashSet<String> {
        let code = is_code(&ext(file));
        let above = || parents(file).into_iter().chain([""]);
        let mut bases = HashSet::new();
        for (i, t) in all.iter().enumerate() {
            if WORK_IN.contains(t) && self.spend(1) {
                let reach = if code { 1 } else { 4 };
                let next = all[i + 1..].iter().take(reach);
                let next = next.take_while(|t| **t != "." && (!code || quoted.contains(**t)));
                let found = next
                    .map(|t| {
                        let near = tails(t).flat_map(|t| above().map(move |d| format!("{d}/{t}")));
                        near.filter_map(|p| self.folder(&p)).collect::<Vec<_>>()
                    })
                    .find(|f| !f.is_empty());
                dirs.extend(found.unwrap_or_default());
            }
        }
        bases.extend(dirs.iter().cloned());
        if code {
            return bases;
        }
        let unique: HashSet<&str> = all
            .iter()
            .copied()
            .filter(|t| t.contains(char::is_alphanumeric) && !t.starts_with('-'))
            .filter(|t| !t.contains('*'))
            .collect();
        for t in unique
            .iter()
            .take_while(|_| self.spend(1))
            .flat_map(|t| tails(t))
        {
            for p in above().map(|d| format!("{d}/{t}")) {
                bases.extend(self.folder(&p));
                let manifest = self.resolve(&p).1.filter(|e| is_manifest(e));
                let manifest = manifest.filter(|e| self.exists(e));
                bases.extend(manifest.and_then(|e| Some(e.rsplit_once('/')?.0.to_string())));
            }
        }
        let tools = ["npm", "pnpm", "yarn", "bun", "cargo", "uv"];
        for pair in all.windows(2).filter(|p| OF_PACKAGE.contains(&p[0])) {
            if !unique.iter().any(|t| tools.contains(t)) || !self.spend(4 * self.files.len()) {
                break;
            }
            let last = pair[1].rsplit('/').next().unwrap_or_default();
            let packages: Vec<&str> = self
                .files
                .keys()
                .filter(|f| is_manifest(f))
                .filter_map(|f| Some(f.rsplit_once('/')?.0))
                .collect();
            let named = |d: &&&str| d.rsplit('/').next() == Some(last);
            let mut found: Vec<&&str> = packages.iter().filter(named).collect();
            if found.is_empty() && self.folder(pair[1]).is_none() {
                found = packages.iter().collect();
            }
            bases.extend(found.into_iter().map(|d| d.to_string()));
        }
        let mut inner = vec![];
        for d in &bases {
            for t in unique.iter().take_while(|_| self.spend(1)) {
                inner.extend(self.folder(&format!("{d}/{t}")));
            }
        }
        bases.extend(inner);
        bases
    }

    fn go_package(&self, dir: &str, out: &mut HashSet<String>) {
        let own = |f: &&String| {
            let name = f[dir.len()..].trim_start_matches('/');
            !name.contains('/') && name.ends_with(".go") && !name.ends_with("_test.go")
        };
        if dir.is_empty() {
            let all = self.files.keys().take_while(|_| self.spend(1));
            out.extend(all.filter(own).cloned());
        } else {
            let all = self.under(dir);
            out.extend(all.filter(own).cloned());
        }
    }

    // What a config can start: the folders that are its program, and the files in them.
    fn started_in(
        &self,
        file: &str,
        text: &str,
        words: &mut HashSet<String>,
    ) -> (HashSet<String>, HashSet<String>) {
        let (mut dirs, mut named) = (HashSet::new(), HashSet::new());
        let kind = ext(file);
        let code = is_code(&kind);
        let comment = |l: &&str| !l.trim_start().starts_with('#') || l.starts_with("#!");
        let text: Vec<&str> = text.lines().filter(comment).collect();
        let text = without_rules(&text.join("\n"));
        let runners = || RUNNERS.iter().flat_map(|(tools, _)| tools.iter());
        for l in text.lines() {
            if !code || runners().any(|t| l.contains(t)) {
                words.extend(command_words(l).map(String::from));
            }
        }
        if ["make", "MAKE)", "just"]
            .iter()
            .any(|t| runs_default(&text, t))
        {
            words.insert(DEFAULT.into());
        }
        let joined = text.replace("\\\n", " ");
        let slashes = joined.replace("\\\\", "/").replace('\\', "/");
        let all: Vec<&str> = tokens(&slashes).map(|(t, _)| t).collect();
        let unique: HashSet<&str> = tokens(&slashes)
            .filter(|(t, quoted)| (!code || *quoted) && t.contains(char::is_alphanumeric))
            .map(|(t, _)| t)
            .collect();
        let bases = self.bases(file, &all, &unique, &mut dirs);
        let above = || parents(file).into_iter().map(String::from);
        let near: Vec<String> = above()
            .chain([String::new()])
            .chain(bases.iter().cloned())
            .collect();
        for pair in all.windows(2).filter(|p| p[0] == "-m" && self.spend(1)) {
            let module = pair[1].replace('.', "/");
            for d in near.iter().flat_map(|d| [d.clone(), format!("{d}/src")]) {
                self.at(&format!("{d}/{module}.py"), false, &mut named);
                self.at(&format!("{d}/{module}"), false, &mut named);
            }
        }
        let shell = !code || ["sh", "bash", "zsh"].contains(&kind.as_str());
        let compose = file.contains("compose") && ["yml", "yaml"].contains(&kind.as_str());
        let more = ["build:", "include:", "extends:"];
        let compose = compose && words.contains(COMPOSE) && more.iter().any(|m| text.contains(m));
        let plain = without_variables(&slashes);
        if composes(&plain, !shell) {
            words.insert(COMPOSE.into());
        }
        let found = started_by(&plain, !shell);
        if found.unread || compose {
            self.unread.set(true);
        }
        if found.project {
            self.project.set(true);
        }
        let run = run_folders(&all);
        for d in &bases {
            for t in unique.iter().take_while(|_| self.spend(1)) {
                let path = format!("{d}/{t}");
                if run.contains(t) || self.folder(&path).is_none() {
                    self.at(&path, true, &mut named);
                }
            }
        }
        for (tools, files) in RUNNERS {
            if tools.iter().any(|t| unique.contains(t)) {
                for (d, f) in near.iter().flat_map(|d| files.iter().map(move |f| (d, f))) {
                    self.at(&format!("{d}/{f}"), true, &mut named);
                }
            }
        }
        if ["uv", "uvx", "poetry"].iter().any(|t| unique.contains(t)) {
            let runs = after(&all, "uv", 8, &["run"]) || after(&all, "poetry", 8, &["run"]);
            for d in near.iter().filter(|_| runs || all.contains(&"--from")) {
                for f in ["pyproject.toml", "uv.lock", "poetry.lock"] {
                    self.at(&format!("{d}/{f}"), false, &mut named);
                }
            }
        }
        if after(&all, "cargo", 6, &CARGO) {
            let crates = |d: &&String| self.exists(format!("{d}/Cargo.toml").trim_matches('/'));
            let chosen: Vec<&String> = bases.iter().filter(crates).collect();
            let runs = after(&all, "cargo", 6, &["run", "r"]);
            for d in near.iter().filter(crates) {
                for f in ["Cargo.toml", "build.rs"] {
                    self.at(&format!("{d}/{f}"), false, &mut named);
                }
                if runs && (chosen.is_empty() || chosen.contains(&d)) {
                    dirs.extend(self.folder(&format!("{d}/src")));
                }
            }
        }
        for t in unique
            .iter()
            .filter(|t| UNREAD.contains(&ext(t).as_str()) && self.spend(1))
        {
            for p in tails(t).flat_map(|t| near.iter().map(move |d| format!("{d}/{t}"))) {
                let program = self.resolve(&p).1.filter(|e| self.exists(e));
                dirs.extend(program.and_then(|e| Some(e.rsplit_once('/')?.0.to_string())));
            }
        }
        if file.ends_with("Cargo.toml") {
            let runs = words.contains("run") || words.contains("r");
            for d in bases
                .iter()
                .filter(|d| self.exists(&format!("{d}/Cargo.toml")))
            {
                for f in ["Cargo.toml", "build.rs"] {
                    self.at(&format!("{d}/{f}"), false, &mut named);
                }
                dirs.extend(self.folder(&format!("{d}/src")).filter(|_| runs));
            }
            if text.contains("proc-macro") {
                let own = file.rsplit_once('/').map_or("", |(d, _)| d);
                dirs.extend(self.folder(&format!("{own}/src")));
            }
        }
        let go = after(&all, "go", 3, &GO);
        if go || kind == "go" {
            for t in unique
                .iter()
                .filter(|t| (go || t.contains('/')) && self.spend(1))
            {
                for p in tails(t).flat_map(|t| near.iter().map(move |d| format!("{d}/{t}"))) {
                    if let Some(end) = self.folder(&p) {
                        self.go_package(&end, &mut named);
                    }
                }
            }
        }
        if go
            && !unique
                .iter()
                .any(|t| t.contains('/') && !t.starts_with('/'))
        {
            for d in &near {
                self.go_package(d, &mut named);
            }
        }
        (dirs, named)
    }

    fn python_imports(&self, file: &str, text: &str, out: &mut HashSet<String>) {
        let here = file.rsplit_once('/').map_or("", |(d, _)| d);
        for line in text.lines().map(str::trim_start) {
            if !self.spend(0) {
                return;
            }
            let (from, names) = match line.split_once(' ') {
                Some(("import", names)) => ("", names),
                Some(("from", rest)) => rest.split_once(" import ").unwrap_or((rest, "")),
                _ => continue,
            };
            let up = from.chars().take_while(|c| *c == '.').count();
            let base = from[up..].trim().replace('.', "/");
            let mut paths = vec![base.clone()];
            for n in names.split([',', '(', ')', ';', '#']) {
                if !self.spend(1 + base.len()) {
                    return;
                }
                let n = n.split_whitespace().next().unwrap_or_default();
                paths.push(format!("{base}/{}", n.replace('.', "/")));
            }
            let above = "../".repeat(up.saturating_sub(1));
            for p in paths.iter().take_while(|_| self.spend(1)) {
                let p = p.trim_matches('/');
                if p.is_empty() {
                    continue;
                }
                let near = [format!("{here}/{above}"), String::new()].into_iter();
                let roots = parents(here).into_iter().map(String::from);
                for d in near.chain(roots.filter(|_| up == 0)) {
                    self.at(&format!("{d}/{p}.py"), false, out);
                    self.at(&format!("{d}/{p}"), false, out);
                }
            }
        }
    }

    fn named_in(&self, file: &str, text: &str) -> HashSet<String> {
        let lower = file.to_ascii_lowercase();
        let name = lower.rsplit('/').next().unwrap_or_default();
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        let prose = matches!(ext, "md" | "mdc");
        let script = !prose;
        let lists = name.starts_with("opencode.json");
        let dirs = parents(file);
        let slashes = text.replace("\\\\", "/").replace('\\', "/");
        let texts = [text, &slashes];
        let texts = &texts[..if text.contains('\\') { 2 } else { 1 }];
        let mut names = HashSet::new();
        let code = is_code(ext);
        let words: Vec<(&str, bool)> = texts.iter().flat_map(|t| tokens(t)).collect();
        let all: Vec<&str> = words.iter().map(|(t, _)| *t).collect();
        let run = run_folders(&all);
        for (token, quoted) in words {
            let folder = code || run.contains(token);
            let token = token.trim_end_matches('.');
            let token = match token.strip_prefix('@') {
                Some(t) => t,
                None if prose => continue,
                None => token,
            };
            if token.contains('/') || (token.contains('.') && (quoted || !code)) {
                names.insert((token, folder));
            }
        }
        let mut out = HashSet::new();
        for (token, folder) in names {
            if !self.spend(1) {
                break;
            }
            if token.contains('*') {
                let text = [".md", ".mdc", ".txt"].iter().any(|e| token.ends_with(e));
                if lists && text {
                    let token = token.trim_start_matches("./");
                    let there = dirs.iter().map(|d| format!("{d}/{token}"));
                    for p in there.chain([token.to_string()]) {
                        let fixed = p.split('*').next().unwrap_or_default();
                        let hits = self.files.keys().chain(self.links.keys());
                        let hits = hits.filter(|f| {
                            f.starts_with(fixed)
                                && self.spend(1 + p.len() * f.len() / 16)
                                && glob(&p, f)
                        });
                        out.extend(hits.cloned());
                    }
                }
                continue;
            }
            // An import is relative to its own file.
            let import = code && token.starts_with('.');
            let near = if import {
                dirs.len().min(1)
            } else {
                dirs.len()
            };
            for t in tails(token).take(if import { 1 } else { usize::MAX }) {
                for d in dirs[..near].iter().copied().chain([""]) {
                    let path = format!("{d}/{t}");
                    if folder || self.folder(&path).is_none() {
                        self.at(&path, script, &mut out);
                    }
                }
            }
        }
        for name in texts.iter().flat_map(|t| odd_names(t)).filter(|_| script) {
            for t in tails(name).take_while(|_| self.spend(1)) {
                for d in dirs.iter().copied().chain([""]) {
                    let path = format!("{d}/{t}");
                    if self.folder(&path).is_none() {
                        self.at(&path, false, &mut out);
                    }
                }
            }
        }
        if SCRIPTS.contains(&ext) && ["'#", "\"#"].iter().any(|q| text.contains(q)) {
            for d in dirs.iter().copied().chain([""]) {
                let package = format!("{d}/package.json");
                let package = package.trim_start_matches('/');
                if self.exists(package) {
                    self.entered.borrow_mut().insert(package.into());
                    out.insert(package.into());
                }
            }
        }
        if ext == "py" {
            self.python_imports(file, text, &mut out);
        }
        out
    }

    fn at(&self, path: &str, script: bool, out: &mut HashSet<String>) {
        let (_, Some(end)) = self.resolve(path) else {
            return;
        };
        if self.exists(&end) {
            out.insert(path.into());
            return;
        }
        if end.is_empty() {
            return;
        }
        let package = format!("{end}/package.json");
        if self.exists(&package) {
            self.entered.borrow_mut().insert(package.clone());
            out.insert(package);
        }
        let folder = self.folder(&end).is_some() && self.spend(200);
        for stem in ENTRIES.iter().filter(|_| folder) {
            let with = SCRIPTS.iter().chain(&PROGRAMS);
            let with = with.map(|e| format!("{end}/{stem}.{e}"));
            out.extend(with.filter(|p| self.exists(p)));
        }
        if !script {
            return;
        }
        let bare = match end.rsplit_once('.') {
            Some((stem, e)) if SCRIPTS.contains(&e) => stem,
            _ => &end,
        };
        for stem in [bare, &end] {
            let with = SCRIPTS.iter().map(|e| format!("{stem}.{e}"));
            out.extend(with.filter(|p| self.exists(p)));
        }
    }
}

#[derive(Default)]
struct Reached {
    seen: HashSet<String>,
    dirs: HashSet<String>,
    started: HashSet<String>,
}

impl Reached {
    fn add(&mut self, tree: &Tree, path: &str) -> Vec<String> {
        let (mut todo, mut new) = (vec![path.to_string()], vec![]);
        while let Some(p) = todo.pop() {
            let (links, end) = tree.resolve(&p);
            self.seen.extend(links);
            let Some(end) = end.filter(|e| !e.is_empty()) else {
                continue;
            };
            if tree.exists(&end) {
                if self.seen.insert(end.clone()) {
                    new.push(end);
                }
            } else if self.dirs.insert(end.clone()) && tree.spend(tree.links.len()) {
                todo.extend(tree.under(&end).cloned());
                let dir = format!("{end}/");
                let special = tree.links.keys().chain(&tree.modules);
                todo.extend(special.filter(|l| l.starts_with(&dir)).cloned());
            }
        }
        new
    }

    fn holds(&self, tree: &Tree, path: &str) -> bool {
        let here = tree.exists(path) || tree.links.contains_key(path);
        let around = |d: &&str| self.dirs.contains(*d) || (here && self.started.contains(*d));
        self.seen.contains(path) || parents(path).iter().any(around)
    }
}

pub fn agent_config(wt: &str, base: Option<&str>, at: &str) -> Res<AgentConfig> {
    let base = base.filter(|b| crate::git::valid_branch(wt, b).is_ok());
    if let Some(b) = base {
        let spec = format!("+refs/heads/{b}:refs/remotes/origin/{b}");
        let args = ["fetch", "--quiet", "--no-tags", "origin", &spec];
        let _ = git(wt, &args, LIMIT);
    }
    let head = git(wt, &["rev-parse", at], LIMIT)?.trim().to_string();
    let mut tree = Tree::read(wt, &head)?;
    tree.until = Some(Instant::now() + MAX_TIME);
    let mut reached = Reached::default();
    let all = tree.files.keys().chain(tree.links.keys());
    let all = all.chain(&tree.modules).filter(|p| is_config(p));
    let mut now: Vec<String> = all.flat_map(|p| reached.add(&tree, p)).collect();
    let mut words = HashSet::new();
    let mut manifests: Vec<(String, String)> = vec![];
    let mut asked = (0, 0);
    let mut hops = 0;
    while hops < MAX_HOPS {
        hops += 1;
        let shas: Vec<String> = now
            .iter()
            .filter_map(|p| tree.files.get(p))
            .cloned()
            .collect();
        let texts = blobs(&tree, wt, &shas)?;
        let mut next = vec![];
        let mut follow = |f: &str, text: &str, words: &mut HashSet<String>| {
            if ["md", "mdc", "txt"].contains(&ext(f).as_str()) {
                next.extend(tree.named_in(f, text));
                return;
            }
            let entered = tree.entered.borrow().contains(f);
            let text = followed(f, text, words, entered);
            let (dirs, started) = tree.started_in(f, &text, words);
            reached.started.extend(dirs);
            next.extend(tree.named_in(f, &text).into_iter().chain(started));
        };
        for f in &now {
            let text = tree.files.get(f).and_then(|sha| texts.get(sha));
            let deep = f.matches('/').count() > MAX_DEPTH;
            if deep || (text.is_none() && may_start(f) && tree.files.contains_key(f)) {
                tree.unread.set(true);
            }
            if deep {
                continue;
            }
            let text = text.map_or("", String::as_str);
            if is_manifest(f) {
                manifests.push((f.clone(), text.to_string()));
            } else {
                follow(f, text, &mut words);
            }
        }
        let known = (words.len(), tree.entered.borrow().len());
        let again = known != asked || now.iter().any(|f| is_manifest(f));
        for (f, text) in manifests.iter().filter(|_| again) {
            if tree.spend(text.len() / 4) {
                follow(f, text, &mut words);
            }
        }
        asked = known;
        now = next.iter().flat_map(|p| reached.add(&tree, p)).collect();
        if now.is_empty() && asked == (words.len(), tree.entered.borrow().len()) {
            break;
        }
    }
    // What is too long, too large or not readable here may start anything.
    let complete = tree.spend(0) && hops < MAX_HOPS && !tree.unread.get();
    let runs_project = tree.project.get();
    let used = |p: &str| {
        let ext = ext(p);
        let text = ["md", "txt"].contains(&ext.as_str()) || ASSETS.contains(&ext.as_str());
        runs_project && !text
    };
    let from = match base {
        Some(b) => format!("refs/remotes/origin/{b}"),
        None => "refs/remotes/origin/HEAD".into(),
    };
    let range = format!("{from}...{head}");
    let mut files: Vec<String> =
        match names(wt, &["diff", "--name-only", "--no-renames", "-z", &range]) {
            Ok(changed) => changed
                .into_iter()
                .filter(|p| !complete || is_config(p) || reached.holds(&tree, p) || used(p))
                .collect(),
            Err(_) => reached.seen.into_iter().collect(),
        };
    files.sort();
    files.dedup();
    Ok(AgentConfig {
        head,
        files,
        complete,
        runs_project,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(files: &[&str], links: &[(&str, &str)]) -> Tree {
        Tree {
            files: files
                .iter()
                .map(|f| (f.to_string(), String::new()))
                .collect(),
            links: links
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            modules: HashSet::from(["vendor".to_string()]),
            ..Default::default()
        }
    }

    #[test]
    fn links_are_followed_through_folders_links_and_submodules() {
        let t = tree(
            &["real/a.md"],
            &[
                ("x", "y"),
                ("y", "x"),
                ("d", "real"),
                ("s", "vendor/r.md"),
                ("up", "../out"),
            ],
        );
        assert_eq!(t.resolve("d/a.md").1.as_deref(), Some("real/a.md"));
        assert_eq!(t.resolve("./d/../d/a.md").1.as_deref(), Some("real/a.md"));
        assert_eq!(t.resolve("s").1.as_deref(), Some("vendor"));
        assert_eq!(t.resolve("x").1, None);
        assert_eq!(t.resolve("up").1, None);
    }

    #[test]
    fn a_star_stays_in_its_folder_and_two_cross_folders() {
        let g = |p: &str, f: &str| glob(p, f);
        assert!(g("guides/*.md", "guides/a.md") && !g("guides/*.md", "guides/x/a.md"));
        assert!(g("docs/**/*.md", "docs/a.md") && g("docs/**/*.md", "docs/x/y/a.md"));
        assert!(g("*.md", "é.md") && !g("*.md", "a.mdc"));
    }

    #[test]
    fn names_are_found_with_backslashes_folders_and_missing_extensions() {
        let t = tree(
            &[
                "win/check.ps1",
                "tools/server/index.js",
                "tools/server/util.js",
                "lib/helper.ts",
            ],
            &[],
        );
        let named = |f: &str, text: &str| {
            let mut v: Vec<String> = t.named_in(f, text).into_iter().collect();
            v.iter_mut()
                .for_each(|p| *p = p.trim_start_matches('/').into());
            v.sort();
            v.dedup();
            v
        };
        assert!(named(".claude/s.json", r#""-File .\\win\\check.ps1""#)
            .iter()
            .any(|p| t.resolve(p).1.as_deref() == Some("win/check.ps1")));
        assert_eq!(
            named(".mcp.json", "node \"./tools/server\""),
            ["tools/server/index.js"]
        );
        assert!(named(".opencode/plugin/p.ts", "from \"../../lib/helper\"")
            .contains(&"lib/helper.ts".to_string()));
        assert_eq!(
            named(".mcp.json", "node ./tools/server/util"),
            ["tools/server/util.js"]
        );
        assert!(named("CLAUDE.md", "see lib/helper.ts").is_empty());
        assert!(named(".claude/s.json", "Edit(lib/**) Edit(tools/**)").is_empty());
    }

    #[test]
    fn a_folder_is_started_by_working_in_it_and_not_by_a_mention() {
        let t = tree(&["lib/a.py", "lib/b.py", "package.json", "src/x/y.js"], &[]);
        let started = |text: &str| t.started_in(".claude/settings.json", text, &mut HashSet::new());
        let allow = r#"{"allow":["Bash(npm run test:*)","Bash(cd lib)","Edit(src/**)"]}"#;
        for text in [allow, "ruff format src/ lib/", "npx -y lib", "cargo fmt"] {
            let (dirs, named) = started(text);
            assert!(dirs.is_empty() && named.is_empty(), "{dirs:?} {named:?}");
        }
        let (dirs, named) = started("cd src && cd x && node y");
        assert!(dirs.is_empty(), "{dirs:?}");
        assert!(named.contains("src/x/y.js"), "{named:?}");
    }

    #[test]
    fn only_the_script_that_runs_is_followed_in_a_manifest() {
        let json = r#"{"main":"m.js","scripts":{"hook":"npm run other","other":"node o.js","dev":"node d.js"}}"#;
        let words = |w: &str| HashSet::from([w.to_string()]);
        let text = followed("package.json", json, &words("hook"), true);
        assert!(text.contains("m.js") && text.contains("o.js") && !text.contains("d.js"));
        let make = "all: a\n\tx src/\na: b\n\trun a.sh\nb:\n\trun b.sh\n";
        let text = followed("Makefile", make, &words("a"), false);
        assert!(text.contains("a.sh") && text.contains("b.sh") && !text.contains("src/"));
    }

    #[test]
    fn a_folder_a_command_reads_is_not_its_program() {
        let t = tree(&["src/index.js", "srv/index.js", "a.json"], &[]);
        for text in [
            "npx prettier --write src/",
            "eslint src/",
            r#"["uvx", "ruff", "src/"]"#,
        ] {
            assert!(t.named_in("a.json", text).is_empty(), "{text}");
        }
        for text in [
            "node srv/",
            "npx -y ./srv/",
            r#"{"command":"node","args":["--inspect","srv/"]}"#,
        ] {
            assert!(
                t.named_in("a.json", text).contains("srv/index.js"),
                "{text}"
            );
        }
        assert!(t
            .named_in("x.js", "require('./srv/')")
            .contains("srv/index.js"));
    }

    #[test]
    fn long_paths_and_many_stars_take_linear_work() {
        let long: String = "a/".repeat(5_000) + "z";
        let stars = format!("{{\"instructions\":[\"{}x.md\"]}}", "*a".repeat(30));
        let t = tree(&[&"a".repeat(200)], &[]);
        let work = |file: &str, text: &str| {
            t.work.set(0);
            t.named_in(file, text);
            t.started_in(file, text, &mut HashSet::new());
            t.work.get()
        };
        assert!(work(".claude/x.json", &format!("\"{long}\"")) < 100_000);
        assert!(work("opencode.json", &stars) < 100_000);
        let mut late = tree(&["a.js"], &[]);
        late.until = Some(Instant::now());
        assert!(!late.spend(0));
        let names = |files: usize| {
            let there: Vec<String> = (0..files).map(|i| format!("d/f{i}.txt")).collect();
            let t = tree(&there.iter().map(String::as_str).collect::<Vec<_>>(), &[]);
            let text: String = (0..500).map(|i| format!("'{i}/../d'\n")).collect();
            t.named_in(".claude/h.js", &text);
            t.work.get()
        };
        assert_eq!(names(100), names(1_000));
        let many = |n: usize| (0..n).map(|i| format!("p{i}/q{i}.js ")).collect::<String>();
        let (one, ten) = (work("x.json", &many(100)), work("x.json", &many(1_000)));
        assert!(ten < one * 15, "{one} {ten}");
    }
}
