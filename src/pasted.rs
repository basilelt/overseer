use crate::util::now_ms;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const HEAD: usize = 24;
const TAIL: usize = 200;
const KEEP_MS: i64 = 86_400_000;
const FILE: &str = "deliveries.json";

// Text put in an agent's input box that the agent has not taken yet. Only this text may be
// completed with an Enter later: anything else in the box is the user's draft.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pasted {
    pub text: String,
    pub job: Option<String>,
    pub pid: u32,
    pub entered: bool,
    pub copies: usize,
    pub unsent: usize,
    pub at_ms: i64,
    #[serde(skip)]
    pub mark: Option<u64>,
}

#[derive(Default)]
struct Store {
    map: HashMap<String, Pasted>,
    dir: Option<PathBuf>,
    saved: bool,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn store<T>(f: impl FnOnce(&mut Store) -> T) -> T {
    f(STORE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Store::default))
}

impl Store {
    fn save(&mut self) {
        let Some(dir) = &self.dir else {
            return;
        };
        let path = dir.join(FILE);
        let r = match self.map.is_empty() {
            true => match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
            false => serde_json::to_string(&self.map)
                .map_err(|e| e.to_string())
                .and_then(|s| crate::install::atomic_write(&path, &s)),
        };
        self.saved = !self.map.is_empty();
        if let Err(e) = r {
            crate::dlog::line("warn", &format!("{}: {e}", path.display()));
        }
    }
}

pub fn load(dir: &Path) {
    let map = std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    store(|s| {
        *s = Store {
            saved: true,
            map,
            dir: Some(dir.into()),
        }
    });
}

pub fn get(label: &str, pid: u32) -> Option<Pasted> {
    store(|s| s.map.get(label).filter(|p| p.pid == pid).cloned())
}

// Saved before the text is typed and again before the Enter: an agent in tmux outlives a daemon
// that is cut off in between, and the next one must know what is in the box.
pub fn put(label: String, p: Pasted) {
    store(|s| {
        s.map.retain(|_, p| now_ms() - p.at_ms < KEEP_MS);
        s.map.insert(label, p);
        s.save();
    });
}

/// Whether the Enter of this job was pressed, in whatever process ran in the terminal then.
pub fn was_entered(label: &str, job: &str) -> bool {
    store(|s| {
        s.map
            .get(label)
            .is_some_and(|p| p.entered && p.job.as_deref() == Some(job))
    })
}

/// The job whose Enter was pressed here before this daemon started, in whatever process ran then.
pub fn last_entered(label: &str) -> Option<Pasted> {
    store(|s| s.map.get(label).filter(|p| p.entered).cloned())
}

/// The job is recorded as delivered, so its text needs no trace here any more.
pub fn done(job: &str) {
    drop_jobs(|_, j| j == job);
}

/// Like `done`, for a job that other terminals get too.
pub fn done_in(label: &str, job: &str) {
    drop_jobs(|l, j| l == label && j == job);
}

/// The job is given up while its text can still be in the box: the same text asked for again is a
/// new wish, not this one.
pub fn give_up(job: &str) {
    store(|s| {
        let mut left = false;
        for p in s.map.values_mut() {
            left |= p.job.take_if(|j| j == job).is_some();
        }
        if left {
            s.save();
        }
    });
}

/// The text left here is sent for this job from now on, so it ends with it.
pub fn take_over(label: &str, job: Option<&str>) {
    store(|s| {
        if let Some(p) = s.map.get_mut(label).filter(|p| p.job.as_deref() != job) {
            p.job = job.map(String::from);
            s.save();
        }
    });
}

/// Forgets a text here that no job waits for any more.
pub fn forget_left(label: &str) {
    store(|s| {
        if s.map.get(label).is_some_and(|p| p.job.is_none()) {
            s.map.remove(label);
            s.save();
        }
    });
}

fn drop_jobs(gone: impl Fn(&str, &str) -> bool) {
    store(|s| {
        let had = s.map.len();
        s.map
            .retain(|l, p| !p.job.as_deref().is_some_and(|j| gone(l, j)));
        if s.map.len() < had && s.saved {
            s.save();
        }
    });
}

pub fn entered(label: &str) {
    store(|s| {
        if let Some(p) = s.map.get_mut(label) {
            p.entered = true;
            s.save();
        }
    });
}

pub fn forget(label: &str) {
    store(|s| {
        if s.map.remove(label).is_some() && s.saved {
            s.save();
        }
    });
}

pub fn squash(s: &str) -> String {
    let words: String = s.chars().filter(|c| c.is_alphanumeric()).collect();
    match words.is_empty() {
        true => s
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '\u{fe0f}')
            .collect(),
        false => words,
    }
}

