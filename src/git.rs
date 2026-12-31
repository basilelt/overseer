use crate::exec::{output_within, run_within, RunError};
use crate::util::normalize_remote;
use crate::util::now_ms;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;
use std::time::Duration;

pub const TIMEOUT: Duration = Duration::from_secs(10);
pub const SLOW_TIMEOUT: Duration = Duration::from_secs(600);
const INFO_TTL_MS: i64 = 300_000;
const MISS_TTL_MS: i64 = 30_000;
const MAX_CACHED: usize = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct WtInfo {
    pub top: String,
    pub common: String,
    pub repo: String,
    pub branch: Option<String>,
    pub email: Option<String>,
}

#[derive(Clone)]
pub struct Worktree {
    pub path: String,
    pub branch: Option<String>,
    pub prunable: bool,
}

#[derive(Default)]
pub struct Git {
    cache: HashMap<String, Option<WtInfo>>,
}

fn subcommand<'a>(args: &[&'a str]) -> &'a str {
    let mut it = args.iter();
    loop {
        match it.next() {
            Some(&"-c") | Some(&"-C") => {
                it.next();
            }
            Some(a) if a.starts_with('-') => {}
            Some(a) => break a,
            None => break "",
        }
    }
}

pub fn limit_for(args: &[&str]) -> Duration {
    let sub = subcommand(args);
    match sub {
        "commit" | "merge" | "fetch" | "push" | "pull" | "rebase" | "stash" | "worktree"
        | "checkout" | "switch" | "cherry-pick" | "am" | "clone" | "gc" | "revert" => {
            if sub == "worktree" && args.contains(&"list") {
                TIMEOUT
            } else {
                SLOW_TIMEOUT
            }
        }
        "submodule" if args.contains(&"update") => SLOW_TIMEOUT,
        _ => TIMEOUT,
    }
}

pub fn git_env(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_TERMINAL_PROMPT", "0")
}

pub fn git_read_env(cmd: &mut Command) -> &mut Command {
    git_env(cmd).env("GIT_OPTIONAL_LOCKS", "0")
}

pub fn gh_env(cmd: &mut Command) -> &mut Command {
    cmd.env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
}

const OWN_SETTINGS: [&str; 10] = [
    "-c",
    "core.fsmonitor=false",
    "-c",
    "log.showSignature=false",
    "-c",
    "diff.suppressBlankEmpty=false",
    "-c",
    "safe.bareRepository=explicit",
    "-c",
    "core.hooksPath=/dev/null",
];

fn reads(args: &[&str]) -> bool {
    matches!(
        subcommand(args),
        "blame"
            | "cat-file"
            | "config"
            | "describe"
            | "diff"
            | "diff-files"
            | "diff-index"
            | "diff-tree"
            | "for-each-ref"
            | "grep"
            | "log"
            | "ls-files"
            | "ls-tree"
            | "merge-base"
            | "merge-tree"
            | "reflog"
            | "rev-list"
            | "rev-parse"
            | "show"
            | "status"
    )
}

pub fn own_settings(args: &[&str]) -> &'static [&'static str] {
    if reads(args) {
        &OWN_SETTINGS
    } else if limit_for(args) == TIMEOUT {
        &OWN_SETTINGS[..8]
    } else {
        &OWN_SETTINGS[..6]
    }
}

pub fn command(program: &str, dir: &str, args: &[&str]) -> Command {
    #[cfg(test)]
    counting::started(dir);
    let mut c = Command::new(program);
    c.arg("-C").arg(dir).args(own_settings(args));
    c
}

#[cfg(test)]
pub mod counting {
    use std::cell::RefCell;

    thread_local! {
        static DIRS: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
    }

    pub fn started(dir: &str) {
        DIRS.with(|d| d.borrow_mut().push(dir.to_string()));
    }

    pub fn dirs<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
        let before = DIRS.with(|d| d.borrow().len());
        let out = f();
        (out, DIRS.with(|d| d.borrow_mut().split_off(before)))
    }
}

pub fn run_in(program: &str, dir: &str, args: &[&str], limit: Duration) -> Result<Output, String> {
    output_within(git_read_env(command(program, dir, args).args(args)), limit)
}

