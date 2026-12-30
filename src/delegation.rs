use crate::registry::Registry;
use crate::status;
use crate::tasks::{self, bad, Res, Task};
use crate::Ctx;
use serde_json::{json, Value};

pub const MAX_DEPTH: usize = 3;
pub const MAX_LIVE_CHILDREN: usize = 8;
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

fn working(t: &Task) -> bool {
    t.status == status::AUTO || t.status == status::IN_PROGRESS
}

pub fn depth(all: &[Task], t: &Task) -> usize {
    let mut n = 0;
    let mut cur = t.parent_id.as_deref();
    while let Some(p) = cur {
        n += 1;
        if n > MAX_CHAIN {
            break;
        }
        cur = all
            .iter()
            .find(|x| x.id == p)
            .and_then(|x| x.parent_id.as_deref());
    }
    n
}

pub fn check_spawn(all: &[Task], parent: &Task, project: &str) -> Res<()> {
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
        .count();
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
                && t.origin.as_deref() == Some("agent")
                && active(t)
                && !t
                    .parent_id
                    .as_deref()
                    .and_then(|p| all.iter().find(|x| x.id == p))
                    .is_some_and(|p| p.quorum.is_some())
        })
        .count();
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
    Ok(crate::agents::approval_level(agent.id, &extra, auto))
}

pub fn cap(ctx: &Ctx, reg: &Registry, t: &Task) -> Result<Cap, String> {
    if t.origin.as_deref() != Some("agent") && !crate::quorum::is_reviewer(t) {
        return Ok(Cap::None);
    }
    let mut cap = Cap::None;
    let mut cur = t.clone();
    for _ in 0..=MAX_CHAIN {
        let Some(pid) = cur.parent_id.clone() else {
            return Ok(cap);
        };
        let level = match tasks::get(reg, &pid) {
            Ok(parent) => {
                let l = level_of(ctx, reg, &parent)?;
                cur = parent;
                l
            }
            Err(_) => {
                return Ok(if cap == Cap::ReadOnly { cap } else { Cap::Ask });
            }
        };
        cap = match level {
            crate::agents::Level::ReadOnly => Cap::ReadOnly,
            crate::agents::Level::Ask if cap != Cap::ReadOnly => Cap::Ask,
            _ => cap,
        };
    }
    Ok(Cap::ReadOnly)
}

pub fn check_child(ctx: &Ctx, reg: &Registry, parent: &Task, agent: &str) -> Res<()> {
    let probe = Task {
        parent_id: Some(parent.id.clone()),
        origin: Some("agent".into()),
        agent: agent.into(),
        quorum: None,
        ..parent.clone()
    };
    check_cap(ctx, reg, &probe).map(|_| ())
}

pub fn check_cap(ctx: &Ctx, reg: &Registry, t: &Task) -> Result<Cap, (u16, String)> {
    let c = cap(ctx, reg, t).map_err(|e| (500, e))?;
    if c == Cap::ReadOnly && crate::agents::read_only_args(&t.agent).is_none() {
        return Err((
            409,
            format!(
                "{} has no read-only mode and the delegating agent runs read-only: pick claude, codex, gemini or agy",
                t.agent
            ),
        ));
    }
    Ok(c)
}

pub fn waits_on_delegates(all: &[Task], t: &Task) -> bool {
    all.iter().any(|k| {
        k.parent_id.as_deref() == Some(t.id.as_str())
            && k.origin.as_deref() == Some("agent")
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

fn db(ctx: &Ctx) -> Res<Registry> {
    crate::registry::db(ctx)
}

pub fn cancel(ctx: &Ctx, id: &str, b: &Value) -> Res<Value> {
    let reg = db(ctx)?;
    let t = tasks::get(&reg, id)?;
    let all = tasks::all(&reg)?;
    match &b["from"] {
        Value::Null => {}
        Value::String(from) => {
            let sender =
                tasks::get(&reg, from).map_err(|_| bad(format!("from {from} is not a task")))?;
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
    let mut stopped: Vec<Task> = descendants(&all, id)
        .into_iter()
        .filter(|(_, d)| live(d))
        .map(|(_, d)| d.clone())
        .collect();
    if live(&t) {
        stopped.push(t);
    }
    if stopped.is_empty() {
        return Ok(json!({"id": id, "cancelled": false}));
    }
    for s in &mut stopped {
        if let Some(term) = s.live_term() {
            if let Err(e) = term.kill() {
                crate::dlog::line("warn", &format!("cancel {}: {e}", s.id));
            }
        }
        s.status = status::COMPLETED.into();
        s.error = Some(tasks::CANCELLED.into());
        tasks::save(ctx, &reg, s)?;
    }
    Ok(json!({"id": id, "cancelled": true, "stopped": stopped.len()}))
}

const MAX_BODY: usize = 8000;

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
    let sender = tasks::get(&reg, from).map_err(|_| bad(format!("from {from} is not a task")))?;
    let lines = crate::daemon::cached_lines(ctx, Some(id)).map_err(|e| (500, e))?;
    let l = crate::actions::find_line(&lines, id).map_err(|e| (404, e))?;
    if sender.line_id.as_deref() == Some(l.id.as_str()) {
        return Err(bad("a session cannot message itself"));
    }
    if !crate::agents::get(l.agent).is_some_and(|a| a.coding()) {
        return Err((409, format!("line {} is not a coding agent session", l.id)));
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
    let ch = crate::deliver::channel(l)
        .ok_or_else(|| (409, format!("line {} has no live terminal", l.id)))?;
    if l.needs_input
        || crate::deliver::not_idle(
            Some(l),
            &ch,
            ctx.tmux.as_ref(),
            crate::deliver::Rules::default(),
        ) == Some(crate::deliver::NotIdle::NeedsInput)
    {
        return Err((
            409,
            format!(
                "session {} is waiting for the user to answer a prompt: try later",
                l.id
            ),
        ));
    }
    let reply = sender
        .line_id
        .as_deref()
        .map(|x| format!("\nReply with the send_session_message tool (to: {x}) if needed."))
        .unwrap_or_default();
    let text = format!(
        "[Overseer] Message from {} task #{} \"{}\" (id {}): {body}{reply}",
        sender.agent, sender.number, sender.title, sender.id
    );
    crate::deliver::send(&ch, &text, ctx.tmux.as_ref(), "overseer-agent-msg")
        .map_err(|e| (502, e))?;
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
