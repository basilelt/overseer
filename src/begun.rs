use crate::agents::{Agent, Transcript};
use crate::claude::GoesOn;
use crate::codex::Place;
use crate::codex::Thread;
use crate::lifecycle::Saved;
use crate::registry::Registry;
use crate::Ctx;
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, PoisonError};

const SLACK_MS: i64 = 2_000;
const SENT_MS: i64 = 3_000;
const COMPARED: usize = 200;
// `activity` cuts a first message there; the mark says that ours can go on after it.
const CUT: usize = 500;
const CUT_MARK: char = '\0';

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
    let said = said["goal"].as_str()?;
    let mut o = opening(said);
    if said.chars().count() >= CUT && o.chars().count() < COMPARED {
        o.push(CUT_MARK);
    }
    Some(o)
}

/// Whether two openings are of the same message.
pub fn same(asked: &str, said: &str) -> bool {
    match said.strip_suffix(CUT_MARK) {
        Some(start) => asked.starts_with(start),
        None => asked == said,
    }
}

/// The session a command names for itself.
pub fn session_id(argv: &[String]) -> Option<&str> {
    let mut own = argv.iter().take_while(|a| *a != "--");
    own.by_ref().find(|a| *a == "--session-id")?;
    own.next().map(String::as_str)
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
    /// In the folder where the agent works, as far as is known.
    here: bool,
    archived: bool,
}

impl Session {
    fn is(&self, asked: &Option<String>) -> bool {
        let both = asked.as_deref().zip(self.opening.as_deref());
        both.is_some_and(|(a, o)| same(a, o))
    }
}

struct Begun {
    id: String,
    cwd: Option<String>,
    started_ms: Option<i64>,
    changed_ms: i64,
    archived: bool,
}

/// The sessions on this machine, each list read once however many terminals ask.
struct Known<'a> {
    ctx: &'a Ctx<'a>,
    threads: &'a [Thread],
    since_ms: i64,
    lists: [OnceCell<Vec<Begun>>; 4],
    dirs: RefCell<HashMap<String, String>>,
}

