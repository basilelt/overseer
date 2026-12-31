use crate::exec::run_stdin;
use crate::github::{git, Res};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(120);
const MAX_LINKS: usize = 40;
const MAX_TEXT: u64 = 1 << 20;
const MAX_BATCH: u64 = 16 << 20;
const MAX_DEPTH: usize = 40;
const MAX_WORK: usize = 4_000_000;
const MAX_HOPS: usize = 5;
const SCRIPTS: [&str; 8] = ["ts", "js", "mts", "mjs", "cts", "cjs", "tsx", "jsx"];
type Runner = (&'static [&'static str], &'static [&'static str]);
const RUNNERS: &[Runner] = &[
    (&["npm", "pnpm", "yarn", "bun"], &["package.json"]),
    (&["make"], &["Makefile", "makefile", "GNUmakefile"]),
    (&["just"], &["justfile", "Justfile", ".justfile"]),
    (&["deno"], &["deno.json", "deno.jsonc"]),
];
const WORK_IN: [&str; 13] = [
    "cd",
    "pushd",
    "cwd",
    "-C",
    "--cwd",
    "--chdir",
    "--dir",
    "--directory",
    "--prefix",
    "--project",
    "workdir",
    "workingDirectory",
    "working_directory",
];
const INTERPRETERS: [&str; 9] = [
    "node", "nodejs", "bun", "deno", "tsx", "ts-node", "python", "python3", "ruby",
];
const PACKAGE_RUNNERS: [&str; 5] = ["npx", "bunx", "pnpx", "uvx", "uv"];
const ENTRIES: [&str; 5] = ["index", "main", "mod", "__main__", "__init__"];

#[derive(Debug, PartialEq)]
pub struct AgentConfig {
    pub head: String,
    pub files: Vec<String>,
}

#[derive(Default)]
struct Tree {
    files: BTreeMap<String, String>,
    links: HashMap<String, String>,
    modules: HashSet<String>,
    work: Cell<usize>,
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
    let mut since = usize::MAX;
    let mut runner = false;
    for t in tokens {
        if INTERPRETERS.contains(t) {
            since = 0;
        } else {
            since = since.saturating_add(1);
        }
        if since <= 8 || runner {
            out.insert(*t);
        }
        let skipped = t.starts_with('-') || *t == "args" || *t == "run";
        runner = PACKAGE_RUNNERS.contains(t) || (runner && skipped);
    }
    out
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

// A manifest names most of a project: only the parts that were asked for are followed.
fn followed(path: &str, text: &str, words: &HashSet<String>) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    match name.to_ascii_lowercase().as_str() {
        "package.json" | "deno.json" | "deno.jsonc" => {
            let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
            let mut out: Vec<String> = ["main", "module", "bin", "exports"]
                .iter()
                .filter(|k| !v[**k].is_null())
                .map(|k| format!("node {}", v[*k]))
                .collect();
            let scripts = [&v["scripts"], &v["tasks"]];
            let mut todo: Vec<(&String, String)> = scripts
                .iter()
                .filter_map(|s| s.as_object())
                .flatten()
                .map(|(k, v)| (k, v.to_string()))
                .collect();
            let mut asked = words.clone();
            for _ in 0..MAX_HOPS {
                let (now, rest): (Vec<_>, Vec<_>) =
                    todo.into_iter().partition(|(k, _)| asked.contains(*k));
                for (_, script) in now {
                    asked.extend(script.split([' ', '"']).map(String::from));
                    out.push(script);
                }
                todo = rest;
            }
            out.join("\n")
        }
        "makefile" | "gnumakefile" | "justfile" | ".justfile" => {
            let mut asked = words.clone();
            let mut out = String::new();
            for _ in 0..2 {
                out.clear();
                let mut on = false;
                for l in text.lines() {
                    if !l.starts_with([' ', '\t']) && !l.is_empty() {
                        let (targets, needs) = l.split_once(':').unwrap_or_default();
                        on = targets.split_whitespace().any(|t| asked.contains(t));
                        if on {
                            asked.extend(needs.split_whitespace().map(String::from));
                        }
                    }
                    if on {
                        out.push_str(l);
                        out.push('\n');
                    }
                }
            }
            out
        }
        "cargo.toml" | "pyproject.toml" | "uv.lock" => String::new(),
        _ => text.to_string(),
    }
}

fn ext(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or_default();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    ext.to_ascii_lowercase()
}