pub fn run_gh<I, S>(args: I, limit: Duration) -> Result<Output, RunError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    run_within(gh_env(Command::new("gh").args(args)), limit)
}

fn failure(out: &Output) -> String {
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    let err = text(&out.stderr);
    if err.is_empty() {
        text(&out.stdout)
    } else {
        err
    }
}

pub fn git_out(dir: &str, args: &[&str]) -> Result<String, String> {
    match git_cut(dir, args, crate::exec::OUTPUT_CAP)? {
        (out, false) => Ok(out),
        (_, true) => Err(format!(
            "git {}: {}",
            subcommand(args),
            crate::exec::RunError::TooLarge(crate::exec::OUTPUT_CAP)
        )),
    }
}

pub fn git_cut(dir: &str, args: &[&str], cap: usize) -> Result<(String, bool), String> {
    let name = subcommand(args);
    let mut cmd = command("git", dir, args);
    cmd.args(["-c", "color.ui=never", "-c", "core.quotepath=off"])
        .args(args);
    match reads(args) {
        true => git_read_env(&mut cmd),
        false => git_env(&mut cmd),
    };
    let (out, cut) = crate::exec::run_cut(&mut cmd, limit_for(args), cap, |_| ())
        .map_err(|e| format!("git {name}: {e}"))?;
    if cut || out.status.success() {
        Ok((String::from_utf8_lossy(&out.stdout).into_owned(), cut))
    } else {
        Err(format!("git {name}: {}", failure(&out)))
    }
}

fn git_dir(dir: &str) -> Result<PathBuf, String> {
    git_out(dir, &["rev-parse", "--absolute-git-dir"])
        .map(|d| PathBuf::from(d.trim_end_matches(['\r', '\n'])))
}

pub struct Fetched {
    pub heads: Vec<String>,
    pub message: String,
}

fn same_remote(a: &str, b: &str) -> bool {
    let bare = |u: &str| {
        let u = u.trim_end_matches('/').trim_end_matches(".git");
        let (scheme, rest) = u.split_once("://").unwrap_or(("", u));
        let host = rest.split_once('@').map_or(rest, |(_, h)| h);
        format!("{scheme}:{}", host.trim_end_matches('/'))
    };
    bare(a) == bare(b)
}

pub fn fetched(
    dir: &str,
    remote: &str,
    wanted: &[&str],
    log: Option<&str>,
) -> Result<Fetched, String> {
    let file = git_dir(dir)?.join("FETCH_HEAD");
    let text = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let text = String::from_utf8_lossy(&text);
    let merge = |l: &&str| l.split('\t').nth(1) == Some("");
    let lines: Vec<&str> = text.lines().filter(merge).collect();
    let named = |l: &&str| {
        wanted.iter().any(|w| {
            let short = ["refs/heads/", "refs/tags/", "refs/remotes/"]
                .iter()
                .find_map(|p| w.strip_prefix(p));
            *w == "HEAD" || l.contains(&format!("'{}'", short.unwrap_or(w)))
        })
    };
    let remotes = git_out(dir, &["remote", "-v"])?;
    let urls = |ours: bool| -> Vec<&str> {
        remotes
            .lines()
            .filter_map(|l| l.split_once(" (fetch)")?.0.split_once('\t'))
            .filter(|(name, _)| (*name == remote) == ours)
            .map(|(_, url)| url)
            .collect()
    };
    let from = |l: &str, urls: &[&str]| {
        let at = l.split_once("' of ").map(|(_, u)| u);
        at.is_some_and(|at| urls.iter().any(|u| same_remote(u, at)))
    };
    let (mut ours, others) = (urls(true), urls(false));
    if remote == "." {
        ours.push(".");
    }
    let foreign = |l: &&str| from(l, &others) && !from(l, &ours);
    if lines.len() > wanted.len() || !lines.iter().all(named) || lines.iter().any(foreign) {
        return Err("another fetch ran during the pull: pull again".into());
    }
    let mut message = String::new();
    if !lines.is_empty() {
        let mut args = vec!["fmt-merge-msg"];
        args.extend(log);
        let mut cmd = command("git", dir, &args);
        let out = crate::exec::run_stdin(
            git_env(cmd.args(&args)),
            (lines.join("\n") + "\n").into_bytes(),
            TIMEOUT,
        )
        .map_err(|e| format!("git fmt-merge-msg: {e}"))?;
        message = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
    }
    let sha = |l: &&str| l.split('\t').next().unwrap_or_default().to_string();
    Ok(Fetched {
        heads: lines.iter().map(sha).collect(),
        message,
    })
}

