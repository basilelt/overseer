use serde_json::Value;

// Tools whose projects are not followed: what they start counts as not checked.
const UNREAD_TOOLS: [&str; 26] = [
    "dotnet", "gradle", "gradlew", "mvn", "mvnw", "java", "kotlin", "scala", "sbt", "swift", "mix",
    "bazel", "dart", "zig", "cabal", "stack", "nx", "turbo", "nix", "bundle", "hatch", "cmake",
    "meson", "ninja", "rake", "poe",
];
const TESTS: [&str; 13] = [
    "pytest", "jest", "vitest", "mocha", "tox", "nox", "rspec", "phpunit", "karma", "ctest",
    "cypress", "unittest", "rails",
];
const CARGO: [&str; 11] = [
    "build", "b", "check", "c", "test", "t", "clippy", "bench", "doc", "install", "nextest",
];
const GO: [&str; 2] = ["test", "generate"];
// These are followed elsewhere; only the listed words run the tests or build.
const FOLLOWED: [(&[&str], &[&str]); 6] = [
    (&["bun", "deno", "playwright"], &["test"]),
    (&["node", "tsx"], &["--test"]),
    (
        &["next", "nuxt", "astro", "gatsby"],
        &["build", "dev", "start"],
    ),
    (&["docker", "podman", "buildx"], &["build", "bake"]),
    (&["manage.py"], &["test", "runserver"]),
    (&["npx", "npm"], &["next build"]),
];
// All that a listed tool may do without a question. `cargo run` and `go run` are followed.
const HARMLESS: [(&str, &[&str]); 7] = [
    ("dotnet", &["format", "csharpier"]),
    ("swift", &["format"]),
    ("dart", &["format"]),
    ("zig", &["fmt"]),
    ("java", &["-jar"]),
    ("cargo", &["fmt", "run", "r", "tree", "metadata"]),
    ("go", &["fmt", "vet", "run", "version"]),
];
const VERSION: [&str; 2] = ["--version", "-version"];
const OPTIONS: [&str; 24] = [
    "--",
    "--all",
    "--check",
    "--quiet",
    "-q",
    "-v",
    "--verbose",
    "-w",
    "--write",
    "-i",
    "-r",
    "--recursive",
    "--in-place",
    "--include",
    "--exclude",
    "--no-restore",
    "--verify-no-changes",
    "--severity",
    "--verbosity",
    "--edition",
    "--manifest-path",
    "-p",
    "--package",
    "--bin",
];
// Plain words too: in code they count only where they are clearly a command.
const WORDS: [&str; 9] = [
    "swift", "mix", "dart", "stack", "bundle", "java", "nix", "ninja", "go",
];
const STARTS: [&str; 17] = [
    "ProcessBuilder",
    "execa",
    "execFile",
    "execFileSync",
    "Command",
    "popen",
    "Exec",
    "exec",
    "execSync",
    "spawn",
    "spawnSync",
    "system",
    "run",
    "Popen",
    "call",
    "check_output",
    "check_call",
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
const FILTERS: [&str; 7] = ["head", "tail", "grep", "cat", "wc", "sort", "jq"];
const ABOUT: [&str; 13] = [
    "name", "id", "type", "language", "version", "model", "matcher", "image", "key", "types",
    "plugins", "extends", "keywords",
];
const PROSE: [&str; 5] = ["description", "title", "prompt", "statusMessage", "$schema"];
const RULES: [&str; 2] = ["permission", "permissions"];

#[derive(Default, Debug, PartialEq)]
pub struct Started {
    pub unread: bool,
    pub project: bool,
}

pub enum Kind {
    Shell,
    Data,
    Code,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || "_-./@+*".contains(c)
}

fn is_verb(target: &str) -> bool {
    let known = |p: &str| {
        let first = p.split('-').next().unwrap_or(p);
        VERBS.contains(&p) || ["test", "lint", "check", "type"].contains(&first)
    };
    target.split(':').any(known)
}

fn tool(word: &str) -> String {
    let name = word.trim_matches(['@', '-', '+', '*', '.']);
    let name = name.rsplit('/').next().unwrap_or(name);
    let end = |n: &'static str| name.strip_suffix(n);
    let name = end(".bat").or(end(".cmd")).or(end(".exe")).unwrap_or(name);
    // `$(CARGO) test` in a Makefile.
    match name.chars().any(char::is_lowercase) {
        true => name.into(),
        false => name.to_ascii_lowercase(),
    }
}

fn is_listed(t: &str) -> bool {
    UNREAD_TOOLS.contains(&t) || TESTS.contains(&t) || ["cargo", "go"].contains(&t)
}

fn harmless(tool: &str, word: &str) -> bool {
    let known = HARMLESS.iter().filter(|(t, _)| *t == tool);
    VERSION.contains(&word) || known.flat_map(|(_, w)| w.iter()).any(|w| *w == word)
}

fn words(text: &str) -> Vec<&str> {
    let split = text.split(|c: char| !is_word(c) && c != ':');
    split.filter(|t| !t.is_empty() && *t != ":").collect()
}

// Which of the two reasons to give, for a tool that was not found harmless.
fn is_project(tool: &str, rest: &[&str]) -> bool {
    let near = &rest[..rest.len().min(64)];
    let has = |verbs: &[&str]| near.iter().any(|t| verbs.contains(t));
    match tool {
        "cargo" => has(&CARGO),
        "go" => has(&GO),
        _ if TESTS.contains(&tool) => true,
        _ => {
            let runs = |t: &&str| RUNS.contains(t) || t.ends_with(":run");
            match near.iter().position(runs) {
                Some(r) => near.get(r + 1).is_some_and(|t| is_verb(t)),
                None => near.iter().any(|t| is_verb(t)),
            }
        }
    }
}

fn follows(tool: &str, rest: &[&str]) -> bool {
    let known = FOLLOWED.iter().filter(|(tools, _)| tools.contains(&tool));
    let mut verbs = known.flat_map(|(_, v)| v.iter());
    verbs.any(|v| rest.iter().any(|t| t == v))
}

impl Started {
    fn count(&mut self, tool: &str, rest: &[&str]) {
        match is_project(tool, rest) {
            true => self.project = true,
            false => self.unread = true,
        }
    }

    pub fn read(text: &str, kind: Kind) -> Started {
        let mut out = Started::default();
        match kind {
            Kind::Code => {
                let text = text.replace("\\\\", "/").replace("\\n", "; ");
                out.code(&text)
            }
            Kind::Shell => out.lines(text, false),
            Kind::Data => out.lines(text, true),
        }
        out
    }

    // A listed tool counts unless its whole line is made of forms that are known to be harmless.
    fn lines(&mut self, text: &str, data: bool) {
        for line in logical_lines(text, data) {
            let line = line.trim();
            let said = says(line.trim_start_matches(['@', '-']));
            let plain = !line.contains(['$', '`', '|', '&', ';', '<', '>']);
            if line.starts_with('#') || (said && plain) {
                continue;
            }
            let all = words(line);
            let (mut listed, mut met) = (vec![], vec![]);
            for (i, w) in all.iter().enumerate() {
                for t in w.split(':').map(tool) {
                    let known = FOLLOWED
                        .iter()
                        .any(|(tools, _)| tools.contains(&t.as_str()));
                    if known && !met.contains(&t) {
                        self.project |= follows(&t, &all[i + 1..]);
                        met.push(t);
                    } else if is_listed(&t) {
                        listed.push((t, i));
                    }
                }
            }
            if listed.is_empty() || (data && is_about(line)) || line_is_harmless(line, data) {
                continue;
            }
            for (t, i) in listed {
                self.count(&t, &all[i + 1..]);
            }
        }
    }

    fn code(&mut self, text: &str) {
        let quote = |c: char| "\"'`".contains(c);
        let at = |t: &str| t.as_ptr() as usize - text.as_ptr() as usize;
        let split = text.split(|c: char| !is_word(c));
        let mut near = split.filter(|t| !t.is_empty() && *t != "args");
        let marks = ["\"\"\"", "'''", "`"];
        let (mut seen, mut open) = (0, [false; 3]);
        while let Some(first) = near.next() {
            let t = tool(first);
            let listed = is_listed(&t);
            if !listed
                && !FOLLOWED
                    .iter()
                    .any(|(tools, _)| tools.contains(&t.as_str()))
            {
                continue;
            }
            let (before, after) = (&text[..at(first)], &text[at(first) + first.len()..]);
            let line = &before[before.floor_char_boundary(before.len().saturating_sub(300))..];
            let line = line.rsplit('\n').next().unwrap_or(line);
            let quoted = line.contains(quote);
            for (mark, open) in marks.iter().zip(&mut open) {
                *open ^= before[seen..].matches(mark).count() % 2 == 1;
            }
            seen = before.len();
            let rest: Vec<&str> = near.clone().take(8).collect();
            // No language has `cargo test` outside of a string or a comment.
            let next = after.strip_prefix(' ').and_then(|_| rest.first());
            let said = next.is_some_and(|n| {
                n.starts_with('-') || is_verb(n) || RUNS.contains(n) || harmless(&t, n)
            });
            let comment = ["//", "#", "*", "/*"]
                .iter()
                .any(|c| line.trim_start().starts_with(c))
                || line.contains(" // ")
                || line.contains(" # ");
            let bare = said && !comment && !WORDS.contains(&t.as_str());
            let blank = line.trim().is_empty() && after.starts_with(' ');
            if !quoted && !open.contains(&true) && !blank && !bare {
                continue;
            }
            if !listed {
                self.project |= follows(&t, &rest);
                continue;
            }
            let quote_at = before.strip_suffix(quote).map(str::trim_end);
            let imports = ["require(", "import(", "from", "import"];
            let before = &before[before.floor_char_boundary(before.len().saturating_sub(300))..];
            let list = before.rfind('[').filter(|i| !before[*i..].contains(']'));
            let key = list.map(|i| before[..i].trim_end_matches([':', '=', '"', '\'', ' ']));
            let key = key.and_then(|k| k.rsplit(|c| !is_word(c)).next());
            let about = after.starts_with(quote) && key.is_some_and(|k| ABOUT.contains(&k));
            // `println!("cargo:rerun-if-changed=x")` in a build script.
            let told = t == "cargo" && after.starts_with(':');
            if about || told || quote_at.is_some_and(|b| imports.iter().any(|i| b.ends_with(i))) {
                continue;
            }
            let plain = WORDS.contains(&t.as_str());
            if plain && !is_command(&t, before, quote_at, after, &rest) {
                continue;
            }
            if !literal_is_harmless(&t, first, before, after) {
                self.count(&t, &rest);
            }
        }
    }
}

// `spawn('java'`, `['java', '-cp'` or `'java Main'`, and not `t('stack')` or `['go', 'java']`.
fn is_command(
    tool_name: &str,
    before: &str,
    open: Option<&str>,
    after: &str,
    rest: &[&str],
) -> bool {
    let next = rest.first().copied().unwrap_or_default();
    let option = next.starts_with('-') || is_verb(next) || RUNS.contains(&next);
    let option = option || harmless(tool_name, next) || GO.contains(&next);
    let named = after.starts_with(' ') && next.starts_with(char::is_uppercase);
    let more = after
        .get(1..)
        .is_some_and(|a| a.trim_start().starts_with(','));
    let option = option && (more || after.starts_with([' ', '\n']));
    let call = |b: &str| {
        let list = b.strip_suffix('[');
        let inside = list.unwrap_or(b).trim_end();
        let starts = inside.strip_suffix('(').is_some_and(|b| {
            let name = b.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next();
            STARTS.contains(&name.unwrap_or_default()) || b.ends_with("Command::new")
        });
        starts || (list.is_some() && more && !is_listed(&tool(next)))
    };
    // `'cd x && ninja'`
    let joined = ["&&", "||", ";", "|"]
        .iter()
        .any(|j| before.trim_end().ends_with(j));
    option || named || (joined && before.ends_with(' ')) || open.is_some_and(call)
}

// `'cargo fmt --all'`, or `'cargo', ['fmt'`.
fn literal_is_harmless(tool: &str, first: &str, before: &str, after: &str) -> bool {
    let after = &after[..after.floor_char_boundary(2_000)];
    let Some(quote) = before.chars().last().filter(|c| "\"'`".contains(*c)) else {
        return false;
    };
    if first != tool {
        return false;
    }
    let Some(next) = after.strip_prefix(quote) else {
        let Some((inner, end)) = after.split_once(quote) else {
            return false;
        };
        let end = end.trim_start();
        let ends = end.is_empty() || end.starts_with([',', ')', ']', ';', '}']);
        return ends
            && !inner.contains(['\n', '$', '{'])
            && line_is_harmless(&format!("{tool}{inner}"), false);
    };
    let next = next.trim_start_matches([' ', '\n', '\t', ',', '[']);
    let word = next.strip_prefix(quote).and_then(|n| n.split_once(quote));
    let Some((word, rest)) = word.filter(|(w, _)| harmless(tool, w)) else {
        return false;
    };
    if !rest.trim_start().is_empty() && !rest.trim_start().starts_with([',', ']', ')']) {
        return false;
    }
    let Some((args, _)) = rest.split_once([']', ')']) else {
        return false;
    };
    let args: Vec<&str> = args.split([',', ' ', '\n', '\t']).collect();
    let args = args
        .iter()
        .map(|a| a.trim_matches(quote))
        .filter(|a| !a.is_empty());
    let args: Vec<&str> = args.collect();
    let spread = args
        .iter()
        .any(|a| a.starts_with("...") || a.starts_with('*'));
    !spread && options_are_known(word, &args)
}

fn options_are_known(word: &str, args: &[&str]) -> bool {
    let own = |a: &&&str| !(["run", "r", "-jar"].contains(&word) && !a.starts_with('-'));
    args.iter().take_while(own).all(|a| {
        let name = a.split('=').next().unwrap_or(a);
        !a.starts_with('-') || OPTIONS.contains(&name)
    })
}

// Lines as a shell joins them: after a single `\`, and never out of a comment.
fn logical_lines(text: &str, data: bool) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut open = false;
    for line in text.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let slashes = line.len() - line.trim_end_matches('\\').len();
        let folded = |l: &str| data && l.starts_with('-') && !l.starts_with("- ") && l != "---";
        open |= !out.is_empty() && folded(line.trim_start());
        let comment = !open && line.trim_start().starts_with('#');
        let more = slashes % 2 == 1 && !comment;
        let kept = if more { &line[..line.len() - 1] } else { line };
        match out.last_mut().filter(|_| open) {
            Some(last) => {
                last.push(' ');
                last.push_str(kept);
            }
            None => out.push(kept.into()),
        }
        open = more;
    }
    out
}

