use crate::http::{bad, Res};
use crate::registry::{db, Registry};
use crate::status;
use crate::tasks::{self, Task};
use crate::util::same_dir;
use crate::Ctx;
use serde_json::{json, Value};

pub const ORIGIN: &str = "agent";
pub const MAX_DEPTH: usize = 3;
pub const MAX_LIVE_CHILDREN: usize = 8;
pub const MAX_WORKERS: usize = 32;
pub const MAX_LIVE_PER_PROJECT: usize = 16;
const MAX_CHAIN: usize = 32;

static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn spawn_lock() -> std::sync::MutexGuard<'static, ()> {
    SPAWN.lock().unwrap_or_else(|e| e.into_inner())
}

fn live(t: &Task) -> bool {
    !status::is_done(&t.status)
}

fn active(t: &Task) -> bool {
    t.status == status::AUTO
        || t.status == status::IN_PROGRESS
        || (t.status == status::IN_TESTING && t.live_term().is_some())
}

pub fn check_workers(all: &[Task], root: &Task) -> Res<()> {
    let live = all
        .iter()
        .filter(|t| t.parent_id.as_deref() == Some(root.id.as_str()) && live(t))
        .count();
    if live >= MAX_WORKERS {
        return Err((
            429,
            format!(
                "task #{} already has {MAX_WORKERS} open subtasks: wait for some to finish.",
                root.number
            ),
        ));
    }
    Ok(())
}

fn working(t: &Task) -> bool {
    t.status == status::AUTO || t.status == status::IN_PROGRESS
}

pub const ACP_OWNER: &str = "acp-session";

pub fn is_acp_owner(t: &Task) -> bool {
    t.task_type.as_deref() == Some(ACP_OWNER)
}

pub fn acp_owner(ctx: &Ctx, id: &str) -> Option<Task> {
    let s = crate::acp::get(&ctx.state_dir, id).ok()?;
    let cwd = s.cwd_str();
    let project = tasks::main_root(&mut crate::git::Git::default(), &cwd)
        .map(|r| r.0)
        .unwrap_or(cwd);
    let now = crate::util::now_ms();
    Some(Task {
        id: s.id.clone(),
        title: format!("{} session", s.agent_name()),
        project,
        status: if s.is_stopped() {
            status::COMPLETED
        } else {
            status::IN_PROGRESS
        }
        .into(),
        agent: s.agent_id().into(),
        task_type: Some(ACP_OWNER.into()),
        parent_id: s.parent().map(String::from),
        cap: (s.is_read_only() || s.in_read_only_mode()).then(|| Cap::ReadOnly.name().into()),
        created_ms: now,
        updated_ms: now,
        ..Default::default()
    })
}

pub fn owner(ctx: &Ctx, reg: &Registry, id: &str) -> Res<Task> {
    match tasks::get(reg, id) {
        Ok(t) => Ok(t),
        Err(e) => acp_owner(ctx, id).ok_or(e),
    }
}

pub fn depth(all: &[Task], t: &Task) -> usize {
    let mut n = 0;
    let mut cur = t.parent_id.clone();
    while let Some(p) = cur {
        n += 1;
        if n > MAX_CHAIN {
            break;
        }
        cur = match all.iter().find(|x| x.id == p) {
            Some(x) => x.parent_id.clone(),
            None => crate::acp::live_parent_of(&p).flatten(),
        };
    }
    n
}