pub fn operation(dir: &str) -> Result<Option<&'static str>, String> {
    let d = git_dir(dir)?;
    let has = |n: &str| d.join(n).exists();
    Ok(if has("rebase-merge") || has("rebase-apply") {
        Some("rebase")
    } else if has("MERGE_HEAD") {
        Some("merge")
    } else if has("CHERRY_PICK_HEAD") {
        Some("cherry-pick")
    } else if has("REVERT_HEAD") {
        Some("revert")
    } else if has("sequencer") {
        Some(match std::fs::read_to_string(d.join("sequencer/todo")) {
            Ok(t) if t.starts_with("revert") => "revert",
            _ => "cherry-pick",
        })
    } else {
        None
    })
}

pub fn no_operation(dir: &str) -> Result<(), String> {
    match operation(dir)? {
        None => Ok(()),
        Some(op) => Err(format!(
            "a {op} is in progress in this worktree: finish or abort it first"
        )),
    }
}

pub fn conflicted(dir: &str) -> String {
    git(dir, &["diff", "--name-only", "--diff-filter=U"])
        .map(|s| s.lines().collect::<Vec<_>>().join(", "))
        .unwrap_or_default()
}

const NAMED: usize = 5;

fn changed(dir: &str) -> Option<Vec<String>> {
    let out = git_out(
        dir,
        &["status", "--porcelain", "-z", "--untracked-files=normal"],
    )
    .ok()?;
    Some(
        out.split('\0')
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect(),
    )
}

fn changed_since(dir: &str, before: Option<&[String]>) -> Option<String> {
    let (Some(before), Some(after)) = (before, changed(dir)) else {
        return Some("could not check what is left in the worktree".into());
    };
    let new: Vec<&str> = after
        .iter()
        .filter(|l| !before.contains(l))
        .map(|l| l.get(3..).unwrap_or(l))
        .collect();
    if new.is_empty() {
        return None;
    }
    let more = match new.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let named = new[..new.len().min(NAMED)].join(", ");
    Some(format!(
        "it stopped partway and left changes in {named}{more}"
    ))
}

fn autostash(dir: &str) -> Option<String> {
    let sha = std::fs::read_to_string(git_dir(dir).ok()?.join("MERGE_AUTOSTASH")).ok()?;
    Some(sha.trim().to_string())
}

fn left_behind(dir: &str, operation: &str, before: Option<&[String]>) -> Option<String> {
    let left = match crate::git::operation(dir) {
        Ok(Some(op)) => Some(format!(
            "a {op} is now unfinished in this worktree: finish or abort it"
        )),
        Err(e) => Some(format!("could not check what is left in the worktree: {e}")),
        Ok(None) if operation != "merge" && staged(dir) == Some(true) => {
            Some(format!("the changes of the {operation} are still staged"))
        }
        Ok(None) => changed_since(dir, before),
    };
    let lock = git_dir(dir).ok().map(|d| d.join("index.lock"));
    let lock = lock.filter(|l| l.exists()).map(|l| {
        format!(
            "{} exists: delete it when no git command is running there",
            l.display()
        )
    });
    let kept = autostash(dir)
        .map(|sha| format!("your uncommitted changes are kept: git stash apply {sha}"));
    let all: Vec<String> = [left, lock, kept].into_iter().flatten().collect();
    (!all.is_empty()).then(|| all.join("; "))
}

fn staged(dir: &str) -> Option<bool> {
    git_out(dir, &["diff", "--cached", "--name-only"])
        .ok()
        .map(|s| !s.trim().is_empty())
}

