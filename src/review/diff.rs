use crate::git::git_out;
use crate::inside::{Entry, Opened};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const FILE_LINES_CAP: usize = 3000;
pub const TOTAL_CAP: usize = 4 << 20;
const UNTRACKED_CAP: u64 = 2 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct DLine {
    pub kind: &'static str,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub struct Hunk {
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DLine>,
    pub open_end: String,
}

#[derive(Clone, Debug, Default)]
pub struct File {
    pub path: String,
    pub old_path: String,
    pub status: &'static str,
    pub binary: bool,
    pub additions: usize,
    pub deletions: usize,
    pub truncated: bool,
    pub hunks: Vec<Hunk>,
    pub submodule: Option<(Option<String>, Option<String>)>,
    pub sub_base: Option<String>,
    pub modes: (String, String),
    pub digest: String,
    pub(super) id: OnceLock<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub author: String,
    pub at_ms: i64,
}

impl Commit {
    pub fn to_json(&self) -> Value {
        json!({"sha": self.sha, "subject": self.subject, "author": self.author, "at": crate::util::format_rfc3339(self.at_ms)})
    }
}

#[derive(Clone, Debug, Default)]
pub struct Review {
    pub worktree: String,
    pub branch: Option<String>,
    pub base: Option<String>,
    pub merge_base: Option<String>,
    pub head: Option<String>,
    pub base_source: Option<&'static str>,
    pub truncated: bool,
    pub files: Vec<File>,
    pub commits: Vec<Commit>,
    pub recent: Vec<Commit>,
}

pub fn fnv(bytes: &[u8]) -> u64 {
    crate::util::fnv1a(bytes)
}

fn sha256<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn hunks_digest(hunks: &[Hunk]) -> String {
    sha256(hunks.iter().flat_map(|h| {
        std::iter::once(h.header.as_bytes()).chain(
            h.lines
                .iter()
                .flat_map(|l| [l.kind.as_bytes(), l.text.as_bytes()])
                .chain([h.open_end.as_bytes()]),
        )
    }))
}

impl File {
    pub fn hash(&self) -> String {
        self.id.get_or_init(|| self.fresh_hash()).clone()
    }

    fn fresh_hash(&self) -> String {
        let (from, to) = self.submodule.clone().unwrap_or_default();
        let flags = format!(
            "{}{}{:?}{:?}",
            self.binary, self.truncated, self.additions, self.deletions
        );
        sha256([
            self.path.as_bytes(),
            self.old_path.as_bytes(),
            self.status.as_bytes(),
            flags.as_bytes(),
            self.modes.0.as_bytes(),
            self.modes.1.as_bytes(),
            self.digest.as_bytes(),
            hunks_digest(&self.hunks).as_bytes(),
            from.unwrap_or_default().as_bytes(),
            to.unwrap_or_default().as_bytes(),
        ])
    }

    fn cut(&mut self) {
        self.digest = hunks_digest(&self.hunks);
        self.hunks.clear();
        self.truncated = true;
    }

    pub fn to_json(&self, viewed: bool) -> Value {
        let mut v = json!({
            "path": self.path, "oldPath": self.old_path, "status": self.status,
            "binary": self.binary, "additions": self.additions, "deletions": self.deletions,
            "hash": self.hash(), "viewed": viewed, "truncated": self.truncated,
            "hunks": self.hunks.iter().map(|h| json!({
                "header": h.header, "oldStart": h.old_start, "oldLines": h.old_lines,
                "newStart": h.new_start, "newLines": h.new_lines,
                "lines": h.lines.iter().map(|l| {
                    let mut v = json!({"kind": l.kind, "text": l.text});
                    if let Some(o) = l.old { v["old"] = json!(o); }
                    if let Some(n) = l.new { v["new"] = json!(n); }
                    v
                }).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        });
        let (from, to) = &self.modes;
        if from != to && ![from, to].iter().any(|m| m.bytes().all(|b| b == b'0')) {
            v["modes"] = json!({"from": from, "to": to});
        }
        if let Some((from, to)) = &self.submodule {
            v["submodule"] = json!({"from": from, "to": to});
        }
        v
    }
}

impl Review {
    pub fn revision(&self) -> String {
        let s: String = self
            .files
            .iter()
            .map(|f| f.hash())
            .chain(self.head.clone())
            .collect::<Vec<_>>()
            .join(",");
        sha256([s.as_bytes()])
    }

    pub fn file(&self, path: &str) -> Option<&File> {
        self.files.iter().find(|f| f.path == path)
    }
}

fn range(s: &str) -> (u32, u32) {
    let (a, b) = s.split_once(',').unwrap_or((s, "1"));
    (a.parse().unwrap_or(0), b.parse().unwrap_or(1))
}

pub fn parse_header(h: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = h.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let (os, ol) = range(old);
    let (ns, nl) = range(new);
    Some((os, ol, ns, nl))
}

#[derive(Debug, Default)]
pub struct Section<'a> {
    pub names: &'a str,
    pub binary: bool,
    pub hunks: Vec<Hunk>,
}

pub fn parse_patch(patch: &str) -> Vec<Section<'_>> {
    let mut out: Vec<Section> = vec![];
    let (mut old, mut new) = (0u32, 0u32);
    let (mut used_old, mut used_new) = (0u32, 0u32);
    for raw in patch.split('\n') {
        if let Some(names) = raw.strip_prefix("diff --git ") {
            out.push(Section {
                names,
                ..Default::default()
            });
            continue;
        }
        let Some(Section { binary, hunks, .. }) = out.last_mut() else {
            continue;
        };
        if hunks.is_empty() && raw.starts_with("Binary files ") {
            *binary = true;
            continue;
        }
        if raw.starts_with("@@ ") {
            if let Some((os, ol, ns, nl)) = parse_header(raw) {
                hunks.push(Hunk {
                    header: raw.to_string(),
                    old_start: os,
                    old_lines: ol,
                    new_start: ns,
                    new_lines: nl,
                    ..Default::default()
                });
                (old, new) = (os, ns);
                (used_old, used_new) = (0, 0);
                continue;
            }
        }
        let Some(h) = hunks.last_mut() else {
            continue;
        };
        if raw.starts_with('\\') {
            h.open_end.extend(h.lines.last().map(|l| l.kind));
            continue;
        }
        let (kind, text) = match raw.as_bytes().first() {
            Some(b'+') => ("add", &raw[1..]),
            Some(b'-') => ("del", &raw[1..]),
            Some(b' ') => ("ctx", &raw[1..]),
            _ => continue,
        };
        if (kind != "add" && used_old >= h.old_lines) || (kind != "del" && used_new >= h.new_lines)
        {
            continue;
        }
        let line = DLine {
            kind,
            old: (kind != "add").then_some(old),
            new: (kind != "del").then_some(new),
            text: text.to_string(),
        };
        if kind != "add" {
            old += 1;
            used_old += 1;
        }
        if kind != "del" {
            new += 1;
            used_new += 1;
        }
        h.lines.push(line);
    }
    out
}

fn status_of(code: u8) -> &'static str {
    match code {
        b'A' => "added",
        b'D' => "deleted",
        b'R' => "renamed",
        b'C' => "copied",
        _ => "modified",
    }
}