impl Known<'_> {
    fn dir(&self, d: &str) -> String {
        let real = || {
            let p = std::fs::canonicalize(d).ok();
            p.map_or_else(|| d.to_string(), |p| p.to_string_lossy().into_owned())
        };
        let mut dirs = self.dirs.borrow_mut();
        dirs.entry(d.to_string()).or_insert_with(real).clone()
    }

    fn sessions(&self, kind: Transcript) -> &[Begun] {
        let begun = |id, cwd, started_ms, changed_ms, archived| Begun {
            id,
            cwd,
            started_ms,
            changed_ms,
            archived,
        };
        let ctx = self.ctx;
        self.lists[kind as usize].get_or_init(|| match kind {
            Transcript::Codex => {
                let ids: HashSet<&str> = self.threads.iter().map(|t| t.id.as_str()).collect();
                let new = crate::codex::written_since(&ctx.codex_dir, self.since_ms)
                    .into_iter()
                    .filter(|w| !ids.contains(w.id.as_str()))
                    .map(|w| {
                        let (cwd, at) = w.at.unzip();
                        begun(
                            w.id,
                            cwd,
                            at.or(Some(w.changed_ms)),
                            w.changed_ms,
                            w.archived,
                        )
                    });
                let listed = self.threads.iter().filter(|t| !t.headless).map(|t| {
                    let (id, cwd) = (t.id.clone(), t.cwd.clone());
                    begun(id, cwd, t.started_ms, t.activity_ms, t.archived)
                });
                listed.chain(new).collect()
            }
            Transcript::Claude => crate::claude::transcripts(&ctx.claude_dir)
                .into_iter()
                .filter(|t| !t.headless)
                .map(|t| begun(t.session_id, t.cwd, t.started_ms, t.mtime_ms, false))
                .collect(),
            Transcript::Gemini => crate::gemini::sessions(&ctx.gemini_dir)
                .into_iter()
                .map(|t| begun(t.id, t.cwd, t.started_ms, 0, false))
                .collect(),
            Transcript::Vibe => crate::vibe::sessions(&crate::vibe::home())
                .into_iter()
                .map(|t| begun(t.id, t.cwd, t.started_ms, 0, t.archived))
                .collect(),
        })
    }

    fn opening(&self, agent: &Agent, id: &str) -> Option<String> {
        let listed = || self.threads.iter().find(|t| t.id == id);
        match agent.transcript {
            Some(Transcript::Codex) => match listed() {
                Some(t) => of_codex(self.ctx, t),
                None => first_said(self.ctx, agent.id, id),
            },
            _ => first_said(self.ctx, agent.id, id),
        }
    }

    // Sessions begun since the agent of a terminal was started, here or in any other folder.
    fn since(&self, agent: &Agent, s: &Saved, place: &Place) -> Vec<Session> {
        let Some(kind) = agent.transcript else {
            return vec![];
        };
        let started = |b: &&Begun| b.started_ms.is_some_and(|at| at + SLACK_MS >= s.created_ms);
        self.sessions(kind)
            .iter()
            .filter(started)
            .filter_map(|b| {
                // A file that was only just created does not say its folder yet.
                let here = b
                    .cwd
                    .as_deref()
                    .is_none_or(|c| place.holds(&self.ctx.codex_dir, &self.dir(c)));
                // Saved without the time it was started, every session there is would count.
                (here || s.created_ms > 0).then(|| Session {
                    opening: self.opening(agent, &b.id),
                    id: b.id.clone(),
                    here,
                    archived: b.archived,
                })
            })
            .collect()
    }

    /// Whether a message was sent to the session that a Claude command goes on with.
    fn went_on(&self, s: &Saved, place: &Place, with: &GoesOn) -> bool {
        let sessions = self.sessions(Transcript::Claude).iter();
        let mut changed = sessions.filter(|b| b.changed_ms >= s.created_ms);
        changed.any(|b| match with {
            GoesOn::With(id) => b.id == *id,
            GoesOn::Last => {
                let cwd = b.cwd.as_deref();
                cwd.is_some_and(|c| place.holds(&self.ctx.codex_dir, &self.dir(c)))
            }
        })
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

// What a task was told can go on after its text. In another folder only the words tell.
fn may_be(asked: &Option<String>, found: &Session) -> bool {
    match (asked, &found.opening) {
        (Some(a), Some(o)) => o.starts_with(a.as_str()) || found.is(asked),
        _ => found.here,
    }
}

fn resumed(s: &mut Saved, agent: &Agent, id: &str) {
    s.flags = s.launch.split_off(1);
    s.launch = vec![];
    s.agent = Some(agent.id.to_string());
    s.session = Some(id.to_string());
}

/// Finds the session of each terminal that was not matched with one before the daemon stopped, and
/// takes the prompt out of its command unless nothing at all says that the agent got it. Returns
/// the terminals whose agent did begin a session, which must not be started again.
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
    let started = saved.iter().filter(|s| unmatched(s)).map(|s| s.created_ms);
    let known = Known {
        ctx,
        threads,
        since_ms: started.min().unwrap_or(0),
        lists: Default::default(),
        dirs: RefCell::default(),
    };
    let places: Vec<Place> = saved
        .iter()
        .map(|s| match crate::codex::place(&s.launch, &s.cwd) {
            Place::Dir(d) => Place::Dir(known.dir(&d)),
            tree => tree,
        })
        .collect();
    let unsent: Vec<bool> = saved
        .iter()
        .map(|s| crate::deliver::never_typed(&s.id))
        .collect();
    let twin = |i: usize| {
        let same = |j: usize| !unsent[j] && asks[j] == asks[i] && places[j] == places[i];
        asks[i].is_some() && (0..asks.len()).any(|j| j != i && same(j))
    };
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
        let shown = std::mem::take(&mut s.shown);
        let named = session_id(&launch).filter(|_| s.task_id.is_none());
        if let (Some(id), Some(_), false) = (named, agent.transcript, s.launch.is_empty()) {
            let (cc, cx, gm) = (&ctx.claude_dir, &ctx.codex_dir, &ctx.gemini_dir);
            if crate::activity::find_transcript(cc, cx, gm, agent.id, id).is_none() {
                if s.unstarted || s.line_id.is_none() {
                    s.shown = shown;
                    s.launch = launch;
                }
            } else if s.agent.is_none() {
                taken.insert(id.to_string());
                resumed(s, agent, id);
            }
            continue;
        }
        let told = asks[i].is_some() || s.told || crate::codex::forks(&launch);
        if s.agent.is_some() || s.launch.is_empty() || !told || unsent[i] {
            continue;
        }
        if crate::codex::remote(&launch) {
            begun.insert(s.id.clone());
            continue;
        }
        let on = Some(agent.id == crate::agents::CLAUDE)
            .filter(|c| *c && !launch.iter().any(|a| a == "--fork-session"))
            .and_then(|_| crate::claude::goes_on(&launch));
        if let Some(on) = on {
            if s.line_id.is_none() && !known.went_on(s, &places[i], &on) {
                s.launch = launch;
                continue;
            }
            begun.insert(s.id.clone());
            s.launch
                .retain(|a| !matches!(a.as_str(), "-c" | "--continue" | "-r" | "--resume"));
            match on {
                GoesOn::With(id) => {
                    s.launch.retain(|a| !a.starts_with("--resume="));
                    resumed(s, agent, &id);
                }
                GoesOn::Last => choose(s, agent),
            }
            continue;
        }
        let found = known.since(agent, s, &places[i]);
        let mine: Vec<&Session> = found.iter().filter(|f| f.is(&asks[i])).collect();
        // Saved by an older version, without the time it was started: nothing is certain.
        match mine[..] {
            [f] if s.created_ms > 0
                && f.here
                && !f.archived
                && !twin(i)
                && !taken.contains(&f.id) =>
            {
                taken.insert(f.id.clone());
                resumed(s, agent, &f.id);
            }
            _ => open.push((i, agent, launch, shown, found)),
        }
    }
    for (i, agent, launch, shown, mut found) in open {
        let s = &mut saved[i];
        found.retain(|f| !taken.contains(&f.id) && may_be(&asks[i], f));
        let dated = s.created_ms > 0;
        // A line is given to it when its session is found, which can be archived or deleted since.
        let matched = s.line_id.is_some() && (s.task_id.is_none() || agent.session.is_none());
        let sure = matched || found.iter().any(|f| f.is(&asks[i]));
        if sure || (dated && !found.is_empty()) {
            begun.insert(s.id.clone());
            choose(s, agent);
        } else if dated && s.task_id.is_none() && crate::agents::prompt_of(&launch).is_some() {
            // Both agents write a session down before they work on its first message.
            s.shown = shown;
            s.launch = launch;
        }
    }
    (saved, begun)
}