fn undo_for(dir: &str, operation: &str, commits: &[String]) -> Option<[&'static str; 2]> {
    let (op, head) = match operation {
        "merge" => ("merge", "MERGE_HEAD"),
        "cherry-pick" => ("cherry-pick", "CHERRY_PICK_HEAD"),
        "revert" => ("revert", "REVERT_HEAD"),
        _ => return None,
    };
    let d = git_dir(dir).ok()?;
    let conflicts = !conflicted(dir).is_empty();
    match crate::git::operation(dir).ok()? {
        Some(now) if now == op => {
            let heads = std::fs::read_to_string(d.join(head)).ok()?;
            let ours = heads.lines().all(|h| commits.iter().any(|c| c == h));
            (ours && (conflicts || staged(dir) == Some(false))).then_some([op, "--abort"])
        }
        None if op == "merge" && conflicts && d.join("SQUASH_MSG").exists() => {
            Some(["reset", "--merge"])
        }
        _ => None,
    }
}

fn restore(dir: &str, stash: &str) -> Option<&'static str> {
    if git(dir, &["rev-parse", "-q", "--verify", "refs/stash"]).as_deref() != Some(stash) {
        return Some("your uncommitted changes are in the stash");
    }
    git_out(dir, &["stash", "pop", "-q"])
        .err()
        .map(|_| "your uncommitted changes are in the stash")
}

pub fn all_or_nothing(
    dir: &str,
    args: &[&str],
    commits: &[&str],
    name: &str,
) -> Result<(), String> {
    no_operation(dir)?;
    let operation = args[0];
    // Merging an annotated tag records the tag, not its commit.
    let revs: Vec<String> = commits
        .iter()
        .flat_map(|c| [c.to_string(), format!("{c}^{{commit}}")])
        .collect();
    let mut resolve = vec!["rev-parse"];
    resolve.extend(revs.iter().map(String::as_str));
    let commits: Vec<String> = git_out(dir, &resolve)?.lines().map(String::from).collect();
    let before = changed(dir);
    let out = output_within(
        git_env(
            command("git", dir, args)
                .args(["-c", "color.ui=never", "-c", "core.quotepath=off"])
                .args(["-c", "rerere.autoupdate=false"])
                .args(args),
        ),
        limit_for(args),
    );
    let (e, stopped) = match out {
        Ok(o) if o.status.success() => return Ok(()),
        Ok(o) => (
            format!("git {operation}: {}", failure(&o)),
            o.status.code() == Some(1),
        ),
        Err(e) => (format!("git {operation}: {e}"), false),
    };
    let files = conflicted(dir);
    let why = match (files.is_empty(), operation) {
        (true, _) => e,
        (false, "merge") => format!("merge conflicts in {files}"),
        (false, _) => format!("conflicts in {files}"),
    };
    let undo = stopped
        .then(|| undo_for(dir, operation, &commits))
        .flatten();
    let Some(undo) = undo else {
        return Err(match left_behind(dir, operation, before.as_deref()) {
            Some(left) => format!("{why}; {left}"),
            None => why,
        });
    };
    let stash = autostash(dir).filter(|_| undo[0] == "reset");
    Err(match git_out(dir, &undo) {
        Ok(_) => match stash.and_then(|s| restore(dir, &s)) {
            Some(left) => format!("{why}; the {name} was aborted; {left}"),
            None => format!("{why}; the {name} was aborted"),
        },
        Err(left) => format!(
            "{why}; the {name} could not be aborted, so the {operation} is still unfinished: {left}"
        ),
    })
}

pub fn current_branch(dir: &str) -> Option<String> {
    git(dir, &["symbolic-ref", "-q", "--short", "HEAD"]).filter(|b| !b.is_empty())
}

pub fn valid_branch(dir: &str, b: &str) -> Result<(), String> {
    if b.starts_with('-') || git(dir, &["check-ref-format", "--branch", b]).is_none() {
        return Err(format!("'{b}' is not a valid branch name"));
    }
    Ok(())
}

pub fn git(dir: &str, args: &[&str]) -> Option<String> {
    let out = match run_in("git", dir, args, limit_for(args)) {
        Ok(o) => o,
        Err(e) => {
            if e.starts_with("timed out") {
                crate::dlog::line(
                    "warn",
                    &format!(
                        "git {} in {dir} {e}",
                        args.first().copied().unwrap_or_default()
                    ),
                );
            }
            return None;
        }
    };
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

fn mtime(p: &Path) -> Option<i128> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(
        t.duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as i128),
    )
}

type Stamp = (Option<i128>, Option<i128>);

struct Cached {
    info: Option<WtInfo>,
    git_dir: Option<PathBuf>,
    stamp: Stamp,
    at_ms: i64,
}