type Sub = Option<(Option<String>, Option<String>)>;

fn sha(s: &str) -> Option<String> {
    Some(s.to_string()).filter(|s| !s.is_empty() && s.bytes().any(|b| b != b'0'))
}

struct Change {
    status: &'static str,
    code: u8,
    old: String,
    new: String,
    checked_out: bool,
    sub: Sub,
    modes: (String, String),
    blobs: (Option<String>, Option<String>),
}

fn raw_changes(z: &str) -> (Vec<Change>, &str) {
    let mut out = vec![];
    let mut rest = z;
    while rest.starts_with(':') {
        let mut next = || {
            let (field, after) = rest.split_once('\0')?;
            rest = after;
            Some(field)
        };
        let (Some(meta), Some(a)) = (next(), next()) else {
            break;
        };
        let f: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let code = f.get(4).and_then(|c| c.bytes().next()).unwrap_or(b'M');
        let b = match code {
            b'R' | b'C' => next().unwrap_or(a),
            _ => a,
        };
        let modes = [f.first(), f.get(1)].map(|m| m.copied().unwrap_or_default());
        let gitlink = modes.contains(&"160000")
            && modes
                .iter()
                .all(|m| *m == "160000" || m.bytes().all(|b| b == b'0'));
        out.push(Change {
            status: status_of(code),
            code,
            old: a.to_string(),
            new: b.to_string(),
            checked_out: modes[1] == "160000",
            modes: (modes[0].to_string(), modes[1].to_string()),
            blobs: (f.get(2).and_then(|s| sha(s)), f.get(3).and_then(|s| sha(s))),
            sub: gitlink.then(|| (f.get(2).and_then(|s| sha(s)), f.get(3).and_then(|s| sha(s)))),
        });
    }
    (out, rest.trim_start_matches('\0'))
}

fn quoted(name: &str) -> String {
    if !name
        .bytes()
        .any(|b| b < 0x20 || matches!(b, b'"' | b'\\' | 0x7f))
    {
        return name.to_string();
    }
    let mut out = String::from("\"");
    for c in name.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c == '\x7f' => {
                out.push_str(&format!("\\{:03o}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn paired(z: &str) -> Result<Vec<(Change, bool, Vec<Hunk>)>, String> {
    let (changes, patch) = raw_changes(z);
    let mut sections = parse_patch(patch).into_iter().peekable();
    let mut out: Vec<(Change, bool, Vec<Hunk>)> = Vec::with_capacity(changes.len());
    let mut it = changes.into_iter().peekable();
    while let Some(c) = it.next() {
        if c.code == b'U' && it.peek().is_some_and(|n| n.new == c.new) {
            continue;
        }
        let names = format!(
            "{} {}",
            quoted(&format!("a/{}", c.old)),
            quoted(&format!("b/{}", c.new))
        );
        let (mut binary, mut hunks) = (false, vec![]);
        for _ in 0..match c.code {
            b'U' => 0,
            b'T' => 2,
            _ => 1,
        } {
            let Some(s) = sections.next_if(|s| s.names == names) else {
                break;
            };
            binary |= s.binary;
            hunks.extend(s.hunks);
        }
        out.push((c, binary, hunks));
    }
    match sections.next() {
        Some(s) => Err(format!("git diff: unexpected patch for {}", s.names)),
        None => Ok(out),
    }
}

fn sub_head(hunks: &[Hunk]) -> Option<String> {
    hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind == "add")
        .find_map(|l| l.text.strip_prefix("Subproject commit "))
        .and_then(|s| sha(s.trim_end_matches("-dirty")))
}

type Stamp = (u64, u64, i128, i128);
type Digests = HashMap<std::path::PathBuf, (Stamp, String)>;
static DIGESTS: Mutex<Option<Digests>> = Mutex::new(None);
const DIGESTS_CAP: usize = 4096;
const DIGEST_BYTES: u64 = 64 << 20;

fn stamp(m: &std::fs::Metadata) -> Stamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let at = |s: i64, n: i64| s as i128 * 1_000_000_000 + n as i128;
        (
            m.ino(),
            m.len(),
            at(m.mtime(), m.mtime_nsec()),
            at(m.ctime(), m.ctime_nsec()),
        )
    }
    #[cfg(not(unix))]
    {
        let at = |t: std::io::Result<std::time::SystemTime>| {
            t.ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as i128)
        };
        (0, m.len(), at(m.modified()), at(m.created()))
    }
}

