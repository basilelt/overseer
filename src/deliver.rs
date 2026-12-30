use crate::agents::{self, Agent};
use crate::term::{self, Term};
use crate::tmux::Tmux;
use crate::util::now_ms;
use crate::Line;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const SILENCE_MS: i64 = 1500;
pub const PASTE_SETTLE: Duration = Duration::from_millis(300);
const ANSWER_GAP: Duration = Duration::from_millis(200);
const CONFIRM_POLL: Duration = Duration::from_millis(200);
const CLAIM_WAIT: Duration = Duration::from_millis(500);
const REDRAW_WAIT: Duration = Duration::from_millis(700);
const LAND_WAIT: Duration = Duration::from_secs(3);
const HEAD: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartupPrompt {
    AnswerForUser,
    WaitForUser,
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

fn typed_in_prompt(t: &Term) -> bool {
    crate::hold::input_text(&t.grid().ansi()).is_some_and(|s| !s.is_empty())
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

pub fn agent_in_pane(tmux: &Tmux, pane: &str) -> Option<&'static Agent> {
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
    System.list().into_iter().find_map(|(pid, argv)| {
        let a = agents::AGENTS.iter().filter(|a| a.coding()).find(|a| {
            argv.iter()
                .take(2)
                .any(|x| agents::runs_as(a.id, x) || agents::base(x) == a.bin)
        })?;
        under(pid).then_some(a)
    })
}

fn term_agent(t: &Term) -> Option<&'static Agent> {
    t.info()
        .agent
        .as_deref()
        .and_then(agents::get)
        .filter(|a| a.coding())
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
                Some(s) if System.info(s.pid).is_some() => Ok(agents::get(s.agent)),
                None if t.info().line_id.is_none() => Ok(None),
                _ => gone,
            }
        }
        Channel::Pane(p) => {
            let tmux = tmux.ok_or(SendError::Failed("tmux is not available".into()))?;
            agent_in_pane(tmux, p).map_or(gone, |a| Ok(Some(a)))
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
    if !a.reads_box {
        return !crate::hold::menu_open(screen);
    }
    let typed = crate::hold::input_text(screen);
    if typed.as_deref().is_some_and(|t| holds(t, text)) {
        return true;
    }
    if typed.as_deref().is_some_and(crate::hold::numbered) {
        return false;
    }
    let words: Vec<char> = squash(text).chars().collect();
    let shell_mode = text.starts_with('!');
    if words.is_empty() || (words.len() < HEAD && !shell_mode) {
        return false;
    }
    let tail: String = words[words.len().saturating_sub(HEAD)..].iter().collect();
    squash(&crate::hold::plain_text(screen)).contains(&tail)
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
    if asking(ch) {
        return Some(SendError::NotReady(ASKING));
    }
    blocked(a, &shown(ch, tmux)).map(SendError::NotReady)
}

pub fn send(ch: &Channel, text: &str, tmux: Option<&Tmux>, buffer: &str) -> Result<(), SendError> {
    Claim::take(ch)?.send(text, tmux, buffer)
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

    pub fn send(&self, text: &str, tmux: Option<&Tmux>, buffer: &str) -> Result<(), SendError> {
        let who = recipient(&self.ch, tmux)?;
        type_in(&self.ch, who, text, tmux, buffer)
    }
}