fn stamp(git_dir: &Path, common: &str) -> Stamp {
    (
        mtime(&git_dir.join("HEAD")),
        mtime(&Path::new(common).join("config")),
    )
}

static INFOS: Mutex<Option<HashMap<String, Cached>>> = Mutex::new(None);

fn cached_info(cwd: &str, now: i64) -> Option<Option<WtInfo>> {
    let g = INFOS.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.as_ref()?.get(cwd)?;
    let fresh = match (&c.info, &c.git_dir) {
        (Some(i), Some(d)) => {
            now - c.at_ms < INFO_TTL_MS
                && c.stamp.0.is_some()
                && stamp(d, &i.common) == c.stamp
                && Path::new(cwd).is_dir()
        }
        _ => now - c.at_ms < MISS_TTL_MS && miss_stamp(cwd) == c.stamp,
    };
    fresh.then(|| c.info.clone())
}

fn remember(cwd: &str, c: Cached) {
    let mut g = INFOS.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() >= MAX_CACHED {
        m.clear();
    }
    m.insert(cwd.to_string(), c);
}

fn miss_stamp(cwd: &str) -> Stamp {
    let d = Path::new(cwd);
    (mtime(d), mtime(&d.join(".git")))
}

impl Git {
    pub fn info(&mut self, cwd: &str) -> Option<WtInfo> {
        if let Some(v) = self.cache.get(cwd) {
            return v.clone();
        }
        let now = now_ms();
        let v = match cached_info(cwd, now) {
            Some(v) => v,
            None => {
                let before_miss = miss_stamp(cwd);
                let before = git_dirs(cwd).map(|(d, c)| stamp(&d, &c.to_string_lossy()));
                let (v, git_dir) = Self::lookup(cwd);
                let st = match (&v, &git_dir) {
                    (Some(i), Some(d)) => {
                        let after = stamp(d, &i.common);
                        if before.is_none_or(|b| b == after) {
                            after
                        } else {
                            (None, None)
                        }
                    }
                    _ => before_miss,
                };
                remember(
                    cwd,
                    Cached {
                        info: v.clone(),
                        git_dir,
                        stamp: st,
                        at_ms: now,
                    },
                );
                v
            }
        };
        self.cache.insert(cwd.to_string(), v.clone());
        v
    }

    fn lookup(cwd: &str) -> (Option<WtInfo>, Option<PathBuf>) {
        if !Path::new(cwd).is_dir() {
            return (None, None);
        }
        let Some(out) = git(
            cwd,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--git-common-dir",
                "--git-dir",
            ],
        ) else {
            return (None, None);
        };
        let mut lines = out.lines();
        let (Some(top), Some(common)) = (lines.next(), lines.next()) else {
            return (None, None);
        };
        let (top, common) = (top.to_string(), common.to_string());
        let git_dir = lines.next().map(PathBuf::from);
        let repo = git(&top, &["config", "--get", "remote.origin.url"])
            .and_then(|u| normalize_remote(&u))
            .unwrap_or_else(|| {
                let main = common.strip_suffix("/.git").unwrap_or(&common);
                format!("local:{main}")
            });
        let branch = current_branch(&top);
        let email = git(&top, &["config", "user.email"]).filter(|e| !e.is_empty());
        (
            Some(WtInfo {
                top,
                common,
                repo,
                branch,
                email,
            }),
            git_dir,
        )
    }
}

type ListStamp = Vec<(String, Option<i128>, bool)>;

type Lists = HashMap<String, (ListStamp, i64, Vec<Worktree>)>;

static LISTS: Mutex<Option<Lists>> = Mutex::new(None);

fn list_stamp(dir: &str, cached: &[Worktree]) -> Option<ListStamp> {
    let common = git_common(dir)?;
    let mut s: ListStamp = vec![
        ("HEAD".into(), mtime(&common.join("HEAD")), false),
        ("worktrees".into(), mtime(&common.join("worktrees")), false),
    ];
    if let Ok(rd) = std::fs::read_dir(common.join("worktrees")) {
        let mut names: Vec<_> = rd
            .flatten()
            .map(|e| {
                let p = e.path();
                (
                    e.file_name().to_string_lossy().into_owned(),
                    mtime(&p.join("HEAD")),
                    p.join("locked").exists(),
                )
            })
            .collect();
        names.sort();
        s.extend(names);
    }
    s.extend(
        cached
            .iter()
            .map(|w| (w.path.clone(), None, Path::new(&w.path).exists())),
    );
    Some(s)
}