fn file_digest(wt: &str, path: &str, f: &Opened) -> String {
    let at = stamp(&f.meta);
    if f.meta.len() > DIGEST_BYTES {
        return format!("{at:?}");
    }
    let key = Path::new(wt).join(path);
    let hit = |d: &Option<Digests>| {
        let (seen, v) = d.as_ref()?.get(&key)?;
        (*seen == at).then(|| v.clone())
    };
    if let Some(v) = hit(&DIGESTS.lock().unwrap_or_else(|e| e.into_inner())) {
        return v;
    }
    let Ok(bytes) = f.read(DIGEST_BYTES) else {
        return format!("{at:?}");
    };
    let v = sha256([bytes.as_slice()]);
    let mut g = DIGESTS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() >= DIGESTS_CAP {
        m.clear();
    }
    m.insert(key, (at, v.clone()));
    v
}

fn is_text(wt: &str, path: &str) -> bool {
    use std::io::Read;
    let Ok(Entry::File(f)) = crate::inside::open(wt, path) else {
        return false;
    };
    let mut start = vec![];
    f.file.take(8000).read_to_end(&mut start).is_ok() && !start.contains(&0)
}

fn live_digest(wt: &str, path: &str) -> String {
    match crate::inside::open(wt, path) {
        Ok(Entry::File(f)) => file_digest(wt, path, &f),
        Ok(Entry::Link(to)) => to,
        Err(_) => String::new(),
    }
}

fn mode_of(m: &std::fs::Metadata) -> &'static str {
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o100 != 0 {
        return "100755";
    }
    let _ = m;
    "100644"
}

fn untracked(wt: &str, path: &str) -> File {
    let mut f = File {
        path: path.into(),
        old_path: path.into(),
        status: "untracked",
        ..Default::default()
    };
    let bytes = match crate::inside::open(wt, path) {
        Ok(Entry::Link(to)) => {
            f.modes.1 = "120000".into();
            to.into_bytes()
        }
        Ok(Entry::File(o)) => {
            f.modes.1 = mode_of(&o.meta).into();
            let Ok(bytes) = o.read(UNTRACKED_CAP) else {
                f.digest = file_digest(wt, path, &o);
                f.truncated = true;
                return f;
            };
            if bytes[..bytes.len().min(8000)].contains(&0) {
                f.digest = sha256([bytes.as_slice()]);
                f.binary = true;
                return f;
            }
            bytes
        }
        Err(_) => return f,
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.split_terminator('\n').collect();
    f.additions = lines.len();
    if lines.len() > FILE_LINES_CAP {
        f.digest = sha256([text.as_bytes()]);
        f.truncated = true;
        return f;
    }
    if text.contains(['\r', '\u{fffd}']) || !text.ends_with('\n') {
        f.digest = sha256([bytes.as_slice()]);
    }
    if !lines.is_empty() {
        f.hunks.push(Hunk {
            header: format!("@@ -0,0 +1,{} @@", lines.len()),
            old_start: 0,
            old_lines: 0,
            new_start: 1,
            new_lines: lines.len() as u32,
            lines: lines
                .iter()
                .enumerate()
                .map(|(i, l)| DLine {
                    kind: "add",
                    old: None,
                    new: Some(i as u32 + 1),
                    text: l.strip_suffix('\r').unwrap_or(l).to_string(),
                })
                .collect(),
            ..Default::default()
        });
    }
    f
}

fn exists(wt: &str, r: &str) -> bool {
    git_out(
        wt,
        &["rev-parse", "--verify", "-q", &format!("{r}^{{commit}}")],
    )
    .is_ok()
}

fn upstream(wt: &str, branch: Option<&str>) -> Option<String> {
    git_out(
        wt,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .ok()
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty() && exists(wt, s))
    .or_else(|| {
        branch
            .map(|b| format!("origin/{b}"))
            .filter(|r| exists(wt, r))
    })
}

pub struct Defaults {
    pub name: String,
    pub start: String,
}

impl Defaults {
    pub fn of(wt: &str) -> Defaults {
        let name = crate::worktrees::default_branch(wt);
        let start = if name == "HEAD" {
            name.clone()
        } else {
            crate::worktrees::start_point(wt, &name)
        };
        Defaults { name, start }
    }
}

pub const BASE_KEY: &str = "overseer-base";

#[derive(Clone, Copy, PartialEq)]
pub enum Infer {
    Default,
    Created,
    Full,
}

pub fn base_ref(
    wt: &str,
    branch: Option<&str>,
    hint: Option<&str>,
    infer: Infer,
) -> (Option<String>, &'static str) {
    if let Some(h) = hint.filter(|h| !h.is_empty() && Some(*h) != branch && exists(wt, h)) {
        return (Some(h.to_string()), "hint");
    }
    let key = (wt.to_string(), branch.map(str::to_string), infer as u8);
    let stamp = crate::git::ref_stamp(wt, branch);
    let hit = BASES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&key))
        .filter(|c| stamp.as_ref() == Some(&c.0) && c.1.elapsed() < BASE_TTL)
        .map(|c| c.2.clone());
    if let Some(r) = hit {
        return r;
    }
    let r = detect(wt, branch, &Defaults::of(wt), infer);
    if let Some(st) = stamp {
        let mut g = BASES.lock().unwrap_or_else(|e| e.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        if m.len() >= 512 {
            m.clear();
        }
        m.insert(key, (st, Instant::now(), r.clone()));
    }
    r
}

const BASE_TTL: Duration = Duration::from_secs(60);