fn key_of(line: &str) -> Option<(&str, &str)> {
    let line = line.strip_prefix("- ").unwrap_or(line).trim_start();
    let end = line.find(|c: char| !(c.is_alphanumeric() || "_-.".contains(c)))?;
    let (key, rest) = line.split_at(end);
    let value = rest.strip_prefix(": ").or(rest.strip_prefix(" = "))?;
    (!key.is_empty()).then_some((key, value.trim()))
}

fn is_about(line: &str) -> bool {
    key_of(line).is_some_and(|(k, v)| {
        PROSE.contains(&k) || (ABOUT.contains(&k) && !v.contains(char::is_whitespace))
    })
}

// `$NAME`, `${NAME:-x}` and `{{name}}` are read as a word.
fn without_variables(text: &str) -> String {
    let name = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['$', '{']) {
        let (before, after) = rest.split_at(at);
        out.push_str(before);
        let close = |open: &str, close: &str| {
            let inner = after[..after.floor_char_boundary(200)].strip_prefix(open)?;
            let inner = &inner[..inner.find(close)?];
            let plain = !inner.contains(['$', '`', '{', '}', '(', ';', '|', '&']);
            plain.then_some(open.len() + inner.len() + close.len())
        };
        let short = || {
            let inner = after.strip_prefix('$')?;
            let end = inner.find(|c| !name(c)).unwrap_or(inner.len());
            (end > 0).then_some(1 + end)
        };
        match close("${", "}")
            .or_else(|| close("{{", "}}"))
            .or_else(short)
        {
            Some(end) => {
                out.push_str("VAR");
                rest = &after[end..];
            }
            None => {
                out.push_str(&after[..1]);
                rest = &after[1..];
            }
        }
    }
    out + rest
}