pub fn git_dirs(dir: &str) -> Option<(PathBuf, PathBuf)> {
    let dot = Path::new(dir).join(".git");
    if dot.is_dir() {
        return Some((dot.clone(), dot));
    }
    let text = crate::util::read_small(&dot, 64 << 10).ok()?;
    let gd = PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
    let gd = if gd.is_absolute() {
        gd
    } else {
        Path::new(dir).join(gd)
    };
    let common = crate::util::read_small(&gd.join("commondir"), 64 << 10)
        .ok()
        .map(|c| {
            let c = PathBuf::from(c.trim());
            if c.is_absolute() {
                c
            } else {
                gd.join(c)
            }
        })
        .unwrap_or_else(|| gd.clone());
    Some((gd, common))
}

fn git_common(dir: &str) -> Option<PathBuf> {
    git_dirs(dir).map(|d| d.1)
}

pub type RefStamp = Vec<Option<i128>>;

pub fn ref_stamp(wt: &str, branch: Option<&str>) -> Option<RefStamp> {
    let (gd, common) = git_dirs(wt)?;
    let mut paths = vec![
        gd.join("HEAD"),
        gd.join("logs/HEAD"),
        common.join("config"),
        common.join("packed-refs"),
        common.join("refs/heads"),
        common.join("refs/remotes/origin"),
        common.join("refs/remotes/origin/HEAD"),
    ];
    for b in branch
        .into_iter()
        .chain(["main", "master", "develop", "trunk"])
    {
        paths.push(common.join("refs/heads").join(b));
        paths.push(common.join("logs/refs/heads").join(b));
        paths.push(common.join("refs/remotes/origin").join(b));
    }
    Some(paths.iter().map(|p| mtime(p)).collect())
}

pub fn worktrees(dir: &str) -> Vec<Worktree> {
    let now = now_ms();
    let hit = LISTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(dir))
        .filter(|c| now - c.1 < INFO_TTL_MS)
        .map(|c| (c.0.clone(), c.2.clone()));
    if let Some((st, list)) = hit {
        if list_stamp(dir, &list).as_ref() == Some(&st) {
            return list;
        }
    }
    let list = list_worktrees(dir);
    if let Some(st) = list_stamp(dir, &list) {
        let mut g = LISTS.lock().unwrap_or_else(|e| e.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        if m.len() >= MAX_CACHED {
            m.clear();
        }
        m.insert(dir.to_string(), (st, now, list.clone()));
    }
    list
}

fn list_worktrees(dir: &str) -> Vec<Worktree> {
    let Some(out) = git(dir, &["worktree", "list", "--porcelain"]) else {
        return vec![];
    };
    parse_worktrees(&out)
        .into_iter()
        .map(|e| Worktree {
            path: e.path,
            branch: e.branch,
            prunable: e.prunable,
        })
        .collect()
}

#[derive(Default, Clone, Debug)]
pub struct Entry {
    pub path: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub locked: bool,
    pub prunable: bool,
    pub bare: bool,
}

pub fn parse_worktrees(out: &str) -> Vec<Entry> {
    let mut res: Vec<Entry> = vec![];
    for line in out.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            res.push(Entry {
                path: p.to_string(),
                ..Default::default()
            });
            continue;
        }
        let Some(w) = res.last_mut() else { continue };
        if let Some(h) = line.strip_prefix("HEAD ") {
            w.head = Some(h.to_string());
        } else if let Some(b) = line.strip_prefix("branch ") {
            w.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if line == "locked" || line.starts_with("locked ") {
            w.locked = true;
        } else if line == "prunable" || line.starts_with("prunable ") {
            w.prunable = true;
        } else if line == "bare" {
            w.bare = true;
        }
    }
    res
}

#[cfg(test)]
pub mod fixture {
    use std::path::Path;
    use std::process::Command;