type Detected = (Option<String>, &'static str);
type BaseKey = (String, Option<String>, u8);
type Bases = HashMap<BaseKey, (crate::git::RefStamp, Instant, Detected)>;

static BASES: Mutex<Option<Bases>> = Mutex::new(None);

pub fn base_with(wt: &str, branch: Option<&str>, d: &Defaults) -> Option<String> {
    detect(wt, branch, d, Infer::Created).0
}

pub fn created_from(wt: &str, branch: &str) -> Option<String> {
    let line = |s: String| s.lines().next().map(str::trim).map(str::to_string);
    let stored = git_out(
        wt,
        &["config", "--get", &format!("branch.{branch}.{BASE_KEY}")],
    )
    .ok()
    .and_then(line);
    let from = stored.or_else(|| {
        git_out(
            wt,
            &[
                "reflog",
                "show",
                "--format=%gs",
                &format!("refs/heads/{branch}"),
                "--",
            ],
        )
        .ok()?
        .lines()
        .last()?
        .strip_prefix("branch: Created from ")
        .map(str::to_string)
    })?;
    Some(from).filter(|f| !f.is_empty() && f != "HEAD" && f != branch && exists(wt, f))
}

fn checked_out_from(wt: &str, branch: &str) -> Option<String> {
    let log = git_out(
        wt,
        &["reflog", "show", "--format=%gs", "-n", "2000", "HEAD", "--"],
    )
    .ok()?;
    let to = format!(" to {branch}");
    log.lines()
        .rev()
        .find_map(|l| {
            l.strip_prefix("checkout: moving from ")?
                .strip_suffix(to.as_str())
                .map(str::to_string)
        })
        .filter(|f| f != branch && exists(wt, &format!("refs/heads/{f}")))
}

fn ahead(wt: &str, base: &str, tip: &str) -> usize {
    git_out(
        wt,
        &["rev-list", "--count", &format!("{base}..{tip}"), "--"],
    )
    .ok()
    .and_then(|s| s.trim().parse().ok())
    .unwrap_or(usize::MAX)
}

pub fn detect(
    wt: &str,
    branch: Option<&str>,
    d: &Defaults,
    deep: Infer,
) -> (Option<String>, &'static str) {
    let on_default = branch == Some(d.name.as_str());
    let own = branch.filter(|_| !on_default && deep != Infer::Default);
    if on_default {
        if let Some(u) = upstream(wt, branch) {
            return (Some(u), "upstream");
        }
    }
    if let Some(c) = own.and_then(|b| created_from(wt, b)) {
        return (Some(c), "created");
    }
    let def = if !on_default
        && d.start != "HEAD"
        && Some(d.start.as_str()) != branch
        && exists(wt, &d.start)
    {
        Some(d.start.clone())
    } else {
        ["main", "master", "develop", "trunk"]
            .into_iter()
            .find(|b| Some(*b) != branch && exists(wt, b))
            .map(str::to_string)
    };
    if let Some(b) = own.filter(|_| deep == Infer::Full) {
        if let Some(c) = checked_out_from(wt, b).filter(|c| Some(c) != def.as_ref()) {
            let tip = format!("refs/heads/{b}");
            if def
                .as_deref()
                .is_none_or(|x| ahead(wt, &c, &tip) <= ahead(wt, x, &tip))
            {
                return (Some(c), "forkpoint");
            }
        }
    }
    (def, "default")
}

pub fn log(wt: &str, range: &str, n: usize) -> Vec<Commit> {
    let Ok(out) = git_out(
        wt,
        &[
            "log",
            "-z",
            "--no-color",
            &format!("-n{n}"),
            "--format=%H%x00%s%x00%an%x00%ct",
            range,
            "--",
        ],
    ) else {
        return vec![];
    };
    let fields: Vec<&str> = out.split('\0').collect();
    fields
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|f| sha(f[0]).is_some_and(|s| s.bytes().all(|b| b.is_ascii_hexdigit())))
        .map(|f| Commit {
            sha: f[0].to_string(),
            subject: f[1].to_string(),
            author: f[2].to_string(),
            at_ms: f[3].trim().parse::<i64>().unwrap_or(0) * 1000,
        })
        .collect()
}

pub const COMMITS_CAP: usize = 50;
pub const RECENT: usize = 10;

fn renames(wt: &str) -> &'static str {
    match git_out(wt, &["config", "--get", "diff.renames"]) {
        Ok(v) if matches!(v.trim(), "copies" | "copy") => "-C",
        _ => "-M",
    }
}

fn tracked(wt: &str, range: &[&str]) -> Result<Vec<File>, String> {
    let detect = renames(wt);
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        detect,
        "--raw",
        "-p",
        "--no-abbrev",
        "-z",
        "--ignore-submodules=none",
        "--submodule=short",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];
    args.extend_from_slice(range);
    args.push("--");
    let (mut out, mut cut) = crate::git::git_cut(wt, &args, crate::exec::OUTPUT_CAP)?;
    let mut large = false;
    if cut {
        // Too much for one answer: leave out the files above this size, then every patch.
        let mut fewer = vec!["-c", "core.bigFileThreshold=4m"];
        fewer.extend_from_slice(&args);
        (out, cut) = crate::git::git_cut(wt, &fewer, crate::exec::OUTPUT_CAP)?;
        large = true;
    }
    if cut {
        args.retain(|a| *a != "-p");
        out = git_out(wt, &args)?;
    }
    let mut files = vec![];
    for (change, binary, hunks) in paired(&out)? {
        let Change {
            status,
            old,
            new,
            checked_out,
            sub,
            modes,
            blobs: (was, now),
            ..
        } = change;
        if let Some((from, to)) = sub {
            let to = to.or_else(|| (status != "deleted").then(|| sub_head(&hunks)).flatten());
            let (inner, base) = match (from.as_ref().filter(|_| checked_out), range.len() > 1, &to)
            {
                (Some(f), false, _) => expand(wt, &new, f, None),
                (Some(f), true, Some(t)) => expand(wt, &new, f, Some(t)),
                _ => (vec![], None),
            };
            if from.is_some() && from == to {
                continue;
            }
            files.extend(inner);
            files.push(File {
                path: new,
                old_path: old,
                status: "submodule",
                submodule: Some((from, to)),
                sub_base: base,
                ..Default::default()
            });
            continue;
        }
        let count = |k: &str| {
            hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind == k)
                .count()
        };
        let left_out = binary && large && is_text(wt, &new);
        let mut f = File {
            path: new,
            old_path: old,
            status,
            binary: binary && !left_out,
            additions: count("add"),
            deletions: count("del"),
            truncated: cut || left_out,
            hunks,
            modes,
            ..Default::default()
        };
        let lossy = |h: &Hunk| h.lines.iter().any(|l| l.text.contains('\u{fffd}'));
        if binary || cut || f.hunks.iter().any(lossy) {
            let now = match now {
                None if status != "deleted" => live_digest(wt, &f.path),
                now => now.unwrap_or_default(),
            };
            f.digest = format!("{} {now}", was.unwrap_or_default());
        }
        if f.hunks.iter().map(|h| h.lines.len()).sum::<usize>() > FILE_LINES_CAP {
            f.cut();
        }
        files.push(f);
    }
    Ok(files)
}