fn mentions(text: &str) -> usize {
    let words = words(text);
    let parts = words.iter().flat_map(|w| w.split(':'));
    parts.filter(|w| is_listed(&tool(w))).count()
}

fn line_is_harmless(line: &str, data: bool) -> bool {
    let mut line = line.trim();
    if let Some((_, value)) = key_of(line).filter(|_| data) {
        line = value;
    }
    let whole = ['"', '\''].iter().find_map(|q| {
        let inner = line.strip_prefix(*q)?.strip_suffix(*q)?;
        (data && !inner.contains(*q)).then_some(inner)
    });
    let line = whole.unwrap_or(line).trim_start_matches(['@', '-', '+']);
    // `*.rs|*.toml) cargo fmt ;;`
    let arm = line.split_once(") ").filter(|(p, _)| {
        !p.is_empty()
            && p.chars()
                .all(|c| c.is_alphanumeric() || "*.|_-?".contains(c))
    });
    let line = arm.map_or(line, |(_, l)| l);
    let mut plain = without_variables(line);
    if mentions(&plain) != mentions(line) {
        return false;
    }
    for to in [
        "2>&1",
        ">&2",
        "&>/dev/null",
        "2>/dev/null",
        ">/dev/null",
        "2> /dev/null",
        "> /dev/null",
    ] {
        plain = plain.replace(to, " ");
    }
    let plain = plain
        .replace("&&", ";")
        .replace("||", ";")
        .replace('&', ";");
    plain.split(';').all(|list| {
        let parts: Vec<&str> = list.split('|').collect();
        let into = parts[1..].iter().all(|p| {
            let first = p.split_whitespace().next().unwrap_or_default();
            FILTERS.contains(&first) && !p.contains(['<', '>', '`', '$'])
        });
        parts
            .iter()
            .all(|p| mentions(p) == 0 || (into && command_is_harmless(p)))
    })
}