    pub fn cmd(dir: &Path) -> Command {
        let mut c = Command::new("git");
        c.current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=T",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "protocol.file.allow=always",
                "-c",
                "init.defaultBranch=main",
            ]);
        c
    }

    pub fn checked(mut c: Command, args: &[&str]) -> String {
        let o = c.args(args).output().unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    pub fn run(dir: &Path, args: &[&str]) -> String {
        checked(cmd(dir), args)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn current_branch_and_valid_branch_answer_for_a_checkout() {
        let d = tmp("branch");
        fixture::run(&d, &["init", "-q"]);
        fixture::run(&d, &["commit", "-q", "--allow-empty", "-m", "i"]);
        let dir = d.to_str().unwrap();
        assert_eq!(current_branch(dir).as_deref(), Some("main"));
        fixture::run(&d, &["checkout", "-q", "--detach"]);
        assert_eq!(current_branch(dir), None);
        assert_eq!(valid_branch(dir, "feat/x"), Ok(()));
        for bad in ["-x", "a b", "a..b"] {
            assert_eq!(
                valid_branch(dir, bad),
                Err(format!("'{bad}' is not a valid branch name"))
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn worktree_porcelain_reads_every_attribute() {
        let w = parse_worktrees(
            "worktree /r\nHEAD abc\nbranch refs/heads/main\n\nworktree /b\nbare\n\nworktree /l\nHEAD def\ndetached\nlocked why\nprunable gone\n",
        );
        assert_eq!(w.len(), 3);
        assert_eq!(
            (
                w[0].path.as_str(),
                w[0].head.as_deref(),
                w[0].branch.as_deref()
            ),
            ("/r", Some("abc"), Some("main"))
        );
        assert!(!w[0].locked && !w[0].prunable && !w[0].bare);
        assert!(w[1].bare);
        assert!(w[2].locked && w[2].prunable && w[2].branch.is_none());
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sb-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    pub fn assert_gone(pid: &Path) {
        let child: i32 = std::fs::read_to_string(pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let gone = (0..100).any(|_| {
            let alive = crate::procs::alive_not_zombie(child);
            if alive {
                std::thread::sleep(Duration::from_millis(20));
            }
            !alive
        });
        assert!(gone, "sleep {child} outlived the timeout");
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_git_is_killed_with_its_process_group() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("hang");
        let pid = d.join("pid");
        let fake = d.join("slow-git");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nsleep 300 &\necho $! > {}\nwait\n",
                pid.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let begin = std::time::Instant::now();
        let e = (0..20)
            .map(|_| {
                run_in(
                    fake.to_str().unwrap(),
                    d.to_str().unwrap(),
                    &["status"],
                    Duration::from_millis(300),
                )
                .unwrap_err()
            })
            .find(|e| !e.contains("os error 26"))
            .unwrap();
        assert!(e.starts_with("timed out"), "{e}");
        assert!(begin.elapsed() < Duration::from_secs(5));
        assert_gone(&pid);
        let fast = run_in("/bin/echo", "x", &["ok"], Duration::from_secs(5)).unwrap();
        let said = String::from_utf8_lossy(&fast.stdout).trim().to_string();
        assert!(said.starts_with("-C x -c core.fsmonitor=false "), "{said}");
        assert!(said.ends_with(" ok"), "{said}");
        let _ = std::fs::remove_dir_all(d);
    }

    fn env_of(c: &Command, k: &str) -> Option<String> {
        c.get_envs()
            .find(|(n, _)| *n == k)
            .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    #[test]
    fn reading_the_status_never_takes_the_index_from_a_commit() {
        let d = tmp("status-lock");
        fixture::run(&d, &["init", "-q"]);
        std::fs::write(d.join("f"), "1").unwrap();
        fixture::run(&d, &["add", "f"]);
        fixture::run(&d, &["commit", "-q", "-m", "i"]);
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        let f = std::fs::File::options().write(true).open(d.join("f"));
        f.unwrap().set_modified(old).unwrap();
        let index = || std::fs::read(d.join(".git/index")).unwrap();
        let before = index();
        let dir = d.to_str().unwrap();
        assert_eq!(git_out(dir, &["status", "--porcelain"]).unwrap(), "");
        assert!(index() == before, "the status wrote the index");
        fixture::run(&d, &["status"]);
        assert!(index() != before, "a plain status does");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn each_tool_gets_its_own_environment() {
        let mut g = Command::new("git");
        git_env(&mut g);
        assert_eq!(env_of(&g, "GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
        assert_eq!(env_of(&g, "GIT_OPTIONAL_LOCKS"), None);
        let mut r = Command::new("git");
        git_read_env(&mut r);
        assert_eq!(env_of(&r, "GIT_OPTIONAL_LOCKS").as_deref(), Some("0"));
        let mut h = Command::new("gh");
        gh_env(&mut h);
        for k in ["GH_PROMPT_DISABLED", "GH_NO_UPDATE_NOTIFIER", "NO_COLOR"] {
            assert_eq!(env_of(&h, k).as_deref(), Some("1"), "{k}");
        }
        assert_eq!(env_of(&h, "GIT_TERMINAL_PROMPT"), None);
    }

    #[test]
    fn git_out_names_the_subcommand_in_both_failure_shapes() {
        let d = tmp("out");
        let dir = d.to_string_lossy().into_owned();
        let e = git_out(&dir, &["rev-parse", "HEAD"]).unwrap_err();
        assert!(e.starts_with("git rev-parse: "), "{e}");
        let gone = d.join("nope").to_string_lossy().into_owned();
        assert!(git_out(&gone, &["status"])
            .unwrap_err()
            .starts_with("git status: "));
        sh(&d, &["init", "-q", "-b", "main"]);
        assert_eq!(
            git_out(&dir, &["symbolic-ref", "HEAD"]).unwrap().trim(),
            "refs/heads/main"
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn slow_subcommands_get_the_long_limit() {
        assert_eq!(limit_for(&["status", "--porcelain"]), TIMEOUT);
        assert_eq!(limit_for(&["-c", "x=y", "commit", "-m", "m"]), SLOW_TIMEOUT);
        assert_eq!(limit_for(&["worktree", "list", "--porcelain"]), TIMEOUT);
        assert_eq!(limit_for(&["worktree", "add", "p"]), SLOW_TIMEOUT);
        assert_eq!(limit_for(&[]), TIMEOUT);
    }

    fn sh(dir: &Path, args: &[&str]) {
        fixture::run(dir, args);
    }

    #[test]
    fn a_folder_seen_mid_init_is_looked_up_again_once_the_repo_exists() {
        let d = tmp("midinit");
        let dir = d.canonicalize().unwrap().join("r");
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let p = dir.to_string_lossy().into_owned();
        assert!(Git::default().info(&p).is_none());
        assert!(Git::default().info(&p).is_none());
        std::thread::sleep(Duration::from_millis(10));
        sh(&dir, &["init", "-q", "-b", "main"]);
        assert_eq!(Git::default().info(&p).map(|i| i.top), Some(p.clone()));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn info_and_worktree_lists_follow_branch_switches() {
        let d = tmp("info");
        let repo = d.join("r");
        std::fs::create_dir_all(&repo).unwrap();
        sh(&repo, &["init", "-q", "-b", "main"]);
        sh(&repo, &["config", "user.email", "t@e.x"]);
        sh(&repo, &["config", "user.name", "t"]);
        sh(&repo, &["commit", "-q", "--allow-empty", "-m", "c"]);
        let top = repo.canonicalize().unwrap().to_string_lossy().into_owned();
        let i = Git::default().info(&top).unwrap();
        assert_eq!(i.branch.as_deref(), Some("main"));
        assert_eq!(Git::default().info(&top), Some(i));
        assert_eq!(worktrees(&top).len(), 1);
        std::thread::sleep(Duration::from_millis(20));
        sh(&repo, &["checkout", "-q", "-b", "feat/x"]);
        assert_eq!(
            Git::default().info(&top).unwrap().branch.as_deref(),
            Some("feat/x")
        );
        let wt = d.join("wt");
        sh(
            &repo,
            &["worktree", "add", "-q", "-b", "other", wt.to_str().unwrap()],
        );
        let list = worktrees(&top);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].branch.as_deref(), Some("feat/x"));
        assert_eq!(list[1].branch.as_deref(), Some("other"));
        std::fs::remove_dir_all(&wt).unwrap();
        assert!(worktrees(&top)[1].prunable);
        let _ = std::fs::remove_dir_all(d);
    }
}