pub fn check_spawn(all: &[Task], parent: &Task, project: &str) -> Res<()> {
    let (acp_children, acp_project) = acp_counts(parent, project);
    if depth(all, parent) + 1 > MAX_DEPTH {
        return Err((
            429,
            format!(
                "delegation is limited to {MAX_DEPTH} levels deep: do this work yourself. Do not retry."
            ),
        ));
    }
    let children = all
        .iter()
        .filter(|t| t.parent_id.as_deref() == Some(parent.id.as_str()) && active(t))
        .count()
        + acp_children;
    if children >= MAX_LIVE_CHILDREN {
        return Err((
            429,
            format!(
                "you already have {MAX_LIVE_CHILDREN} delegated tasks running: await or cancel some first."
            ),
        ));
    }
    let in_project = all
        .iter()
        .filter(|t| {
            t.project == project
                && t.origin.as_deref() == Some(ORIGIN)
                && active(t)
                && !t
                    .parent_id
                    .as_deref()
                    .and_then(|p| all.iter().find(|x| x.id == p))
                    .is_some_and(|p| p.quorum.is_some())
        })
        .count()
        + acp_project;
    if in_project >= MAX_LIVE_PER_PROJECT {
        return Err((
            429,
            format!(
                "{MAX_LIVE_PER_PROJECT} agent-created tasks already run in this project: wait for some to finish."
            ),
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cap {
    None,
    Ask,
    ReadOnly,
}

fn level_of(ctx: &Ctx, reg: &Registry, t: &Task) -> Result<crate::agents::Level, String> {
    let Some(agent) = crate::agents::get(&t.agent) else {
        return Ok(crate::agents::Level::Ask);
    };
    let mut extra = tasks::applied(ctx, t).extra;
    if agent.start_args {
        extra.extend(ctx.config.start_args.iter().cloned());
    }
    let auto = crate::agents::auto_approve_enabled(reg, &t.agent)?;
    let level = crate::agents::approval_level(agent.id, &extra, auto);
    let running = t
        .live_term()
        .map(|x| x.info().cmd)
        .filter(|c| crate::agents::of_launch_argv(c).is_some_and(|a| a.id == agent.id));
    let level = running.map_or(level, |c| {
        level.min(crate::agents::approval_level(agent.id, &c[1..], false))
    });
    let cwd = t.worktree_path.as_deref().unwrap_or(&t.project);
    if level == crate::agents::Level::Ask
        && crate::approval_cfg::config_read_only(agent.id, &extra, std::path::Path::new(cwd))
    {
        return Ok(crate::agents::Level::ReadOnly);
    }
    Ok(level)
}

impl Cap {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Cap::None => "none",
            Cap::Ask => "ask",
            Cap::ReadOnly => "readonly",
        }
    }

    fn parse(s: &str) -> Option<Cap> {
        match s {
            "none" => Some(Cap::None),
            "ask" => Some(Cap::Ask),
            "readonly" => Some(Cap::ReadOnly),
            _ => None,
        }
    }

    fn rank(self) -> u8 {
        match self {
            Cap::None => 0,
            Cap::Ask => 1,
            Cap::ReadOnly => 2,
        }
    }

    fn max(self, other: Cap) -> Cap {
        if other.rank() > self.rank() {
            other
        } else {
            self
        }
    }
}

fn applies(t: &Task) -> bool {
    t.origin.as_deref() == Some(ORIGIN) || crate::quorum::is_reviewer(t)
}

fn stored(t: &Task) -> Option<Cap> {
    t.cap.as_deref().and_then(Cap::parse)
}

fn of_level(level: crate::agents::Level) -> Cap {
    match level {
        crate::agents::Level::ReadOnly => Cap::ReadOnly,
        crate::agents::Level::Ask => Cap::Ask,
        _ => Cap::None,
    }
}

fn derive(ctx: &Ctx, reg: &Registry, t: &Task) -> Result<Cap, String> {
    let mut cap = Cap::None;
    let mut cur = t.clone();
    for _ in 0..=MAX_CHAIN {
        let Some(pid) = cur.parent_id.clone() else {
            return Ok(cap);
        };
        let Ok(parent) = owner(ctx, reg, &pid) else {
            return Ok(cap.max(Cap::Ask));
        };
        cap = cap.max(if is_acp_owner(&parent) {
            Cap::Ask
        } else {
            of_level(level_of(ctx, reg, &parent)?)
        });
        if let Some(c) = stored(&parent) {
            return Ok(cap.max(c));
        }
        cur = parent;
    }
    Ok(Cap::ReadOnly)
}

pub fn cap(ctx: &Ctx, reg: &Registry, t: &Task) -> Result<Cap, String> {
    if !applies(t) {
        return Ok(Cap::None);
    }
    if let Some(c) = stored(t) {
        return Ok(c);
    }
    derive(ctx, reg, t)
}

pub fn stamp(ctx: &Ctx, reg: &Registry, t: &mut Task) -> Result<(), String> {
    if applies(t) && stored(t).is_none() {
        t.cap = Some(derive(ctx, reg, t)?.name().into());
    }
    Ok(())
}

pub fn check_child(ctx: &Ctx, reg: &Registry, parent: &Task, agent: &str) -> Res<()> {
    let probe = Task {
        parent_id: Some(parent.id.clone()),
        origin: Some(ORIGIN.into()),
        agent: agent.into(),
        quorum: None,
        cap: None,
        ..parent.clone()
    };
    check_cap(ctx, reg, &probe).map(|_| ())
}

pub fn check_cap(ctx: &Ctx, reg: &Registry, t: &Task) -> Result<Cap, (u16, String)> {
    let c = cap(ctx, reg, t).map_err(|e| (500, e))?;
    check_agent(c, &t.agent, &t.project)?;
    Ok(c)
}

fn check_agent(c: Cap, agent: &str, project: &str) -> Res<()> {
    if c == Cap::ReadOnly {
        if let Some(why) = crate::agents::read_only_refusal(agent, std::path::Path::new(project)) {
            return Err((409, why));
        }
    }
    if c == Cap::ReadOnly && crate::agents::read_only_args(agent).is_none() {
        return Err((
            409,
            format!(
                "{agent} has no read-only mode and the delegating agent runs read-only: pick claude, codex, gemini, agy, pi or maki"
            ),
        ));
    }
    if c == Cap::Ask && !crate::approval_cfg::can_ask(agent) {
        return Err((
            409,
            format!(
                "Overseer cannot make {agent} ask before it acts, and the delegating agent has to ask: pick claude, codex, gemini, opencode or vibe"
            ),
        ));
    }
    Ok(())
}

pub fn check_quorum(ctx: &Ctx, reg: &Registry, t: &Task) -> Res<()> {
    let Some(q) = &t.quorum else {
        return Ok(());
    };
    let c = of_level(level_of(ctx, reg, t).map_err(|e| (500, e))?);
    let check = |a: &String| check_agent(c, a, &t.project);
    let workers = crate::quorum::list(q, "workers");
    let refused: Vec<_> = workers.iter().filter_map(|a| check(a).err()).collect();
    let none = refused.first().filter(|_| refused.len() == workers.len());
    let reviewers = crate::quorum::list(q, "reviewers");
    match none
        .cloned()
        .or(reviewers.iter().find_map(|a| check(a).err()))
    {
        Some((code, e)) => Err((code, format!("this quorum cannot run: {e}"))),
        None => Ok(()),
    }
}

pub struct Relaunch {
    agent: String,
    pub flags: Vec<String>,
    task: Option<String>,
    capped: bool,
}

impl Relaunch {
    pub fn env(&self, env: Vec<(String, String)>) -> Vec<(String, String)> {
        let env = match self.capped {
            true => crate::agents::capped_env(&self.agent, env),
            false => env,
        };
        match &self.task {
            Some(id) => tasks::agent_env(id, env),
            None => env,
        }
    }

    pub fn shell_env(&self) -> Vec<(String, String)> {
        let mut env = match self.capped {
            true => crate::agents::capped_env(&self.agent, vec![]),
            false => vec![],
        };
        env.extend(self.task.iter().map(|t| (tasks::ID_ENV.into(), t.clone())));
        env
    }
}

pub fn relaunch(
    ctx: &Ctx,
    reg: &Registry,
    agent: &str,
    t: Option<&Task>,
    flags: &[String],
    cwd: &str,
) -> Result<Relaunch, String> {
    let c = t.map_or(Ok(Cap::None), |t| cap(ctx, reg, t))?;
    let mut out = Relaunch {
        agent: agent.into(),
        flags: flags.to_vec(),
        task: t.map(|t| t.id.clone()),
        capped: c != Cap::None,
    };
    let Some(t) = t.filter(|_| out.capped) else {
        return Ok(out);
    };
    let read_only = c == Cap::ReadOnly;
    let kept = tasks::without_mcp(agent, flags);
    out.flags = crate::agents::capped_args(agent, &kept, read_only);
    if read_only {
        let args = crate::agents::read_only_args(agent).ok_or_else(|| {
            format!("{agent} has no read-only mode and the delegating agent runs read-only")
        })?;
        out.flags.extend(args.iter().map(|a| (*a).to_string()));
        crate::agents::holds_read_only(agent, &out.flags)?;
        if let Some(why) = crate::agents::read_only_refusal(agent, std::path::Path::new(cwd)) {
            return Err(why);
        }
    } else {
        let ask = crate::approval_cfg::enforce_ask(agent, &out.flags, std::path::Path::new(cwd));
        out.flags.extend(ask);
    }
    out.flags
        .extend(tasks::overseer_mcp(ctx, agent, &t.id, true));
    Ok(out)
}

pub fn waits_on_delegates(all: &[Task], t: &Task) -> bool {
    all.iter().any(|k| {
        k.parent_id.as_deref() == Some(t.id.as_str())
            && k.origin.as_deref() == Some(ORIGIN)
            && working(k)
    })
}

pub fn descendants<'a>(all: &'a [Task], root: &str) -> Vec<(usize, &'a Task)> {
    fn walk<'a>(all: &'a [Task], id: &str, d: usize, out: &mut Vec<(usize, &'a Task)>) {
        if d > MAX_CHAIN {
            return;
        }
        let mut kids: Vec<&Task> = all
            .iter()
            .filter(|t| t.parent_id.as_deref() == Some(id))
            .collect();
        kids.sort_by_key(|t| t.created_ms);
        for k in kids {
            if out.iter().any(|(_, x)| x.id == k.id) {
                continue;
            }
            out.push((d, k));
            walk(all, &k.id, d + 1, out);
        }
    }
    let mut out = vec![];
    walk(all, root, 1, &mut out);
    out.retain(|(_, t)| t.id != root);
    out
}

pub fn is_ancestor(all: &[Task], ancestor: &str, t: &Task) -> bool {
    descendants(all, ancestor).iter().any(|(_, d)| d.id == t.id)
}

pub fn cancel(ctx: &Ctx, id: &str, b: &Value) -> Res<Value> {
    let reg = db(ctx)?;
    let t = tasks::get(&reg, id)?;
    let all = tasks::all(&reg)?;
    match &b["from"] {
        Value::Null => {}
        Value::String(from) => {
            let sender =
                owner(ctx, &reg, from).map_err(|_| bad(format!("from {from} is not a task")))?;
            if sender.id == t.id {
                return Err(bad("a task cannot cancel itself"));
            }
            if !is_ancestor(&all, &sender.id, &t) {
                return Err((
                    403,
                    format!(
                        "task {id} is not one of your delegated tasks: you may only cancel what you started. Do not retry."
                    ),
                ));
            }
        }
        _ => return Err(bad("from must be a task id")),
    }
    let _started = tasks::start_lock();
    let all = tasks::all(&reg)?;
    let t = tasks::get(&reg, id)?;
    let mut family: Vec<String> = descendants(&all, id)
        .into_iter()
        .map(|(_, d)| d.id.clone())
        .collect();
    family.push(id.to_string());
    let acp_stopped = stop_acp_children(&family);
    let mut stopped: Vec<Task> = descendants(&all, id)
        .into_iter()
        .filter(|(_, d)| live(d))
        .map(|(_, d)| d.clone())
        .collect();
    if live(&t) {
        stopped.push(t);
    }
    if stopped.is_empty() {
        return Ok(json!({"id": id, "cancelled": acp_stopped > 0, "stopped": acp_stopped}));
    }
    for s in &mut stopped {
        if let Some(term) = s.live_term() {
            if let Err(e) = term.kill() {
                crate::dlog::line("warn", &format!("cancel {}: {e}", s.id));
            }
        }
        let before = s.clone();
        s.status = status::COMPLETED.into();
        s.error = Some(tasks::CANCELLED.into());
        tasks::save_changes(ctx, &reg, &before, s, false)?;
    }
    Ok(json!({"id": id, "cancelled": true, "stopped": stopped.len() + acp_stopped}))
}

pub fn stop_acp_children(parents: &[String]) -> usize {
    let mut n = 0;
    let mut family: Vec<String> = parents.to_vec();
    let mut seen = std::collections::HashSet::new();
    let mut grew = true;
    while grew && seen.len() <= MAX_CHAIN * MAX_LIVE_CHILDREN {
        grew = false;
        for s in crate::acp::delegated() {
            if !seen.contains(&s.id) && s.parent().is_some_and(|p| family.iter().any(|x| x == p)) {
                seen.insert(s.id.clone());
                family.push(s.id.clone());
                grew = true;
                if s.working() {
                    n += 1;
                }
                s.discard();
            }
        }
    }
    n
}

fn cancel_tasks_of(ctx: &Ctx, owners: &[String]) {
    let Ok(reg) = db(ctx) else { return };
    let Ok(all) = tasks::all(&reg) else { return };
    for t in all.iter().filter(|t| {
        t.parent_id
            .as_deref()
            .is_some_and(|p| owners.iter().any(|o| o == p))
            && live(t)
    }) {
        let _ = cancel(ctx, &t.id, &json!({}));
    }
}

// The agent that delegates waits for this answer and may give up on a tool call after a minute.
fn start_wait() -> std::time::Duration {
    std::time::Duration::from_millis(
        std::env::var("OVERSEER_ACP_DELEGATE_WAIT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(45_000),
    )
}

fn acp_counts(parent: &Task, project: &str) -> (usize, usize) {
    let mine = crate::acp::delegated()
        .into_iter()
        .filter(|s| !s.is_stopped())
        .collect::<Vec<_>>();
    let children = mine
        .iter()
        .filter(|s| s.parent() == Some(parent.id.as_str()))
        .count();
    let in_project = mine
        .iter()
        .filter(|s| same_dir(&s.cwd_str(), project))
        .count();
    (children, in_project)
}

fn child_cap(ctx: &Ctx, reg: &Registry, parent: &Task) -> Res<Cap> {
    let probe = Task {
        parent_id: Some(parent.id.clone()),
        origin: Some(ORIGIN.into()),
        quorum: None,
        cap: None,
        ..parent.clone()
    };
    cap(ctx, reg, &probe).map_err(|e| (500, e))
}

fn make_read_only(s: &std::sync::Arc<crate::acp::Session>, name: &str) -> Res<()> {
    s.set_read_only(true);
    let Some(mode) = s.read_only_mode() else {
        return Err((
            409,
            format!("{name} has no read-only mode and the delegating agent runs read-only"),
        ));
    };
    s.configure(&json!({"modeId": mode}))
        .map(|_| ())
        .map_err(|(_, e)| (409, format!("cannot make {name} read-only: {e}")))
}

fn asks(id: &Value, name: &Value) -> bool {
    let id = id.as_str().unwrap_or_default().to_ascii_lowercase();
    let name = name.as_str().unwrap_or_default().to_ascii_lowercase();
    let t = format!("{id} {name}");
    !["auto", "yolo", "bypass", "full", "never", "don't"]
        .iter()
        .any(|w| t.contains(w))
        && (matches!(id.as_str(), "default" | "ask" | "manual" | "approve")
            || name
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == "ask"))
}

/// The level of the mode a session is in; None when it asks too little or the agent does not say.
fn acp_level(s: &crate::acp::Session) -> Option<crate::agents::Level> {
    if s.in_read_only_mode() {
        return Some(crate::agents::Level::ReadOnly);
    }
    let j = s.json();
    let on = |list: &Value, key: &str, now: &Value| {
        let mut all = list.as_array().into_iter().flatten();
        now.is_string() && all.any(|m| m[key] == *now && asks(&m[key], &m["name"]))
    };
    let modes = &j["modes"];
    let options = j["configOptions"].as_array().into_iter().flatten();
    (on(&modes["availableModes"], "id", &modes["currentModeId"])
        || options
            .filter(|c| c["category"] == "mode" || c["id"] == "mode")
            .any(|c| on(&c["options"], "value", &c["currentValue"])))
    .then_some(crate::agents::Level::Ask)
}

fn asking_mode(j: &Value) -> Option<Value> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    if let Some(m) = list(&j["modes"]["availableModes"])
        .iter()
        .find(|m| asks(&m["id"], &m["name"]))
    {
        return Some(json!({"modeId": m["id"]}));
    }
    list(&j["configOptions"])
        .iter()
        .filter(|c| c["category"] == "mode" || c["id"] == "mode")
        .find_map(|c| {
            list(&c["options"])
                .iter()
                .find(|o| asks(&o["value"], &o["name"]))
                .map(|o| json!({"configId": c["id"], "value": o["value"]}))
        })
}

