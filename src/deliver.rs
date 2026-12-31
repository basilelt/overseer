use crate::agents::{self, Agent};
use crate::first::{self, First};
use crate::pasted::{self, Pasted};
use crate::term::{self, Term};
use crate::tmux::Tmux;
use crate::util::now_ms;
use crate::Line;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const SILENCE_MS: i64 = 1500;
pub const PASTE_SETTLE: Duration = Duration::from_millis(300);
const ANSWER_GAP: Duration = Duration::from_millis(200);
const CONFIRM_POLL: Duration = Duration::from_millis(200);
const CLAIM_WAIT: Duration = Duration::from_millis(1500);
const REDRAW_WAIT: Duration = Duration::from_millis(700);
const LAND_WAIT: Duration = Duration::from_secs(3);
const STALL_MS: i64 = 300_000;
const REPASTE_MS: i64 = 10_000;
const PLACEHOLDERS: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum StartupPrompt {
    AnswerForUser,
    #[default]
    WaitForUser,
}

#[derive(Default)]
struct Gate {
    active: usize,
    paused: bool,
}

static GATE: Mutex<Gate> = Mutex::new(Gate {
    active: 0,
    paused: false,
});
static LEFT: Condvar = Condvar::new();

fn gate() -> MutexGuard<'static, Gate> {
    GATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Held from the first key of a delivery until its result is stored, so that an upgrade, which
/// ends every thread, does not cut it in two.
pub struct Active(());

pub fn active() -> Result<Active, SendError> {
    let mut g = gate();
    if g.paused {
        return Err(SendError::NotReady(UPDATING));
    }
    g.active += 1;
    Ok(Active(()))
}

impl Drop for Active {
    fn drop(&mut self) {
        gate().active -= 1;
        LEFT.notify_all();
    }
}

/// Lets no delivery start and waits for those that did. False when one is still running.
pub fn pause(limit: Duration) -> bool {
    let mut g = gate();
    g.paused = true;
    let (g, _) = LEFT
        .wait_timeout_while(g, limit, |g| g.active > 0)
        .unwrap_or_else(|e| e.into_inner());
    g.active == 0
}

pub fn unpause() {
    gate().paused = false;
}

#[derive(Clone)]
pub enum Channel {
    Term(Arc<Term>),
    Pane(String),
}

