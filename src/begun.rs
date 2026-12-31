use crate::agents::{Agent, Transcript};
use crate::codex::Thread;
use crate::lifecycle::Saved;
use crate::registry::Registry;
use crate::Ctx;
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, PoisonError};

const SLACK_MS: i64 = 2_000;
const SENT_MS: i64 = 3_000;
const COMPARED: usize = 200;

/// The start of a first message, the same whether read from a command, a task or a session.
pub fn opening(text: &str) -> String {
    let clean = crate::naming::clean_prompt(text);
    let clean = clean.as_deref().unwrap_or(text);
    let words = clean.chars().filter(|c| !c.is_whitespace());
    words.take(COMPARED).collect()
}

fn first_said(ctx: &Ctx, agent: &str, session: &str) -> Option<String> {
    let path = crate::activity::find_transcript(
        &ctx.claude_dir,
        &ctx.codex_dir,
        &ctx.gemini_dir,
        agent,
        session,
    )?;
    let said = crate::activity::activity(agent, &path, None)?;
    said["goal"].as_str().map(opening)
}

// Every scan asks for them again, and the first message of a session never changes.
const KNOWN_MAX: usize = 20_000;
static KNOWN: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

pub fn of_codex(ctx: &Ctx, t: &Thread) -> Option<String> {
    if let Some(f) = &t.first {
        return Some(opening(f));
    }
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(o) = known().get(&t.id) {
        return Some(o.clone());
    }
    let said = first_said(ctx, crate::agents::CODEX, &t.id)?;
    let mut known = known();
    if known.len() >= KNOWN_MAX {
        known.clear();
    }
    known.insert(t.id.clone(), said.clone());
    Some(said)
}