// `echo "Run cargo test"` or `echo "next: ..."`. Any other text may be a command for the caller.
fn says(command: &str) -> bool {
    let text = command.strip_prefix("echo ").unwrap_or_default();
    let mut words = text.split(|c: char| c.is_whitespace() || "\"'".contains(c));
    words.find(|w| !w.is_empty()).is_some_and(|w| {
        let title = w.starts_with(char::is_uppercase) && w.contains(char::is_lowercase);
        w.chars().all(|c| c.is_alphabetic() || c == ':') && (title || w.ends_with(':'))
    })
}

fn command_is_harmless(command: &str) -> bool {
    let known = ["if", "then", "else", "do", "!"];
    let mut rest = command.trim();
    while let Some((_, after)) = rest.split_once(' ').filter(|(w, _)| known.contains(w)) {
        rest = after.trim_start();
    }
    if rest.contains(['`', '<', '>', '\\']) || rest.contains("$(") {
        return false;
    }
    let said = says(rest);
    let asks = ["command -v ", "which ", "type "];
    if said || asks.iter().any(|a| rest.starts_with(a)) {
        return true;
    }
    let Some(args) = simple(rest) else {
        return false;
    };
    let [name, word, args @ ..] = args.as_slice() else {
        return false;
    };
    let bare = name.chars().all(|c| c.is_ascii_lowercase());
    let version = VERSION.contains(word) && !args.is_empty();
    bare && !version
        && mentions(command) == 1
        && harmless(name, word)
        && options_are_known(word, args)
}

