use crate::autostart;
use crate::http::err;
use crate::registry::Registry;
use crate::term::Info;
use crate::Line;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

const BOOT_KEY: &str = "boot_id";
const TERMS_KEY: &str = "saved_terms";
const AFTER_KEY: &str = "after_reboot";

static LAST: Mutex<Option<String>> = Mutex::new(None);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AfterReboot {
    Agents,
    Shells,
    Nothing,
}

impl AfterReboot {
    pub fn parse(s: &str) -> Option<AfterReboot> {
        match s {
            "agents" => Some(AfterReboot::Agents),
            "shells" => Some(AfterReboot::Shells),
            "nothing" => Some(AfterReboot::Nothing),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AfterReboot::Agents => "agents",
            AfterReboot::Shells => "shells",
            AfterReboot::Nothing => "nothing",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Saved {
    pub id: String,
    pub cwd: String,
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    pub agent: Option<String>,
    pub session: Option<String>,
    pub flags: Vec<String>,
    pub line_id: Option<String>,
    pub task_id: Option<String>,
    pub workspace_id: Option<String>,
    pub title_override: Option<String>,
    pub profile: Option<crate::profiles::Chip>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub launch: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub busy: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unstarted: bool,
    #[serde(skip_serializing_if = "undated")]
    pub created_ms: i64,
    /// Whether something was sent to it, if only the Enter of a prompt.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
    /// What is shown instead of the command, which has a prompt that the user did not write in it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shown: Vec<String>,
}

fn undated(ms: &i64) -> bool {
    *ms == 0
}

impl From<&Info> for Saved {
    fn from(i: &Info) -> Self {
        Self {
            id: i.id.clone(),
            cwd: i.cwd.clone(),
            title: i.title.clone(),
            cols: i.cols,
            rows: i.rows,
            agent: i.agent.clone(),
            session: i.session.clone(),
            flags: i.flags.clone(),
            line_id: i.line_id.clone(),
            task_id: i.task_id.clone(),
            workspace_id: i.workspace_id.clone(),
            title_override: i.title_override.clone(),
            profile: i.profile.clone(),
            launch: vec![],
            busy: false,
            unstarted: false,
            created_ms: 0,
            told: false,
            shown: vec![],
        }
    }
}

fn fresh_launch(i: &Info) -> Vec<String> {
    let cmd = i.command();
    let name = cmd
        .first()
        .and_then(|c| c.rsplit('/').next())
        .unwrap_or_default();
    let agent = crate::agents::get(name).filter(|a| a.coding());
    if crate::agents::chooses_session(cmd) {
        return cmd.to_vec();
    }
    let pinned = cmd
        .iter()
        .any(|a| a == "--resume" || a == "resume" || a.starts_with("--session-id"));
    // Whether it began the session named in its command, and so got the prompt, can be looked up.
    let known = i.run.is_some()
        && agent.is_some_and(|a| a.transcript.is_some())
        && crate::begun::session_id(cmd).is_some();
    if agent.is_some() && (known || !pinned) {
        cmd.to_vec()
    } else {
        vec![]
    }
}

#[derive(Debug, PartialEq)]
pub struct Restore {
    pub saved: Saved,
    pub cmd: Vec<String>,
}

pub fn boot_id() -> Option<String> {
    if cfg!(target_os = "linux") {
        return std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    if cfg!(target_os = "macos") {
        let out = crate::exec::output_within(
            std::process::Command::new("sysctl").args(["-n", "kern.boottime"]),
            crate::exec::PROBE_TIMEOUT,
        )
        .ok()?;
        return parse_boottime(&String::from_utf8_lossy(&out.stdout));
    }
    None
}

pub fn parse_boottime(s: &str) -> Option<String> {
    let rest = &s[s.find("sec =")? + 5..];
    let n: String = rest
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (!n.is_empty()).then_some(n)
}

pub fn is_reboot(stored: Option<&str>, current: Option<&str>) -> bool {
    matches!((stored, current), (Some(a), Some(b)) if a != b)
}

pub fn is_stub_wrapper(cmd: &[String]) -> bool {
    cmd.last().is_some_and(|c| c.contains(" stub "))
}

pub fn snapshot(terms: &[Info], lines: &[Line]) -> Vec<Saved> {
    terms
        .iter()
        .filter_map(|i| {
            if i.exited {
                return None;
            }
            let line = lines
                .iter()
                .find(|l| {
                    l.term_id.as_deref() == Some(i.id.as_str())
                        && l.alive()
                        && i.line_id.as_deref() == Some(l.id.as_str())
                })
                .or_else(|| {
                    lines
                        .iter()
                        .find(|l| l.term_id.as_deref() == Some(i.id.as_str()) && l.alive())
                });
            if line.is_none() && is_stub_wrapper(&i.cmd) {
                return None;
            }
            if line.is_none() && never_seen(i) {
                return Some(Saved {
                    unstarted: true,
                    launch: fresh_launch(i),
                    ..Saved::from(i)
                });
            }
            Some(Saved {
                agent: line.map(|l| l.agent.to_string()),
                session: line.map(|l| l.session_id.clone()),
                flags: line.map(|l| l.launch_args.clone()).unwrap_or_default(),
                line_id: line.map(|l| l.id.clone()).or_else(|| i.line_id.clone()),
                profile: i
                    .profile
                    .clone()
                    .filter(|_| line.is_some() || i.agent.is_some()),
                busy: line.is_some_and(|l| l.busy_known && l.busy && !l.needs_input),
                launch: if line.is_none() {
                    fresh_launch(i)
                } else {
                    vec![]
                },
                ..Saved::from(i)
            })
        })
        .collect()
}

fn never_seen(i: &Info) -> bool {
    i.agent_pending && i.agent.is_some() && i.session.as_deref().is_some_and(|s| !s.is_empty())
}

pub fn triage(
    saved: Vec<Saved>,
    started: impl Fn(&str, &str) -> bool,
) -> (Vec<Saved>, Vec<crate::tasks::Unstarted>) {
    let (mut keep, mut restart) = (vec![], vec![]);
    for mut s in saved {
        if !s.unstarted {
            keep.push(s);
            continue;
        }
        s.unstarted = false;
        let fresh = std::mem::take(&mut s.launch);
        let (Some(agent), Some(sid)) = (&s.agent, &s.session) else {
            continue;
        };
        if started(agent, sid) {
            keep.push(s);
        } else if let Some(task) = &s.task_id {
            restart.push(crate::tasks::Unstarted {
                task_id: task.clone(),
                term_id: s.id.clone(),
                line_id: s.line_id.clone(),
                session: sid.clone(),
                size: (s.cols.max(20), s.rows.max(5)),
            });
        } else {
            s.agent = None;
            s.session = None;
            s.launch = fresh;
            keep.push(s);
        }
    }
    (keep, restart)
}

pub fn plan(saved: Vec<Saved>, mode: AfterReboot, exists: impl Fn(&str) -> bool) -> Vec<Restore> {
    if mode == AfterReboot::Nothing {
        return vec![];
    }
    let mut out = vec![];
    for s in saved {
        if s.id.is_empty() || !exists(&s.cwd) {
            continue;
        }
        let resume = match (&s.agent, &s.session) {
            (Some(a), Some(sid)) if !sid.is_empty() => {
                if mode != AfterReboot::Agents {
                    continue;
                }
                crate::agents::get(a)
                    .and_then(|ag| ag.resume_argv(sid, &crate::resume_flags(a, &s.flags)))
            }
            _ => None,
        };
        let fresh = if resume.is_none() && mode == AfterReboot::Agents {
            s.launch.clone()
        } else {
            vec![]
        };
        let relaunched = resume.is_none() && !fresh.is_empty();
        let resume = resume.or_else(|| Some(fresh).filter(|f| !f.is_empty()));
        let mut saved = s;
        saved.launch = vec![];
        if resume.is_none() || relaunched {
            saved.busy = false;
        }
        if resume.is_none() {
            saved.agent = None;
            saved.session = None;
            saved.flags = vec![];
            saved.line_id = None;
            saved.task_id = None;
            saved.profile = None;
        } else if relaunched {
            saved.agent = None;
            saved.session = None;
            saved.flags = vec![];
            saved.line_id = None;
            saved.profile = None;
        }
        out.push(Restore {
            cmd: resume.unwrap_or_default(),
            saved,
        });
    }
    out
}

type Relaunches = std::collections::HashMap<String, crate::delegation::Relaunch>;

// A session resumed by hand has no task of its own, but its line still belongs to one.
fn task_of(reg: &Registry, s: &Saved) -> Result<Option<crate::tasks::Task>, String> {
    let read = || match (&s.task_id, &s.line_id) {
        (Some(id), _) => match crate::tasks::get(reg, id) {
            Err((404, _)) => Ok(None),
            r => r.map(Some),
        },
        (None, Some(line)) => {
            crate::tasks::of_line(reg, line).map(|t| t.filter(|t| !t.from_session()))
        }
        (None, None) => Ok(None),
    };
    for _ in 0..4 {
        if let Ok(t) = read() {
            return Ok(t);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    read().map_err(|(_, e)| e)
}

struct Wanted {
    keep: Vec<Saved>,
    how: Relaunches,
    again: Vec<crate::tasks::Unstarted>,
}

// The session a task was last seen in, when the agent wrote one and its terminal was not matched
// with it any more.
fn known_session(
    ctx: &crate::Ctx,
    reg: &Registry,
    t: &crate::tasks::Task,
    line: &str,
) -> Option<Saved> {
    let (agent, sessions, flags) = reg.sessions_of(line)?;
    let written = |session: &String| {
        crate::activity::find_transcript(
            &ctx.claude_dir,
            &ctx.codex_dir,
            &ctx.gemini_dir,
            &agent,
            session,
        )
        .is_some()
    };
    let session = sessions.into_iter().find(written)?;
    (agent == t.agent).then(|| Saved {
        line_id: Some(line.to_string()),
        agent: Some(agent),
        session: Some(session),
        flags,
        ..Default::default()
    })
}

fn still_wanted(
    ctx: &crate::Ctx,
    reg: &Registry,
    saved: Vec<Saved>,
    begun: &std::collections::HashSet<String>,
) -> Wanted {
    let mut how = Relaunches::new();
    let mut again = vec![];
    let keep = saved.into_iter().filter_map(|mut s| {
        let by_hand = s.task_id.is_none();
        let refused = |why: &str| {
            crate::dlog::line(
                "warn",
                &format!("overseer daemon: term {} not restored: {why}", s.id),
            );
        };
        let t = match task_of(reg, &s) {
            Ok(Some(t)) => t,
            Ok(None) if by_hand => return Some(s),
            Ok(None) => {
                refused("its task was deleted");
                return None;
            }
            Err(e) => {
                refused(&e);
                return None;
            }
        };
        if t.cancelled() && !by_hand {
            refused("its task was cancelled");
            return None;
        }
        if s.agent.is_none() && !by_hand {
            let mut last = [s.line_id.clone(), t.line_id.clone()].into_iter().flatten();
            let known = last.find_map(|l| known_session(ctx, reg, &t, &l));
            if let Some(k) = known {
                (s.line_id, s.agent, s.session, s.flags) = (k.line_id, k.agent, k.session, k.flags);
            } else {
                s.profile = None;
            }
        }
        // No session to resume yet: the saved command has neither the prompt nor today's limits.
        if s.agent.is_none() && begun.contains(&s.id) && !by_hand {
            let program = s.launch[0].clone();
            let flags = crate::agents::without_prompt(&s.launch).split_off(1);
            let agent = crate::agents::get(&t.agent)?;
            match crate::delegation::relaunch(ctx, reg, agent.id, Some(&t), &flags, &s.cwd) {
                Ok(r) => {
                    let flags = crate::resume_flags(agent.id, &r.flags);
                    s.launch = crate::agents::choose_session(&program, agent, &flags)
                        .unwrap_or_else(|| [vec![program], flags].concat());
                    how.insert(s.id.clone(), r);
                }
                Err(e) => {
                    refused(&e);
                    return None;
                }
            }
        } else if s.agent.is_none() && !s.launch.is_empty() && !by_hand {
            if t.status == crate::status::IN_PROGRESS && t.term_id.as_ref() == Some(&s.id) {
                again.push(crate::tasks::Unstarted {
                    task_id: t.id,
                    term_id: s.id,
                    line_id: None,
                    session: String::new(),
                    size: (s.cols.max(20), s.rows.max(5)),
                });
                return None;
            }
            s.launch = vec![];
        }
        if let Some(agent) = s.agent.clone() {
            match crate::delegation::relaunch(ctx, reg, &agent, Some(&t), &s.flags, &s.cwd) {
                Ok(r) => {
                    s.flags = r.flags.clone();
                    how.insert(s.id.clone(), r);
                }
                Err(e) => {
                    refused(&e);
                    return None;
                }
            }
        }
        Some(s)
    });
    let keep = keep.collect();
    Wanted { keep, how, again }
}

pub fn continue_prompt(cause: &str) -> String {
    format!(
        "Overseer: the {cause} while you were working, so your last turn, its sub-agents and \
         its background commands were killed. Check what was already done (git status, files, \
         command output), then carry on from where you stopped, starting again any sub-agent \
         or command that did not finish."
    )
}

pub fn after_reboot(reg: &Registry) -> AfterReboot {
    reg.get(AFTER_KEY)
        .ok()
        .flatten()
        .and_then(|v| AfterReboot::parse(&v))
        .unwrap_or(AfterReboot::Agents)
}

type Parents = std::collections::HashMap<String, String>;

fn remap_codex_roots(parents: &Parents, mut saved: Vec<Saved>) -> Vec<Saved> {
    for s in &mut saved {
        if s.agent.as_deref() == Some(crate::agents::CODEX) {
            if let Some(sid) = s.session.clone() {
                if let Some(root) = crate::codex::root_in(parents, &sid) {
                    s.session = Some(root);
                }
            }
        }
    }
    saved
}

pub fn on_start(state_dir: &Path, takeover: bool) -> Vec<crate::tasks::Unstarted> {
    let reg = match Registry::open(state_dir) {
        Ok(r) => r,
        Err(e) => {
            crate::dlog::line("warn", &format!("overseer daemon: boot check: {e}"));
            return vec![];
        }
    };
    let current = boot_id();
    let stored = reg.get(BOOT_KEY).ok().flatten();
    if let Some(c) = &current {
        let _ = reg.put(BOOT_KEY, c);
    }
    if takeover {
        return vec![];
    }
    let cause = if is_reboot(stored.as_deref(), current.as_deref()) {
        "machine rebooted"
    } else {
        "daemon restarted"
    };
    let nudge = continue_prompt(cause);
    let mode = after_reboot(&reg);
    let saved: Vec<Saved> = reg
        .get(TERMS_KEY)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let codex_dir = crate::agents::config_dir(crate::agents::CODEX);
    let (threads, parents) = crate::codex::load(&codex_dir, state_dir);
    let saved = remap_codex_roots(&parents, saved);
    let probe = crate::procs::System;
    let ctx = crate::Ctx::from_env(&probe);
    let (mut saved, begun) = crate::begun::settle(&ctx, &reg, &threads, saved);
    let transcript = |agent: &str, sid: &str| {
        crate::activity::find_transcript(
            &crate::agents::config_dir(crate::agents::CLAUDE),
            &codex_dir,
            &crate::agents::config_dir(crate::agents::GEMINI),
            agent,
            sid,
        )
    };
    let mut waiting = std::collections::HashMap::new();
    for s in &mut saved {
        if begun.contains(&s.id) {
            crate::deliver::first_taken(&s.id);
            crate::deliver::settle_unknown(&s.id);
            continue;
        }
        let agent = s.agent.as_deref().and_then(crate::agents::get);
        let launched = crate::agents::of_launch_argv(&s.launch);
        if s.agent.is_none() && launched.is_some_and(|a| a.transcript.is_some()) {
            // It wrote no session down, so it was told nothing.
            waiting.extend(crate::first::get(&s.id).map(|f| (s.id.clone(), f)));
            continue;
        }
        let written = agent
            .zip(s.session.as_deref())
            .and_then(|(a, sid)| transcript(a.id, sid));
        crate::deliver::settle_taken(&s.id, agent, written.as_deref());
        let Some(first) = crate::deliver::unfinished(&s.id, agent, written.as_deref()) else {
            continue;
        };
        waiting.insert(s.id.clone(), first);
        // An agent that was told nothing yet has no session to resume.
        let blank = agent.is_some_and(|a| a.transcript.is_some()) && written.is_none();
        s.unstarted |= blank && s.task_id.is_some();
    }
    let Wanted { keep, how, again } = still_wanted(&ctx, &reg, saved, &begun);
    let (saved, mut restart) = triage(keep, |agent, sid| transcript(agent, sid).is_some());
    restart.extend(again);
    let restart = if mode == AfterReboot::Agents {
        restart
    } else {
        vec![]
    };
    let todo = plan(saved, mode, |p| Path::new(p).is_dir());
    let (mut agents, mut shells, mut resumed) = (0, 0, 0);
    for r in todo {
        let s = r.saved;
        let agent = s.agent.as_deref().and_then(crate::agents::get);
        let launched = agent.is_none() && crate::agents::of_launch_argv(&r.cmd).is_some();
        let applied = agent
            .map(|a| crate::profiles::for_restore(state_dir, a, &s.cwd, s.profile.as_ref()))
            .unwrap_or_default();
        let env = match (how.get(&s.id), &s.task_id) {
            (Some(again), _) if !r.cmd.is_empty() => again.env(applied.env),
            (_, Some(task)) if !r.cmd.is_empty() => crate::tasks::agent_env(task, applied.env),
            _ => applied.env,
        };
        let spawned = crate::term::spawn(crate::term::Spec {
            id: Some(s.id.clone()),
            cwd: s.cwd.clone(),
            shown: Some(s.shown.clone()).filter(|c| !c.is_empty() && launched),
            cmd: r.cmd,
            env,
            cols: s.cols.max(20),
            rows: s.rows.max(5),
            title: Some(s.title.clone()).filter(|t| !t.is_empty()),
            line_id: s.line_id.clone(),
            task_id: s.task_id.clone(),
            session: s.session.clone(),
            flags: s.flags.clone(),
            profile: applied.chip,
            ..Default::default()
        });
        if let Ok(t) = &spawned {
            t.set_workspace(s.workspace_id.clone());
            t.set_title(s.title_override.clone());
            let first = waiting
                .remove(&s.id)
                .filter(|_| agent.is_some() || launched);
            if first.is_none() {
                crate::first::forget(&s.id);
            }
            if first.is_some() || (agent.is_some() && s.busy) {
                resumed += usize::from(first.is_none());
                let first = first.unwrap_or_else(|| crate::first::First {
                    text: nudge.clone(),
                    ..Default::default()
                });
                crate::deliver::when_started(t, first);
            }
        }
        match spawned {
            Ok(_) if agent.is_some() => agents += 1,
            Ok(_) => shells += 1,
            Err(e) => crate::dlog::line(
                "warn",
                &format!(
                    "overseer daemon: after reboot: term {} not restored: {e}",
                    s.id
                ),
            ),
        }
    }
    crate::dlog::line(
        "info",
        &format!(
            "overseer daemon: {cause}; restored {agents} agent sessions ({resumed} told to carry on) and {shells} shells, {} tasks to start again ({})",
            restart.len(),
            mode.as_str()
        ),
    );
    restart
}

pub fn restart_tasks(ctx: &crate::Ctx, todo: &[crate::tasks::Unstarted]) {
    for u in todo {
        if let Err((_, e)) = crate::tasks::restart_unstarted(ctx, u) {
            crate::dlog::line(
                "warn",
                &format!("overseer daemon: task {} not started again: {e}", u.task_id),
            );
        }
    }
}

pub fn persist(state_dir: &Path, lines: &[Line]) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let saved = saved_of(&crate::term::all(), lines);
    write(state_dir, &saved, &mut last);
}

/// A terminal that was just started, before the next scan sees it.
pub fn remember(state_dir: &Path, term: &std::sync::Arc<crate::term::Term>) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_none() {
        // Nothing was scanned since the start: the list is still the one of the last daemon.
        match Registry::open(state_dir).and_then(|r| r.get(TERMS_KEY)) {
            Ok(saved) => *last = saved,
            Err(_) => return,
        }
    }
    let known = last.as_deref().and_then(|s| serde_json::from_str(s).ok());
    let mut saved: Vec<Saved> = known.unwrap_or_default();
    let id = term.info().id;
    saved.retain(|s| s.id != id);
    saved.extend(saved_of(std::slice::from_ref(term), &[]));
    write(state_dir, &saved, &mut last);
}

fn saved_of(terms: &[std::sync::Arc<crate::term::Term>], lines: &[Line]) -> Vec<Saved> {
    let infos: Vec<Info> = terms.iter().map(|t| t.info()).collect();
    let mut saved = snapshot(&infos, lines);
    for s in saved.iter_mut().filter(|s| !s.launch.is_empty()) {
        let term = terms.iter().find(|t| t.info().id == s.id);
        s.told = term.is_some_and(|t| !t.told_nothing());
        s.created_ms = term.map_or(0, |t| t.info().created_ms);
        s.shown = term
            .map(|t| t.info())
            .filter(|i| i.run.is_some())
            .map_or(vec![], |i| i.cmd);
    }
    saved
}

fn write(state_dir: &Path, saved: &[Saved], last: &mut Option<String>) {
    let text = serde_json::to_string(saved).unwrap_or_default();
    if last.as_deref() == Some(text.as_str()) {
        return;
    }
    if Registry::open(state_dir)
        .and_then(|r| r.put(TERMS_KEY, &text))
        .is_ok()
    {
        *last = Some(text);
    }
}

fn payload(state_dir: &Path, reg: &Registry) -> Value {
    let env = autostart::Env::current(state_dir);
    json!({
        "afterReboot": after_reboot(reg).as_str(),
        "autostart": autostart::status(&env, &autostart::run_cmd),
    })
}

pub fn routes(method: &str, segs: &[&str], body: &Value, state_dir: &Path) -> Option<(u16, Value)> {
    if segs != ["v1", "lifecycle"] {
        return None;
    }
    let reg = match Registry::open(state_dir) {
        Ok(r) => r,
        Err(e) => return Some(err(500, e)),
    };
    match method {
        "GET" => Some((200, payload(state_dir, &reg))),
        "PATCH" => {
            if let Some(v) = body.get("afterReboot") {
                let Some(m) = v.as_str().and_then(AfterReboot::parse) else {
                    return Some(err(400, "afterReboot must be agents, shells or nothing"));
                };
                if let Err(e) = reg.put(AFTER_KEY, m.as_str()) {
                    return Some(err(500, e));
                }
            }
            let env = autostart::Env::current(state_dir);
            let mut errors = vec![];
            match body.get("autostart").and_then(Value::as_bool) {
                Some(true) => errors.extend(autostart::enable(&env, &autostart::run_cmd).err()),
                Some(false) => errors.extend(autostart::disable(&env, &autostart::run_cmd).err()),
                None => {}
            }
            if body.get("linger").and_then(Value::as_bool) == Some(true) {
                errors.extend(autostart::enable_linger(&env, &autostart::run_cmd, state_dir).err());
            }
            let mut out = payload(state_dir, &reg);
            if !errors.is_empty() {
                out["error"] = json!(errors.join("; "));
            }
            Some((200, out))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_SAVED: &str = r#"{"id":"t","cwd":"/w","title":"T","cols":80,"rows":24,"agent":"claude","session":"s","flags":["--x"],"lineId":"l","taskId":"k","workspaceId":"w1","titleOverride":"O","profile":{"id":"p1","name":"Fast","model":"m","effort":"high"}}"#;

    #[test]
    fn saved_json_is_pinned() {
        let sv = Saved {
            id: "t".into(),
            cwd: "/w".into(),
            title: "T".into(),
            cols: 80,
            rows: 24,
            agent: Some("claude".into()),
            session: Some("s".into()),
            flags: vec!["--x".into()],
            line_id: Some("l".into()),
            task_id: Some("k".into()),
            workspace_id: Some("w1".into()),
            title_override: Some("O".into()),
            profile: Some(crate::profiles::Chip {
                id: "p1".into(),
                name: "Fast".into(),
                model: "m".into(),
                effort: "high".into(),
            }),
            launch: vec![],
            busy: false,
            unstarted: false,
            created_ms: 0,
            told: false,
            shown: vec![],
        };
        let want: serde_json::Value = serde_json::from_str(FULL_SAVED).unwrap();
        assert_eq!(serde_json::to_value(&sv).unwrap(), want);
        assert_eq!(serde_json::from_str::<Saved>(FULL_SAVED).unwrap(), sv);
    }

    #[test]
    fn an_agent_that_never_started_a_turn_comes_back_as_a_fresh_agent() {
        let terms = [
            info("t1", &["codex"], false),
            info("t2", &["/usr/bin/codex", "--no-daemon"], false),
            info("t3", &["claude", "--session-id", "s9"], false),
            info("t4", &["codex", "resume", "x"], false),
            info("t5", &["zsh"], false),
        ];
        let saved = snapshot(&terms, &[]);
        let all = plan(saved.clone(), AfterReboot::Agents, |_| true);
        assert_eq!(all[0].cmd, ["codex"]);
        assert_eq!(all[1].cmd, ["/usr/bin/codex", "--no-daemon"]);
        assert!(
            all[2].cmd.is_empty(),
            "a pinned session id is not started twice"
        );
        assert!(all[3].cmd.is_empty());
        assert!(all[4].cmd.is_empty(), "a shell stays a shell");
        assert!(all[0].saved.launch.is_empty() && all[0].saved.agent.is_none());
        let mut tasked = saved[0].clone();
        tasked.task_id = Some("task-1".into());
        let kept = plan(vec![tasked.clone()], AfterReboot::Agents, |_| true);
        assert_eq!(
            kept[0].saved.task_id.as_deref(),
            Some("task-1"),
            "a relaunched agent keeps its task"
        );
        tasked.launch = vec![];
        let dropped = plan(vec![tasked], AfterReboot::Agents, |_| true);
        assert_eq!(
            dropped[0].saved.task_id, None,
            "a shell restored in its place does not claim the task"
        );
        let shells = plan(saved, AfterReboot::Shells, |_| true);
        assert!(
            shells.iter().all(|r| r.cmd.is_empty()),
            "shells only restores shells"
        );
        let json = serde_json::to_string(&snapshot(&terms[..1], &[])).unwrap();
        assert!(json.contains(r#""launch":["codex"]"#));
        let line_json = serde_json::to_string(&snapshot(&terms[4..], &[])).unwrap();
        assert!(!line_json.contains("launch"));
    }

    #[test]
    fn only_an_agent_caught_mid_turn_is_marked_to_carry_on() {
        let terms = [
            info("t1", &["claude"], false),
            info("t2", &["claude"], false),
            info("t3", &["claude"], false),
            info("t4", &["claude"], false),
            info("t5", &["codex"], false),
        ];
        let mut working = line("L1", "t1", "s1", true);
        working.busy = true;
        working.busy_known = true;
        let idle = line("L2", "t2", "s2", true);
        let mut asking = line("L3", "t3", "s3", true);
        asking.busy = true;
        asking.busy_known = true;
        asking.needs_input = true;
        let mut unknown = line("L4", "t4", "s4", true);
        unknown.busy = true;
        let saved = snapshot(&terms, &[working, idle, asking, unknown]);
        assert_eq!(
            saved.iter().map(|s| s.busy).collect::<Vec<_>>(),
            [true, false, false, false, false],
            "idle, waiting on the user or of unknown state is not resumed mid-turn"
        );
        let json = serde_json::to_string(&saved[1..]).unwrap();
        assert!(!json.contains("busy"), "{json}");
        let back: Vec<Saved> =
            serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(back, saved);
        let todo = plan(saved.clone(), AfterReboot::Agents, |_| true);
        assert!(todo[0].saved.busy && todo[0].cmd.contains(&"--resume".to_string()));
        let mut fresh = saved[4].clone();
        fresh.busy = true;
        assert!(
            !plan(vec![fresh], AfterReboot::Agents, |_| true)[0]
                .saved
                .busy,
            "a relaunched agent has no turn to carry on"
        );
        let mut gone = saved[0].clone();
        gone.agent = None;
        assert!(
            !plan(vec![gone], AfterReboot::Agents, |_| true)[0]
                .saved
                .busy,
            "a shell is never told to carry on"
        );
    }

    #[test]
    fn the_continue_prompt_names_the_cause_and_the_lost_sub_agents() {
        let p = continue_prompt("machine rebooted");
        assert!(p.contains("machine rebooted"), "{p}");
        assert!(p.contains("sub-agents") && p.contains("carry on"), "{p}");
        assert!(!p.contains('\n'), "a single line is typed as one prompt");
    }

    #[test]
    fn an_agent_the_scanner_never_saw_in_its_term_is_marked_unstarted() {
        let mut task = info("t1", &["claude", "--session-id", "s1"], false);
        task.task_id = Some("k1".into());
        task.agent = Some("claude".into());
        task.session = Some("s1".into());
        task.line_id = Some("L1".into());
        task.agent_pending = true;
        let mut resumed = info("t2", &["claude", "--resume", "s2"], false);
        resumed.agent = Some("claude".into());
        resumed.session = Some("s2".into());
        resumed.line_id = Some("L2".into());
        resumed.agent_pending = true;
        let mut closed = resumed.clone();
        closed.id = "t3".into();
        closed.agent_pending = false;
        let lines = [line("L2", "t2", "s2", false), line("L3", "t3", "s2", false)];
        let saved = snapshot(&[task.clone(), resumed, closed], &lines);
        assert!(saved[0].unstarted, "a task cut off before its agent ran");
        assert_eq!(saved[0].session.as_deref(), Some("s1"));
        assert_eq!(saved[0].task_id.as_deref(), Some("k1"));
        assert!(
            saved[1].unstarted,
            "an agent being resumed, cut off again before it was seen"
        );
        assert_eq!(saved[1].session.as_deref(), Some("s2"));
        assert!(
            saved[1].launch.is_empty(),
            "a resume is never run as a fresh start"
        );
        assert!(
            !saved[2].unstarted && saved[2].session.is_none(),
            "an agent seen in its term and then closed stays closed"
        );
        let json = serde_json::to_string(&saved[2]).unwrap();
        assert!(!json.contains("unstarted"), "{json}");
        let seen = snapshot(&[task], &[line("L1", "t1", "s1", true)]);
        assert!(!seen[0].unstarted, "a running agent is resumed as usual");
    }

    #[cfg(unix)]
    #[test]
    fn link_lines_clears_the_pending_mark_only_for_a_live_agent() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!(
            "sb-pending-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        std::fs::create_dir_all(&d).unwrap();
        let bin = d.join("claude");
        std::fs::write(&bin, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let t = crate::term::spawn(crate::term::Spec {
            cwd: d.to_string_lossy().into_owned(),
            cmd: vec![
                bin.to_string_lossy().into_owned(),
                "--resume".into(),
                "sid".into(),
            ],
            session: Some("sid".into()),
            cols: 80,
            rows: 24,
            ..Default::default()
        });
        let Ok(t) = t else {
            return;
        };
        let id = t.info().id;
        assert!(
            t.info().agent_pending,
            "a launched agent with a session waits to be seen"
        );
        crate::term::link_lines(&[line("L", &id, "sid", false)]);
        assert!(t.info().agent_pending, "a dead line does not count");
        crate::term::link_lines(&[line("L", &id, "sid", true)]);
        assert!(!t.info().agent_pending);
        let _ = t.kill();
        crate::term::remove(&id);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn triage_starts_again_only_the_tasks_without_a_conversation() {
        let unstarted = |id: &str, sid: &str| Saved {
            id: id.into(),
            cwd: "/w".into(),
            cols: 10,
            rows: 2,
            agent: Some("claude".into()),
            session: Some(sid.into()),
            line_id: Some(format!("L-{id}")),
            task_id: Some(format!("k-{id}")),
            unstarted: true,
            ..Default::default()
        };
        let other = Saved {
            id: "sh".into(),
            cwd: "/w".into(),
            ..Default::default()
        };
        let mut plain = unstarted("t3", "never");
        plain.task_id = None;
        let mut unpinned = unstarted("t4", "never");
        unpinned.task_id = None;
        unpinned.launch = vec!["claude".into()];
        let (keep, restart) = triage(
            vec![
                unstarted("t1", "fresh"),
                unstarted("t2", "talked"),
                other,
                plain,
                unpinned,
            ],
            |agent, sid| agent == "claude" && sid == "talked",
        );
        assert_eq!(
            restart,
            [crate::tasks::Unstarted {
                task_id: "k-t1".into(),
                term_id: "t1".into(),
                line_id: Some("L-t1".into()),
                session: "fresh".into(),
                size: (20, 5),
            }]
        );
        assert_eq!(
            keep.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["t2", "sh", "t3", "t4"]
        );
        assert!(
            keep[2].session.is_none() && keep[2].launch.is_empty(),
            "an agent with nothing to resume comes back as a shell"
        );
        assert_eq!(
            keep[3].launch,
            ["claude"],
            "or fresh when its launch was not pinned"
        );
        assert!(!keep[0].unstarted);
        let resumed = plan(keep, AfterReboot::Agents, |_| true);
        assert_eq!(resumed[0].cmd, ["claude", "--resume", "talked"]);
        assert_eq!(
            resumed[0].saved.task_id.as_deref(),
            Some("k-t2"),
            "a task whose agent already talked is resumed and keeps its task"
        );
    }

    #[test]
    fn saved_minimal_json_takes_defaults() {
        let sv: Saved = serde_json::from_str(r#"{"id":"t","cwd":"/w"}"#).unwrap();
        assert_eq!(
            sv,
            Saved {
                id: "t".into(),
                cwd: "/w".into(),
                ..Default::default()
            }
        );
        assert!(sv.flags.is_empty() && sv.agent.is_none() && sv.cols == 0);
    }

    fn info(id: &str, cmd: &[&str], exited: bool) -> Info {
        Info {
            id: id.into(),
            pid: 1,
            cwd: format!("/w/{id}"),
            cmd: cmd.iter().map(|s| s.to_string()).collect(),
            title: id.into(),
            title_override: None,
            cols: 100,
            rows: 30,
            created_ms: 0,
            exited,
            exit_code: None,
            line_id: None,
            task_id: None,
            agent: None,
            session: None,
            flags: vec![],
            sized_by: None,
            profile: None,
            workspace_id: None,
            resume: None,
            agent_pending: false,
            run: None,
        }
    }

    fn line(id: &str, term: &str, sid: &str, alive: bool) -> Line {
        Line {
            id: id.into(),
            agent: "claude",
            session_id: sid.into(),
            term_id: Some(term.into()),
            pid: alive.then_some(42),
            state: if alive {
                crate::wire::STATE_ACTIVE
            } else {
                crate::wire::STATE_IDLE
            },
            launch_args: vec!["--model".into(), "opus".into()],
            ..Default::default()
        }
    }

    #[test]
    fn reboot_is_a_changed_boot_id() {
        assert!(is_reboot(Some("a"), Some("b")));
        assert!(!is_reboot(Some("a"), Some("a")), "daemon restart");
        assert!(!is_reboot(None, Some("b")), "first run");
        assert!(!is_reboot(Some("a"), None));
        assert_eq!(
            parse_boottime("{ sec = 1793300000, usec = 412345 } Thu Oct 29 21:00:00 2026\n")
                .as_deref(),
            Some("1793300000")
        );
        assert_eq!(parse_boottime("garbage"), None);
    }

    #[test]
    fn snapshot_keeps_live_terms_with_the_agent_session_each_runs_now() {
        let terms = [
            info("t1", &["claude", "--session-id", "launch"], false),
            info("t2", &["zsh"], false),
            info("t3", &["claude"], true),
            info(
                "t4",
                &["sh", "-c", "trap : INT; sb stub L9; exec sh"],
                false,
            ),
            info("t5", &["claude", "--resume", "dead"], false),
            info(
                "t6",
                &["sh", "-c", "trap : INT; sb stub L6; exec sh"],
                false,
            ),
        ];
        let lines = [
            line("L1", "t1", "current", true),
            line("L5", "t5", "dead", false),
            line("L6", "t6", "resumed", true),
        ];
        let mut terms = terms;
        terms[1].workspace_id = Some("w1".into());
        terms[1].title_override = Some("build".into());
        let chip = crate::profiles::Chip {
            id: "economy".into(),
            name: "Economy".into(),
            model: "sonnet".into(),
            effort: "low".into(),
        };
        terms[0].profile = Some(chip.clone());
        terms[1].profile = Some(chip.clone());
        let s = snapshot(&terms, &lines);
        assert_eq!(s[0].profile, Some(chip), "the agent keeps its profile chip");
        assert_eq!(s[1].profile, None, "a shell left by the agent has no chip");
        assert_eq!(
            s.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["t1", "t2", "t5", "t6"]
        );
        assert_eq!(
            s[3].session.as_deref(),
            Some("resumed"),
            "an agent resumed under the held wrapper is restored like any other"
        );
        assert_eq!(s[1].workspace_id.as_deref(), Some("w1"));
        assert_eq!(s[1].title_override.as_deref(), Some("build"));
        assert_eq!(s[0].session.as_deref(), Some("current"));
        assert_eq!(s[0].agent.as_deref(), Some("claude"));
        assert_eq!(s[0].line_id.as_deref(), Some("L1"));
        assert_eq!(s[0].flags, ["--model", "opus"]);
        assert_eq!(s[1].agent, None);
        assert_eq!(
            s[2].session, None,
            "an agent that was not running stays stopped"
        );
    }

    #[test]
    fn a_term_shared_by_several_lines_snapshots_its_own_line() {
        let mut t = info("t1", &["codex"], false);
        t.line_id = Some("L-root".into());
        let lines = [
            line("L-sub", "t1", "sub-sid", true),
            line("L-root", "t1", "root-sid", true),
        ];
        let s = snapshot(&[t], &lines);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].line_id.as_deref(), Some("L-root"));
        assert_eq!(s[0].session.as_deref(), Some("root-sid"));
        let lines2 = [
            line("L-sub", "t2", "sub-sid", true),
            line("L-root", "t2", "root-sid", true),
        ];
        let s = snapshot(&[info("t2", &["codex"], false)], &lines2);
        assert_eq!(s[0].line_id.as_deref(), Some("L-sub"));
    }

    #[test]
    fn a_saved_codex_sub_agent_session_is_remapped_to_its_root() {
        let d = std::env::temp_dir().join(format!(
            "sb-lifecycle-codex-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&d);
        let day = d.join("sessions/2026/11/19");
        std::fs::create_dir_all(&day).unwrap();
        let meta = |id: &str, ts: &str, parent: Option<&str>| {
            let source = match parent {
                Some(p) => {
                    serde_json::json!({"subagent": {"thread_spawn": {"parent_thread_id": p}}})
                }
                None => serde_json::json!("vscode"),
            };
            serde_json::json!({
                "type": "session_meta",
                "payload": {"id": id, "timestamp": format!("2026-11-19T{ts}Z"), "cwd": "/w",
                            "source": source, "thread_source": parent.map(|_| "subagent")}
            })
            .to_string()
        };
        std::fs::write(
            day.join("rollout-10-00-00-root-r.jsonl"),
            format!("{}\n", meta("root-r", "10-00-00", None)),
        )
        .unwrap();
        std::fs::write(
            day.join("rollout-12-00-00-sub-s.jsonl"),
            format!("{}\n", meta("sub-s", "12-00-00", Some("root-r"))),
        )
        .unwrap();
        let saved = vec![Saved {
            id: "t1".into(),
            cwd: "/w".into(),
            agent: Some("codex".into()),
            session: Some("sub-s".into()),
            ..Default::default()
        }];
        let out = remap_codex_roots(&crate::codex::load(&d, &d.join("state")).1, saved);
        assert_eq!(
            out[0].session.as_deref(),
            Some("root-r"),
            "the persisted sub-agent id resumes the root session"
        );
        let saved = vec![Saved {
            id: "t2".into(),
            cwd: "/w".into(),
            agent: Some("codex".into()),
            session: Some("root-r".into()),
            ..Default::default()
        }];
        assert_eq!(
            remap_codex_roots(&crate::codex::load(&d, &d.join("state")).1, saved)[0]
                .session
                .as_deref(),
            Some("root-r"),
            "a root session is left alone"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_stored_initial_prompt_is_not_passed_to_resume() {
        let resumed = |agent: &str, flags: &[&str]| {
            let s = Saved {
                id: "t".into(),
                cwd: "/w".into(),
                agent: Some(agent.into()),
                session: Some("sid".into()),
                flags: flags.iter().map(|f| f.to_string()).collect(),
                ..Default::default()
            };
            plan(vec![s], AfterReboot::Agents, |_| true).remove(0).cmd
        };
        assert_eq!(
            resumed("claude", &["--effort", "high", "File this issue"]),
            ["claude", "--effort", "high", "--resume", "sid"]
        );
        assert_eq!(
            resumed("codex", &["-m", "o3", "File this issue"]),
            ["codex", "resume", "-m", "o3", "sid"]
        );
        assert_eq!(
            resumed("gemini", &["-m", "pro"]),
            ["gemini", "-m", "pro", "--resume", "sid"]
        );
    }

    #[test]
    fn plan_follows_the_setting() {
        let terms = [
            info("t1", &["claude"], false),
            info("t2", &["zsh"], false),
            info("t3", &["zsh"], false),
        ];
        let saved = snapshot(&terms, &[line("L1", "t1", "s1", true)]);
        let exists = |p: &str| p != "/w/t3";
        let agents = plan(saved.clone(), AfterReboot::Agents, exists);
        assert_eq!(agents.len(), 2, "missing cwd is skipped");
        assert_eq!(
            agents[0].cmd,
            ["claude", "--model", "opus", "--resume", "s1"]
        );
        assert_eq!(agents[0].saved.line_id.as_deref(), Some("L1"));
        assert_eq!(
            agents[1].cmd,
            Vec::<String>::new(),
            "shells start the login shell"
        );
        let mut shell = saved[1].clone();
        shell.profile = Some(crate::profiles::Chip::default());
        assert_eq!(
            plan(vec![shell], AfterReboot::Agents, exists)[0]
                .saved
                .profile,
            None,
            "a term restored as a shell drops the chip"
        );
        let shells = plan(saved.clone(), AfterReboot::Shells, exists);
        assert_eq!(shells.len(), 1);
        assert_eq!(shells[0].saved.id, "t2");
        assert!(plan(saved, AfterReboot::Nothing, exists).is_empty());
    }

    #[test]
    fn on_start_restores_after_a_reboot_or_a_restart_but_not_a_takeover() {
        let d = std::env::temp_dir().join(format!(
            "sb-lifecycle-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        std::fs::create_dir_all(&d).unwrap();
        let reg = Registry::open(&d).unwrap();
        let cwd = d.to_string_lossy().into_owned();
        let saved = vec![Saved {
            id: "sbtest-restore-1".into(),
            cwd: cwd.clone(),
            cols: 80,
            rows: 24,
            workspace_id: Some("w1".into()),
            title_override: Some("build".into()),
            ..Default::default()
        }];
        reg.put(TERMS_KEY, &serde_json::to_string(&saved).unwrap())
            .unwrap();
        let Some(now) = boot_id() else {
            return;
        };
        reg.put(BOOT_KEY, "an-older-boot").unwrap();
        on_start(&d, true);
        assert!(
            crate::term::get("sbtest-restore-1").is_none(),
            "takeover: nothing"
        );
        reg.put(BOOT_KEY, "an-older-boot").unwrap();
        reg.put(AFTER_KEY, "nothing").unwrap();
        on_start(&d, false);
        assert!(
            crate::term::get("sbtest-restore-1").is_none(),
            "setting: nothing"
        );
        assert_eq!(reg.get(BOOT_KEY).unwrap(), Some(now.clone()));
        reg.put(BOOT_KEY, "an-older-boot").unwrap();
        reg.put(AFTER_KEY, "shells").unwrap();
        on_start(&d, false);
        let t = crate::term::get("sbtest-restore-1").expect("restored after a reboot");
        assert_eq!(t.info().cwd, cwd);
        assert_eq!(t.info().workspace_id.as_deref(), Some("w1"));
        assert_eq!(t.info().title_override.as_deref(), Some("build"));
        let _ = t.kill();
        crate::term::remove("sbtest-restore-1");
        reg.put(BOOT_KEY, &now).unwrap();
        on_start(&d, false);
        let t = crate::term::get("sbtest-restore-1")
            .expect("restored after a restart on the same boot");
        let _ = t.kill();
        let _ = std::fs::remove_dir_all(&d);
    }
}
