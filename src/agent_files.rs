use crate::exec::run_stdin;
use crate::github::{git, Res};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(120);
const MAX_LINKS: usize = 40;
const MAX_TEXT: u64 = 1 << 20;
const MAX_BATCH: u64 = 16 << 20;
const MAX_BASES: usize = 64;
const MAX_TOKENS: usize = 4096;
const MAX_HOPS: usize = 5;
const SCRIPTS: [&str; 8] = ["ts", "js", "mts", "mjs", "cts", "cjs", "tsx", "jsx"];
const PROSE: [&str; 3] = ["md", "mdc", "txt"];
const DATA: [&str; 9] = [
    "json", "jsonc", "toml", "yaml", "yml", "png", "svg", "lock", "env",
];
type Runner = (&'static [&'static str], &'static [&'static str]);
const RUNNERS: &[Runner] = &[
    (
        &["npm", "pnpm", "yarn", "bun", "npx", "bunx"],
        &["package.json"],
    ),
    (&["make"], &["Makefile", "makefile", "GNUmakefile"]),
    (&["just"], &["justfile", "Justfile", ".justfile"]),
    (&["task"], &["Taskfile.yml", "Taskfile.yaml"]),
    (
        &["uv", "uvx", "poetry"],
        &["pyproject.toml", "uv.lock", "poetry.lock"],
    ),
    (&["deno"], &["deno.json", "deno.jsonc"]),
    (
        &["cargo"],
        &["Cargo.toml", "build.rs", "src/main.rs", "src/lib.rs"],
    ),
];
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
}