impl Channel {
    pub fn label(&self) -> String {
        match self {
            Channel::Term(t) => format!("term:{}", t.info().id),
            Channel::Pane(p) => format!("tmux:{p}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NotIdle {
    NeedsInput,
    Busy,
    Settling,
}

#[derive(Clone, Copy, Default)]
pub struct Rules {
    pub settle_panes: bool,
    pub require_output: bool,
}

fn live(t: Arc<Term>) -> Option<Arc<Term>> {
    (!t.exited()).then_some(t)
}

pub fn line_term(l: &Line) -> Option<Arc<Term>> {
    l.term_id
        .as_deref()
        .and_then(term::get)
        .and_then(live)
        .or_else(|| {
            term::all()
                .into_iter()
                .find(|t| !t.exited() && t.info().line_id.as_deref() == Some(l.id.as_str()))
        })
}

pub fn channel(l: &Line) -> Option<Channel> {
    match (line_term(l), &l.pane) {
        (Some(t), _) => Some(Channel::Term(t)),
        (None, Some(p)) => Some(Channel::Pane(p.clone())),
        (None, None) => None,
    }
}

fn typed_in_prompt(t: &Arc<Term>) -> bool {
    let (screen, ch) = (t.grid().ansi(), Channel::Term(t.clone()));
    let agent = term_agent(t).or_else(|| seen(&ch).and_then(|s| agents::get(s.agent)));
    let typed = match agent {
        Some(a) if !a.reads_box => has_draft(&ch, a, &screen),
        _ => crate::hold::input_text(&screen).is_some_and(|s| !s.is_empty()),
    };
    typed && !left_over(&ch, &screen)
}

static SCREENS: Mutex<Option<HashMap<String, u64>>> = Mutex::new(None);

pub fn not_idle(
    l: Option<&Line>,
    ch: &Channel,
    tmux: Option<&Tmux>,
    rules: Rules,
) -> Option<NotIdle> {
    if let Some(l) = l {
        if l.needs_input {
            return Some(NotIdle::NeedsInput);
        }
        if l.busy_known && l.busy {
            return Some(NotIdle::Busy);
        }
        if l.busy_known {
            return match ch {
                Channel::Term(t) if typed_in_prompt(t) => Some(NotIdle::Busy),
                _ => None,
            };
        }
    }
    match ch {
        Channel::Term(t) => {
            let last = t.last_output_ms();
            if last == 0 && rules.require_output {
                return Some(NotIdle::Settling);
            }
            (last > 0 && now_ms() - last < SILENCE_MS).then_some(NotIdle::Busy)
        }
        Channel::Pane(p) if rules.settle_panes => {
            let h = tmux
                .and_then(|t| t.capture(p))
                .map(|s| crate::review::diff::fnv(s.as_bytes()));
            let mut g = SCREENS.lock().unwrap_or_else(|e| e.into_inner());
            let m = g.get_or_insert_with(HashMap::new);
            if m.len() >= 1024 {
                m.clear();
            }
            let prev = h.and_then(|h| m.insert(p.clone(), h));
            (h.is_none() || prev != h).then_some(NotIdle::Settling)
        }
        Channel::Pane(_) => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendError {
    NotReady(&'static str),
    Failed(String),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SendError::NotReady(why) => f.write_str(why),
            SendError::Failed(e) => f.write_str(e),
        }
    }
}

impl From<SendError> for (u16, String) {
    fn from(e: SendError) -> Self {
        match e {
            SendError::NotReady(why) => (409, why.into()),
            SendError::Failed(e) => (500, e),
        }
    }
}

pub const GONE: &str = "the agent is not running any more: resume its session first";
pub const ASKING: &str = "the agent is waiting for your answer: answer it in its terminal first";
pub const BOX_FULL: &str =
    "the agent's input box already has text: send or clear it in its terminal first";
pub const NO_BOX: &str =
    "the agent is not showing its input box (it is starting or a dialog is open): check its terminal";
pub const SUSPENDED: &str =
    "the agent does not have the terminal (stopped with Ctrl+Z, or another program is open): bring it back first";
pub const UPDATING: &str = "Overseer is updating: try again in a moment";
const NOT_TAKEN: &str =
    "the text is in the agent's input box but was not sent: press Enter in its terminal";
const SENDING: &str =
    "the agent is still taking an earlier message or its first prompt: try again once it has it";

#[derive(Clone, PartialEq, Debug)]
struct Seen {
    line: String,
    term: Option<String>,
    pane: Option<String>,
    agent: &'static str,
    pid: u32,
    asking: bool,
}

static SEEN: Mutex<Vec<Seen>> = Mutex::new(vec![]);

pub fn observe(lines: &[Line]) {
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = lines
        .iter()
        .filter_map(|l| {
            Some(Seen {
                line: l.id.clone(),
                term: l.term_id.clone(),
                pane: l.pane.clone(),
                agent: l.agent,
                pid: l.pid?,
                asking: l.needs_input,
            })
        })
        .collect();
}

fn seen(ch: &Channel) -> Option<Seen> {
    let g = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    match ch {
        Channel::Term(t) => {
            let i = t.info();
            g.iter()
                .find(|s| s.term.as_deref() == Some(i.id.as_str()))
                .or_else(|| g.iter().find(|s| i.line_id.as_ref() == Some(&s.line)))
        }
        Channel::Pane(p) => g.iter().find(|s| s.pane.as_ref() == Some(p)),
    }
    .cloned()
}

fn asking(ch: &Channel) -> bool {
    seen(ch).is_some_and(|s| s.asking)
}

// The agent that runs in the pane, and whether it reads what is typed there.
fn agent_in_pane(tmux: &Tmux, pane: &str) -> Option<(&'static Agent, bool)> {
    use crate::procs::{Probe, System};
    let top: u32 = tmux
        .run(&["display-message", "-p", "-t", pane, "#{pane_pid}"])?
        .trim()
        .parse()
        .ok()?;
    let under = |mut pid: u32| {
        (0..8).any(|_| {
            if pid == top {
                return true;
            }
            pid = System.ppid(pid).unwrap_or(0);
            pid == top
        })
    };
    let mut stopped = None;
    for (pid, argv) in System.list() {
        let Some(a) = agents::AGENTS.iter().filter(|a| a.coding()).find(|a| {
            argv.iter()
                .take(2)
                .any(|x| agents::runs_as(a.id, x) || agents::base(x) == a.bin)
        }) else {
            continue;
        };
        if !under(pid) {
            continue;
        }
        if crate::procs::in_foreground(pid) != Some(false) {
            return Some((a, true));
        }
        stopped = Some((a, false));
    }
    stopped
}

// A paused session keeps its agent's name while its terminal runs the screen that resumes it.
fn term_agent(t: &Term) -> Option<&'static Agent> {
    let i = t.info();
    i.agent
        .as_deref()
        .and_then(agents::get)
        .filter(|a| a.coding() && agents::of_launch_argv(&i.cmd).is_some())
}

fn recipient(ch: &Channel, tmux: Option<&Tmux>) -> Result<Option<&'static Agent>, SendError> {
    let gone = Err(SendError::NotReady(GONE));
    match ch {
        Channel::Term(t) => {
            if t.exited() {
                return gone;
            }
            if let Some(a) = term_agent(t) {
                return Ok(Some(a));
            }
            use crate::procs::{Probe, System};
            match seen(ch) {
                Some(s) if System.info(s.pid).is_some() => {
                    match crate::procs::in_foreground(s.pid) {
                        Some(false) => Err(SendError::NotReady(SUSPENDED)),
                        _ => Ok(agents::get(s.agent)),
                    }
                }
                None if t.info().line_id.is_none() && t.info().agent.is_none() => Ok(None),
                _ => gone,
            }
        }
        Channel::Pane(p) => {
            let tmux = tmux.ok_or(SendError::Failed("tmux is not available".into()))?;
            match agent_in_pane(tmux, p) {
                Some((a, true)) => Ok(Some(a)),
                Some((_, false)) => Err(SendError::NotReady(SUSPENDED)),
                None => gone,
            }
        }
    }
}

fn shown(ch: &Channel, tmux: Option<&Tmux>) -> String {
    match ch {
        Channel::Term(t) => t.grid().ansi(),
        Channel::Pane(p) => tmux.and_then(|t| t.capture(p)).unwrap_or_default(),
    }
}

fn blocked(a: &Agent, screen: &str) -> Option<&'static str> {
    if !a.reads_box {
        return crate::hold::menu_open(screen).then_some(ASKING);
    }
    match crate::hold::input_text(screen) {
        Some(t) if t.is_empty() => None,
        Some(t) if crate::hold::numbered(&t) => Some(ASKING),
        Some(_) => Some(BOX_FULL),
        None => Some(NO_BOX),
    }
}

fn landed(a: &Agent, screen: &str, text: &str) -> bool {
    match a.reads_box {
        true => pasted::in_box(screen, text),
        false => pasted::in_box(screen, text) || !crate::hold::menu_open(screen),
    }
}

fn pid(ch: &Channel) -> u32 {
    match ch {
        Channel::Term(t) => t.info().pid,
        Channel::Pane(_) => seen(ch).map_or(0, |s| s.pid),
    }
}

fn unsent(ch: &Channel) -> Option<usize> {
    match ch {
        Channel::Term(t) => t.unsent(),
        Channel::Pane(_) => None,
    }
}

fn mark(ch: &Channel, screen: &str) -> u64 {
    match ch {
        Channel::Term(t) => t.written(),
        Channel::Pane(_) => crate::review::diff::fnv(screen.as_bytes()),
    }
}

fn left_over(ch: &Channel, screen: &str) -> bool {
    pasted::get(&ch.label(), pid(ch)).is_some_and(|p| pasted::in_box(screen, &p.text))
}

static HINTS: Mutex<Vec<(&'static str, String)>> = Mutex::new(vec![]);

// The hint an agent shows in an empty input box is not always dim. What the box holds while
// nothing was typed is that hint, so it is remembered and not taken for a draft later.
fn has_draft(ch: &Channel, a: &Agent, screen: &str) -> bool {
    let typed = crate::hold::input_text(screen);
    let loose = matches!(ch, Channel::Term(t) if t.unsent_loose());
    let mut hints = HINTS.lock().unwrap_or_else(|e| e.into_inner());
    match (unsent(ch), typed) {
        (_, Some(t)) if t.is_empty() => false,
        (_, Some(t)) if loose => !hints.iter().any(|h| h.0 == a.id && h.1 == t),
        (Some(0), Some(t)) => {
            if !hints.iter().any(|h| h.0 == a.id && h.1 == t) {
                if hints.len() >= PLACEHOLDERS {
                    hints.remove(0);
                }
                hints.push((a.id, t));
            }
            false
        }
        (Some(n), Some(t)) => {
            let shown = t.chars().filter(|c| !c.is_whitespace()).count();
            (n > 2 || shown == n) && !hints.iter().any(|h| h.0 == a.id && h.1 == t)
        }
        (Some(n), None) => n > 2,
        (None, _) => false,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Paste,
    Enter,
    Done,
}

// `job` names a delivery that is tried again until it goes through. The same text sent again
// without it is a new wish of the user, so it is not taken for the earlier one.
fn next_step(
    ch: &Channel,
    a: &Agent,
    screen: &str,
    text: &str,
    job: Option<&str>,
) -> Result<Step, &'static str> {
    let before = pasted::get(&ch.label(), pid(ch));
    let (same, other) = match before {
        Some(p) if p.text == text => (Some(p), None),
        p => (None, p),
    };
    let again = same
        .as_ref()
        .is_some_and(|p| job.is_some() && p.job.as_deref() == job);
    if !a.reads_box {
        let in_box = same.is_some() && pasted::in_box(screen, text);
        if asking(ch) || crate::hold::menu_open(screen) && !in_box {
            return Err(ASKING);
        }
        return match (same, unsent(ch)) {
            (Some(p), None) => Ok(match crate::hold::input_text(screen) {
                Some(_) if in_box => Step::Enter,
                Some(_) if again && p.entered => Step::Done,
                Some(_) => Step::Paste,
                None => Step::Enter,
            }),
            (Some(p), Some(n)) if n == p.unsent && n > 0 => Ok(Step::Enter),
            (Some(p), Some(0)) if again && (p.entered || p.mark.is_none() && p.unsent > 0) => {
                Ok(Step::Done)
            }
            (Some(_), Some(n)) if n > 0 => Err(BOX_FULL),
            _ if has_draft(ch, a, screen) => Err(BOX_FULL),
            _ => Ok(Step::Paste),
        };
    }
    let now = mark(ch, screen);
    let moved = |p: &Pasted| p.mark != Some(now);
    let age = |p: &Pasted| now_ms() - p.at_ms;
    let empty = crate::hold::input_text(screen).as_deref() == Some("");
    if let Some(p) = same {
        if pasted::in_box(screen, text) {
            return match undisturbed(ch, &p) || !pasted::noted(screen) {
                true => Ok(Step::Enter),
                false => Err(BOX_FULL),
            };
        }
        if empty {
            let taken = moved(&p) && pasted::copies(screen, text) > p.copies;
            return match p.entered {
                _ if taken => Ok(Step::Done),
                true if again => Ok(Step::Done),
                false if !moved(&p) && age(&p) < STALL_MS => Err(SENDING),
                false if again && age(&p) < REPASTE_MS => Err(SENDING),
                _ => Ok(Step::Paste),
            };
        }
    }
    if other.is_some_and(|p| empty && !p.entered && !moved(&p) && age(&p) < STALL_MS) {
        return Err(SENDING);
    }
    blocked(a, screen).map_or(Ok(Step::Paste), Err)
}

// Whether nothing was typed in the terminal since the text was put there.
fn undisturbed(ch: &Channel, p: &Pasted) -> bool {
    unsent(ch).is_none_or(|n| n == p.unsent || p.entered && n == 0)
}

struct Busy(String);

static TYPING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

impl Busy {
    fn claim(ch: &Channel) -> Option<Busy> {
        let label = ch.label();
        let free = TYPING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(HashSet::new)
            .insert(label.clone());
        free.then(|| Busy(label))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        let mut g = TYPING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = g.as_mut() {
            s.remove(&self.0);
        }
    }
}

pub fn held(ch: &Channel, tmux: Option<&Tmux>) -> Option<SendError> {
    let a = match recipient(ch, tmux) {
        Ok(a) => a?,
        Err(e) => return Some(e),
    };
    let screen = shown(ch, tmux);
    if !a.reads_box && asking(ch) {
        return Some(SendError::NotReady(ASKING));
    }
    if left_over(ch, &screen) {
        return Some(SendError::NotReady(NOT_TAKEN));
    }
    if !a.reads_box && has_draft(ch, a, &screen) {
        return Some(SendError::NotReady(BOX_FULL));
    }
    blocked(a, &screen).map(SendError::NotReady)
}

/// Why a text that waits its turn cannot be typed yet, at the cost of one look at the screen.
pub fn still_held(ch: &Channel, tmux: Option<&Tmux>) -> Option<&'static str> {
    match held(ch, tmux) {
        Some(SendError::NotReady(why)) if why != NOT_TAKEN => Some(why),
        _ => None,
    }
}

pub fn send(ch: &Channel, text: &str, tmux: Option<&Tmux>, buffer: &str) -> Result<(), SendError> {
    Claim::take(ch)?.send(text, tmux, buffer, None)
}

pub fn send_job(
    ch: &Channel,
    text: &str,
    tmux: Option<&Tmux>,
    buffer: &str,
    job: &str,
) -> Result<(), SendError> {
    Claim::take(ch)?.send(text, tmux, buffer, Some(job))
}

pub struct Claim {
    ch: Channel,
    _busy: Busy,
}

impl Claim {
    pub fn take(ch: &Channel) -> Result<Claim, SendError> {
        let begin = Instant::now();
        loop {
            if let Some(busy) = Busy::claim(ch) {
                return Ok(Claim {
                    ch: ch.clone(),
                    _busy: busy,
                });
            }
            if begin.elapsed() >= CLAIM_WAIT {
                return Err(SendError::NotReady(SENDING));
            }
            std::thread::sleep(CLAIM_WAIT / 10);
        }
    }