// `Bash(npm run test:*)` allows a command, it does not run one.
fn without_rules(text: &str) -> String {
    let rules = [
        "Bash", "Read", "Edit", "Write", "Glob", "Grep", "WebFetch", "Skill",
    ];
    rules
        .iter()
        .fold(text.to_string(), |t, r| without_rule(&t, r))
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
        self.work.get() < MAX_WORK
    }

    fn under<'a>(&'a self, dir: &str) -> impl Iterator<Item = &'a String> {
        let dir = format!("{dir}/");
        self.files
            .range(dir.clone()..)
            .map(|(p, _)| p)
            .take_while(move |p| p.starts_with(&dir))
    }

    fn resolve(&self, path: &str) -> (Vec<String>, Option<String>) {
        if !self.spend(path.len()) {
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

    // What a config can start: the folders it works in, and the programs in them.
    fn started_in(
        &self,
        file: &str,
        text: &str,
        words: &mut HashSet<String>,
    ) -> (HashSet<String>, HashSet<String>) {
        let (mut dirs, mut named) = (HashSet::new(), HashSet::new());
        let slashes = text.replace("\\\\", "/").replace('\\', "/");
        let text = without_rules(&slashes);
        let tokens: Vec<&str> = text
            .split(|c: char| !(c.is_alphanumeric() || "_-./@+*".contains(c)))
            .filter(|t| !t.is_empty())
            .collect();
        words.extend(tokens.iter().map(|t| t.to_string()));
        let above = || parents(file).into_iter().chain([""]);
        for pair in tokens.windows(2) {
            let [before, token] = pair else { continue };
            if *before == "-m" {
                let module = token.replace('.', "/");
                for d in above() {
                    self.at(&format!("{d}/{module}.py"), false, &mut named);
                    self.at(&format!("{d}/{module}"), false, &mut named);
                }
            }
            if !WORK_IN.contains(before) || !self.spend(dirs.len()) {
                continue;
            }
            let from: Vec<String> = above()
                .map(String::from)
                .chain(dirs.iter().cloned())
                .collect();
            for t in tails(token) {
                for d in &from {
                    let (_, Some(end)) = self.resolve(&format!("{d}/{t}")) else {
                        continue;
                    };
                    if !end.is_empty() && self.under(&end).next().is_some() {
                        dirs.insert(end);
                    }
                }
            }
        }
        let unique: HashSet<&str> = tokens.iter().copied().collect();
        for d in &dirs {
            for token in unique.iter().take_while(|_| self.spend(1)) {
                self.at(&format!("{d}/{token}"), true, &mut named);
            }
        }
        let has = |w: &str| unique.contains(w);
        let near: Vec<String> = above().map(String::from).chain(dirs.clone()).collect();
        for (tools, files) in RUNNERS {
            if tools.iter().any(|t| has(t)) {
                for (d, f) in near.iter().flat_map(|d| files.iter().map(move |f| (d, f))) {
                    self.at(&format!("{d}/{f}"), false, &mut named);
                }
            }
        }
        if has("run") && (has("cargo") || has("uv")) {
            for d in &near {
                for f in ["Cargo.toml", "build.rs", "pyproject.toml", "uv.lock"] {
                    self.at(&format!("{d}/{f}"), false, &mut named);
                }
                let src = format!("{d}/src").trim_start_matches('/').to_string();
                if has("cargo") && self.under(&src).next().is_some() {
                    dirs.insert(src);
                }
            }
        }
        (dirs, named)
    }

    fn python_imports(&self, file: &str, text: &str, out: &mut HashSet<String>) {
        let here = file.rsplit_once('/').map_or("", |(d, _)| d);
        for line in text.lines().map(str::trim_start) {
            let (from, names) = match line.split_once(' ') {
                Some(("import", names)) => ("", names),
                Some(("from", rest)) => rest.split_once(" import ").unwrap_or((rest, "")),
                _ => continue,
            };
            let up = from.chars().take_while(|c| *c == '.').count();
            let base = from[up..].trim().replace('.', "/");
            let mut paths = vec![base.clone()];
            for n in names.split([',', '(', ')', ';', '#']) {
                let n = n.split_whitespace().next().unwrap_or_default();
                paths.push(format!("{base}/{}", n.replace('.', "/")));
            }
            let above = "../".repeat(up.saturating_sub(1));
            for p in paths {
                let p = p.trim_matches('/');
                if p.is_empty() {
                    continue;
                }
                for d in [format!("{here}/{above}"), String::new()] {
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
        let word = |c: char| c.is_alphanumeric() || "_-./@+*".contains(c);
        let slashes = text.replace("\\\\", "/").replace('\\', "/");
        let texts = [text, &slashes];
        let texts = &texts[..if text.contains('\\') { 2 } else { 1 }];
        let mut tokens = HashSet::new();
        let code = ext == "py" || ext == "rb" || SCRIPTS.contains(&ext);
        let words: Vec<&str> = texts
            .iter()
            .flat_map(|t| t.split(|c| !word(c)))
            .filter(|t| !t.is_empty())
            .collect();
        let run = run_folders(&words);
        for token in words {
            let folder = code || run.contains(token);
            let token = token.trim_end_matches('.');
            let token = match token.strip_prefix('@') {
                Some(t) => t,
                None if prose => continue,
                None => token,
            };
            if token.contains(['/', '.']) {
                tokens.insert((token, folder));
            }
        }
        let mut out = HashSet::new();
        for (token, folder) in tokens {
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
            for t in tails(token) {
                for d in dirs.iter().copied().chain([""]) {
                    let path = format!("{d}/{t}");
                    if folder || !self.is_folder(&path) {
                        self.at(&path, script, &mut out);
                    }
                }
            }
        }
        if ext == "py" {
            self.python_imports(file, text, &mut out);
        }
        out
    }

    fn is_folder(&self, path: &str) -> bool {
        matches!(self.resolve(path), (_, Some(end)) if !self.exists(&end) && self.under(&end).next().is_some())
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
        let entry = |p: &&String| {
            let name = &p[end.len() + 1..];
            let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
            name == "package.json" || (ENTRIES.contains(&stem) && !name.contains('/'))
        };
        out.extend(self.under(&end).filter(entry).cloned());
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
            } else if self.dirs.insert(end.clone()) {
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
    let tree = Tree::read(wt, &head)?;
    let mut reached = Reached::default();
    let all = tree.files.keys().chain(tree.links.keys());
    let all = all.chain(&tree.modules).filter(|p| is_config(p));
    let mut now: Vec<String> = all.flat_map(|p| reached.add(&tree, p)).collect();
    let mut words = HashSet::new();
    for _ in 0..MAX_HOPS {
        let shas: Vec<String> = now
            .iter()
            .filter_map(|p| tree.files.get(p))
            .cloned()
            .collect();
        let texts = blobs(&tree, wt, &shas)?;
        let mut next = vec![];
        for f in &now {
            let text = tree.files.get(f).and_then(|sha| texts.get(sha));
            let text = followed(f, text.map_or("", String::as_str), &words);
            let prose = ["md", "mdc", "txt"].contains(&ext(f).as_str());
            let (dirs, started) = if prose {
                Default::default()
            } else {
                tree.started_in(f, &text, &mut words)
            };
            reached.started.extend(dirs);
            for named in tree.named_in(f, &text).into_iter().chain(started) {
                next.extend(reached.add(&tree, &named));
            }
        }
        now = next;
    }
    // Files that take too long to read may start anything.
    let read = tree.spend(0);
    let from = match base {
        Some(b) => format!("refs/remotes/origin/{b}"),
        None => "refs/remotes/origin/HEAD".into(),
    };
    let range = format!("{from}...{head}");
    let mut files: Vec<String> =
        match names(wt, &["diff", "--name-only", "--no-renames", "-z", &range]) {
            Ok(changed) => changed
                .into_iter()
                .filter(|p| !read || is_config(p) || reached.holds(&tree, p))
                .collect(),
            Err(_) => reached.seen.into_iter().collect(),
        };
    files.sort();
    files.dedup();
    Ok(AgentConfig { head, files })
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
        assert!(dirs.contains("src") && dirs.contains("src/x"), "{dirs:?}");
        assert!(named.contains("src/x/y.js"), "{named:?}");
    }

    #[test]
    fn only_the_script_that_runs_is_followed_in_a_manifest() {
        let json = r#"{"main":"m.js","scripts":{"hook":"npm run other","other":"node o.js","dev":"node d.js"}}"#;
        let words = |w: &str| HashSet::from([w.to_string()]);
        let text = followed("package.json", json, &words("hook"));
        assert!(text.contains("m.js") && text.contains("o.js") && !text.contains("d.js"));
        let make = "all: a\n\tx src/\na: b\n\trun a.sh\nb:\n\trun b.sh\n";
        let text = followed("Makefile", make, &words("a"));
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
        let many = |n: usize| (0..n).map(|i| format!("p{i}/q{i}.js ")).collect::<String>();
        let (one, ten) = (work("x.json", &many(100)), work("x.json", &many(1_000)));
        assert!(ten < one * 15, "{one} {ten}");
    }
}