fn blobs(wt: &str, shas: &[String]) -> Res<HashMap<String, String>> {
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
        if size > MAX_TEXT {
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

fn glob(pattern: &[u8], path: &[u8]) -> bool {
    match pattern {
        [] => path.is_empty(),
        [b'*', b'*', b'/', rest @ ..] => {
            glob(rest, path)
                || (0..path.len()).any(|i| path[i] == b'/' && glob(rest, &path[i + 1..]))
        }
        [b'*', rest @ ..] => {
            let end = path.iter().position(|b| *b == b'/').unwrap_or(path.len());
            (0..=end).any(|i| glob(rest, &path[i..]))
        }
        [c, rest @ ..] => path.first() == Some(c) && glob(rest, &path[1..]),
    }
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
        let targets = blobs(wt, &shas)?;
        for (path, sha) in links {
            let to = targets.get(&sha).cloned().unwrap_or_default();
            t.links.insert(path, to);
        }
        Ok(t)
    }

    fn under<'a>(&'a self, dir: &str) -> impl Iterator<Item = &'a String> {
        let dir = format!("{dir}/");
        self.files
            .range(dir.clone()..)
            .map(|(p, _)| p)
            .take_while(move |p| p.starts_with(&dir))
    }

    fn resolve(&self, path: &str) -> (Vec<String>, Option<String>) {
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

    // What a config can start: the folders it names, the programs in them and their folders.
    fn started_in(&self, file: &str, text: &str) -> (HashSet<String>, HashSet<String>) {
        let (mut dirs, mut named) = (HashSet::new(), HashSet::new());
        if PROSE.contains(&ext(file).as_str()) || file.ends_with("package.json") {
            return (dirs, named);
        }
        let above = || parents(file).into_iter().chain([""]);
        let word = |c: char| c.is_alphanumeric() || "_-./@+*".contains(c);
        let slashes = text.replace("\\\\", "/").replace('\\', "/");
        let text = without_rules(&slashes);
        let tokens: HashSet<&str> = text
            .split(|c| !word(c))
            .filter(|t| !t.is_empty() && !t.starts_with("//") && !t.contains('*'))
            .collect();
        let mut bases = HashSet::new();
        for token in &tokens {
            let mut tail = Some(*token);
            while let Some(t) = tail {
                for d in above() {
                    let (_, Some(end)) = self.resolve(&format!("{d}/{t}")) else {
                        continue;
                    };
                    if self.exists(&end) {
                        named.insert(end);
                    } else if !end.is_empty() && self.under(&end).next().is_some() {
                        if token.contains('/') {
                            dirs.insert(end.clone());
                        }
                        bases.insert(end);
                    }
                }
                tail = t.split_once('/').map(|(_, rest)| rest);
            }
        }
        for d in bases.iter().take(MAX_BASES) {
            for token in tokens.iter().take(MAX_TOKENS) {
                self.at(&format!("{d}/{token}"), true, &mut named);
            }
        }
        for p in &named {
            let (_, Some(end)) = self.resolve(p) else {
                continue;
            };
            let kind = ext(&end);
            let kind = kind.as_str();
            if PROSE.contains(&kind) || DATA.contains(&kind) || SCRIPTS.contains(&kind) {
                continue;
            }
            dirs.extend(end.rsplit_once('/').map(|(d, _)| d.to_string()));
        }
        for (tools, files) in RUNNERS {
            if tools.iter().any(|t| tokens.contains(t)) {
                for (d, f) in above().flat_map(|d| files.iter().map(move |f| (d, f))) {
                    self.at(&format!("{d}/{f}"), false, &mut named);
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
        for token in texts.iter().flat_map(|t| t.split(|c| !word(c))) {
            let token = token.trim_end_matches('.');
            let token = match token.strip_prefix('@') {
                Some(t) => t,
                None if prose => continue,
                None => token,
            };
            if token.contains(['/', '.']) {
                tokens.insert(token);
            }
        }
        let mut out = HashSet::new();
        for token in tokens {
            if token.contains('*') {
                let text = [".md", ".mdc", ".txt"].iter().any(|e| token.ends_with(e));
                if lists && text {
                    let token = token.trim_start_matches("./");
                    let there = dirs.iter().map(|d| format!("{d}/{token}"));
                    for p in there.chain([token.to_string()]) {
                        let hits = self.files.keys().chain(self.links.keys());
                        out.extend(hits.filter(|f| glob(p.as_bytes(), f.as_bytes())).cloned());
                    }
                }
                continue;
            }
            let mut tail = Some(token);
            while let Some(t) = tail {
                for d in dirs.iter().copied().chain([""]) {
                    self.at(&format!("{d}/{t}"), script, &mut out);
                }
                tail = t.split_once('/').map(|(_, rest)| rest);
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
    for _ in 0..MAX_HOPS {
        let shas: Vec<String> = now
            .iter()
            .filter_map(|p| tree.files.get(p))
            .cloned()
            .collect();
        let texts = blobs(wt, &shas)?;
        let mut next = vec![];
        for f in &now {
            let text = tree.files.get(f).and_then(|sha| texts.get(sha));
            let text = text.map_or("", String::as_str);
            let (dirs, started) = tree.started_in(f, text);
            reached.started.extend(dirs);
            for named in tree.named_in(f, text).into_iter().chain(started) {
                next.extend(reached.add(&tree, &named));
            }
        }
        now = next;
    }
    let from = match base {
        Some(b) => format!("refs/remotes/origin/{b}"),
        None => "refs/remotes/origin/HEAD".into(),
    };
    let range = format!("{from}...{head}");
    let mut files: Vec<String> =
        match names(wt, &["diff", "--name-only", "--no-renames", "-z", &range]) {
            Ok(changed) => changed
                .into_iter()
                .filter(|p| is_config(p) || reached.holds(&tree, p))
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
        let g = |p: &str, f: &str| glob(p.as_bytes(), f.as_bytes());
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
            named(".mcp.json", "\"./tools/server\""),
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
    fn a_permission_rule_starts_nothing() {
        let t = tree(&["lib/a.py", "lib/b.py", "package.json", "docs/x.md"], &[]);
        let allow = r#"{"allow":["Bash(npm run test:*)","Bash(python3 lib/a.py)","Read(./lib/b.py)","Edit(docs/**)"]}"#;
        let (dirs, named) = t.started_in(".claude/settings.json", allow);
        assert!(dirs.is_empty() && named.is_empty(), "{dirs:?} {named:?}");
        let (dirs, _) = t.started_in(".claude/settings.json", r#"{"command":"python3 lib/a.py"}"#);
        assert_eq!(dirs, HashSet::from(["lib".to_string()]));
    }
}