    pub fn send(
        &self,
        text: &str,
        tmux: Option<&Tmux>,
        buffer: &str,
        job: Option<&str>,
    ) -> Result<(), SendError> {
        let who = recipient(&self.ch, tmux)?;
        type_in(&self.ch, who, text, tmux, buffer, job, None)
    }
}

fn type_in(
    ch: &Channel,
    who: Option<&'static Agent>,
    text: &str,
    tmux: Option<&Tmux>,
    buffer: &str,
    job: Option<&str>,
    startup: Option<bool>,
) -> Result<(), SendError> {
    let _active = active()?;
    let r = put_and_enter(ch, who, text, tmux, buffer, job, startup);
    // A daemon that ends before it wrote down that a job is delivered must leave a trace of it.
    let kept = r.is_ok() && job.is_some();
    if !kept && !matches!(&r, Err(SendError::NotReady(_))) {
        pasted::forget(&ch.label());
    }
    r
}

/// The task that a text left in this terminal was for has moved on: the same text sent later is new.
pub fn forget_left(term: &str) {
    if let Some(t) = term::get(term) {
        let ch = Channel::Term(t);
        if let Some(_busy) = Busy::claim(&ch) {
            pasted::forget_left(&ch.label());
        }
    }
}

/// A text the agent took just before the last daemon ended, which could not write it down, counts
/// as delivered.
pub fn settle_taken(term: &str, agent: Option<&Agent>, transcript: Option<&Path>) {
    let Some(p) = pasted::last(&format!("term:{term}")) else {
        return;
    };
    let Some(job) = p.job.filter(|j| j != FIRST) else {
        return;
    };
    let got = match agent.and_then(|a| a.transcript) {
        // The Enter is written down after it is pressed, so the transcript counts for more.
        Some(_) => transcript.is_some_and(|t| first::said(t, &p.text, p.at_ms, true)),
        None => agent.is_some() && p.entered,
    };
    if !got && !p.entered {
        return;
    }
    settled(job, got);
}

/// The same for an agent whose session is not known: nothing can say that it missed an Enter.
pub fn settle_unknown(term: &str) {
    let last = pasted::last(&format!("term:{term}")).filter(|p| p.entered);
    if let Some(job) = last.and_then(|p| p.job).filter(|j| j != FIRST) {
        settled(job, true);
    }
}

fn settled(job: String, got: bool) {
    if let (true, Some(dir)) = (got, first::dir()) {
        crate::task_agents::typed(&dir, std::slice::from_ref(&job));
    }
    pasted::done(&job);
}

// The agent can open a dialog between the paste and the Enter, and an Enter would answer it.
// `startup` is set for a first prompt, and says whether the agent showed its input box.
fn put_and_enter(
    ch: &Channel,
    who: Option<&'static Agent>,
    text: &str,
    tmux: Option<&Tmux>,
    buffer: &str,
    job: Option<&str>,
    startup: Option<bool>,
) -> Result<(), SendError> {
    let label = ch.label();
    let step = match who {
        Some(a) => first_step(ch, a, text, tmux, job)?,
        None => Step::Paste,
    };
    if step != Step::Paste {
        pasted::take_over(&label, job);
    }
    if step == Step::Done {
        return Ok(());
    }
    let mut copies = pasted::get(&label, pid(ch)).map_or(0, |p| p.copies);
    if step == Step::Paste {
        let screen = shown(ch, tmux);
        copies = pasted::copies(&screen, text);
        if who.is_some() {
            let now = Pasted {
                text: text.into(),
                job: job.map(String::from),
                pid: pid(ch),
                entered: false,
                copies,
                unsent: unsent(ch).unwrap_or(0) + crate::draft::Draft::of_paste(&term::plain(text)),
                at_ms: now_ms(),
                mark: Some(mark(ch, &screen)),
            };
            pasted::put(label.clone(), now);
        }
        insert(ch, text, tmux, buffer).map_err(SendError::Failed)?;
        std::thread::sleep(PASTE_SETTLE);
    }
    if let Some(a) = who {
        let begin = Instant::now();
        loop {
            let screen = shown(ch, tmux);
            if landed(a, &screen, text) {
                break;
            }
            if begin.elapsed() >= LAND_WAIT {
                return Err(SendError::NotReady(blocked(a, &screen).unwrap_or(SENDING)));
            }
            std::thread::sleep(ANSWER_GAP);
        }
        if !a.reads_box && asking(ch) {
            return Err(SendError::NotReady(ASKING));
        }
        let kept = pasted::get(&label, pid(ch));
        if kept.is_some_and(|p| !undisturbed(ch, &p)) {
            let typed = unsent(ch);
            std::thread::sleep(REDRAW_WAIT);
            let only_ours = a.reads_box && pasted::in_box(&shown(ch, tmux), text);
            if !only_ours || unsent(ch) != typed {
                return Err(SendError::NotReady(BOX_FULL));
            }
        }
    }
    enter(ch, tmux)?;
    pasted::entered(&label);
    match who.is_some_and(|a| a.reads_box) {
        false if startup.is_none() => Ok(()),
        reads => {
            let blind = match startup {
                Some(false) => READY_WAIT * 3,
                _ => CONFIRM_AFTER,
            };
            match taken(ch, text, tmux, blind, copies, reads) {
                Err(SendError::NotReady(_)) if !reads => Ok(()),
                r => r,
            }
        }
    }
}

// A "needs input" flag can outlive its dialog, and can also come just before the dialog is
// drawn: an input box that stays empty for a moment tells the two apart. So it does for keys
// that the agent has not drawn yet.
fn first_step(
    ch: &Channel,
    a: &Agent,
    text: &str,
    tmux: Option<&Tmux>,
    job: Option<&str>,
) -> Result<Step, SendError> {
    let begin = Instant::now();
    loop {
        let waited = begin.elapsed() >= REDRAW_WAIT;
        let undrawn = unsent(ch).is_some_and(|n| n > 0);
        match next_step(ch, a, &shown(ch, tmux), text, job) {
            Ok(s) if waited || !asking(ch) && !(undrawn && s == Step::Paste) => return Ok(s),
            Err(why) if waited || why == ASKING => return Err(SendError::NotReady(why)),
            _ => std::thread::sleep(REDRAW_WAIT / 10),
        }
    }
}

fn enter(ch: &Channel, tmux: Option<&Tmux>) -> Result<(), SendError> {
    match (ch, tmux) {
        (Channel::Term(t), _) => t.input(b"\r").map_err(|e| e.to_string()),
        (Channel::Pane(p), Some(tmux)) => tmux.ok(&["send-keys", "-t", p, "Enter"]),
        _ => Err("tmux is not available".into()),
    }
    .map_err(SendError::Failed)
}

// An agent can show the pasted text yet miss the Enter that follows it. Press Enter again
// only while its input box still holds this text, so a dialog or menu that replaced the box
// is never answered by mistake. While the box is hidden, only a new copy of the text in the
// conversation tells that it was taken and not covered.
fn taken(
    ch: &Channel,
    text: &str,
    tmux: Option<&Tmux>,
    blind: Duration,
    copies: usize,
    reads: bool,
) -> Result<(), SendError> {
    let begin = Instant::now();
    let (mut pressed, mut resent) = (begin, 0);
    loop {
        std::thread::sleep(match ch {
            Channel::Term(_) => CONFIRM_POLL / 4,
            Channel::Pane(_) => CONFIRM_POLL,
        });
        if matches!(ch, Channel::Term(t) if t.exited()) {
            return Ok(());
        }
        let screen = shown(ch, tmux);
        let typed = crate::hold::input_text(&screen);
        if pasted::in_box(&screen, text) {
            if pressed.elapsed() < CONFIRM_AFTER {
                continue;
            }
            // Something was typed after the Enter, so a note in the box can be the user's own.
            if pasted::noted(&screen) && unsent(ch).is_some_and(|n| n > 0) {
                return match pasted::copies(&screen, text) > copies {
                    true => Ok(()),
                    false => Err(SendError::NotReady(BOX_FULL)),
                };
            }
            if resent == RESENDS {
                return Err(SendError::NotReady(NOT_TAKEN));
            }
            enter(ch, tmux)?;
            (pressed, resent) = (Instant::now(), resent + 1);
            continue;
        }
        if typed.as_deref() == Some("") {
            return Ok(());
        }
        if text.starts_with('/')
            || pasted::copies(&screen, text) > copies
            || (!reads && typed.is_some())
        {
            return Ok(());
        }
        if begin.elapsed() >= blind {
            return Err(SendError::NotReady(match typed {
                Some(t) if crate::hold::numbered(&t) => ASKING,
                Some(_) => BOX_FULL,
                None => NO_BOX,
            }));
        }
    }
}

pub fn insert(ch: &Channel, text: &str, tmux: Option<&Tmux>, buffer: &str) -> Result<(), String> {
    match ch {
        Channel::Term(t) => term::insert(t, text).map_err(|e| e.to_string()),
        Channel::Pane(p) => {
            let tmux = tmux.ok_or("tmux is not available")?;
            tmux.load_buffer(buffer, &term::plain(text))?;
            tmux.ok(&["paste-buffer", "-p", "-d", "-b", buffer, "-t", p])
        }
    }
}

fn settle(t: &Term, limit: Duration, poll: Duration) -> bool {
    let begin = Instant::now();
    let (mut last, mut since) = (t.written(), Instant::now());
    while begin.elapsed() < limit {
        std::thread::sleep(poll);
        if t.exited() {
            return false;
        }
        let n = t.written();
        if n != last {
            (last, since) = (n, Instant::now());
        } else if n > 0 && since.elapsed() >= Duration::from_millis(SILENCE_MS as u64) {
            break;
        }
    }
    true
}

fn trust_answer(screen: &[u8], prompt: &agents::StartupPrompt) -> Option<&'static [u8]> {
    let s = String::from_utf8_lossy(screen);
    let mut plain = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match (c, it.peek()) {
            ('\x1b', Some('[')) => {
                it.next();
                while it.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
            }
            ('\x1b', Some(']')) => while it.next().is_some_and(|c| c != '\x07' && c != '\x1b') {},
            (c, _) if c.is_whitespace() || c.is_control() => {}
            (c, _) => plain.push(c),
        }
    }
    let at = plain.rfind(prompt.marker)?;
    let cursor = plain[..at].rfind(prompt.cursor)?;
    match plain[cursor..]
        .trim_start_matches([
            prompt.cursor,
            '.',
            '0',
            '1',
            '2',
            '3',
            '4',
            '5',
            '6',
            '7',
            '8',
            '9',
        ])
        .starts_with(prompt.accept_label)
    {
        true => Some(prompt.accept),
        false => Some(prompt.select_then_accept),
    }
}