// The words of a command without substitution or open quotes.
fn simple(command: &str) -> Option<Vec<&str>> {
    let safe = |c: char| c.is_alphanumeric() || "_-./:=@,+*%~^".contains(c);
    let mut out = vec![];
    let mut rest = command.trim();
    while let Some(first) = rest.chars().next() {
        let (word, after) = if first == '"' || first == '\'' {
            let (word, after) = rest[1..].split_once(first)?;
            let plain = word.chars().all(|c| safe(c) || c == ' ');
            (word, plain.then_some(after)?)
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let (word, after) = rest.split_at(end);
            (word, word.chars().all(safe).then_some(after)?)
        };
        if !after.is_empty() && !after.starts_with(char::is_whitespace) {
            return None;
        }
        out.push(word);
        rest = after.trim_start();
    }
    Some(out)
}

// Every line that a JSON file can hold as a command, without permission rules and descriptions.
pub fn json_lines(v: &Value) -> String {
    let mut out = String::new();
    walk("", v, &mut out);
    out
}

fn one_line(v: &Value) -> String {
    let all = v.as_array().into_iter().flatten();
    let all = all.chain(v.is_string().then_some(v));
    let all: Vec<&str> = all.filter_map(|a| a.as_str()).collect();
    all.join(" ")
}