// The agent can open a dialog between the paste and the Enter, and an Enter would answer it.
fn type_in(
    ch: &Channel,
    who: Option<&'static Agent>,
    text: &str,
    tmux: Option<&Tmux>,
    buffer: &str,
) -> Result<(), SendError> {
    let mut left_over = false;
    if let Some(a) = who {
        if asking(ch) {
            return Err(SendError::NotReady(ASKING));
        }
        let begin = Instant::now();
        loop {
            let screen = shown(ch, tmux);
            let typed = crate::hold::input_text(&screen);
            left_over = a.reads_box && typed.is_some_and(|t| starts_as(&t, text));
            match blocked(a, &screen).filter(|_| !left_over) {
                None => break,
                Some(why) if why == ASKING || begin.elapsed() >= REDRAW_WAIT => {
                    return Err(SendError::NotReady(why))
                }
                Some(_) => std::thread::sleep(REDRAW_WAIT / 10),
            }
        }
    }
    if !left_over {
        insert(ch, text, tmux, buffer).map_err(SendError::Failed)?;
    }
    std::thread::sleep(PASTE_SETTLE);
    if let Some(a) = who {
        let begin = Instant::now();
        while !landed(a, &shown(ch, tmux), text) {
            if begin.elapsed() >= LAND_WAIT {
                return Err(SendError::NotReady(NO_BOX));
            }
            std::thread::sleep(ANSWER_GAP);
        }
        if asking(ch) {
            return Err(SendError::NotReady(ASKING));
        }
    }
    match (ch, tmux) {
        (Channel::Term(t), _) => t.input(b"\r").map_err(|e| e.to_string()),
        (Channel::Pane(p), Some(tmux)) => tmux.ok(&["send-keys", "-t", p, "Enter"]),
        _ => Err("tmux is not available".into()),
    }
    .map_err(SendError::Failed)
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

pub fn when_started(t: &Arc<Term>, text: &str, startup: StartupPrompt) {
    let ch = Channel::Term(t.clone());
    let Some(mut busy) = claim_when_free(t, &ch) else {
        return;
    };
    if !settle(t, Duration::from_secs(30), Duration::from_millis(100)) {
        return;
    }
    if let Some(keys) = startup_answer(&t.screen()) {
        let mark = t.written();
        let (limit, poll) = match startup {
            StartupPrompt::AnswerForUser => (30, 100),
            StartupPrompt::WaitForUser => (86_400, 1000),
        };
        if startup == StartupPrompt::AnswerForUser {
            let _ = t.input(&keys[..keys.len() - 1]);
            std::thread::sleep(ANSWER_GAP);
            let _ = t.input(b"\r");
        }
        let begin = Instant::now();
        while t.written() == mark {
            if t.exited() || begin.elapsed() >= Duration::from_secs(limit) {
                return;
            }
            std::thread::sleep(Duration::from_millis(poll));
        }
        if !settle(t, Duration::from_secs(30), Duration::from_millis(100)) {
            return;
        }
    }
    let who = term_agent(t);
    let begin = Instant::now();
    loop {
        if let Some(a) = who {
            if !unblocked(t, a, PROMPT_WAIT, PROMPT_POLL) {
                break;
            }
        }
        match submit(t, who, text, busy, READY_WAIT, CONFIRM_POLL, CONFIRM_AFTER) {
            Err(SendError::NotReady(_)) if begin.elapsed() < PROMPT_WAIT && !t.exited() => {
                std::thread::sleep(CONFIRM_AFTER);
                match claim_when_free(t, &ch) {
                    Some(b) => busy = b,
                    None => return,
                }
            }
            _ => return,
        }
    }
    if !t.exited() {
        crate::dlog::line(
            "warn",
            "startup prompt not sent: the agent never showed an empty input box",
        );
    }
}

const PROMPT_WAIT: Duration = Duration::from_secs(86_400);
const PROMPT_POLL: Duration = Duration::from_millis(250);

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

fn unblocked(t: &Term, a: &Agent, limit: Duration, poll: Duration) -> bool {
    let begin = Instant::now();
    let mut seen = u64::MAX;
    loop {
        if t.exited() {
            return false;
        }
        let w = t.written();
        if w != seen {
            seen = w;
            if blocked(a, &t.grid().ansi()).is_none() {
                return true;
            }
        }
        if begin.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(if begin.elapsed() > Duration::from_secs(30) {
            poll * 8
        } else {
            poll
        });
    }
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn starts_as(typed: &str, text: &str) -> bool {
    let head: String = squash(text).chars().take(HEAD).collect();
    !head.is_empty() && squash(typed).starts_with(&head)
}

fn holds(typed: &str, text: &str) -> bool {
    starts_as(typed, text) || (!text.is_empty() && typed.trim_start().starts_with("[Pasted"))
}

// An agent can show the pasted text yet miss the Enter that follows it. Press Enter again
// only while its input box still holds this text, so a dialog or menu that replaced the box
// is never answered by mistake.
fn submit(
    t: &Arc<Term>,
    who: Option<&'static Agent>,
    text: &str,
    busy: Busy,
    ready_wait: Duration,
    poll: Duration,
    confirm: Duration,
) -> Result<(), SendError> {
    let ready = empty_prompt(t, ready_wait, poll);
    if t.exited() {
        return Ok(());
    }
    type_in(&Channel::Term(t.clone()), who, text, None, "")?;
    drop(busy);
    let watch = match ready {
        true => confirm * RESENDS as u32,
        false => ready_wait * 3,
    };
    let begin = Instant::now();
    let mut resent = 0;
    while resent < RESENDS && begin.elapsed() < watch {
        std::thread::sleep(confirm);
        if t.exited() {
            return Ok(());
        }
        match crate::hold::input_text(&t.grid().ansi()) {
            Some(typed) if holds(&typed, text) => {
                let _ = t.input(b"\r");
                resent += 1;
            }
            Some(_) => return Ok(()),
            None => {}
        }
    }
    Ok(())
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

    pub fn remove(&self, id: &str) {
        self.lock().retain(|j| j.id != id);
    }

    pub fn snapshot(&self) -> Vec<Job> {
        self.lock().clone()
    }

    pub fn drain(&self, mut keep: impl FnMut(&Job) -> bool) {
        let pending = std::mem::take(&mut *self.lock());
        let mut kept: Vec<Job> = pending.into_iter().filter(|j| keep(j)).collect();
        let mut g = self.lock();
        kept.append(&mut g);
        *g = kept;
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

    fn claimed(t: &Arc<Term>) -> Busy {
        Busy::claim(&Channel::Term(t.clone())).unwrap()
    }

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
    fn answers_the_claude_trust_dialog_with_yes() {
        let no_first = b"\x1b[2GQuick\x1b[8Gsafety check\r\n\x1b[2G\x1b[38;2;177;185;249m\xe2\x9d\xaf\x1b[4GNo,\x1b[8Gexit\x1b[39m\r\r\n\x1b[4GYes,\x1b[9GI\x1b[11Gtrust\x1b[17Gthis\x1b[22Gfolder\r\n\x1b]11;?\x07";
        assert_eq!(startup_answer(no_first), Some(&b"\x1b[B\r"[..]));
        let yes_first = "❯ 1. Yes, I trust this folder\r\n  2. No, exit".as_bytes();
        assert_eq!(startup_answer(yes_first), Some(&b"\r"[..]));
        assert_eq!(startup_answer("❯ hello, I trust you".as_bytes()), None);
    }

    fn unsent(screen: &str, text: &str) -> bool {
        let shown = crate::screen::render(screen.as_bytes(), 60, 12).ansi();
        crate::hold::input_text(&shown).is_some_and(|typed| holds(&typed, text))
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
    #[test]
    fn a_dropped_enter_is_pressed_again() {
        let t = agent(&format!(
            r#"{RULE}sleep 0.3; printf '%s\n❯ ' "$r"; read a; printf '%s\n❯ %s\n%s\n' "$r" "$a" "$r"; read b; echo "got: $a"; sleep 30"#
        ));
        let ms = Duration::from_millis;
        submit(
            &t,
            None,
            "Fix it\n\nnow",
            claimed(&t),
            ms(3000),
            ms(20),
            ms(200),
        )
        .unwrap();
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
        let ms = Duration::from_millis;
        submit(&t, None, "Fix it", claimed(&t), ms(300), ms(20), ms(200)).unwrap();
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
        let ms = Duration::from_millis;
        submit(&t, None, "Fix it", claimed(&t), ms(3000), ms(20), ms(500)).unwrap();
        std::thread::sleep(ms(300));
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
        let ms = Duration::from_millis;
        submit(&t, None, "Fix it", claimed(&t), ms(3000), ms(20), ms(500)).unwrap();
        std::thread::sleep(ms(300));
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
        assert!(!q.contains("a") && q.contains("b"));
        q.remove("b");
        assert!(!q.contains("b"));
    }
}