/// Whether the terminal shows a question instead of an agent that has finished.
pub fn asks_something(t: &Term) -> bool {
    question_on(&t.grid().ansi())
}

fn question_on(screen: &str) -> bool {
    !crate::hold::empty_box(screen)
        && (crate::hold::menu_open(screen)
            || crate::hold::choice_open(screen)
            || crate::hold::trust_open(screen)
            || startup_answer(screen.as_bytes()).is_some())
}

fn startup_answer(screen: &[u8]) -> Option<&'static [u8]> {
    agents::AGENTS
        .iter()
        .filter_map(|a| a.startup_prompt.as_ref())
        .find_map(|p| trust_answer(screen, p))
}

fn claim_when_free(t: &Term, ch: &Channel) -> Option<Busy> {
    loop {
        if let Some(b) = Busy::claim(ch) {
            return Some(b);
        }
        if t.exited() {
            return None;
        }
        std::thread::sleep(CONFIRM_POLL);
    }
}

/// Types the first text once the agent is ready, and says so in `messages` once it has it. The
/// text is kept on disk until then.
pub fn when_started(t: &Arc<Term>, first: First) {
    let claim = Claim::take(&Channel::Term(t.clone())).ok();
    when_claimed(t, first, claim);
}

pub fn when_claimed(t: &Arc<Term>, first: First, claim: Option<Claim>) {
    let id = t.info().id;
    first::put(&id, first.clone());
    let t = t.clone();
    std::thread::spawn(move || {
        let ch = Channel::Term(t.clone());
        let claim = claim.or_else(|| claim_when_free(&t, &ch).map(|b| Claim { ch, _busy: b }));
        if let Some(c) = claim {
            type_first(&t, &first, c);
        }
        first_over(&id);
    });
}

/// Goes on with the first texts that the daemon before this one had not typed yet.
pub fn resume_first() {
    for id in first::terms() {
        match (first::get(&id), term::get(&id).and_then(live)) {
            (Some(f), Some(t)) => when_started(&t, f),
            _ => first_over(&id),
        }
    }
}

/// Whether the first text of a terminal is still kept and was never put in its input box.
pub fn never_typed(term: &str) -> bool {
    first::get(term).is_some_and(|f| {
        let last = pasted::last(&format!("term:{term}"));
        !last.is_some_and(|p| p.job.as_deref() == Some(FIRST) && p.at_ms >= f.at_ms)
    })
}

/// The text a terminal was still waiting for when the last daemon ended. `transcript` is what its
/// agent wrote about the session: an Enter that the agent missed left no trace there.
pub fn unfinished(term: &str, agent: Option<&Agent>, transcript: Option<&Path>) -> Option<First> {
    let first = first::get(term)?;
    let got = match agent.and_then(|a| a.transcript) {
        Some(_) => transcript.is_some_and(|t| first::said(t, &first.text, first.at_ms, false)),
        None => pasted::was_entered(&format!("term:{term}"), FIRST),
    };
    if !got {
        return Some(first);
    }
    first_taken(term);
    None
}

/// The agent of a terminal has the text it was waiting for.
pub fn first_taken(term: &str) {
    let Some(first) = first::get(term) else {
        return;
    };
    if let (false, Some(dir)) = (first.messages.is_empty(), first::dir()) {
        crate::task_agents::typed(&dir, &first.messages);
    }
    first_over(term);
}

// In this order: a text without a trace that it was typed is typed again after a crash.
fn first_over(term: &str) {
    first::forget(term);
    pasted::done_in(&format!("term:{term}"), FIRST);
}

fn type_first(t: &Arc<Term>, first: &First, claim: Claim) {
    let (text, startup) = (first.text.as_str(), first.startup);
    let ch = claim.ch.clone();
    if !settle(t, Duration::from_secs(30), Duration::from_millis(100)) {
        return;
    }
    // The terminal's history still holds a dialog that was answered meanwhile.
    let answered = || crate::hold::input_text(&t.grid().ansi()).as_deref() == Some("");
    if let Some(keys) = startup_answer(&t.screen()).filter(|_| !answered()) {
        let mark = t.written();
        let (limit, poll) = match startup {
            StartupPrompt::AnswerForUser => (Some(Duration::from_secs(30)), 100),
            StartupPrompt::WaitForUser => (None, 1000),
        };
        if startup == StartupPrompt::AnswerForUser {
            let _ = t.input(&keys[..keys.len() - 1]);
            std::thread::sleep(ANSWER_GAP);
            let _ = t.input(b"\r");
        }
        let begin = Instant::now();
        while t.written() == mark && !answered() {
            if t.exited() || limit.is_some_and(|l| begin.elapsed() >= l) {
                return;
            }
            std::thread::sleep(Duration::from_millis(poll));
        }
        if !settle(t, Duration::from_secs(30), Duration::from_millis(100)) {
            return;
        }
    }
    let who = term_agent(t);
    loop {
        let ready = match who {
            Some(a) if !unblocked(&ch, t, a, text) => return,
            Some(a) if a.reads_box => true,
            _ => empty_prompt(t, READY_WAIT, CONFIRM_POLL),
        };
        if t.exited() {
            return;
        }
        let Ok(_active) = active() else {
            std::thread::sleep(CONFIRM_AFTER);
            continue;
        };
        match type_in(&ch, who, text, None, "", Some(FIRST), Some(ready)) {
            Ok(()) => {
                if let (false, Some(dir)) = (first.messages.is_empty(), first::dir()) {
                    crate::task_agents::typed(&dir, &first.messages);
                }
                return;
            }
            Err(SendError::NotReady(_)) => {
                drop(_active);
                std::thread::sleep(CONFIRM_AFTER)
            }
            _ => return,
        }
    }
}

const FIRST: &str = "first prompt";
const PROMPT_POLL: Duration = Duration::from_millis(250);

const RECHECK: Duration = Duration::from_secs(10);
const READY_WAIT: Duration = Duration::from_secs(5);
const CONFIRM_AFTER: Duration = Duration::from_secs(1);
const RESENDS: usize = 3;