fn long_enough(words: &str, all: &str) -> bool {
    words.chars().count() >= all.chars().count().min(HEAD)
}

// Agents show a long paste, an image path or the middle of a long text as a note in brackets.
fn pieces(typed: &str) -> Option<Vec<String>> {
    let mut out = vec![];
    let mut rest = typed;
    loop {
        let at = ["[Pasted ", "[Image ", "[...Truncated ", "[…Truncated "]
            .iter()
            .filter_map(|p| rest.find(p))
            .min();
        let Some(at) = at else {
            break;
        };
        let end = rest[at..].find(']')?;
        out.push(squash(&rest[..at]));
        rest = &rest[at + end + 1..];
    }
    if out.is_empty() {
        return None;
    }
    out.push(squash(rest));
    Some(out)
}

/// True when the box holds a text shown as a note, which looks the same for every long text.
pub fn noted(screen: &str) -> bool {
    crate::hold::input_text(screen).is_some_and(|t| pieces(&t).is_some())
}

fn is_rule(l: &str) -> bool {
    let l = l.trim();
    l.chars().count() >= 10 && l.chars().all(|c| matches!(c, '─' | '━' | '-' | '╌' | '═'))
}

pub fn ours(typed: &str, text: &str) -> bool {
    let (typed, words, all) = (typed.trim(), squash(typed), squash(text));
    if all.is_empty() || typed.is_empty() {
        return false;
    }
    if all.contains(&words) && long_enough(&words, &all) {
        return true;
    }
    let first: Vec<&str> = text.lines().take_while(|l| !is_rule(l)).collect();
    if first.len() < text.lines().count() && words == squash(&first.join("\n")) {
        return true;
    }
    let Some(parts) = pieces(typed) else {
        return false;
    };
    let (Some(head), Some(tail)) = (parts.first(), parts.last()) else {
        return false;
    };
    let mut left = match all.strip_prefix(head.as_str()) {
        Some(l) => l,
        None => return false,
    };
    for p in &parts[1..parts.len() - 1] {
        match left.find(p.as_str()) {
            Some(i) => left = &left[i + p.len()..],
            None => return false,
        }
    }
    left.ends_with(tail.as_str())
}

pub fn in_box(screen: &str, text: &str) -> bool {
    use crate::hold;
    if let Some(cmd) = text.strip_prefix('!') {
        if hold::shell_text(screen).is_some_and(|t| ours(&t, cmd)) {
            return true;
        }
    }
    let quotes: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with(hold::is_marker))
        .map(squash)
        .collect();
    let quoted = |line: &str| {
        let l = squash(line);
        quotes
            .iter()
            .any(|q| *q == l || !l.is_empty() && q.starts_with(&l))
    };
    if let Some(t) = hold::box_text(screen, false, &quoted) {
        return ours(&t, text);
    }
    let all = squash(text);
    if all.chars().count() <= TAIL {
        return false;
    }
    if let Some(t) = hold::box_text(screen, true, &quoted) {
        if ours(&t, text) {
            return true;
        }
        if squash(&t).contains(&all) {
            return false;
        }
    }
    let skip = all.chars().count() - TAIL;
    let tail: String = all.chars().skip(skip).collect();
    hold::above_footer(screen)
        .iter()
        .any(|t| squash(t).ends_with(&tail))
}