fn expand(wt: &str, sub: &str, from: &str, to: Option<&str>) -> (Vec<File>, Option<String>) {
    let Some(dir) = crate::submodules::registered(wt, sub) else {
        return (vec![], None);
    };
    if git_out(&dir, &["rev-parse", "--show-prefix"]).map_or(true, |p| !p.trim().is_empty()) {
        return (vec![], None);
    }
    let branch = git_out(&dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && *s != crate::worktrees::default_branch_cached(&dir));
    if branch.is_none() {
        return (vec![], None);
    }
    let (mut files, base) = match to {
        None => match assemble(&dir, None) {
            Ok(r) => (r.files, r.merge_base),
            Err(_) => return (vec![], None),
        },
        Some(to) => {
            let (b, _) = base_ref(&dir, branch.as_deref(), None, Infer::Default);
            let mb = merge_base_of(&dir, to, b.as_ref())
                .or_else(|| exists(&dir, &format!("{from}^{{commit}}")).then(|| from.to_string()));
            let Some(mb) = mb else { return (vec![], None) };
            (tracked(&dir, &[&mb, to]).unwrap_or_default(), Some(mb))
        }
    };
    for f in &mut files {
        f.path = format!("{sub}/{}", f.path);
        f.old_path = format!("{sub}/{}", f.old_path);
        f.id = OnceLock::new();
    }
    (files, base)
}

fn in_submodule<'a>(r: &'a Review, path: &'a str) -> Option<(&'a File, &'a str)> {
    r.files
        .iter()
        .filter(|f| f.submodule.is_some())
        .filter_map(|f| Some((f, path.strip_prefix(f.path.as_str())?.strip_prefix('/')?)))
        .max_by_key(|(f, _)| f.path.len())
}

pub fn blob_at(r: &Review, old: bool, path: &str) -> Option<(String, String, String)> {
    match in_submodule(r, path) {
        Some((f, rest)) => {
            let (_, to) = f.submodule.as_ref()?;
            let rev = if old {
                f.sub_base.clone()?
            } else {
                to.clone()?
            };
            let dir = Path::new(&r.worktree).join(&f.path);
            Some((dir.to_string_lossy().into_owned(), rev, rest.to_string()))
        }
        None => {
            let rev = if old {
                r.merge_base.clone()?
            } else {
                r.head.clone().unwrap_or_else(|| "HEAD".into())
            };
            Some((r.worktree.clone(), rev, path.to_string()))
        }
    }
}

fn cap(files: &mut [File]) -> bool {
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let mut size = 0usize;
    let mut truncated = false;
    for f in files {
        size += f
            .hunks
            .iter()
            .flat_map(|h| &h.lines)
            .map(|l| l.text.len() + 16)
            .sum::<usize>();
        if size > TOTAL_CAP {
            truncated = true;
            if !f.hunks.is_empty() {
                f.cut();
            }
        }
    }
    truncated
}