// `Bash(cargo test:*)`
fn is_rule(text: &str) -> bool {
    let name = text.split_once('(').map_or("", |(name, _)| name);
    let known = name.starts_with(char::is_uppercase) || name == "run_shell_command";
    let plain = name.chars().all(|c| c.is_alphabetic() || c == '_');
    known && plain && text.ends_with(')') && !text.contains([';', '{'])
}

fn walk(key: &str, v: &Value, out: &mut String) {
    match v {
        Value::String(s) => {
            let about = ABOUT.contains(&key) && !s.contains(char::is_whitespace);
            if !PROSE.contains(&key) && !about && !is_rule(s) {
                out.push_str(&format!("{s}\n"));
            }
        }
        Value::Array(all) => {
            let about = ABOUT.contains(&key);
            if all.iter().all(Value::is_string) && key != "args" && !about {
                let lines = all.iter().filter(|a| !is_rule(&one_line(a)));
                let lines: Vec<String> = lines.map(one_line).collect();
                out.push_str(&format!("{}\n", lines.join(" ")));
            }
            all.iter().for_each(|v| walk(key, v, out));
        }
        Value::Object(o) => {
            let started = v.get("command").is_some_and(|c| !one_line(c).is_empty());
            if RULES.contains(&key) && !started && !v.to_string().contains("\"command\"") {
                return;
            }
            if started {
                let command = one_line(&v["command"]);
                out.push_str(&format!("{command} {}\n", one_line(&v["args"])));
            }
            for (k, v) in o {
                if !(started && ["command", "args"].contains(&k.as_str())) {
                    walk(k, v, out);
                }
            }
        }
        _ => {}
    }
}