/// What a terminal shows, without its control sequences and blanks.
pub fn letters(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let mut out = String::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.extend((!c.is_whitespace() && !c.is_control()).then_some(c));
            continue;
        }
        match it.next() {
            Some('[') => {
                it.find(|c| ('@'..='~').contains(c));
            }
            Some(']' | 'P' | '_' | '^') => {
                while let Some(c) = it.next() {
                    if c == '\x07' || (c == '\x1b' && it.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            Some('(' | ')') => {
                it.next();
            }
            _ => {}
        }
    }
    out
}

/// Whether the last message of a session is the one just sent in a terminal, where it is shown.
pub fn sent_in(ctx: &Ctx, t: &Thread, sent_ms: i64, shown: impl Fn(&str) -> bool) -> bool {
    let path = crate::activity::find_transcript(
        &ctx.claude_dir,
        &ctx.codex_dir,
        &ctx.gemini_dir,
        crate::agents::CODEX,
        &t.id,
    );
    path.and_then(|p| crate::activity::codex_prompt(&p))
        .is_some_and(|(at, text)| (at - sent_ms).abs() <= SENT_MS && shown(&text))
}

struct Session {
    id: String,
    opening: Option<String>,
}

// Sessions begun in the folder of a terminal since its agent was started.
fn since(ctx: &Ctx, threads: &[Thread], agent: &Agent, s: &Saved) -> Vec<Session> {
    let here = |cwd: &Option<String>, started: Option<i64>| {
        started.is_some_and(|at| at + SLACK_MS >= s.created_ms)
            && cwd
                .as_deref()
                .is_some_and(|c| crate::util::same_dir(c, &s.cwd))
    };
    let read = |id: String| Session {
        opening: first_said(ctx, agent.id, &id),
        id,
    };
    match agent.transcript {
        Some(Transcript::Codex) => {
            let listed = threads
                .iter()
                .filter(|t| !t.headless && !t.archived && here(&t.cwd, t.started_ms))
                .map(|t| Session {
                    id: t.id.clone(),
                    opening: of_codex(ctx, t),
                });
            let new = crate::codex::written_since(&ctx.codex_dir, s.created_ms)
                .into_iter()
                .filter(|(id, _)| threads.iter().all(|t| t.id != *id))
                .filter(|(_, at)| {
                    at.as_ref()
                        .is_none_or(|(cwd, ms)| here(&Some(cwd.clone()), Some(*ms)))
                })
                .map(|(id, _)| read(id));
            listed.chain(new).collect()
        }
        Some(Transcript::Claude) => crate::claude::transcripts(&ctx.claude_dir)
            .into_iter()
            .filter(|t| !t.headless && here(&t.cwd, t.started_ms))
            .map(|t| read(t.session_id))
            .collect(),
        Some(Transcript::Gemini) => crate::gemini::sessions(&ctx.gemini_dir)
            .into_iter()
            .filter(|t| here(&t.cwd, t.started_ms))
            .map(|t| read(t.id))
            .collect(),
        Some(Transcript::Vibe) => crate::vibe::sessions(&crate::vibe::home())
            .into_iter()
            .filter(|t| !t.archived && here(&t.cwd, t.started_ms))
            .map(|t| read(t.id))
            .collect(),
        None => vec![],
    }
}

fn unmatched(s: &Saved) -> bool {
    s.agent.is_none() && !s.launch.is_empty()
}

fn asked(reg: &Registry, s: &Saved) -> Option<String> {
    if let Some(p) = crate::agents::prompt_of(&s.launch) {
        return Some(opening(&p));
    }
    if let Some(f) = crate::first::get(&s.id) {
        return Some(opening(&f.text));
    }
    let t = crate::tasks::get(reg, s.task_id.as_deref()?).ok()?;
    Some(opening(&format!("{}\n\n{}", t.title, t.description)))
}

// What a task was told can go on after its text.
fn may_be(asked: &Option<String>, found: &Session) -> bool {
    match (asked, &found.opening) {
        (Some(a), Some(o)) => o.starts_with(a.as_str()),
        _ => true,
    }
}

/// Finds the session of each terminal that was not matched with one before the daemon stopped, and
/// takes the prompt out of its command when the agent has it already. Returns the terminals whose
/// agent did begin a session, which must not be started again.
pub fn settle(
    ctx: &Ctx,
    reg: &Registry,
    threads: &[Thread],
    mut saved: Vec<Saved>,
) -> (Vec<Saved>, HashSet<String>) {
    let mut taken: HashSet<String> = saved.iter().filter_map(|s| s.session.clone()).collect();
    let asks: Vec<Option<String>> = saved
        .iter()
        .map(|s| unmatched(s).then(|| asked(reg, s)).flatten())
        .collect();
    let twin = |i: usize| {
        (0..saved.len()).any(|j| {
            j != i
                && asks[i].is_some()
                && asks[j] == asks[i]
                && crate::util::same_dir(&saved[j].cwd, &saved[i].cwd)
        })
    };
    let twins: Vec<bool> = (0..saved.len()).map(twin).collect();
    let mut begun = HashSet::new();
    let mut open = vec![];
    for (i, s) in saved.iter_mut().enumerate() {
        let Some(agent) = crate::agents::of_launch_argv(&s.launch) else {
            continue;
        };
        if crate::agents::chooses_session(&s.launch) {
            begun.insert(s.id.clone());
            continue;
        }
        let launch = std::mem::take(&mut s.launch);
        s.launch = crate::agents::without_prompt(&launch);
        let told = asks[i].is_some() || s.told || crate::codex::forks(&launch);
        if s.agent.is_some() || s.launch.is_empty() || !told {
            continue;
        }
        let found = since(ctx, threads, agent, s);
        let mine = |f: &&Session| asks[i].is_some() && f.opening == asks[i];
        let mine: Vec<&String> = found.iter().filter(mine).map(|f| &f.id).collect();
        // Saved by an older version, without the time it was started: nothing is certain.
        match mine[..] {
            [id] if s.created_ms > 0 && !twins[i] && !taken.contains(id) => {
                s.flags = s.launch.split_off(1);
                s.launch = vec![];
                s.agent = Some(agent.id.to_string());
                s.session = Some(id.clone());
                taken.insert(id.clone());
            }
            _ => open.push((i, agent, launch, found)),
        }
    }
    for (i, agent, launch, mut found) in open {
        let s = &mut saved[i];
        found.retain(|f| !taken.contains(&f.id) && may_be(&asks[i], f));
        let dated = s.created_ms > 0;
        let sure = found
            .iter()
            .any(|f| f.opening.is_some() && f.opening == asks[i]);
        if sure || (dated && !found.is_empty()) {
            begun.insert(s.id.clone());
            let choose = crate::agents::choose_session(&s.launch[0], agent, &s.launch[1..]);
            s.launch = choose.unwrap_or_else(|| s.launch.clone());
        } else if dated && s.task_id.is_none() && crate::agents::prompt_of(&launch).is_some() {
            // Both agents write a session down before they work on its first message.
            s.launch = launch;
        }
    }
    (saved, begun)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_can_be_read_is_left_of_the_output_of_a_terminal() {
        let out = "\x1b[2J\x1b]0;a title\x07\x1b[38;5;244m›\x1b[0m go \x1b]8;;http://x\x1b\\on\r\n\x1b(Bnow\x1b[5;1Hé";
        assert_eq!(letters(out.as_bytes()), "›goonnowé");
        assert_eq!(letters(b"cut \x1b]0;off"), "cut");
        assert_eq!(letters(b"cut \x1b["), "cut");
    }

    #[test]
    fn a_session_with_other_first_words_is_not_the_one_of_a_task() {
        let found = |o: Option<&str>| Session {
            id: "s".into(),
            opening: o.map(opening),
        };
        let asked = Some(opening("tidy the menu"));
        assert!(may_be(&asked, &found(None)));
        assert!(may_be(&asked, &found(Some("tidy the menu"))));
        assert!(may_be(
            &asked,
            &found(Some("tidy the menu\n\nMessages received"))
        ));
        assert!(!may_be(&asked, &found(Some("something else"))));
        assert!(may_be(&None, &found(Some("something else"))));
    }
}