fn empty_prompt(t: &Term, limit: Duration, poll: Duration) -> bool {
    let begin = Instant::now();
    loop {
        if t.exited() {
            return false;
        }
        if crate::hold::input_text(&t.grid().ansi()).is_some_and(|s| s.is_empty()) {
            return true;
        }
        if begin.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(poll);
    }
}

fn unblocked(ch: &Channel, t: &Term, a: &Agent, text: &str) -> bool {
    let begin = Instant::now();
    let (mut seen, mut looked) = (u64::MAX, begin);
    loop {
        if t.exited() {
            return false;
        }
        let w = t.written();
        if w != seen
            || looked.elapsed() >= RECHECK && pasted::get(&ch.label(), t.info().pid).is_some()
        {
            (seen, looked) = (w, Instant::now());
            if recipient(ch, None).is_ok()
                && next_step(ch, a, &t.grid().ansi(), text, Some(FIRST)).is_ok()
            {
                return true;
            }
        }
        std::thread::sleep(if begin.elapsed() > Duration::from_secs(30) {
            PROMPT_POLL * 8
        } else {
            PROMPT_POLL
        });
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Job {
    pub id: String,
    pub target: String,
    pub text: String,
    pub at_ms: i64,
}

pub struct Queue(Mutex<Vec<Job>>);

impl Queue {
    pub const fn new() -> Queue {
        Queue(Mutex::new(vec![]))
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Job>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn push(&self, j: Job) {
        let mut g = self.lock();
        if !g.iter().any(|x| x.id == j.id && x.target == j.target) {
            g.push(j);
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.lock().iter().any(|j| j.id == id)
    }

    pub fn take(&self, j: &Job) {
        self.lock().retain(|x| x.id != j.id || x.target != j.target);
    }

    pub fn remove(&self, id: &str) {
        self.lock().retain(|j| j.id != id);
    }

    pub fn snapshot(&self) -> Vec<Job> {
        self.lock().clone()
    }

    pub fn drain(&self, mut keep: impl FnMut(&Job) -> bool) {
        for j in self.snapshot() {
            if !keep(&j) {
                self.take(&j);
            }
        }
    }
}

impl Default for Queue {
    fn default() -> Self {
        Queue::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_that_is_being_typed_in_refuses_a_second_sender_without_blocking() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ch = Channel::Pane("%claim-test".into());
            let first = Busy::claim(&ch);
            let second = Busy::claim(&ch).is_some();
            let third = Busy::claim(&ch).is_some();
            let held = first.is_some();
            drop(first);
            let _ = tx.send((held, second, third, Busy::claim(&ch).is_some()));
        });
        let got = rx.recv_timeout(Duration::from_secs(5));
        assert_eq!(got, Ok((true, false, false, true)));
    }

    #[test]
    fn a_question_is_told_from_an_agent_that_has_finished() {
        let line = "─".repeat(40);
        assert!(question_on(
            "loading\nDo you trust the files in this folder?\n\n"
        ));
        assert!(question_on("Run rm -rf build?\n❯ 1. Yes\n  2. No\n"));
        assert!(question_on(
            "Do you trust the contents of this project?\nAntigravity CLI requires permission to read, edit, and execute files here.\n> Yes, I trust this folder\n  No, exit\n  up/down Navigate - enter Confirm\n"
        ));
        assert!(question_on(
            "Do you trust the files in this folder? [y/N]\n> \n"
        ));
        for ask in [
            "Do you want to proceed?\n> 1. Yes\n  2. Yes, always\n  3. No\n",
            "Requesting permission for: ls\n  Yes, allow tool call\n> No, deny permission\n\n  esc Cancel\n",
            "Select login method:\n│ > 1. Google OAuth │\n│   2. API key      │\n",
        ] {
            assert!(question_on(ask), "{ask}");
        }
        assert!(!question_on(
            "The mail says:\n> it broke yesterday\nI fixed it.\n"
        ));
        assert!(!question_on("> fix it\n  and test it\nDone\n> \n"));
        assert!(!question_on("tick\ntick\n"));
        assert!(!question_on(
            "Done\n\n› \x1b[2mAsk Codex to do anything\x1b[0m\n\n  gpt-5 · 97% left\n"
        ));
        assert!(!question_on(&format!(
            "❯ 1. Fix the login\n● Do you trust this input? It was not checked.\n{line}\n❯ \n{line}\n"
        )));
        assert!(!question_on(
            "Do you trust the files in this folder?\nyes\nReading\nEditing\nTesting\nDone\n"
        ));
    }

    #[test]
    fn answers_the_claude_trust_dialog_with_yes() {
        let no_first = b"\x1b[2GQuick\x1b[8Gsafety check\r\n\x1b[2G\x1b[38;2;177;185;249m\xe2\x9d\xaf\x1b[4GNo,\x1b[8Gexit\x1b[39m\r\r\n\x1b[4GYes,\x1b[9GI\x1b[11Gtrust\x1b[17Gthis\x1b[22Gfolder\r\n\x1b]11;?\x07";
        assert_eq!(startup_answer(no_first), Some(&b"\x1b[B\r"[..]));
        let yes_first = "❯ 1. Yes, I trust this folder\r\n  2. No, exit".as_bytes();
        assert_eq!(startup_answer(yes_first), Some(&b"\r"[..]));
        assert_eq!(startup_answer("❯ hello, I trust you".as_bytes()), None);
    }

    fn unsent(screen: &str, text: &str) -> bool {
        let shown = crate::screen::render(screen.as_bytes(), 60, 12).ansi();
        crate::hold::input_text(&shown).is_some_and(|typed| pasted::ours(&typed, text))
    }

    #[test]
    fn enter_is_pressed_again_only_while_the_box_holds_the_text() {
        let rule = "─".repeat(30);
        let text = "Fix the login\n\nThe button does nothing when clicked twice.";
        let typed = format!(
            "{rule}\r\n❯ Fix the login The button does nothing when\r\nclicked twice.\r\n{rule}"
        );
        assert!(unsent(&typed, text));
        let pasted = format!("{rule}\r\n❯ [Pasted text #1 +40 lines]\r\n{rule}");
        assert!(unsent(&pasted, text));
        let codex = "› [Pasted Content 4120 chars]\r\n\r\n  ⏎ send";
        assert!(unsent(codex, text));
        let more = format!("{rule}\r\n❯ [Pasted text #1 +40 lines] and more\r\n{rule}");
        assert!(!unsent(&more, text));
        let longer = format!("{rule}\r\n❯ Fix the login page, but wait for\r\n{rule}");
        assert!(!unsent(&longer, "Fix"));
        let same_head = format!("{rule}\r\n❯ [Overseer] Message from the user: one\r\n{rule}");
        assert!(!unsent(&same_head, "[Overseer] Message from the user: two"));
        let empty = format!("● Working\r\n{rule}\r\n❯ \x1b[2mTry \"fix lint\"\x1b[0m\r\n{rule}");
        assert!(!unsent(&empty, text));
        let other = format!("{rule}\r\n❯ something the user typed\r\n{rule}");
        assert!(!unsent(&other, text));
        let menu = "Do you want to proceed?\r\n❯ 1. Yes\r\n  2. No, exit";
        assert!(!unsent(menu, text));
        assert!(!unsent("Loading…", text));
        assert!(!unsent(&typed, ""));
    }

    #[cfg(unix)]
    fn agent(script: &str) -> Arc<Term> {
        term::spawn(term::Spec {
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            cmd: vec!["/bin/sh".into(), "-c".into(), script.into()],
            cols: 80,
            rows: 24,
            ..Default::default()
        })
        .unwrap()
    }

    #[cfg(unix)]
    fn wait_screen(t: &Term, word: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let s = t.grid().text();
            if s.contains(word) || Instant::now() >= deadline {
                return s;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[cfg(unix)]
    const RULE: &str = "r=────────────────────────────────; ";

    #[cfg(unix)]
    fn first(t: &Arc<Term>, text: &str, ready: bool) {
        type_in(
            &Channel::Term(t.clone()),
            None,
            text,
            None,
            "",
            None,
            Some(ready),
        )
        .unwrap();
    }

    #[cfg(unix)]
    struct Fake {
        t: Arc<Term>,
        dir: std::path::PathBuf,
    }

    #[cfg(unix)]
    impl Fake {
        fn new(tag: &str, body: &str) -> Fake {
            Fake::of("claude", tag, body)
        }

        fn of(agent: &str, tag: &str, body: &str) -> Fake {
            let dir = std::env::temp_dir().join(format!("sb-deliver-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let (bin, script) = (dir.join(agent), dir.join("script"));
            std::os::unix::fs::symlink("/bin/sh", &bin).unwrap();
            let head = r##"cd "$(dirname "$0")"
stty -echo -icanon
r=────────────────────────────────────────
draw() { printf '\033[2J\033[H%s\n❯ %s\n%s\n' "$r" "$1" "$r"; }
rd() { dd bs=8192 count=1 2>/dev/null; }
take() { rd >/dev/null; echo "$a" >> got; }
"##;
            std::fs::write(&script, format!("{head}{body}\nsleep 60\n")).unwrap();
            let t = term::spawn(term::Spec {
                cwd: dir.to_string_lossy().into_owned(),
                cmd: [bin, script]
                    .map(|p| p.to_string_lossy().into_owned())
                    .to_vec(),
                cols: 100,
                rows: 24,
                ..Default::default()
            })
            .unwrap();
            assert_eq!(t.info().agent.as_deref(), Some(agent));
            wait_screen(&t, "❯");
            Fake { t, dir }
        }

        fn ch(&self) -> Channel {
            Channel::Term(self.t.clone())
        }

        fn send_job(&self, text: &str, job: &str) -> Result<(), SendError> {
            send_job(&self.ch(), text, None, "", job)
        }

        fn send(&self, text: &str) -> Result<(), SendError> {
            send(&self.ch(), text, None, "")
        }

        fn got(&self) -> String {
            std::fs::read_to_string(self.dir.join("got")).unwrap_or_default()
        }

        fn wait_got(&self, want: &str, secs: u64) {
            let begin = Instant::now();
            while self.got() != want && begin.elapsed() < Duration::from_secs(secs) {
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(self.got(), want);
        }
    }

    #[cfg(unix)]
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = self.t.kill();
            term::remove(&self.t.info().id);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[cfg(unix)]
    const ONE: &str = "[Overseer] Message from the user: one";
    #[cfg(unix)]
    const TWO: &str = "[Overseer] Message from the user: two";

    #[cfg(unix)]
    #[test]
    fn two_messages_in_a_row_both_arrive_however_slow_the_agent_redraws() {
        for lag in ["0.05", "0.15", "0.5"] {
            let f = Fake::new(
                &format!("lag{lag}"),
                &format!("draw ''; while :; do a=$(rd); draw \"$a\"; rd >/dev/null; sleep {lag}; echo \"$a\" >> got; draw ''; done"),
            );
            assert_eq!((f.send(ONE), f.send(TWO)), (Ok(()), Ok(())), "{lag}");
            f.wait_got(&format!("{ONE}\n{TWO}\n"), 5);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_missed_enter_never_swallows_the_next_message() {
        let f = Fake::new(
            "drop",
            "draw ''; a=$(rd); draw \"$a\"; rd >/dev/null; take; draw ''; while :; do a=$(rd); draw \"$a\"; take; draw ''; done",
        );
        assert_eq!((f.send(ONE), f.send(TWO)), (Ok(()), Ok(())));
        f.wait_got(&format!("{ONE}\n{TWO}\n"), 5);
    }

    #[cfg(unix)]
    #[test]
    fn a_draft_that_starts_like_the_message_is_left_alone() {
        let f = Fake::new(
            "draft",
            "draw 'fix the login page, but wait for'; a=draft; take",
        );
        assert_eq!(f.send("fix"), Err(SendError::NotReady(BOX_FULL)));
        assert_eq!(f.got(), "");
    }

    #[cfg(unix)]
    #[test]
    fn a_message_without_letters_is_sent() {
        let f = Fake::new("emoji", "draw ''; a=$(rd); draw \"$a\"; take; draw ''");
        assert_eq!(f.send("👍"), Ok(()));
        f.wait_got("👍\n", 5);
    }

    #[cfg(unix)]
    #[test]
    fn text_kept_back_by_a_dialog_is_sent_once_when_the_dialog_closes() {
        let f = Fake::new(
            "dialog",
            "draw ''; a=$(rd); printf '\\033[2J\\033[HProceed?\\n❯ 1. Yes\\n  2. No\\n'; sleep 5; draw \"$a\"; take; draw ''; a=$(rd); draw \"$a\"; take; draw ''",
        );
        let first = First {
            text: "Fix the login button please".into(),
            ..Default::default()
        };
        when_started(&f.t, first);
        assert!(first::get(&f.t.info().id).is_some());
        f.wait_got("Fix the login button please\n", 25);
        let begin = Instant::now();
        while first::get(&f.t.info().id).is_some() && begin.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(f.send(TWO), Ok(()));
        f.wait_got(&format!("Fix the login button please\n{TWO}\n"), 5);
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_that_stalls_gets_the_text_only_once() {
        let f = Fake::new(
            "stall",
            "draw ''; sleep 8; a=$(rd); draw \"$a\"; take; draw ''",
        );
        let refused = f.send_job(ONE, "m1");
        assert_eq!(refused, Err(SendError::NotReady(SENDING)));
        let begin = Instant::now();
        while f.send_job(ONE, "m1").is_err() && begin.elapsed() < Duration::from_secs(20) {}
        f.wait_got(&format!("{ONE}\n"), 5);
    }

    #[cfg(unix)]
    #[test]
    fn words_typed_by_the_user_during_a_delivery_are_not_sent_with_it() {
        for (tag, shown) in [("before", "abc $a"), ("after", "$a and also my own words")] {
            let f = Fake::new(
                tag,
                &format!("draw ''; a=$(rd); draw \"{shown}\"; a=entered; take"),
            );
            assert_eq!(f.send(ONE), Err(SendError::NotReady(BOX_FULL)), "{tag}");
            assert_eq!(f.got(), "");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_dialog_without_numbers_is_not_answered_when_the_text_was_sent_before() {
        let f = Fake::new(
            "plain-dialog",
            &format!("draw ''; a=$(rd); printf '\\033[2J\\033[H❯ {ONE}\\n● ok\\nMay I?\\n❯ Yes, allow\\n  No\\n'; a=answered; take"),
        );
        assert!(matches!(f.send(ONE), Err(SendError::NotReady(_))));
        assert_eq!(f.got(), "");
    }

    #[cfg(unix)]
    #[test]
    fn a_dialog_that_takes_the_enter_does_not_count_as_sent() {
        let f = Fake::new(
            "swallow",
            "draw ''; a=$(rd); draw \"$a\"; rd >/dev/null; printf '\\033[2J\\033[HProceed?\\n❯ 1. Yes\\n  2. No\\n'; sleep 3; draw \"$a\"; take; draw ''; a=$(rd); draw \"$a\"; take; draw ''",
        );
        assert_eq!(f.send_job(ONE, "m1"), Err(SendError::NotReady(ASKING)));
        assert_eq!(f.got(), "");
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(f.send_job(ONE, "m1"), Ok(()));
        f.wait_got(&format!("{ONE}\n"), 5);
        assert_eq!(f.send(TWO), Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn a_dialog_the_agent_opens_after_taking_the_text_counts_as_sent() {
        let f = Fake::new(
            "answered",
            "draw ''; a=$(rd); draw \"$a\"; take; printf '\\033[2J\\033[H❯ %s\\n\\nProceed?\\n❯ 1. Yes\\n  2. No\\n' \"$a\"",
        );
        assert_eq!(f.send(ONE), Ok(()));
        f.wait_got(&format!("{ONE}\n"), 5);
    }

    #[cfg(unix)]
    #[test]
    fn text_the_user_cleared_is_typed_again_when_it_is_sent_again() {
        let f = Fake::new(
            "cleared",
            "draw ''; a=$(rd); draw \"$a\"; for i in 1 2 3 4; do rd >/dev/null; done; sleep 2; draw ''; a=$(rd); draw \"$a\"; take; draw ''",
        );
        assert_eq!(f.send(ONE), Err(SendError::NotReady(NOT_TAKEN)));
        wait_empty(&f.t);
        assert_eq!(f.send(ONE), Ok(()));
        f.wait_got(&format!("{ONE}\n"), 5);
    }

    #[cfg(unix)]
    fn wait_empty(t: &Arc<Term>) {
        assert!(empty_prompt(
            t,
            Duration::from_secs(5),
            Duration::from_millis(50)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_repeated_text_is_not_lost_when_the_agent_stalls() {
        let f = Fake::new(
            "repeat",
            "echo2() { printf '\\033[2J\\033[H❯ %s\\n● ok\\n%s\\n❯ %s\\n%s\\n' \"$o\" \"$r\" \"$1\" \"$r\"; }; draw ''; a=$(rd); draw \"$a\"; take; o=$a; echo2 ''; sleep 6; a=$(rd); echo2 \"$a\"; take; echo2 ''",
        );
        assert_eq!(f.send(ONE), Ok(()));
        assert_eq!(f.send_job(ONE, "m2"), Err(SendError::NotReady(SENDING)));
        let begin = Instant::now();
        while f.send_job(ONE, "m2").is_err() && begin.elapsed() < Duration::from_secs(15) {}
        f.wait_got(&format!("{ONE}\n{ONE}\n"), 5);
    }

    #[cfg(unix)]
    #[test]
    fn a_draft_is_left_alone_in_every_agent() {
        let f = Fake::of(
            "gemini",
            "gemini-draft",
            "p() { printf '\\033[2J\\033[H%s\\n> %s\\n%s\\n' \"$r\" \"$1\" \"$r\"; }; p '❯ hint'; a=$(rd); p \"$a\"; rd >/dev/null; echo \"user: $a\" >> got; p '❯ hint'; a=$(rd); p \"$a\"; take",
        );
        assert_eq!(held(&f.ch(), None), None);
        f.t.input(b"delete the").unwrap();
        wait_screen(&f.t, "delete the");
        assert_eq!(held(&f.ch(), None), Some(SendError::NotReady(BOX_FULL)));
        assert_eq!(f.send(ONE), Err(SendError::NotReady(BOX_FULL)));
        f.t.input(b"\r").unwrap();
        f.wait_got("user: delete the\n", 5);
        assert_eq!(f.send(ONE), Ok(()));
        f.wait_got(&format!("user: delete the\n{ONE}\n"), 5);
    }

    #[cfg(unix)]
    #[test]
    fn a_short_text_kept_back_by_a_menu_is_typed_once_in_every_agent() {
        let f = Fake::of(
            "gemini",
            "gemini-menu",
            "printf '❯ \\n'; a=$(rd); printf '\\033[2J\\033[HAllow?\\n❯ 1. Yes\\n  2. No\\n'; sleep 5; printf '\\033[2J\\033[H> %s\\n' \"$a\"; b=$(rd); a=\"$a$b\"; echo \"$a\" >> got",
        );
        assert_eq!(
            f.send_job("continue", "m1"),
            Err(SendError::NotReady(ASKING))
        );
        let begin = Instant::now();
        while f.send_job("continue", "m1").is_err() && begin.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(200));
        }
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(f.got().trim(), "continue");
    }

    // An agent whose hint is not dim, so the box never looks empty.
    #[cfg(unix)]
    const HINT: &str = "p() { printf '\\033[2J\\033[H%s\\n> %s\\n%s\\n' \"$r\" \"$1\" \"$r\"; }; printf '❯\\n'; p 'Type here'; ";

    #[cfg(unix)]
    #[test]
    fn keys_typed_before_the_agent_draws_them_keep_the_message_back() {
        let f = Fake::new(
            "lag-after",
            "draw ''; a=$(rd); draw \"$a\"; b=$(rd); sleep 0.4; draw \"$a$b\"; take; draw ''",
        );
        let t = f.t.clone();
        let typing = std::thread::spawn(move || {
            wait_screen(&t, "user: one");
            t.input(b" wait I am typing").unwrap();
        });
        assert_eq!(f.send(ONE), Err(SendError::NotReady(BOX_FULL)));
        typing.join().unwrap();
        let f = Fake::new(
            "lag-before",
            "draw ''; b=$(rd); sleep 0.4; draw \"$b\"; take",
        );
        f.t.input(b"delete the ").unwrap();
        assert_eq!(f.send(ONE), Err(SendError::NotReady(BOX_FULL)));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(f.got(), "");
    }

    #[cfg(unix)]
    #[test]
    fn a_recalled_prompt_or_a_completion_is_a_draft_although_nothing_was_typed() {
        let f = Fake::of(
            "gemini",
            "recall",
            &format!("{HINT} rd; p 'rm the old build'; take"),
        );
        f.t.input(b"\x1b[A").unwrap();
        wait_screen(&f.t, "old build");
        assert_eq!(f.send(ONE), Err(SendError::NotReady(BOX_FULL)));
        let f = Fake::of(
            "gemini",
            "complete",
            &format!("{HINT} a=$(rd); p \"$a\"; rd; p 'fix @src/main.rs '; take"),
        );
        f.t.input(b"fix @src/ma").unwrap();
        wait_screen(&f.t, "src/ma");
        f.t.input(b"\r").unwrap();
        wait_screen(&f.t, "main.rs");
        assert_eq!(f.send(ONE), Err(SendError::NotReady(BOX_FULL)));
        assert_eq!(f.got(), "");
    }

    #[cfg(unix)]
    #[test]
    fn what_a_deleted_word_leaves_in_the_box_is_not_sent_along() {
        let f = Fake::of(
            "gemini",
            "ctrl-w",
            &format!("{HINT} a=$(rd); p \"$a\"; rd; p 'delete src/'; a=$(rd); echo \"$a\" >> got"),
        );
        wait_screen(&f.t, "Type here");
        f.t.input(b"src/foo").unwrap();
        wait_screen(&f.t, "foo");
        f.t.input(b"\x17").unwrap();
        wait_screen(&f.t, "delete src/");
        assert!(matches!(f.send(ONE), Err(SendError::NotReady(BOX_FULL))));
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(f.got(), "");
    }

    #[cfg(unix)]
    #[test]
    fn numbered_text_is_not_a_menu() {
        let list = "1. fix the login 2. add a test";
        let f = Fake::of(
            "copilot",
            "numbered",
            "draw ''; a=$(rd); draw \"$a\"; take; draw ''",
        );
        assert_eq!(f.send(list), Ok(()));
        f.wait_got(&format!("{list}\n"), 3);
        let f = Fake::of(
            "copilot",
            "numbered-before",
            "printf '\\033[2J\\033[H❯ 1. fix the login\\n  2. add a test\\n\\n● Done.\\n\\n%s\\n❯ \\n%s\\n' \"$r\" \"$r\"; a=$(rd); draw \"$a\"; take; draw ''",
        );
        assert_eq!(f.send(ONE), Ok(()));
        f.wait_got(&format!("{ONE}\n"), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_long_paste_of_the_user_is_not_taken_for_ours() {
        let f = Fake::new(
            "own-paste",
            "draw ''; a=$(rd); printf '\\033[2J\\033[HProceed?\\n❯ 1. Yes\\n  2. No\\n'; rd; b=$(rd); draw '[Pasted text #2 +12 lines]'; take",
        );
        assert_eq!(f.send_job(ONE, "m1"), Err(SendError::NotReady(ASKING)));
        f.t.input(b"\x15").unwrap();
        std::thread::sleep(Duration::from_millis(100));
        f.t.input(b"\x1b[200~the user's own long text\x1b[201~")
            .unwrap();
        wait_screen(&f.t, "#2");
        assert_eq!(f.send_job(ONE, "m1"), Err(SendError::NotReady(BOX_FULL)));
        assert_eq!(f.got(), "");
    }

    #[cfg(unix)]
    #[test]
    fn a_first_text_leaves_a_trace_until_it_is_not_kept_any_more() {
        let f = Fake::new(
            "first-trace",
            "draw ''; a=$(rd); draw \"$a\"; take; draw ''",
        );
        let id = f.t.info().id;
        let claim = Claim::take(&f.ch()).unwrap();
        first::put(
            &id,
            First {
                text: ONE.into(),
                ..Default::default()
            },
        );
        assert!(never_typed(&id));
        let who = term_agent(&f.t);
        let sent = type_in(&claim.ch, who, ONE, None, "", Some(FIRST), Some(true));
        assert_eq!(sent, Ok(()));
        assert!(!never_typed(&id), "a crash here must not type it again");
        first_taken(&id);
        assert!(first::get(&id).is_none());
        assert!(pasted::last(&format!("term:{id}")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_paused_session_gets_nothing() {
        for agent in ["gemini", "claude"] {
            let f = Fake::of(agent, &format!("paused-{agent}"), "draw ''");
            let got = f.dir.join("got");
            f.t.hold(true);
            let screen = format!(
                "printf '\\033[2J\\033[Hpaused\\n❯ '; read a; echo \"$a\" > {}; sleep 30",
                got.display()
            );
            f.t.respawn(vec!["/bin/sh".into(), "-c".into(), screen])
                .unwrap();
            wait_screen(&f.t, "paused");
            assert_eq!(f.send(ONE), Err(SendError::NotReady(GONE)), "{agent}");
            assert_eq!(held(&f.ch(), None), Some(SendError::NotReady(GONE)));
            assert_eq!(f.got(), "");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_dialog_with_named_choices_is_not_answered() {
        let f = Fake::of(
            "opencode",
            "named",
            "printf '\\033[2J\\033[H❯\\n△ Permission required\\n  $ rm -rf build\\n\\n Allow once   Allow always   Reject\\n'; take",
        );
        assert_eq!(f.send(ONE), Err(SendError::NotReady(ASKING)));
        assert_eq!(f.got(), "");
    }

    #[cfg(unix)]
    #[test]
    fn a_hint_that_is_not_dim_does_not_make_an_idle_agent_busy() {
        let f = Fake::of(
            "gemini",
            "idle-hint",
            &format!("{HINT} a=$(rd); p \"$a\"; take"),
        );
        wait_screen(&f.t, "Type here");
        let l = Line {
            busy_known: true,
            agent: "gemini",
            ..Default::default()
        };
        let idle = || not_idle(Some(&l), &f.ch(), None, Rules::default());
        assert_eq!(idle(), None);
        f.t.input(b"abc").unwrap();
        wait_screen(&f.t, "abc");
        assert_eq!(idle(), Some(NotIdle::Busy));
    }

    #[test]
    fn a_job_stays_queued_while_it_is_handled() {
        let q = Queue::new();
        let job = |id: &str| Job {
            id: id.into(),
            target: "t".into(),
            text: "x".into(),
            at_ms: 1,
        };
        q.push(job("a"));
        q.push(job("b"));
        q.drain(|j| {
            assert!(q.contains(&j.id));
            j.id == "b"
        });
        assert_eq!(q.snapshot(), [job("b")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_flag_that_outlived_its_dialog_does_not_hold_a_message() {
        let f = Fake::new("stale", "draw ''; a=$(rd); draw \"$a\"; take; draw ''");
        let line = Line {
            id: "stale-flag".into(),
            term_id: Some(f.t.info().id),
            agent: "claude",
            pid: Some(1),
            needs_input: true,
            ..Default::default()
        };
        observe(&[line]);
        let sent = f.send(ONE);
        observe(&[]);
        assert_eq!(sent, Ok(()));
        f.wait_got(&format!("{ONE}\n"), 5);
    }

    #[cfg(unix)]
    #[test]
    fn a_dropped_enter_is_pressed_again() {
        let t = agent(&format!(
            r#"{RULE}sleep 0.3; printf '%s\n❯ ' "$r"; read a; printf '%s\n❯ %s\n%s\n' "$r" "$a" "$r"; read b; echo "got: $a"; sleep 30"#
        ));
        first(&t, "Fix it\n\nnow", true);
        let s = wait_screen(&t, "got:");
        t.kill().unwrap();
        term::remove(&t.info().id);
        assert!(s.contains("got: Fix it  now"), "{s}");
    }

    #[cfg(unix)]
    #[test]
    fn a_dropped_enter_is_pressed_again_when_the_prompt_shows_late() {
        let t = agent(&format!(
            r#"{RULE}read a; printf '%s\n❯ %s\n%s\n' "$r" "$a" "$r"; read b; echo "got: $a"; sleep 30"#
        ));
        first(&t, "Fix it", false);
        let s = wait_screen(&t, "got:");
        t.kill().unwrap();
        term::remove(&t.info().id);
        assert!(s.contains("got: Fix it"), "{s}");
    }

    #[cfg(unix)]
    #[test]
    fn a_submitted_prompt_gets_no_extra_enter() {
        let t = agent(&format!(
            r#"{RULE}printf '%s\n❯ ' "$r"; read a; echo "got: $a"; printf '%s\n❯ \n%s\n' "$r" "$r"; read b; echo "extra: $b"; sleep 30"#
        ));
        first(&t, "Fix it", true);
        std::thread::sleep(CONFIRM_AFTER);
        let s = t.grid().text();
        t.kill().unwrap();
        term::remove(&t.info().id);
        assert!(s.contains("got: Fix it") && !s.contains("extra:"), "{s}");
    }

    #[cfg(unix)]
    #[test]
    fn a_menu_after_the_paste_is_never_answered() {
        let t = agent(&format!(
            r#"{RULE}printf '%s\n❯ ' "$r"; read a; printf 'Proceed?\n❯ 1. Yes\n  2. No\n'; read b; echo "answered: $b"; sleep 30"#
        ));
        first(&t, "Fix it", true);
        std::thread::sleep(CONFIRM_AFTER);
        let s = t.grid().text();
        t.kill().unwrap();
        term::remove(&t.info().id);
        assert!(s.contains("Proceed?") && !s.contains("answered:"), "{s}");
    }

    #[test]
    fn needs_input_and_busy_lines_are_never_idle() {
        let ch = Channel::Pane("%1".into());
        let mut l = Line {
            needs_input: true,
            busy_known: true,
            ..Default::default()
        };
        assert_eq!(
            not_idle(Some(&l), &ch, None, Rules::default()),
            Some(NotIdle::NeedsInput)
        );
        l.needs_input = false;
        l.busy = true;
        assert_eq!(
            not_idle(Some(&l), &ch, None, Rules::default()),
            Some(NotIdle::Busy)
        );
        l.busy = false;
        assert_eq!(
            not_idle(
                Some(&l),
                &ch,
                None,
                Rules {
                    settle_panes: true,
                    ..Default::default()
                }
            ),
            None
        );
        assert_eq!(not_idle(None, &ch, None, Rules::default()), None);
        assert_eq!(
            not_idle(
                None,
                &ch,
                None,
                Rules {
                    settle_panes: true,
                    ..Default::default()
                }
            ),
            Some(NotIdle::Settling)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_known_idle_state_wins_over_term_output_recency() {
        let t = agent("printf 'tick\\n'; sleep 30");
        let ch = Channel::Term(t.clone());
        wait_screen(&t, "tick");
        let known_idle = Line {
            busy_known: true,
            busy: false,
            ..Default::default()
        };
        assert_eq!(
            not_idle(Some(&known_idle), &ch, None, Rules::default()),
            None
        );
        let mut known_busy = known_idle.clone();
        known_busy.busy = true;
        assert_eq!(
            not_idle(Some(&known_busy), &ch, None, Rules::default()),
            Some(NotIdle::Busy)
        );
        let unknown = Line::default();
        assert_eq!(
            not_idle(Some(&unknown), &ch, None, Rules::default()),
            Some(NotIdle::Busy)
        );
        assert_eq!(
            not_idle(None, &ch, None, Rules::default()),
            Some(NotIdle::Busy)
        );
        std::thread::sleep(Duration::from_millis(SILENCE_MS as u64 + 200));
        assert_eq!(not_idle(Some(&unknown), &ch, None, Rules::default()), None);
        assert_eq!(not_idle(None, &ch, None, Rules::default()), None);
        t.kill().unwrap();
        term::remove(&t.info().id);
    }

    #[cfg(unix)]
    #[test]
    fn a_known_idle_line_with_typed_text_is_not_idle() {
        let t = agent(&format!(
            r#"{RULE}printf '%s\n❯ half typed\n%s\n' "$r" "$r"; sleep 30"#
        ));
        let ch = Channel::Term(t.clone());
        wait_screen(&t, "half typed");
        let known_idle = Line {
            busy_known: true,
            busy: false,
            ..Default::default()
        };
        assert_eq!(
            not_idle(Some(&known_idle), &ch, None, Rules::default()),
            Some(NotIdle::Busy)
        );
        t.kill().unwrap();
        term::remove(&t.info().id);
    }

    #[cfg(unix)]
    #[test]
    fn a_known_idle_line_with_an_empty_prompt_is_idle() {
        let t = agent(&format!(
            r#"{RULE}printf '%s\n❯ \n%s\n' "$r" "$r"; sleep 30"#
        ));
        let ch = Channel::Term(t.clone());
        wait_screen(&t, "❯");
        let known_idle = Line {
            busy_known: true,
            busy: false,
            ..Default::default()
        };
        assert_eq!(
            not_idle(Some(&known_idle), &ch, None, Rules::default()),
            None
        );
        t.kill().unwrap();
        term::remove(&t.info().id);
    }

    #[test]
    fn queue_keeps_order_dedups_and_drains() {
        let q = Queue::new();
        for (id, t) in [("a", "x"), ("b", "y"), ("a", "x")] {
            q.push(Job {
                id: id.into(),
                target: t.into(),
                text: String::new(),
                at_ms: 0,
            });
        }
        assert!(q.contains("a") && q.contains("b"));
        let mut seen = vec![];
        q.drain(|j| {
            seen.push(j.id.clone());
            j.id == "b"
        });
        assert_eq!(seen, ["a", "b"]);
        q.drain(|j| {
            q.push(j.clone());
            true
        });
        assert_eq!(q.snapshot().len(), 1);
        assert!(!q.contains("a") && q.contains("b"));
        q.remove("b");
        assert!(!q.contains("b"));
    }

    #[cfg(unix)]
    #[test]
    fn a_draft_that_ctrl_u_deletes_only_in_part_still_holds_a_message() {
        for (tag, keys, seen, left) in [
            (
                "ctrlu-cursor",
                "fix the bug\x1b[H\x15",
                "bug",
                "fix the bug",
            ),
            (
                "ctrlu-line",
                "\x1b[200~first line of mine\nsecond\x1b[201~\x15",
                "mine",
                "first line of mine",
            ),
        ] {
            let f = Fake::of(
                "gemini",
                tag,
                &format!("{HINT} rd >/dev/null; p '{left}'; b=$(rd); echo \"$b\" >> got"),
            );
            wait_screen(&f.t, "Type here");
            f.t.input(keys.as_bytes()).unwrap();
            wait_screen(&f.t, seen);
            assert!(
                matches!(f.send(ONE), Err(SendError::NotReady(BOX_FULL))),
                "{tag}"
            );
        }
    }
}