// Whether `docker compose` starts or builds something.
pub fn composes(text: &str, code: bool) -> bool {
    let starts = |words: &[&str]| {
        let mut at = words
            .iter()
            .enumerate()
            .filter(|(_, w)| w.contains("compose"));
        at.any(|(i, _)| {
            let near = &words[i + 1..words.len().min(i + 41)];
            near.iter()
                .any(|t| ["up", "run", "watch", "create", "build"].contains(t))
        })
    };
    match code {
        true => starts(&words(text)),
        false => logical_lines(text, false).iter().any(|l| starts(&words(l))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HARMLESS_FORMS: [&str; 11] = [
        "cargo fmt",
        "cargo fmt --all -- --check",
        "dotnet format",
        "dotnet csharpier .",
        "swift format -i a.swift",
        "dart format .",
        "zig fmt src",
        "java -jar /opt/format.jar -i x",
        "go vet ./...",
        "go fmt ./...",
        "go run ./cmd/x -flag",
    ];

    fn quiet(text: &str, kind: Kind) -> bool {
        Started::read(text, kind) == Started::default()
    }

    #[test]
    fn a_known_form_is_quiet_in_the_shapes_that_are_read() {
        for form in HARMLESS_FORMS {
            for shape in [
                "{}",
                "  @{}",
                "-{}",
                "cd x && {} || true",
                "{} > /dev/null 2>&1",
                "if ! {}; then",
                "{} | tail -n 3",
                "{} \"$FILE\" ${DIR}/a {{x}}",
                "npx prettier . && {}; npx eslint .",
                "# env {} $(",
                "echo \"Run {} first\"",
                "*.rs|*.x) {} ;;",
                "{} \\\n  a",
            ] {
                let text = shape.replacen("{}", form, 1);
                assert!(quiet(&text, Kind::Shell), "{text}");
            }
            for shape in ["run: {}", "- run: \"{}\"", "command = '{}'"] {
                let text = shape.replacen("{}", form, 1);
                assert!(quiet(&text, Kind::Data), "{text}");
            }
            for shape in ["exec('{}')", "run(\"{}\", x)", "const c = `{}`;"] {
                let text = shape.replacen("{}", form, 1);
                assert!(quiet(&text, Kind::Code), "{text}");
            }
        }
        assert!(quiet("echo \"next: start a build\"", Kind::Shell));
        assert!(!quiet("echo x; next build", Kind::Shell));
        assert!(quiet("spawn('cargo', ['fmt', '--all'])", Kind::Code));
        assert!(quiet("println!(\"cargo:rustc-cfg=x\");", Kind::Code));
        assert!(quiet("// Run cargo test first\nx()", Kind::Code));
        assert!(quiet("cargo --version && ctest --version", Kind::Shell));
        assert!(quiet("const a=['swift','java']; run(a)", Kind::Code));
        assert!(quiet("command -v cargo >/dev/null || exit 0", Kind::Shell));
    }

    #[test]
    fn a_known_form_in_an_unknown_shape_asks() {
        for form in HARMLESS_FORMS {
            for shape in [
                "env {}",
                "env -i {}",
                "sudo {}",
                "time {}",
                "timeout 5 {}",
                "nice -n 5 {}",
                "X=1 {}",
                "X=./x.sh {}",
                "exec {}",
                "eval {}",
                "eval \"{}\"",
                "xargs {}",
                "ls | xargs {}",
                "find . -exec {} +",
                "sh -c '{}'",
                "sh -c \"{}\"",
                "bash -lc '{}; x'",
                "bundle exec {}",
                "npx {}",
                "mise exec -- {}",
                "direnv exec . {}",
                "watch {}",
                "ssh host {}",
                "$({})",
                "x $({}) y",
                "`{}`",
                "({})",
                "{ {}; }",
                "x() { {}; }",
                "<({})",
                "{} $(x)",
                "{} `x`",
                "{} ${X:-$(x)}",
                "${X:-{}}",
                "{{ {} }}",
                "$X {}",
                "$X/{}",
                "./{}",
                "tools/{}",
                "{} | sh",
                "{} | tee x.sh",
                "{} > x.sh",
                "{} < x",
                "{} <<EOF",
                "echo {}",
                "echo '{}'",
                "echo {} | sh",
                "echo {} > x.sh",
                "echo $({})",
                "echo `{}`",
                "eval $(echo {})",
                "\"{}",
                "'{}",
                "{} \"",
                "{} 'a",
                "{}\" x",
                "case x in y) {};; esac",
                "for i in 1; do env {}; done",
                "while {}; do x; done",
                "\\{}",
                "run: {}",
                "x: env {}",
                "x = {}",
                "[ \"{}\" ]",
                "alias x='{}'",
                "function x { {}; }",
                "trap '{}' EXIT",
                "coproc {}",
                "@@env {}",
                "%{}",
                "!{}",
                "{},x\"",
            ] {
                let text = shape.replacen("{}", form, 1);
                assert!(!quiet(&text, Kind::Shell), "{text}");
            }
            let (tool, _) = form.split_once(' ').unwrap();
            for shape in [
                "{}",
                "{} -z",
                "{} --unknown fmt",
                "{} --config x fmt",
                "{} +nightly fmt",
                "{} \\\n  other",
                "{} other",
                "{} $X",
                "{} ${X}",
                "{} \"$@\"",
                "{} fm\\t",
                "{}.exe fmt",
                "\"{}\" other",
                "{} \"fmt x\"",
            ] {
                let text = shape.replacen("{}", tool, 1);
                assert!(!quiet(&text, Kind::Shell), "{text}");
            }
            for shape in [
                "exec('env {}')",
                "exec('{}' + x)",
                "exec('{} ' + x)",
                "exec('{} $(x)')",
                "exec(`{} ${x}`)",
                "exec('sh -c \"{}\"')",
                "exec('{}; x | sh ; {}')",
                "exec(\"\"\"\n  env {}\n\"\"\")",
                "exec('{}'.replace(a, b))",
                "exec('{}",
            ] {
                let text = shape.replacen("{}", form, 1);
                assert!(!quiet(&text, Kind::Code), "{text}");
            }
            for shape in [
                "run: env {}",
                "run: \"{} $(x)\"",
                "a: b: {}",
                "name: x {}",
                "x {}",
            ] {
                let text = shape.replacen("{}", form, 1);
                assert!(!quiet(&text, Kind::Data), "{text}");
            }
        }
        for text in [
            "Command::new(\"go\").arg(\"test\")",
            "run(\"cd x\\ncargo test\")",
            "run(\"cd x\\nninja\")",
            "spawn('go', ['vet', ...more])",
            "run([\"go\", \"vet\", *more])",
            "valid = [\"cargo\", \"test\"]",
            "let s = r#\"\n  set -e; cargo test\n\"#;",
            "// it`s\nrun(`\n  x; cargo test\n`)",
            "x = 'cd a \\\n b; cargo test'",
            "exec('cd x && ninja')",
            "execFileSync('ninja')",
            "execSync('cd srv && java com.x.Main')",
            "subprocess.check_call([\"ninja\"])",
            "exec.Command(\"java\", \"com.x.Main\")",
            "run([\"go\", \"vet\" if q else \"test\"])",
        ] {
            assert!(!quiet(text, Kind::Code), "{text}");
        }
        let folded = "run: >\n  go vet\n  -vettool=./x\n  ./...";
        assert!(!quiet(folded, Kind::Data));
        for text in [
            "ctest -V",
            "mvn -V verify",
            "cargo --version test",
            "# see \\\ncargo test",
            "echo x \\\\\ncargo test",
            "echo \"cargo test\" | cat > x.sh",
            "echo cargo test",
            "x=$([ -f a ] && echo \"npx vitest run\" || echo x)",
            "x=$(if y; then\n  echo \"npx vitest run\"\nfi)",
            "echo \"CI=1 cargo test\"",
            "echo CI cargo test",
            "echo -n \"cargo test\"",
            "printf 'cargo test'",
            "echo \"cd x && cargo test\" | sh",
            "f() {\n  echo cargo test\n}\n$(f)",
            "{\n  echo cargo test\n} | sh",
            "for i in 1; do\n  echo cargo test\ndone > x.sh",
            "go vet -vettool=./x ./...",
            "go run -exec ./x ./cmd",
            "cargo fmt --config x",
            "dotnet format --unknown",
            "java -jar -javaagent:x a.jar",
        ] {
            assert!(!quiet(text, Kind::Shell), "{text}");
        }
    }

    #[test]
    fn unclosed_forms_do_not_scan_the_rest_of_the_file_each_time() {
        let start = std::time::Instant::now();
        for unit in ["${", "{{", "'cargo','fmt' ", "'cargo fmt ", "['cargo'"] {
            let text = format!("cargo fmt {}", unit.repeat(200_000 / unit.len()));
            Started::read(&text, Kind::Shell);
            Started::read(&text, Kind::Code);
        }
        assert!(start.elapsed().as_secs() < 30);
    }

    #[test]
    fn json_is_read_by_value() {
        let quiet = |v: Value| quiet(&json_lines(&v), Kind::Shell);
        use serde_json::json;
        assert!(quiet(
            json!({"permissions": {"allow": ["Bash(cargo test:*)"]}})
        ));
        assert!(quiet(json!({"allow": ["Bash(cargo test:*)", "Read"]})));
        assert!(quiet(json!({"command": "cargo", "args": ["fmt"]})));
        assert!(quiet(
            json!({"type": "java", "description": "Runs cargo test"})
        ));
        for v in [
            json!({"command": "cargo", "args": ["test"]}),
            json!({"args": ["run"], "command": "dotnet"}),
            json!({"x": {"command": ["dotnet", "run"]}}),
            json!({"command": {"path": "dotnet", "args": ["run"]}}),
            json!({"env": ["cargo", "test"]}),
            json!({"bash": "f(){ cargo test; };(f)"}),
            json!({"bash": "cd x\ncargo test"}),
            json!({"run": ["java", "Main"]}),
            json!({"name": "cargo test"}),
            json!({"permissions": {"command": "dotnet", "args": ["run"]}}),
        ] {
            assert!(!quiet(v.clone()), "{v}");
        }
    }

    #[test]
    fn compose_is_found_across_lines_and_variables() {
        assert!(composes("docker compose \\\n -f ${A} \\\n up -d", false));
        assert!(composes("docker compose --dir \"${A:-b}\" up", false));
        assert!(composes("spawn('docker', [\n'compose',\n'up'])", true));
        assert!(!composes("docker compose ps\nwake up", false));
    }
}