fn merge_base_of(wt: &str, rev: &str, base: Option<&String>) -> Option<String> {
    base.and_then(|b| git_out(wt, &["merge-base", rev, b]).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn history(r: &mut Review, wt: &str, tip: &str) {
    if let (Some(mb), Some(h)) = (&r.merge_base, &r.head) {
        if mb != h {
            r.commits = log(wt, &format!("{mb}..{tip}"), COMMITS_CAP);
        }
    }
    if r.files.is_empty() && r.commits.is_empty() && r.head.is_some() {
        r.recent = log(wt, tip, RECENT);
    }
}

pub fn assemble(wt: &str, base_hint: Option<&str>) -> Result<Review, String> {
    let head = git_out(wt, &["rev-parse", "--verify", "-q", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string());
    let branch = git_out(wt, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let (base, source) = match head {
        Some(_) => base_ref(wt, branch.as_deref(), base_hint, Infer::Full),
        None => (None, "default"),
    };
    let merge_base = merge_base_of(wt, "HEAD", base.as_ref()).or_else(|| head.clone());
    let mut files = match &merge_base {
        Some(mb) => tracked(wt, &[mb])?,
        None => vec![],
    };
    let others = git_out(wt, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for p in others.split('\0').filter(|s| !s.is_empty()) {
        files.push(untracked(wt, p));
    }
    let truncated = cap(&mut files);
    let mut r = Review {
        worktree: wt.to_string(),
        branch,
        base_source: base.as_ref().map(|_| source),
        base,
        merge_base,
        head,
        truncated,
        files,
        ..Default::default()
    };
    history(&mut r, wt, "HEAD");
    Ok(r)
}

pub fn assemble_branch(wt: &str, branch: &str, base_hint: Option<&str>) -> Result<Review, String> {
    let rev = format!("refs/heads/{branch}");
    let head = git_out(
        wt,
        &["rev-parse", "--verify", "-q", &format!("{rev}^{{commit}}")],
    )
    .map(|s| s.trim().to_string())
    .map_err(|_| format!("no local branch {branch}"))?;
    let (base, source) = base_ref(wt, Some(branch), base_hint, Infer::Default);
    let merge_base = merge_base_of(wt, &rev, base.as_ref()).unwrap_or_else(|| head.clone());
    let mut files = tracked(wt, &[&merge_base, &head])?;
    let truncated = cap(&mut files);
    let mut r = Review {
        worktree: wt.to_string(),
        branch: Some(branch.to_string()),
        base_source: base.as_ref().map(|_| source),
        base,
        merge_base: Some(merge_base),
        head: Some(head.clone()),
        truncated,
        files,
        ..Default::default()
    };
    history(&mut r, wt, &head);
    Ok(r)
}

pub fn lines_at(wt: &str, rev: &str, path: &str) -> Option<Vec<String>> {
    if let Some(l) = base_lines(wt, rev, path) {
        return Some(l);
    }
    let mut at = 0;
    while let Some(i) = path[at..].find('/') {
        let (sub, rest) = (&path[..at + i], &path[at + i + 1..]);
        at += i + 1;
        let tree = git_out(wt, &["ls-tree", rev, "--", sub]).ok()?;
        if let Some(sha) = tree
            .strip_prefix("160000 commit ")
            .and_then(|t| t.split('\t').next())
        {
            return lines_at(&crate::submodules::registered(wt, sub)?, sha, rest);
        }
    }
    None
}

pub fn base_lines(wt: &str, merge_base: &str, path: &str) -> Option<Vec<String>> {
    git_out(wt, &["show", &format!("{merge_base}:{path}")])
        .ok()
        .map(|s| s.split_terminator('\n').map(str::to_string).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hunks_and_numbers() {
        let p = "diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,3 +1,4 @@ fn\n a\n-b\n+B\n+C\n c\ndiff --git a/y b/y\nBinary files a/y and b/y differ\n";
        let v = parse_patch(p);
        assert_eq!(v.len(), 2);
        let h = &v[0].hunks[0];
        assert_eq!(
            (h.old_start, h.old_lines, h.new_start, h.new_lines),
            (1, 3, 1, 4)
        );
        let k: Vec<_> = h.lines.iter().map(|l| (l.kind, l.old, l.new)).collect();
        assert_eq!(
            k,
            [
                ("ctx", Some(1), Some(1)),
                ("del", Some(2), None),
                ("add", None, Some(2)),
                ("add", None, Some(3)),
                ("ctx", Some(3), Some(4))
            ]
        );
        assert!(v[1].binary && v[1].hunks.is_empty());
        assert_eq!(parse_header("@@ -0,0 +1 @@"), Some((0, 0, 1, 1)));
    }

    fn repo(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sb-review-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let d = d.canonicalize().unwrap();
        run(&d, &["init", "-q", "-b", "main"]);
        d
    }

    fn run(d: &Path, args: &[&str]) {
        crate::git::fixture::run(d, args);
    }

    #[test]
    fn cached_base_follows_ref_and_config_changes() {
        let d = repo("basecache");
        std::fs::write(d.join("a"), "a\n").unwrap();
        run(&d, &["add", "-A"]);
        run(&d, &["commit", "-q", "-m", "a"]);
        run(&d, &["branch", "other"]);
        run(&d, &["checkout", "-q", "-b", "feat"]);
        let wt = d.to_string_lossy().into_owned();
        let base = || base_ref(&wt, Some("feat"), None, Infer::Created);
        assert_eq!(base(), (Some("main".into()), "default"));
        assert_eq!(base(), (Some("main".into()), "default"));
        std::thread::sleep(Duration::from_millis(10));
        run(&d, &["config", &format!("branch.feat.{BASE_KEY}"), "other"]);
        assert_eq!(base(), (Some("other".into()), "created"));
        std::thread::sleep(Duration::from_millis(10));
        run(
            &d,
            &["config", "--unset", &format!("branch.feat.{BASE_KEY}")],
        );
        run(&d, &["branch", "-m", "main", "trunk"]);
        assert_eq!(base(), (Some("trunk".into()), "default"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn assembles_branch_uncommitted_and_untracked_against_merge_base() {
        let d = repo("asm");
        let w = |p: &str, s: &str| std::fs::write(d.join(p), s).unwrap();
        w("a.rs", "fn a() {\n    one();\n}\n");
        w("gone.txt", "bye\n");
        w("old.txt", "keep me\nas is\nplease\n");
        run(&d, &["add", "-A"]);
        run(&d, &["commit", "-q", "-m", "base"]);
        run(&d, &["checkout", "-q", "-b", "feature"]);
        w("a.rs", "fn a() {\n    two();\n}\n");
        run(&d, &["mv", "old.txt", "new.txt"]);
        run(&d, &["commit", "-q", "-am", "on branch"]);
        run(&d, &["checkout", "-q", "main"]);
        w("main_only.txt", "later on main\n");
        run(&d, &["add", "-A"]);
        run(&d, &["commit", "-q", "-m", "main moves on"]);
        run(&d, &["checkout", "-q", "feature"]);
        std::fs::remove_file(d.join("gone.txt")).unwrap();
        w("a.rs", "fn a() {\n    two();\n    three();\n}\n");
        w("fresh.md", "# new\n\nfile\n");
        std::fs::write(d.join("blob.bin"), [0u8, 1, 2, 3]).unwrap();
        let wt = d.to_string_lossy().into_owned();

        let r = assemble(&wt, None).unwrap();
        assert_eq!(r.branch.as_deref(), Some("feature"));
        assert_eq!(r.base.as_deref(), Some("main"));
        assert_ne!(r.merge_base, r.head);
        let st: Vec<(&str, &str)> = r
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.status))
            .collect();
        assert_eq!(
            st,
            [
                ("a.rs", "modified"),
                ("blob.bin", "untracked"),
                ("fresh.md", "untracked"),
                ("gone.txt", "deleted"),
                ("new.txt", "renamed")
            ]
        );
        assert!(r.file("main_only.txt").is_none());
        let a = r.file("a.rs").unwrap();
        assert_eq!((a.additions, a.deletions), (2, 1));
        let added: Vec<(Option<u32>, &str)> = a.hunks[0]
            .lines
            .iter()
            .filter(|l| l.kind == "add")
            .map(|l| (l.new, l.text.as_str()))
            .collect();
        assert_eq!(added, [(Some(2), "    two();"), (Some(3), "    three();")]);
        assert_eq!(r.file("new.txt").unwrap().old_path, "old.txt");
        let fresh = r.file("fresh.md").unwrap();
        assert_eq!(fresh.hunks[0].header, "@@ -0,0 +1,3 @@");
        assert_eq!(fresh.additions, 3);
        assert!(r.file("blob.bin").unwrap().binary);
        let rev = r.revision();
        assert_eq!(assemble(&wt, None).unwrap().revision(), rev);
        w("fresh.md", "# new\n\nfile!\n");
        let r2 = assemble(&wt, None).unwrap();
        assert_ne!(r2.revision(), rev);
        assert_ne!(r2.file("fresh.md").unwrap().hash(), fresh.hash());
        assert_eq!(r2.file("a.rs").unwrap().hash(), a.hash());

        let only_head = assemble(&wt, Some("feature")).unwrap();
        assert_eq!(only_head.base.as_deref(), Some("main"));
        assert_eq!(
            base_lines(&wt, r.merge_base.as_deref().unwrap(), "a.rs").unwrap(),
            ["fn a() {", "    one();", "}"]
        );
        std::fs::remove_dir_all(d).unwrap();

        let m = repo("main");
        std::fs::write(m.join("x.txt"), "1\n").unwrap();
        run(&m, &["add", "-A"]);
        run(&m, &["commit", "-q", "-m", "one"]);
        std::fs::write(m.join("x.txt"), "2\n").unwrap();
        let mw = m.to_string_lossy().into_owned();
        let on_main = assemble(&mw, None).unwrap();
        assert_eq!(on_main.base, None);
        assert_eq!(on_main.merge_base, on_main.head);
        assert_eq!(on_main.files.len(), 1);
        assert_eq!(on_main.files[0].status, "modified");
        std::fs::remove_dir_all(m).unwrap();
    }

    #[test]
    fn default_branch_reviews_unpushed_work_against_its_upstream_then_recent_commits() {
        let origin = repo("origin");
        std::fs::write(origin.join("x.txt"), "1\n").unwrap();
        run(&origin, &["add", "-A"]);
        run(&origin, &["commit", "-q", "-m", "first"]);
        let d = std::env::temp_dir().join(format!("sb-review-clone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        run(
            &origin,
            &["clone", "-q", origin.to_str().unwrap(), d.to_str().unwrap()],
        );
        let wt = d.canonicalize().unwrap().to_string_lossy().into_owned();
        run(Path::new(&wt), &["remote", "set-head", "origin", "-d"]);

        let clean = assemble(&wt, None).unwrap();
        assert_eq!(clean.base.as_deref(), Some("origin/main"));
        assert!(clean.files.is_empty() && clean.commits.is_empty());
        let subjects: Vec<&str> = clean.recent.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, ["first"]);
        assert!(clean.recent[0].at_ms > 0);

        std::fs::write(Path::new(&wt).join("y.txt"), "2\n").unwrap();
        run(Path::new(&wt), &["add", "-A"]);
        run(Path::new(&wt), &["commit", "-q", "-m", "local only"]);
        std::fs::write(Path::new(&wt).join("x.txt"), "1\n1b\n").unwrap();
        std::fs::write(Path::new(&wt).join("z.txt"), "3\n").unwrap();
        let r = assemble(&wt, None).unwrap();
        assert_eq!(r.branch.as_deref(), Some("main"));
        assert_eq!(r.base.as_deref(), Some("origin/main"));
        assert_ne!(r.merge_base, r.head);
        let st: Vec<(&str, &str)> = r
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.status))
            .collect();
        assert_eq!(
            st,
            [
                ("x.txt", "modified"),
                ("y.txt", "added"),
                ("z.txt", "untracked")
            ]
        );
        assert_eq!(r.commits.len(), 1);
        assert_eq!(r.commits[0].subject, "local only");
        assert!(r.recent.is_empty());

        let since = assemble(&wt, Some(&format!("{}~1", r.commits[0].sha))).unwrap();
        assert!(since.file("y.txt").is_some());
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&origin).unwrap();
    }

    #[test]
    fn base_is_where_the_branch_was_created_then_its_fork_point_then_the_default() {
        let d = repo("base");
        let wt = d.to_string_lossy().into_owned();
        let commit = |f: &str, m: &str| {
            std::fs::write(d.join(f), m).unwrap();
            run(&d, &["add", "-A"]);
            run(&d, &["commit", "-q", "-m", m]);
        };
        commit("a.txt", "base");
        run(&d, &["checkout", "-q", "-b", "dev"]);
        commit("dev.txt", "dev work");
        run(&d, &["checkout", "-q", "-b", "feat", "dev"]);
        commit("feat.txt", "feat work");

        let r = assemble(&wt, None).unwrap();
        assert_eq!(
            (r.base.as_deref(), r.base_source),
            (Some("dev"), Some("created"))
        );
        let paths: Vec<&str> = r.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["feat.txt"]);

        let explicit = assemble(&wt, Some("main")).unwrap();
        assert_eq!(
            (explicit.base.as_deref(), explicit.base_source),
            (Some("main"), Some("hint"))
        );
        assert_eq!(explicit.files.len(), 2);
        let other = assemble_branch(&wt, "feat", None).unwrap();
        assert_eq!(other.base.as_deref(), Some("main"));

        run(&d, &["checkout", "-q", "dev"]);
        run(&d, &["checkout", "-q", "-b", "feat2"]);
        commit("f2.txt", "feat2 work");
        let r = assemble(&wt, None).unwrap();
        assert_eq!(
            (r.base.as_deref(), r.base_source),
            (Some("dev"), Some("forkpoint"))
        );

        run(&d, &["branch", "feat3", "main"]);
        run(&d, &["config", &format!("branch.feat3.{BASE_KEY}"), "dev"]);
        run(&d, &["checkout", "-q", "feat3"]);
        let r = assemble(&wt, None).unwrap();
        assert_eq!(
            (r.base.as_deref(), r.base_source),
            (Some("dev"), Some("created"))
        );

        run(&d, &["checkout", "-q", "main"]);
        run(&d, &["checkout", "-q", "-b", "feat4"]);
        let r = assemble(&wt, None).unwrap();
        assert_eq!(
            (r.base.as_deref(), r.base_source),
            (Some("main"), Some("default"))
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn copies_are_detected_when_the_repo_opts_in() {
        let d = repo("copies");
        let body = "fn shared() {\n    let a = 1;\n    let b = 2;\n    a + b;\n}\n";
        std::fs::write(d.join("a.rs"), body).unwrap();
        run(&d, &["add", "-A"]);
        run(&d, &["commit", "-q", "-m", "base"]);
        run(&d, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(d.join("a.rs"), format!("{body}fn more() {{}}\n")).unwrap();
        std::fs::write(d.join("b.rs"), body).unwrap();
        run(&d, &["add", "-A"]);
        run(&d, &["commit", "-q", "-m", "copy"]);
        let wt = d.to_string_lossy().into_owned();
        let plain = assemble(&wt, None).unwrap();
        assert_eq!(plain.file("b.rs").unwrap().status, "added");
        run(&d, &["config", "diff.renames", "copies"]);
        let r = assemble(&wt, None).unwrap();
        let b = r.file("b.rs").unwrap();
        assert_eq!((b.status, b.old_path.as_str()), ("copied", "a.rs"));
        assert!(b.hunks.is_empty());
        let t = super::super::triage::analyze(&r.files);
        assert_eq!(t.by_kind.get("rename"), Some(&1));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn raw_status_handles_renames_and_submodules() {
        let z = ":100644 100644 aa bb M\0a.rs\0:100644 100644 aa aa R087\0old.rs\0new.rs\0:100644 000000 aa 0000 D\0gone.rs\0:160000 160000 c1 0000000 M\0vendor/lib\0";
        let (v, rest) = raw_changes(z);
        assert_eq!(v[1].status, "renamed");
        assert_eq!((v[1].old.as_str(), v[1].new.as_str()), ("old.rs", "new.rs"));
        assert_eq!(v[2].status, "deleted");
        assert_eq!(v[0].sub, None);
        assert_eq!(v[3].sub, Some((Some("c1".into()), None)));
        assert_eq!((v.len(), rest), (4, ""));
    }

    #[test]
    fn a_patch_that_does_not_match_the_changes_is_refused() {
        let raw = ":100644 100644 aa bb M\0a.rs\0";
        let patch = |f: &str| {
            format!("{raw}\0diff --git a/{f} b/{f}\n--- a/{f}\n+++ b/{f}\n@@ -1 +1 @@\n-a\n+b\n")
        };
        assert_eq!(paired(&patch("a.rs")).unwrap()[0].2.len(), 1);
        assert!(paired(&patch("b.rs")).is_err());
        assert_eq!(quoted("a/e f\u{e9}"), "a/e f\u{e9}");
        assert_eq!(quoted("a/t\tq\"\u{1}"), "\"a/t\\tq\\\"\\001\"");
    }

    #[cfg(unix)]
    #[test]
    fn hunks_stay_with_their_file_during_a_conflict() {
        let d = std::env::temp_dir().join(format!("sb-pairs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let write = |f: &str, t: &str| std::fs::write(d.join(f), t).unwrap();
        run(&d, &["init", "-q", "-b", "main"]);
        for f in ["a", "clash", "link", "z\té"] {
            write(f, "one\n");
        }
        run(&d, &["add", "-A"]);
        run(&d, &["commit", "-q", "-m", "base"]);
        run(&d, &["checkout", "-q", "-b", "side"]);
        write("clash", "side\n");
        run(&d, &["commit", "-q", "-am", "side"]);
        run(&d, &["checkout", "-q", "main"]);
        write("clash", "main\n");
        run(&d, &["commit", "-q", "-am", "main"]);
        let merged = crate::git::fixture::cmd(&d)
            .args(["merge", "-q", "side"])
            .output()
            .unwrap();
        assert!(!merged.status.success());
        write("a", "new a\n");
        write("z\té", "new z\n");
        std::fs::remove_file(d.join("link")).unwrap();
        std::os::unix::fs::symlink("a", d.join("link")).unwrap();
        let files = tracked(&d.to_string_lossy(), &["HEAD"]).unwrap();
        let added = |p: &str| -> Vec<&str> {
            files
                .iter()
                .filter(|f| f.path == p)
                .flat_map(|f| &f.hunks)
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind == "add")
                .map(|l| l.text.as_str())
                .collect()
        };
        let names: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(names, ["a", "clash", "link", "z\té"]);
        assert_eq!(added("a"), ["new a"]);
        assert_eq!(added("link"), ["a"]);
        assert_eq!(added("z\té"), ["new z"]);
        assert!(added("clash").contains(&"side"));
        std::fs::remove_dir_all(d).unwrap();
    }
}