fn make_ask(s: &std::sync::Arc<crate::acp::Session>, name: &str) -> Res<()> {
    let Some(mode) = asking_mode(&s.json()) else {
        return Err((
            409,
            format!(
                "{name} has no mode that asks first over ACP, and the delegating agent has to ask"
            ),
        ));
    };
    s.configure(&mode)
        .map(|_| ())
        .map_err(|(_, e)| (409, format!("cannot make {name} ask first: {e}")))
}

fn restrict(s: &std::sync::Arc<crate::acp::Session>, name: &str, c: Cap) -> Res<()> {
    match c {
        Cap::ReadOnly => make_read_only(s, name),
        Cap::Ask if s.in_read_only_mode() => Ok(()),
        Cap::Ask => make_ask(s, name),
        Cap::None => Ok(()),
    }
}

fn live_parent(ctx: &Ctx, reg: &Registry, id: &str) -> Res<Task> {
    let t = owner(ctx, reg, id)?;
    if !live(&t) {
        return Err((
            409,
            format!("task #{} is finished: it can no longer delegate", t.number),
        ));
    }
    Ok(t)
}

pub fn acp_delegate(ctx: &Ctx, parent_id: &str, b: &Value) -> Res<Value> {
    let reg = db(ctx)?;
    let parent = live_parent(ctx, &reg, parent_id)?;
    let agent = b["agent"].as_str().unwrap_or_default();
    let entry =
        crate::acp_catalog::get(agent).ok_or_else(|| bad(format!("unknown ACP agent {agent}")))?;
    if !entry.agent.is_empty() && b["acp"] != true {
        return Err(bad(format!(
            "{agent} has a terminal mode: delegate it as a task instead, or send acp: true"
        )));
    }
    if crate::task_agents::is_organizer(&parent) {
        return Err(bad("the organizer may not create tasks"));
    }
    let text = [b["title"].as_str(), b["description"].as_str()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if text.is_empty() {
        return Err(bad("title or description required"));
    }
    if b["project"].as_str().is_some_and(|p| p != parent.project) {
        return Err(bad(format!(
            "a delegated task must run in your own project ({})",
            parent.project
        )));
    }
    let c = child_cap(ctx, &reg, &parent)?;
    let read_only = c == Cap::ReadOnly;
    if !entry.agent.is_empty()
        && c != Cap::None
        && crate::approval_cfg::effective(entry.agent, &[], std::path::Path::new(&parent.project))
            .is_some_and(|l| l > crate::agents::Level::Ask)
    {
        return Err((
            409,
            format!(
                "{agent} would run with approval defaults looser than the delegating agent's: delegate it as a task instead"
            ),
        ));
    }
    let s = {
        let _spawn = spawn_lock();
        let all = tasks::all(&reg)?;
        check_spawn(&all, &parent, &parent.project)?;
        crate::acp::start(
            &ctx.state_dir,
            crate::acp::Start {
                agent,
                cwd: &parent.project,
                mcp: true,
                parent: Some(&parent.id),
            },
        )?
    };
    let fail = |s: &std::sync::Arc<crate::acp::Session>, code: u16, msg: String| {
        s.stop();
        let _ = crate::acp::remove(&ctx.state_dir, &s.id);
        (code, msg)
    };
    s.set_read_only(read_only);
    s.set_title(b["title"].as_str().unwrap_or_default().trim());
    let name = entry.name;
    if let Err((code, e)) = s.send_when_ready(s.prepare(), start_wait(), text, move |s| {
        restrict(s, name, c)
    }) {
        return Err(fail(&s, code, e));
    }
    Ok(
        json!({"id": s.id, "kind": "acp", "agent": agent, "readOnly": read_only, "state": s.json()["state"]}),
    )
}

pub fn acp_owned(
    ctx: &Ctx,
    parent_id: &str,
    sid: &str,
) -> Res<std::sync::Arc<crate::acp::Session>> {
    let reg = db(ctx)?;
    owner(ctx, &reg, parent_id)?;
    let s = crate::acp::get(&ctx.state_dir, sid)?;
    let all = tasks::all(&reg)?;
    let mut family: Vec<String> = descendants(&all, parent_id)
        .into_iter()
        .map(|(_, d)| d.id.clone())
        .collect();
    family.push(parent_id.to_string());
    if s.parent().is_some_and(|p| family.iter().any(|x| x == p)) {
        Ok(s)
    } else {
        Err((
            403,
            format!("session {sid} is not one of your delegated tasks. Do not retry."),
        ))
    }
}

pub fn acp_status(ctx: &Ctx, parent_id: &str, sid: &str) -> Res<Value> {
    let s = acp_owned(ctx, parent_id, sid)?;
    let working = s.working();
    let j = s.json();
    let mut state = j["state"].as_str().unwrap_or_default();
    let done = !working && !matches!(state, "starting" | "busy");
    // An agent that exits or cannot start again after a finished turn takes nothing away from its answer.
    let finished = j["turnError"].is_null()
        && j["stopReason"]
            .as_str()
            .is_some_and(|r| !matches!(r, "error" | "interrupted"));
    let mut error = [&j["error"], &j["turnError"]]
        .into_iter()
        .find_map(|e| e.as_str())
        .filter(|_| !finished || state == "auth_required")
        .map(String::from);
    if state == "ready" && done && j["needsInput"] != true {
        s.stop();
    }
    if done && j["awaiting"] == true && state != "auth_required" {
        let why = error.map_or(String::new(), |e| format!(" ({e})"));
        error = Some(format!(
            "it stopped before it got your message{why}: send it again"
        ));
    }
    if done && error.is_none() {
        error = match j["stopReason"].as_str() {
            Some("error" | "interrupted") => {
                Some("it stopped before it could answer: send it the message again".into())
            }
            _ => None,
        };
    }
    if done && state != "auth_required" {
        state = match (&error, state) {
            (Some(_), _) => "failed",
            (None, "failed") => "stopped",
            _ => state,
        };
    }
    let mut out = json!({
        "id": sid, "kind": "acp", "agent": j["agent"], "status": state, "done": done,
        "needsInput": j["needsInput"], "stopReason": j["stopReason"], "error": error,
        "lastMessage": j["lastReply"],
    });
    if j["replyCut"] == true {
        out["truncated"] = json!(true);
        out["note"] = json!(cut_note("send_session_message"));
    }
    Ok(out)
}

pub fn cut_note(tool: &str) -> String {
    format!(
        "lastMessage is only the start of a longer answer: ask for the rest with {tool}, or for a file with all of it."
    )
}

pub fn acp_cancel(ctx: &Ctx, parent_id: &str, sid: &str) -> Res<Value> {
    let s = acp_owned(ctx, parent_id, sid)?;
    let was = !s.is_stopped();
    s.discard();
    let mut family = vec![sid.to_string()];
    let mut i = 0;
    while i < family.len() && family.len() <= MAX_CHAIN * MAX_LIVE_CHILDREN {
        let cur = family[i].clone();
        for k in crate::acp::delegated() {
            if k.parent() == Some(cur.as_str()) && !family.contains(&k.id) {
                family.push(k.id.clone());
            }
        }
        i += 1;
    }
    stop_acp_children(&[sid.to_string()]);
    cancel_tasks_of(ctx, &family);
    Ok(json!({"id": sid, "cancelled": was}))
}

pub fn acp_message(ctx: &Ctx, parent_id: &str, sid: &str, b: &Value) -> Res<Value> {
    let s = acp_owned(ctx, parent_id, sid)?;
    let reg = db(ctx)?;
    let parent = live_parent(ctx, &reg, s.parent().unwrap_or(parent_id))?;
    let body = b["body"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| bad("body required"))?;
    if body.chars().count() > MAX_BODY {
        return Err(bad(format!("body must be at most {MAX_BODY} characters")));
    }
    let c = match s.is_read_only() {
        true => Cap::ReadOnly,
        false => child_cap(ctx, &reg, &parent)?,
    };
    let name = s.agent_name();
    let reserved = s.reserve()?;
    s.set_read_only(c == Cap::ReadOnly);
    if let Some(boot) = reserved {
        restrict(&s, name, c)
            .inspect_err(|_| {
                if c == Cap::ReadOnly {
                    s.stop();
                }
            })
            .and_then(|_| s.send_reserved(boot, body))
            .inspect_err(|_| s.release(boot))?;
        return Ok(json!({"id": sid, "delivered": true}));
    }
    let boot = {
        let _spawn = spawn_lock();
        let all = tasks::all(&reg)?;
        check_spawn(&all, &parent, &parent.project)?;
        s.revive()?
    };
    let sent = s.send_when_ready(boot, start_wait(), body.into(), move |s| {
        restrict(s, name, c)
    })?;
    let mut out = json!({"id": sid, "delivered": sent});
    if !sent {
        out["note"] = json!(
            "it is still starting and gets the message once it has: wait for its answer with await_task"
        );
    }
    Ok(out)
}

const MAX_BODY: usize = 8000;

fn allow_level(
    ctx: &Ctx,
    reg: &Registry,
    sender: &Task,
    line: Option<&crate::Line>,
    target: Option<&Task>,
) -> Res<()> {
    let sent_by = child_cap(ctx, reg, sender)?;
    let most = match sent_by {
        Cap::None => return Ok(()),
        Cap::Ask => crate::agents::Level::Ask,
        Cap::ReadOnly => crate::agents::Level::ReadOnly,
    };
    let all = tasks::all(reg)?;
    if target.is_some_and(|t| {
        sender.parent_id.as_deref() == Some(t.id.as_str()) || is_ancestor(&all, &t.id, sender)
    }) {
        return Ok(());
    }
    let known = all.iter().filter(|t| match target {
        Some(x) => t.id == x.id,
        None => t.line_id.is_some() && t.line_id.as_deref() == line.map(|l| l.id.as_str()),
    });
    for t in known {
        let started_sender = is_ancestor(&all, &t.id, sender);
        let limited =
            applies(t) && cap(ctx, reg, t).map_err(|e| (500, e))?.rank() >= sent_by.rank();
        if started_sender || limited {
            return Ok(());
        }
    }
    let allowed = match (line, target) {
        (Some(l), _) => {
            crate::approval_cfg::effective(l.agent, &l.launch_args, std::path::Path::new(&l.cwd))
                .is_some_and(|x| x <= most)
        }
        (None, Some(t)) if is_acp_owner(t) => crate::acp::get(&ctx.state_dir, &t.id)
            .ok()
            .and_then(|s| acp_level(&s))
            .is_some_and(|x| x <= most),
        (None, Some(t)) => child_cap(ctx, reg, t)?.rank() >= sent_by.rank(),
        (None, None) => false,
    };
    if allowed {
        return Ok(());
    }
    let name = match (target, line) {
        (Some(t), _) if is_acp_owner(t) => format!("session {}", t.id),
        (Some(t), _) => format!("task #{}", t.number),
        (None, Some(l)) => format!("session {}", l.id),
        (None, None) => "it".into(),
    };
    Err((
        409,
        format!(
            "{name} acts with fewer approvals than you: ask the user to pass the message on. Do not retry."
        ),
    ))
}

pub fn allow_task_message(ctx: &Ctx, reg: &Registry, sender: &Task, target: &Task) -> Res<()> {
    let lines = match target.live_term() {
        Some(_) => crate::daemon::cached_lines(ctx, None).map_err(|e| (500, e))?,
        None => vec![],
    };
    let line = lines
        .iter()
        .find(|l| l.alive() && target.line_id.as_deref() == Some(l.id.as_str()));
    allow_level(ctx, reg, sender, line, Some(target))
}

pub fn message_line(ctx: &Ctx, id: &str, b: &Value) -> Res<Value> {
    let body = b["body"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("body required"))?;
    if body.chars().count() > MAX_BODY {
        return Err(bad(format!("body must be at most {MAX_BODY} characters")));
    }
    let from = b["from"]
        .as_str()
        .ok_or_else(|| bad("from must be the id of your own task"))?;
    let reg = db(ctx)?;
    let sender = owner(ctx, &reg, from).map_err(|_| bad(format!("from {from} is not a task")))?;
    let lines = crate::daemon::cached_lines(ctx, Some(id)).map_err(|e| (500, e))?;
    let l = crate::actions::find_line(&lines, id).map_err(|e| (404, e))?;
    if sender.line_id.as_deref() == Some(l.id.as_str()) {
        return Err(bad("a session cannot message itself"));
    }
    let project = tasks::main_root(&mut crate::git::Git::default(), &l.cwd).map(|(r, _)| r);
    if project.as_deref() != Some(sender.project.as_str()) {
        return Err((
            403,
            format!(
                "session {} belongs to another project: agents may only message sessions of their own project. Do not retry.",
                l.id
            ),
        ));
    }
    if !crate::agents::get(l.agent).is_some_and(|a| a.coding()) {
        return Err((409, format!("line {} is not a coding agent session", l.id)));
    }
    if !l.alive() {
        return Err((409, format!("session {}: {}", l.id, crate::deliver::GONE)));
    }
    allow_level(ctx, &reg, &sender, Some(l), None)?;
    let ch = crate::deliver::channel(l)
        .ok_or_else(|| (409, format!("line {} has no live terminal", l.id)))?;
    let reply = sender
        .line_id
        .as_deref()
        .map(|x| format!("\nReply with the send_session_message tool (to: {x}) if needed."))
        .unwrap_or_default();
    let text = format!(
        "[Overseer] Message from {} task #{} \"{}\" (id {}):{}{reply}",
        sender.agent,
        sender.number,
        crate::quote::line(&sender.title),
        sender.id,
        crate::quote::body(body)
    );
    crate::deliver::send(&ch, &text, ctx.tmux.as_ref(), "overseer-agent-msg").map_err(
        |e| match e {
            crate::deliver::SendError::NotReady(why) => (409, format!("session {}: {why}", l.id)),
            crate::deliver::SendError::Failed(e) => (502, e),
        },
    )?;
    Ok(json!({"lineId": l.id, "delivered": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(
        id: &str,
        parent: Option<&str>,
        status: &str,
        project: &str,
        origin: Option<&str>,
    ) -> Task {
        Task {
            id: id.into(),
            parent_id: parent.map(str::to_string),
            status: status.into(),
            project: project.into(),
            origin: origin.map(str::to_string),
            ..Default::default()
        }
    }

    #[test]
    fn a_mode_that_asks_is_found_in_the_modes_or_in_the_options() {
        let modes = |v: Value| asking_mode(&json!({"modes": {"availableModes": v}}));
        assert_eq!(
            modes(json!([{"id": "yolo", "name": "Yolo"}, {"id": "default", "name": "Always Ask"}])),
            Some(json!({"modeId": "default"}))
        );
        assert_eq!(
            modes(
                json!([{"id": "auto", "name": "Ask never, auto"}, {"id": "bypassPermissions", "name": "Bypass"}])
            ),
            None
        );
        assert_eq!(modes(Value::Null), None);
        let goose =
            ["auto", "smart_approve", "approve", "chat"].map(|m| json!({"id": m, "name": m}));
        assert_eq!(modes(json!(goose)), Some(json!({"modeId": "approve"})));
        assert_eq!(modes(json!([{"id": "work", "name": "Task"}])), None);
        let options = json!({"configOptions": [
            {"id": "model", "category": "model", "options": [{"value": "default", "name": "Default"}]},
            {"id": "perm", "category": "mode", "options": [
                {"value": "full", "name": "Full access"}, {"value": "x", "name": "Ask first"}]}]});
        assert_eq!(
            asking_mode(&options),
            Some(json!({"configId": "perm", "value": "x"}))
        );
    }

    #[test]
    fn depth_counts_ancestors() {
        let all = vec![
            task("a", None, "in_progress", "/p", None),
            task("b", Some("a"), "in_progress", "/p", Some("agent")),
            task("c", Some("b"), "in_progress", "/p", Some("agent")),
        ];
        assert_eq!(depth(&all, &all[0]), 0);
        assert_eq!(depth(&all, &all[2]), 2);
    }

    #[test]
    fn depth_terminates_on_a_cycle() {
        let all = vec![
            task("a", Some("b"), "in_progress", "/p", None),
            task("b", Some("a"), "in_progress", "/p", None),
        ];
        assert!(depth(&all, &all[0]) > MAX_DEPTH);
    }

    #[test]
    fn spawn_is_refused_past_the_depth_limit() {
        let all = vec![
            task("a", None, "in_progress", "/p", None),
            task("b", Some("a"), "in_progress", "/p", Some("agent")),
            task("c", Some("b"), "in_progress", "/p", Some("agent")),
            task("d", Some("c"), "in_progress", "/p", Some("agent")),
        ];
        assert!(check_spawn(&all, &all[2], "/p").is_ok());
        assert_eq!(check_spawn(&all, &all[3], "/p").unwrap_err().0, 429);
    }

    #[test]
    fn spawn_is_refused_with_too_many_live_children() {
        let mut all = vec![task("a", None, "in_progress", "/p", None)];
        for i in 0..MAX_LIVE_CHILDREN {
            all.push(task(
                &format!("k{i}"),
                Some("a"),
                "in_progress",
                "/p",
                Some("agent"),
            ));
        }
        assert_eq!(check_spawn(&all, &all[0], "/p").unwrap_err().0, 429);
        all[1].status = "completed".into();
        assert!(check_spawn(&all, &all[0], "/p").is_ok());
    }

    #[test]
    fn finished_and_quorum_tasks_do_not_count_against_the_limits() {
        let mut all = vec![task("a", None, "in_progress", "/p", None)];
        for i in 0..MAX_LIVE_CHILDREN {
            all.push(task(
                &format!("k{i}"),
                Some("a"),
                "in_testing",
                "/p",
                Some("agent"),
            ));
        }
        assert!(check_spawn(&all, &all[0], "/p").is_ok());
        let mut quorum = task("q", None, "in_progress", "/p", None);
        quorum.quorum = Some(json!({}));
        let mut all = vec![quorum];
        for i in 0..MAX_LIVE_PER_PROJECT {
            all.push(task(
                &format!("w{i}"),
                Some("q"),
                "in_progress",
                "/p",
                Some("agent"),
            ));
        }
        let parent = task("a", None, "in_progress", "/p", None);
        assert!(check_spawn(&all, &parent, "/p").is_ok());
    }

    #[test]
    fn spawn_is_capped_per_project() {
        let mut all = vec![];
        for i in 0..MAX_LIVE_PER_PROJECT {
            all.push(task(&format!("t{i}"), None, "auto", "/p", Some("agent")));
        }
        let parent = task("a", None, "in_progress", "/p", None);
        assert_eq!(check_spawn(&all, &parent, "/p").unwrap_err().0, 429);
        assert!(check_spawn(&all, &parent, "/other").is_ok());
    }

    #[test]
    fn a_task_waiting_on_live_delegations_does_not_hold_a_slot() {
        let parent = task("a", None, "in_progress", "/p", None);
        let mut all = vec![
            parent.clone(),
            task("k", Some("a"), "auto", "/p", Some("agent")),
        ];
        assert!(waits_on_delegates(&all, &parent));
        all[1].status = "pending".into();
        assert!(!waits_on_delegates(&all, &parent));
        all[1].status = "completed".into();
        assert!(!waits_on_delegates(&all, &parent));
        all[1].status = "in_testing".into();
        assert!(!waits_on_delegates(&all, &parent));
        all[1].status = "in_progress".into();
        all[1].origin = Some("user".into());
        assert!(!waits_on_delegates(&all, &parent));
    }

    #[test]
    fn descendants_lists_the_whole_subtree_with_depth() {
        let all = vec![
            task("a", None, "in_progress", "/p", None),
            task("b", Some("a"), "in_progress", "/p", None),
            task("c", Some("b"), "in_progress", "/p", None),
            task("x", None, "in_progress", "/p", None),
        ];
        let d: Vec<(usize, &str)> = descendants(&all, "a")
            .into_iter()
            .map(|(n, t)| (n, t.id.as_str()))
            .collect();
        assert_eq!(d, vec![(1, "b"), (2, "c")]);
        assert!(is_ancestor(&all, "a", &all[2]));
        assert!(!is_ancestor(&all, "x", &all[2]));
    }
}