// Copies of the text in the conversation above the input box: one more than before the paste
// means the agent took it, even when a dialog hides the box.
pub fn copies(screen: &str, text: &str) -> usize {
    let all = squash(text);
    let long = all.chars().count() >= HEAD;
    crate::hold::echoes(screen)
        .iter()
        .filter(|(said, rest)| {
            squash(rest).starts_with(&all)
                || long
                    && (squash(said).contains(&all) || said.trim_start().starts_with("[Pasted "))
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "Fix the login\n\nThe button does nothing when clicked twice.";

    #[test]
    fn only_the_exact_text_or_a_visible_part_of_it_is_ours() {
        assert!(ours(
            "Fix the login The button does nothing when clicked twice.",
            TEXT
        ));
        assert!(ours("The button does nothing when clicked twice.", TEXT));
        assert!(!ours("Fix the", TEXT));
        assert!(!ours(
            "abc Fix the login The button does nothing when clicked twice.",
            TEXT
        ));
        assert!(!ours(
            "Fix the login The button does nothing when clicked twice. and more",
            TEXT
        ));
        assert!(!ours("fix the login page", "fix"));
        assert!(ours("fix", "fix"));
        assert!(!ours("", TEXT) && !ours("x", ""));
        assert!(ours("👍", "👍"));
    }

    #[test]
    fn a_note_in_brackets_stands_for_the_text_it_replaces() {
        assert!(ours("[Pasted text #1 +40 lines]", TEXT));
        assert!(!ours("[Pasted text #1 +40 lines] and more", TEXT));
        assert!(!ours("before [Pasted Content 4120 chars]", TEXT));
        assert!(ours(
            "Fix the login [...Truncated text #1 +9 lines...] clicked twice.",
            TEXT
        ));
        assert!(ours(
            "look at [Image #1] please",
            "look at /tmp/a.png please"
        ));
        assert!(!ours("[Pasted text", TEXT));
    }

    #[test]
    fn a_line_in_the_text_can_end_the_visible_box() {
        let text = format!("Title\n{}\nbody of the message", "-".repeat(20));
        assert!(ours("Title", &text));
        assert!(!ours("Titles", &text));
    }

    #[test]
    fn a_long_text_is_found_when_its_first_line_is_off_screen() {
        let rule = "─".repeat(40);
        let text: Vec<String> = (0..30)
            .map(|i| format!("line number {i} of the text"))
            .collect();
        let text = text.join("\n");
        let shown: Vec<&str> = text.lines().skip(8).collect();
        let shown = shown.join("\n");
        assert!(in_box(&format!("{shown}\n{rule}\n  footer"), &text));
        assert!(!in_box(&format!("{shown} mine\n{rule}\n  footer"), &text));
        let whole = format!("{rule}\n❯ {text}\n{rule}\n  footer");
        assert!(in_box(&whole, &text));
        let before = format!("{rule}\n❯ mine {text}\n{rule}\n  footer");
        assert!(!in_box(&before, &text));
        let codex = format!("› {text}\n\n  gpt-5 · 97% left");
        assert!(in_box(&codex, &text));
    }

    #[test]
    fn a_shell_command_is_found_behind_its_own_marker() {
        let rule = "─".repeat(40);
        let screen = format!("❯ old words\n● done\n{rule}\n! ls -la\n{rule}\n  ! for bash mode");
        assert!(in_box(&screen, "!ls -la"));
        assert!(!in_box(&screen, "!ls"));
        assert!(!in_box(&screen, "ls -la"));
    }

    #[test]
    fn a_quoted_line_of_the_text_is_not_taken_for_the_input_line() {
        let rule = "─".repeat(40);
        let text = "Address each one.\n\n1. a.txt:2\n   > two\n   Fine.";
        let old = format!("❯ {text}\n● ok\n");
        let screen = format!("{old}{rule}\n❯ {text}\n{rule}\n  footer");
        assert!(in_box(&screen, text));
        assert_eq!(copies(&screen, text), 2);
        let mine = format!("{old}{rule}\n❯ mine {text}\n{rule}\n  footer");
        assert!(!in_box(&mine, text));
        let after = format!("{old}{rule}\n❯ {text} and mine\n{rule}\n  footer");
        assert!(!in_box(&after, text));
        assert!(!in_box(&format!("{old}{rule}\n❯ \n{rule}\n  footer"), text));
    }

    #[test]
    fn a_new_copy_in_the_conversation_is_counted_and_a_question_is_not() {
        let rule = "─".repeat(40);
        let ask = "Do you want to continue?\n❯ 1. Yes\n  2. No";
        assert_eq!(copies(ask, "continue"), 0);
        assert_eq!(copies(&format!("❯ continue\n\n● ok\n{ask}"), "continue"), 1);
        let long = "[Overseer] Message from the user: one";
        let screen = format!("❯ {long}\n● ok\n❯ {long}\n● ok\n{rule}\n❯ \n{rule}");
        assert_eq!(copies(&screen, long), 2);
        assert_eq!(copies(&format!("❯ mine {long}\n{ask}"), long), 1);
    }

    #[test]
    fn a_record_belongs_to_one_process_and_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("sb-pasted-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = Pasted {
            text: TEXT.into(),
            job: Some("j".into()),
            pid: 7,
            entered: true,
            copies: 0,
            unsent: 3,
            at_ms: now_ms(),
            mark: None,
        };
        let raw = serde_json::to_string(&HashMap::from([("tmux:%9", &p)])).unwrap();
        let back: HashMap<String, Pasted> = serde_json::from_str(&raw).unwrap();
        assert_eq!(back["tmux:%9"], p);
        put("tmux:%pasted-test".into(), p.clone());
        assert_eq!(get("tmux:%pasted-test", 7), Some(p));
        assert_eq!(get("tmux:%pasted-test", 8), None);
        forget("tmux:%pasted-test");
        assert_eq!(get("tmux:%pasted-test", 7), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