fn choose(s: &mut Saved, agent: &Agent) {
    let choose = crate::agents::choose_session(&s.launch[0], agent, &s.launch[1..]);
    s.launch = choose.unwrap_or_else(|| s.launch.clone());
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
    fn a_first_message_that_was_cut_is_compared_as_far_as_it_goes() {
        let cut = format!("{}{CUT_MARK}", opening("wide words"));
        assert!(same(&opening("wide words and more"), &cut));
        assert!(!same(&opening("other words"), &cut));
        assert!(!same(
            &opening("wide words and more"),
            &opening("wide words")
        ));
    }

    #[test]
    fn a_command_can_name_its_own_session() {
        let id = |c: &str| {
            let a: Vec<String> = c.split(' ').map(str::to_string).collect();
            session_id(&a).map(str::to_string)
        };
        assert_eq!(id("claude --session-id x hello").as_deref(), Some("x"));
        assert_eq!(id("claude -- --session-id x"), None);
        assert_eq!(id("claude hello"), None);
    }

    #[test]
    fn a_session_with_other_first_words_is_not_the_one_of_a_task() {
        let found = |o: Option<&str>| Session {
            id: "s".into(),
            opening: o.map(opening),
            here: true,
            archived: false,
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
        let away = |o| Session {
            here: false,
            ..found(o)
        };
        assert!(may_be(&asked, &away(Some("tidy the menu"))));
        assert!(!may_be(&asked, &away(None)) && !may_be(&None, &away(Some("tidy the menu"))));
    }
}
