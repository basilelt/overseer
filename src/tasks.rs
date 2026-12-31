use crate::board::publish;
use crate::git::git_out;
use crate::git::Git;
use crate::http::{bad, Res};
use crate::registry::{col_at, columns, db, insert_row, sql, Registry};
use crate::status::{self, COMPLETED, IN_PROGRESS, MERGED, PENDING};
use crate::task_transition::{self, Origin};
use crate::term::{self, Spec, Term};
use crate::util::{format_rfc3339, ticket_any, ulid};
use crate::{Ctx, Line};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

columns!(
    COLUMNS,
    COLS = id,
    number,
    title,
    description,
    project,
    status,
    agent,
    model,
    effort,
    ticket_key,
    line_id,
    term_id,
    branch,
    worktree_path,
    progress,
    error,
    started_ms,
    created_ms,
    updated_ms,
    rank,
    origin,
    manual_status,
    session_state,
    badge,
    profile,
    title_source,
    urgent,
    important,
    parent_id,
    depends_on,
    inherit_branch,
    quorum,
    votes,
    cost,
    task_type,
    cap
);

pub const CANCELLED: &str = "cancelled";
pub const TITLE_USER: &str = "user";
pub const TITLE_AUTO: &str = "auto";

static START: Mutex<()> = Mutex::new(());

pub(crate) fn start_lock() -> std::sync::MutexGuard<'static, ()> {
    START.lock().unwrap_or_else(|e| e.into_inner())
}
static SEEN_BUSY: Mutex<Option<HashSet<String>>> = Mutex::new(None);

#[derive(Clone, Debug, Default)]
pub struct Task {
    pub id: String,
    pub number: i64,
    pub title: String,
    pub description: String,
    pub project: String,
    pub status: String,
    pub agent: String,
    pub model: String,
    pub effort: String,
    pub ticket_key: Option<String>,
    pub line_id: Option<String>,
    pub term_id: Option<String>,
    pub branch: Option<String>,
    pub worktree_path: Option<String>,
    pub progress: Option<Value>,
    pub error: Option<String>,
    pub started_ms: Option<i64>,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub rank: f64,
    pub origin: Option<String>,
    pub manual_status: Option<String>,
    pub session_state: Option<String>,
    pub badge: Option<String>,
    pub profile: Option<String>,
    pub title_source: Option<String>,
    pub urgent: Option<bool>,
    pub important: Option<bool>,
    pub parent_id: Option<String>,
    pub depends_on: Vec<String>,
    pub inherit_branch: Option<bool>,
    pub quorum: Option<Value>,
    pub votes: Option<Value>,
    pub cost: Option<Value>,
    pub task_type: Option<String>,
    pub cap: Option<String>,
}

macro_rules! at {
    ($n:literal) => {
        col_at!(COLUMNS, $n)
    };
}

fn row(r: &Row) -> rusqlite::Result<Task> {
    let created: i64 = r.get(at!("created_ms"))?;
    Ok(Task {
        id: r.get(at!("id"))?,
        number: r.get(at!("number"))?,
        title: r.get(at!("title"))?,
        description: r.get(at!("description"))?,
        project: r.get(at!("project"))?,
        status: r.get(at!("status"))?,
        agent: r.get(at!("agent"))?,
        model: r.get(at!("model"))?,
        effort: r.get(at!("effort"))?,
        ticket_key: r.get(at!("ticket_key"))?,
        line_id: r.get(at!("line_id"))?,
        term_id: r.get(at!("term_id"))?,
        branch: r.get(at!("branch"))?,
        worktree_path: r.get(at!("worktree_path"))?,
        progress: r
            .get::<_, Option<String>>(at!("progress"))?
            .and_then(|s| serde_json::from_str(&s).ok()),
        error: r.get(at!("error"))?,
        started_ms: r.get(at!("started_ms"))?,
        created_ms: created,
        updated_ms: r.get(at!("updated_ms"))?,
        rank: r
            .get::<_, Option<f64>>(at!("rank"))?
            .unwrap_or(created as f64),
        origin: r.get(at!("origin"))?,
        manual_status: r.get(at!("manual_status"))?,
        session_state: r.get(at!("session_state"))?,
        badge: r.get(at!("badge"))?,
        profile: r.get(at!("profile"))?,
        title_source: r.get(at!("title_source"))?,
        urgent: r.get(at!("urgent"))?,
        important: r.get(at!("important"))?,
        parent_id: r.get(at!("parent_id"))?,
        depends_on: r
            .get::<_, Option<String>>(at!("depends_on"))?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        inherit_branch: r.get(at!("inherit_branch"))?,
        quorum: json_col(r, at!("quorum"))?,
        votes: json_col(r, at!("votes"))?,
        cost: json_col(r, at!("cost"))?,
        task_type: r.get(at!("task_type"))?,
        cap: r.get(at!("cap"))?,
    })
}

fn json_col(r: &Row, i: usize) -> rusqlite::Result<Option<Value>> {
    Ok(r.get::<_, Option<String>>(i)?
        .and_then(|s| serde_json::from_str(&s).ok()))
}

impl Task {
    pub fn to_json(&self, station: &str) -> Value {
        let mut v = json!({
            "id": self.id, "number": self.number, "title": self.title,
            "description": self.description, "project": self.project, "status": self.status,
            "agent": self.agent, "model": self.model, "effort": self.effort, "station": station,
            "rank": self.rank, "origin": self.origin.as_deref().unwrap_or("user"),
            "createdAt": format_rfc3339(self.created_ms), "updatedAt": format_rfc3339(self.updated_ms), "updatedMs": self.updated_ms,
            "dependsOn": self.depends_on,
        });
        for (k, val) in [
            ("ticketKey", &self.ticket_key),
            ("lineId", &self.line_id),
            ("termId", &self.term_id),
            ("branch", &self.branch),
            ("worktreePath", &self.worktree_path),
            ("error", &self.error),
            ("manualStatus", &self.manual_status),
            ("profile", &self.profile),
            ("taskType", &self.task_type),
        ] {
            if let Some(x) = val {
                v[k] = json!(x);
            }
        }
        if let Some(p) = &self.progress {
            v["progress"] = p.clone();
        }
        for (k, val) in [
            ("urgent", self.urgent),
            ("important", self.important),
            ("inheritBranch", self.inherit_branch),
        ] {
            if let Some(x) = val {
                v[k] = json!(x);
            }
        }
        if let Some(x) = &self.parent_id {
            v["parentId"] = json!(x);
        }
        if let Some(q) = &self.quorum {
            v["quorum"] = q.clone();
        }
        if let Some(x) = &self.votes {
            v["votes"] = x.clone();
        }
        if let Some(b) = &self.badge {
            v["badges"] = json!([b]);
        }
        if let Some(c) = self.cost.as_ref().and_then(cost_total) {
            v["cost"] = c;
        }
        v
    }

    pub fn cancelled(&self) -> bool {
        self.status == status::COMPLETED && self.error.as_deref() == Some(CANCELLED)
    }

    pub fn from_session(&self) -> bool {
        self.origin.as_deref() == Some(crate::session_tasks::ORIGIN)
    }

    pub(crate) fn live_term(&self) -> Option<Arc<Term>> {
        self.term_id
            .as_deref()
            .and_then(term::get)
            .filter(|t| {
                let i = t.info();
                !i.exited
                    && (i.agent.is_some()
                        || i.task_id.as_deref() == Some(self.id.as_str())
                        || (i.line_id.is_some() && i.line_id == self.line_id))
            })
            .or_else(|| self.line_id.as_deref().and_then(term::live_of_line))
    }

    pub(crate) fn is_running(&self) -> bool {
        self.status == IN_PROGRESS && self.live_term().is_some()
    }
}

const COST_BUSY_MS: i64 = 60_000;
const COST_PER_TICK: usize = 8;

static COST_SEEN: Mutex<Option<HashMap<String, (i64, i64)>>> = Mutex::new(None);

fn cost_due(seen: Option<(i64, i64)>, activity_ms: i64, busy: bool, now: i64) -> bool {
    match seen {
        None => true,
        Some((a, _)) if a == activity_ms => false,
        Some((_, at)) => !busy || now - at >= COST_BUSY_MS,
    }
}

fn cost_total(c: &Value) -> Option<Value> {
    let sessions = c["sessions"].as_object().filter(|m| !m.is_empty())?;
    let mut out = json!({"input": 0, "cacheWrite": 0, "cacheRead": 0, "output": 0, "cost": null, "partial": false, "sessions": sessions.len()});
    let mut latest = i64::MIN;
    for s in sessions.values() {
        for k in ["input", "cacheWrite", "cacheRead", "output"] {
            out[k] = json!(out[k].as_u64().unwrap_or(0) + s[k].as_u64().unwrap_or(0));
        }
        if let Some(x) = s["cost"].as_f64() {
            let sum = out["cost"].as_f64().unwrap_or(0.0) + x;
            out["cost"] = json!((sum * 10_000.0).round() / 10_000.0);
        }
        if s["partial"] == true {
            out["partial"] = json!(true);
        }
        let at = s["at"].as_i64().unwrap_or(0);
        if at >= latest {
            latest = at;
            out["model"] = s["model"].clone();
            out["effort"] = s["effort"].clone();
        }
    }
    Some(out)
}

fn track_cost(ctx: &Ctx, reg: &Registry, lines: &[Line]) {
    let Ok(tasks) = all(reg) else { return };
    let now = crate::util::now_ms();
    let mut budget = COST_PER_TICK;
    let mut seen = COST_SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashMap::new);
    let live: HashSet<String> = tasks.iter().map(|t| t.id.clone()).collect();
    seen.retain(|k, _| k.split_once(' ').is_some_and(|(id, _)| live.contains(id)));
    for t in tasks {
        let Some(l) = t
            .line_id
            .as_deref()
            .and_then(|id| lines.iter().find(|l| l.id == id))
        else {
            continue;
        };
        if l.session_id.is_empty() {
            continue;
        }
        let key = format!("{}:{}", l.agent, l.session_id);
        let mark = format!("{} {key}", t.id);
        if !cost_due(seen.get(&mark).copied(), l.last_activity_ms, l.busy, now) || budget == 0 {
            continue;
        }
        budget -= 1;
        seen.insert(mark, (l.last_activity_ms, now));
        let Some(spend) = crate::activity::find_transcript(
            &ctx.claude_dir,
            &ctx.codex_dir,
            &ctx.gemini_dir,
            l.agent,
            &l.session_id,
        )
        .and_then(|p| crate::activity::spend(l.agent, &p)) else {
            continue;
        };
        let full = crate::activity::spend_json(&spend, &l.launch_args);
        let mut cost = t.cost.clone().unwrap_or_else(|| json!({"sessions": {}}));
        if !cost["sessions"].is_object() {
            cost["sessions"] = json!({});
        }
        let old = cost["sessions"][&key].clone();
        let mut snap = json!({"at": now.max(l.last_activity_ms)});
        for k in [
            "model",
            "effort",
            "cost",
            "partial",
            "input",
            "cacheWrite",
            "cacheRead",
            "output",
        ] {
            snap[k] = full[k].clone();
        }
        if snap["effort"].is_null() {
            snap["effort"] = match &old["effort"] {
                Value::Null if !t.effort.is_empty() => json!(t.effort),
                e => e.clone(),
            };
        }
        if [
            "model",
            "effort",
            "cost",
            "partial",
            "input",
            "cacheWrite",
            "cacheRead",
            "output",
        ]
        .iter()
        .all(|k| old[k] == snap[k])
        {
            continue;
        }
        cost["sessions"][&key] = snap;
        if reg
            .conn
            .execute(
                "UPDATE tasks SET cost = ?2 WHERE id = ?1",
                params![t.id, cost.to_string()],
            )
            .is_err()
        {
            continue;
        }
        let mut t = t;
        t.cost = Some(cost);
        published(&t, &ctx.config.station_id);
    }
}

pub fn all(reg: &Registry) -> Res<Vec<Task>> {
    let mut st = sql(reg.conn.prepare(&format!(
        "SELECT {COLS} FROM tasks ORDER BY project, number"
    )))?;
    let rows = sql(st.query_map([], row))?;
    sql(rows.collect())
}

pub fn get(reg: &Registry, id: &str) -> Res<Task> {
    sql(reg
        .conn
        .query_row(
            &format!("SELECT {COLS} FROM tasks WHERE id = ?1"),
            [id],
            row,
        )
        .optional())?
    .ok_or_else(|| (404, format!("no task {id}")))
}

pub(crate) fn published(t: &Task, station: &str) {
    publish("task.updated", json!({"task": t.to_json(station)}));
}

pub(crate) fn logged<T>(what: &str, r: Res<T>) -> bool {
    match r {
        Ok(_) => true,
        Err((_, e)) => {
            crate::dlog::line("warn", &format!("{what}: {e}"));
            false
        }
    }
}

fn stored(t: &Task) -> Vec<(&'static str, rusqlite::types::Value)> {
    vec![
        ("title", t.title.clone().into()),
        ("description", t.description.clone().into()),
        ("status", t.status.clone().into()),
        ("agent", t.agent.clone().into()),
        ("model", t.model.clone().into()),
        ("effort", t.effort.clone().into()),
        ("ticket_key", t.ticket_key.clone().into()),
        ("line_id", t.line_id.clone().into()),
        ("term_id", t.term_id.clone().into()),
        ("branch", t.branch.clone().into()),
        ("worktree_path", t.worktree_path.clone().into()),
        ("progress", t.progress.as_ref().map(Value::to_string).into()),
        ("error", t.error.clone().into()),
        ("started_ms", t.started_ms.into()),
        ("rank", t.rank.into()),
        ("manual_status", t.manual_status.clone().into()),
        ("session_state", t.session_state.clone().into()),
        ("badge", t.badge.clone().into()),
        ("profile", t.profile.clone().into()),
        ("title_source", t.title_source.clone().into()),
        ("urgent", t.urgent.into()),
        ("important", t.important.into()),
        ("depends_on", deps_json(&t.depends_on).into()),
        ("inherit_branch", t.inherit_branch.into()),
        ("quorum", t.quorum.as_ref().map(Value::to_string).into()),
        ("votes", t.votes.as_ref().map(Value::to_string).into()),
        ("task_type", t.task_type.clone().into()),
        ("cap", t.cap.clone().into()),
    ]
}

fn write(
    reg: &Registry,
    t: &Task,
    cols: Vec<(&'static str, rusqlite::types::Value)>,
    was: Option<&str>,
) -> Res<usize> {
    let set: Vec<String> = cols.iter().map(|(c, _)| format!("{c} = ?")).collect();
    let guard = was.map_or("", |_| " AND status = ?");
    let values = cols
        .into_iter()
        .map(|(_, v)| v)
        .chain([t.updated_ms.into(), t.id.clone().into()])
        .chain(was.map(|w| w.to_string().into()));
    sql(reg.conn.execute(
        &format!(
            "UPDATE tasks SET {}updated_ms = ? WHERE id = ?{guard}",
            set.iter().map(|c| format!("{c}, ")).collect::<String>()
        ),
        rusqlite::params_from_iter(values),
    ))
}

#[cfg(test)]
pub(crate) fn store(reg: &Registry, t: &mut Task, station: &str) -> Res<()> {
    t.updated_ms = crate::util::now_ms();
    write(reg, t, stored(t), None)?;
    published(t, station);
    Ok(())
}

// Writes what changed since `before` was read, so a cancel, a start or a vote saved meanwhile
// stays; a change of status is refused when the status moved.
pub(crate) fn save_changes(
    ctx: &Ctx,
    reg: &Registry,
    before: &Task,
    t: &mut Task,
    guard: bool,
) -> Res<()> {
    save_changed(reg, before, t, &ctx.config.station_id, guard)
}

pub(crate) fn save_changed(
    reg: &Registry,
    before: &Task,
    t: &mut Task,
    station: &str,
    guard: bool,
) -> Res<()> {
    t.updated_ms = crate::util::now_ms();
    let old = stored(before);
    let cols: Vec<_> = stored(t)
        .into_iter()
        .zip(old)
        .filter(|(new, old)| new.1 != old.1)
        .map(|(new, _)| new)
        .collect();
    let guarded = guard && cols.iter().any(|(c, _)| matches!(*c, "status" | "quorum"));
    if write(reg, t, cols, guarded.then_some(before.status.as_str()))? == 0 {
        let now = get(reg, &t.id)?;
        return Err((
            409,
            format!(
                "task #{} changed to {} in the meantime: look at it again and retry",
                now.number, now.status
            ),
        ));
    }
    if before.status != t.status {
        crate::typed::remove_all(&format!("review:{}:", t.id));
        t.term_id
            .iter()
            .for_each(|id| crate::deliver::forget_left(id));
    }
    *t = get(reg, &t.id)?;
    published(t, station);
    Ok(())
}

/// A finished task whose parent just asked it something more works again, so `await_task` waits for the new answer.
pub(crate) fn asked_again(reg: &Registry, station: &str, id: &str, by: &str, since: i64) {
    let Ok(before) = get(reg, id) else { return };
    let again = before.status == status::IN_TESTING
        && before.votes.is_none()
        && all(reg).is_ok_and(|a| crate::delegation::is_ancestor(&a, by, &before));
    if !again {
        return;
    }
    let mut t = before.clone();
    t.status = status::IN_PROGRESS.into();
    t.started_ms = Some(since);
    t.error = None;
    seen_busy(|s| s.remove(&t.id));
    logged(
        "task not saved after a new message",
        save_changed(reg, &before, &mut t, station, true),
    );
}

fn pick<'a>(b: &'a Value, k: &str, allowed: &[&str], default: &'a str) -> Res<&'a str> {
    match &b[k] {
        Value::Null => Ok(default),
        Value::String(s) if allowed.contains(&s.as_str()) => Ok(s),
        _ => Err(bad(format!("{k} must be one of {}", allowed.join(", ")))),
    }
}

use crate::agents::EFFORTS;

fn agent_of(b: &Value, k: &str) -> Res<Option<&'static str>> {
    match &b[k] {
        Value::Null => Ok(None),
        Value::String(s) if crate::agents::task_agent(s) => Ok(Some(crate::agents::id_of(s))),
        _ => Err(bad(format!(
            "{k} must be one of {}",
            crate::agents::AGENTS
                .iter()
                .filter(|a| crate::agents::task_agent(a.id))
                .map(|a| a.id)
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn rank_of(v: &Value) -> Res<f64> {
    v.as_f64()
        .filter(|r| r.is_finite())
        .ok_or_else(|| bad("rank must be a finite number"))
}

fn flag_of(k: &str, v: &Value) -> Res<Option<bool>> {
    match v {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => Err(bad(format!("{k} must be a boolean or null"))),
    }
}

fn deps_json(d: &[String]) -> Option<String> {
    (!d.is_empty()).then(|| json!(d).to_string())
}

use crate::status::is_done;

pub fn blockers<'a>(t: &Task, tasks: &'a [Task]) -> Vec<&'a Task> {
    t.depends_on
        .iter()
        .filter_map(|d| tasks.iter().find(|x| &x.id == d))
        .filter(|x| !is_done(&x.status) || x.cancelled())
        .collect()
}

fn reaches(from: &[String], target: &str, tasks: &[Task]) -> bool {
    let mut stack: Vec<&str> = from.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    while let Some(d) = stack.pop() {
        if d == target {
            return true;
        }
        if seen.insert(d) {
            if let Some(x) = tasks.iter().find(|x| x.id == d) {
                stack.extend(x.depends_on.iter().map(String::as_str));
            }
        }
    }
    false
}

fn check_deps(id: &str, raw: &[String], tasks: &[Task]) -> Res<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for d in raw {
        if d == id {
            return Err(bad("a task cannot depend on itself"));
        }
        if !tasks.iter().any(|x| &x.id == d) {
            return Err(bad(format!("dependsOn {d} is not a task")));
        }
        if !out.contains(d) {
            out.push(d.clone());
        }
    }
    if reaches(&out, id, tasks) {
        return Err(bad("dependsOn would create a cycle"));
    }
    Ok(out)
}

#[derive(Debug, PartialEq)]
enum DepRef {
    Id(String),
    Number(i64),
}

fn dep_ref(v: &Value) -> Option<DepRef> {
    match v {
        Value::Number(n) => n.as_i64().map(DepRef::Number),
        Value::String(s) => Some(match s.trim().trim_start_matches('#').parse() {
            Ok(n) => DepRef::Number(n),
            Err(_) => DepRef::Id(s.clone()),
        }),
        _ => None,
    }
}

fn deps_of(reg: &Registry, id: &str, project: &str, v: &Value) -> Res<Vec<String>> {
    const SHAPE: &str = "dependsOn must be an array of task ids or numbers";
    let refs: Vec<DepRef> = match v {
        Value::Null => return Ok(vec![]),
        Value::Array(a) => a
            .iter()
            .map(dep_ref)
            .collect::<Option<_>>()
            .ok_or_else(|| bad(SHAPE))?,
        _ => return Err(bad(SHAPE)),
    };
    if refs.is_empty() {
        return Ok(vec![]);
    }
    let tasks = all(reg)?;
    let raw = refs
        .into_iter()
        .map(|r| match r {
            DepRef::Id(id) => Ok(id),
            DepRef::Number(n) => tasks
                .iter()
                .find(|x| x.project == project && x.number == n)
                .map(|x| x.id.clone())
                .ok_or_else(|| bad(format!("dependsOn #{n} is not a task of {project}"))),
        })
        .collect::<Res<Vec<_>>>()?;
    check_deps(id, &raw, &tasks)
}

fn ticket_of(v: &Value) -> Res<Option<String>> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) => ticket_any(s)
            .map(Some)
            .ok_or_else(|| bad("ticketKey must look like PROJ-1234")),
        _ => Err(bad("ticketKey must be a string or null")),
    }
}

fn task_type_of(v: &Value) -> Res<Option<String>> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        Value::String(s) if crate::profiles::TASK_TYPES.contains(&s.as_str()) => {
            Ok(Some(s.clone()))
        }
        _ => Err(bad(format!(
            "taskType must be one of {}",
            crate::profiles::TASK_TYPES.join(", ")
        ))),
    }
}

fn profile_of(ctx: &Ctx, v: &Value) -> Res<Option<String>> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.is_empty() => Ok(None),
        Value::String(s) if s == "none" => Ok(Some(s.clone())),
        Value::String(s) => crate::profiles::find(&crate::profiles::load(&ctx.state_dir), s)
            .map(|p| Some(p.id))
            .ok_or_else(|| bad(format!("unknown profile {s}"))),
        _ => Err(bad("profile must be a string or null")),
    }
}

/// The checkout of a submodule whose git dir is `<repo>/.git/modules/<name>`: git
/// records it as `core.worktree`, so a worktree of a submodule maps back to it.
pub fn module_worktree(common: &Path) -> Option<String> {
    let text = std::fs::read_to_string(common.join("config")).ok()?;
    let mut core = false;
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            core = l.eq_ignore_ascii_case("[core]");
        } else if let Some((k, v)) = l.split_once('=').filter(|_| core) {
            if k.trim() == "worktree" {
                let p = common.join(v.trim()).canonicalize().ok()?;
                return Some(p.to_string_lossy().into_owned());
            }
        }
    }
    None
}

pub fn main_root(g: &mut Git, path: &str) -> Option<(String, String)> {
    let i = g.info(path)?;
    let common = Path::new(&i.common);
    let bare = |at: &Path| {
        let args = ["rev-parse", "--is-bare-repository"];
        crate::git::git(&at.to_string_lossy(), &args).is_some_and(|b| b.trim() == "true")
    };
    let parent = common.parent().filter(|_| common.ends_with(".git"));
    let parent = parent.map(|p| p.to_string_lossy().into_owned());
    let root = if parent.is_some_and(|p| g.info(&p).is_none()) && bare(common) {
        i.top.clone()
    } else if common.file_name().is_some_and(|n| n == ".git") {
        common.parent()?.to_string_lossy().into_owned()
    } else {
        module_worktree(common).unwrap_or_else(|| i.top.clone())
    };
    let repo = g.info(&root).map(|r| r.repo).unwrap_or(i.repo);
    Some((root, repo))
}

/// Lines, terminals and sessions (`agent/session`) of the tasks with limits. A new session is in its terminal before its line is
/// written on the task.
pub fn limited_places(reg: &Registry) -> Res<std::collections::HashSet<String>> {
    let mut q = sql(reg.conn.prepare(
        "SELECT id FROM tasks WHERE cap IN (?1, ?2)
         UNION SELECT line_id FROM tasks WHERE line_id IS NOT NULL AND cap IN (?1, ?2)
         UNION SELECT term_id FROM tasks WHERE term_id IS NOT NULL AND cap IN (?1, ?2)
         UNION SELECT h.agent || '/' || h.session_id FROM session_home h
               JOIN tasks ON tasks.id = h.task_id WHERE tasks.cap IN (?1, ?2)",
    ))?;
    let caps = [
        crate::delegation::Cap::Ask,
        crate::delegation::Cap::ReadOnly,
    ]
    .map(|c| c.name());
    let rows = sql(q.query_map(caps, |r| r.get(0)))?;
    sql(rows.collect())
}

/// The task that the session shown by a line works for.
pub fn of_line(reg: &Registry, line: &str) -> Res<Option<Task>> {
    let failed = |e: String| (500, e);
    let Some((agent, first, now)) = reg.shown_by(line).map_err(failed)? else {
        return Ok(None);
    };
    if now == first {
        return of_session(reg, &agent, &first);
    }
    let begun = |s: &str| {
        reg.line_begun_with(&agent, s)
            .map_err(failed)
            .map(|l| l.and_then(|l| l.1))
    };
    if reg.home(&agent, &now).map_err(failed)?.is_some() {
        return of_session(reg, &agent, &now);
    }
    // A session of its own from before this line was only opened here; any other began here.
    match (of_session(reg, &agent, &now)?, begun(&now)?, begun(&first)?) {
        (Some(t), ..) if !t.from_session() => Ok(Some(t)),
        (_, Some(at), Some(line_at)) if at < line_at => Ok(None),
        _ => of_session(reg, &agent, &first),
    }
}

/// The task a session works for: the one whose line began with it, or the one it was seen to
/// continue.
pub fn of_session(reg: &Registry, agent: &str, session: &str) -> Res<Option<Task>> {
    sql(reg
        .conn
        .query_row(
            &format!(
                "SELECT {COLS} FROM tasks
                 WHERE line_id = (SELECT id FROM lines WHERE agent = ?1 AND session_id = ?2)
                   OR id = (SELECT task_id FROM session_home WHERE agent = ?1 AND session_id = ?2)
                 ORDER BY origin = 'session', created_ms DESC LIMIT 1"
            ),
            [agent, session],
            row,
        )
        .optional())
}

fn check_model(model: &str) -> Res<()> {
    if model.starts_with('-') || model.chars().any(char::is_control) {
        return Err(bad(format!(
            "invalid model {model:?}: it cannot start with a dash"
        )));
    }
    Ok(())
}

pub fn create(ctx: &Ctx, b: &Value) -> Res<Task> {
    let _started = (b["origin"] == "agent" && b["parentId"].is_string()).then(start_lock);
    let _spawn = crate::delegation::spawn_lock();
    let title = b["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("title required"))?;
    let path = b["project"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("project required"))?;
    let (project, _) = main_root(&mut Git::default(), path)
        .ok_or_else(|| bad(format!("{path} is not in a git repository")))?;
    let mut status = pick(b, "status", &status::TASK_CREATE_SETTABLE, PENDING)?;
    let reg = db(ctx)?;
    let parent = match &b["parentId"] {
        Value::Null => None,
        Value::String(p) => {
            let parent = crate::delegation::owner(ctx, &reg, p)
                .map_err(|_| bad(format!("parentId {p} is not a task")))?;
            if crate::task_agents::is_organizer(&parent) {
                return Err(bad("the organizer may not create tasks"));
            }
            Some(parent)
        }
        _ => return Err(bad("parentId must be a string or null")),
    };
    let asked = agent_of(b, "agent")?;
    let agent = match &parent {
        Some(p) => crate::quorum::child_agent(p, asked)?,
        None => asked,
    }
    .unwrap_or(crate::agents::DEFAULT_ID);
    let quorum = crate::quorum::parse(&b["quorum"])?;
    if quorum.is_some() && parent.is_some() {
        return Err(bad("a subtask cannot run a quorum"));
    }
    if parent.as_ref().is_some_and(|p| p.quorum.is_some()) {
        status = status::AUTO;
    }
    let profile = profile_of(ctx, &b["profile"])?;
    let task_type = task_type_of(&b["taskType"])?;
    let profiled = {
        let s = crate::profiles::load(&ctx.state_dir);
        crate::profiles::resolve(
            &s,
            profile.as_deref(),
            task_type.as_deref(),
            &[project.as_str()],
        )
        .map_err(|(_, e)| bad(e))?
        .is_some_and(|p| p.agents.get(agent).is_some_and(|c| !c.effort.is_empty()))
    };
    let levels = crate::agents::get(agent)
        .map(|a| a.valid_efforts())
        .unwrap_or(EFFORTS);
    let effort = pick(b, "effort", levels, if profiled { "" } else { "high" })?;
    let model = match &b["model"] {
        Value::Null => "",
        Value::String(s) => s.trim(),
        _ => return Err(bad("model must be a string")),
    };
    check_model(model)?;
    let origin = pick(b, "origin", &["user", "agent"], "user")?;
    if origin == "agent" {
        if let Some(p) = parent.as_ref() {
            if status == status::AUTO && status::is_done(&p.status) {
                return Err((
                    409,
                    format!("task #{} is finished: it can no longer delegate", p.number),
                ));
            }
            if status == status::AUTO && p.project != project {
                return Err(bad(format!(
                    "a delegated task must run in your own project ({})",
                    p.project
                )));
            }
            if status == status::AUTO && p.quorum.is_some() {
                crate::delegation::check_child(ctx, &reg, p, agent)?;
                crate::delegation::check_workers(&all(&reg)?, p)?;
            }
            if status == status::AUTO && p.quorum.is_none() {
                if !crate::agents::get(agent).is_some_and(crate::agents::is_installed) {
                    return Err(bad(format!("agent {agent} is not installed")));
                }
                crate::delegation::check_spawn(&all(&reg)?, p, &project)?;
                crate::delegation::check_child(ctx, &reg, p, agent)?;
            }
        }
    }
    let parent_id = parent.map(|p| p.id);
    let depends_on = deps_of(&reg, "", &project, &b["dependsOn"])?;
    let now = crate::util::now_ms();
    let mut t = Task {
        id: ulid(now),
        title: title.into(),
        description: b["description"].as_str().unwrap_or_default().into(),
        project,
        status: status.into(),
        agent: agent.into(),
        model: model.into(),
        effort: effort.into(),
        ticket_key: ticket_of(&b["ticketKey"])?,
        profile,
        task_type,
        origin: (origin != "user").then(|| origin.to_string()),
        urgent: flag_of("urgent", &b["urgent"])?,
        important: flag_of("important", &b["important"])?,
        parent_id,
        depends_on,
        inherit_branch: flag_of("inheritBranch", &b["inheritBranch"])?,
        quorum,
        created_ms: now,
        updated_ms: now,
        rank: match &b["rank"] {
            Value::Null => now as f64,
            r => rank_of(r)?,
        },
        ..Default::default()
    };
    let files =
        crate::uploads::attachments(&crate::uploads::dir(), &b["attachments"]).map_err(bad)?;
    if !files.is_empty() {
        let kept =
            crate::uploads::keep(&crate::uploads::task_dir(&t.id), &files).map_err(|e| (500, e))?;
        t.description = with_attachments(&t.description, &kept);
    }
    crate::delegation::stamp(ctx, &reg, &mut t).map_err(|e| (500, e))?;
    insert(&reg, &mut t, &ctx.config.station_id)?;
    Ok(t)
}

fn with_attachments(description: &str, files: &[std::path::PathBuf]) -> String {
    let list: Vec<String> = files.iter().map(|f| format!("- {}", f.display())).collect();
    let head = description.trim_end();
    let sep = if head.is_empty() { "" } else { "\n\n" };
    format!("{head}{sep}Attachments:\n{}", list.join("\n"))
}

pub(crate) fn insert(reg: &Registry, t: &mut Task, station: &str) -> Res<bool> {
    let tx = sql(reg.conn.unchecked_transaction())?;
    t.number = sql(tx.query_row(
        "INSERT INTO task_numbers (project, last) VALUES (?1, 1)
         ON CONFLICT (project) DO UPDATE SET last = last + 1 RETURNING last",
        [&t.project],
        |r| r.get(0),
    ))?;
    let n = sql(insert_row!(
        tx, "INSERT INTO", "tasks", " ON CONFLICT DO NOTHING";
        id = t.id,
        number = t.number,
        title = t.title,
        description = t.description,
        project = t.project,
        status = t.status,
        agent = t.agent,
        model = t.model,
        effort = t.effort,
        ticket_key = t.ticket_key,
        line_id = t.line_id,
        branch = t.branch,
        worktree_path = t.worktree_path,
        progress = t.progress.as_ref().map(Value::to_string),
        created_ms = t.created_ms,
        updated_ms = t.updated_ms,
        rank = t.rank,
        origin = t.origin,
        session_state = t.session_state,
        badge = t.badge,
        profile = t.profile,
        title_source = t.title_source,
        urgent = t.urgent,
        important = t.important,
        parent_id = t.parent_id,
        depends_on = deps_json(&t.depends_on),
        inherit_branch = t.inherit_branch,
        quorum = t.quorum.as_ref().map(Value::to_string),
        votes = t.votes.as_ref().map(Value::to_string),
        task_type = t.task_type,
        cap = t.cap,
    ))?;
    if n == 0 {
        return Ok(false);
    }
    sql(tx.commit())?;
    publish("task.created", json!({"task": t.to_json(station)}));
    Ok(true)
}

fn progress(v: &Value) -> Res<Option<Value>> {
    if v.is_null() {
        return Ok(None);
    }
    let (Some(done), Some(total)) = (v["done"].as_u64(), v["total"].as_u64()) else {
        return Err(bad("progress needs integer done and total"));
    };
    let mut p = json!({"done": done, "total": total});
    match &v["note"] {
        Value::Null => {}
        Value::String(n) => p["note"] = json!(n),
        _ => return Err(bad("progress.note must be a string")),
    }
    Ok(Some(p))
}

pub fn patch(ctx: &Ctx, id: &str, b: &Value) -> Res<Task> {
    let obj = b.as_object().ok_or_else(|| bad("JSON object expected"))?;
    let reg = db(ctx)?;
    let mut t = get(&reg, id)?;
    if let Some(s) = crate::task_agents::scope(ctx, &reg, crate::task_agents::sender(b)?)? {
        s.write_task(&t)?;
    }
    let before = t.clone();
    let effort_agent = b["agent"].as_str().unwrap_or(&t.agent).to_owned();
    let mut _spawn = None;
    for (k, v) in obj {
        let s = || {
            v.as_str()
                .ok_or_else(|| bad(format!("{k} must be a string")))
        };
        match k.as_str() {
            "title" => {
                let title = s()?.trim().to_string();
                if title.is_empty() {
                    return Err(bad("title must not be empty"));
                }
                if title != t.title {
                    t.title = title;
                    t.title_source = Some(TITLE_USER.into());
                }
            }
            "description" => t.description = s()?.to_string(),
            "model" => {
                t.model = s()?.trim().to_string();
                check_model(&t.model)?;
            }
            "status" if t.from_session() => {
                let s = pick(b, k, &status::SESSION_TASK_SETTABLE, "").map_err(|_| {
                    bad(format!(
                        "a session task follows its session: status must be one of {}",
                        status::SESSION_TASK_SETTABLE.join(", ")
                    ))
                })?;
                t.status = s.into();
                t.manual_status = Some(s.into());
            }
            "status" if v == status::IN_PROGRESS && t.status != status::IN_PROGRESS => {
                if t.live_term().is_none() {
                    return Err(bad("use POST /v1/tasks/{id}/start to start a task"));
                }
                t.status = status::IN_PROGRESS.into();
                t.started_ms = Some(crate::util::now_ms());
                seen_busy(|s| s.remove(&t.id));
            }
            "status" if v == status::IN_PROGRESS => {}
            "status" => {
                let next = pick(b, k, &status::TASK_PATCH_SETTABLE, "")?;
                if next == status::AUTO
                    && t.status != status::AUTO
                    && t.origin.as_deref() == Some(crate::delegation::ORIGIN)
                {
                    _spawn = Some(crate::delegation::spawn_lock());
                    if let Some(p) = t
                        .parent_id
                        .as_deref()
                        .and_then(|p| crate::delegation::owner(ctx, &reg, p).ok())
                    {
                        let mut others = all(&reg)?;
                        others.retain(|x| x.id != t.id);
                        if p.quorum.is_some() {
                            crate::delegation::check_workers(&others, &p)?;
                        } else {
                            crate::delegation::check_spawn(&others, &p, &t.project)?;
                        }
                    }
                }
                if t.cancelled() && next != status::COMPLETED {
                    t.error = None;
                }
                t.status = next.into();
            }
            "agent" => {
                t.agent = agent_of(b, k)?
                    .ok_or_else(|| bad("agent must not be null"))?
                    .into()
            }
            "rank" => t.rank = rank_of(v)?,
            "urgent" => t.urgent = flag_of(k, v)?,
            "important" => t.important = flag_of(k, v)?,
            "inheritBranch" => t.inherit_branch = flag_of(k, v)?,
            "dependsOn" => t.depends_on = deps_of(&reg, id, &t.project, v)?,
            "effort" if v == "" => t.effort.clear(),
            "effort" => {
                let levels = crate::agents::get(&effort_agent)
                    .map(|a| a.valid_efforts())
                    .unwrap_or(EFFORTS);
                t.effort = pick(b, k, levels, "")?.into();
            }
            "profile" => t.profile = profile_of(ctx, v)?,
            "taskType" => t.task_type = task_type_of(v)?,
            "ticketKey" => t.ticket_key = ticket_of(v)?,
            "progress" => t.progress = progress(v)?,
            "quorum" => {
                if !status::is_unstarted(&before.status) {
                    return Err((
                        409,
                        "the quorum can only change before the task starts".into(),
                    ));
                }
                t.quorum = crate::quorum::parse(v)?;
            }
            _ => {}
        }
    }
    if let Some(line) = t.line_id.as_deref().filter(|_| t.from_session()) {
        reg.keep_line(line).map_err(|e| (500, e))?;
    }
    task_transition::enter(ctx, &reg, &mut t, &before, Origin::Patch)?;
    Ok(t)
}

pub fn purge_files(ctx: &Ctx, id: &str) {
    let _ = std::fs::remove_dir_all(crate::uploads::task_dir(id));
    crate::proof::purge(ctx, id);
}

pub fn discard(ctx: &Ctx, reg: &Registry, id: &str) {
    let Ok(dependents) = remove(reg, id) else {
        return;
    };
    purge_files(ctx, id);
    publish("task.deleted", json!({"id": id}));
    for d in dependents {
        publish(
            "task.updated",
            json!({"task": d.to_json(&ctx.config.station_id)}),
        );
    }
}

pub fn delete(ctx: &Ctx, id: &str) -> Res<Value> {
    let reg = db(ctx)?;
    let t = get(&reg, id)?;
    if t.from_session() {
        return Err((
            409,
            format!(
                "task #{} follows its session: close the session or hide session tasks",
                t.number
            ),
        ));
    }
    if let Some(term) = t.live_term() {
        return Err((
            409,
            format!("task #{} still runs in term {}", t.number, term.info().id),
        ));
    }
    crate::delegation::stop_acp_children(&[id.to_string()]);
    let dependents = remove(&reg, id)?;
    purge_files(ctx, id);
    publish("task.deleted", json!({"id": id}));
    for d in dependents {
        published(&d, &ctx.config.station_id);
    }
    Ok(json!({"deleted": id}))
}

fn remove(reg: &Registry, id: &str) -> Res<Vec<Task>> {
    let now = crate::util::now_ms();
    let dependents: Vec<Task> = all(reg)?
        .into_iter()
        .filter(|d| d.id != id && d.depends_on.iter().any(|x| x == id))
        .map(|mut d| {
            d.depends_on.retain(|x| x != id);
            d.updated_ms = now;
            d
        })
        .collect();
    let tx = sql(reg.conn.unchecked_transaction())?;
    for d in &dependents {
        sql(tx.execute(
            "UPDATE tasks SET depends_on = ?2, updated_ms = ?3 WHERE id = ?1",
            params![d.id, deps_json(&d.depends_on), d.updated_ms],
        ))?;
    }
    sql(tx.execute("DELETE FROM tasks WHERE id = ?1", [id]))?;
    sql(tx.execute(
        "DELETE FROM task_messages WHERE task_id = ?1 OR from_id = ?1",
        [id],
    ))?;
    sql(tx.commit())?;
    crate::typed::remove_all(&format!("review:{id}:"));
    Ok(dependents)
}

fn dep_base(reg: &Registry, t: &Task) -> Option<String> {
    let [d] = t.depends_on.as_slice() else {
        return None;
    };
    if t.inherit_branch == Some(false) {
        return None;
    }
    get(reg, d).ok()?.branch.filter(|b| {
        crate::git::git(
            &t.project,
            &["rev-parse", "--verify", "-q", &format!("{b}^{{commit}}")],
        )
        .is_some()
    })
}

fn worktree(ctx: &Ctx, reg: &Registry, t: &mut Task) -> Res<String> {
    if let Some(p) = t.worktree_path.as_ref().filter(|p| Path::new(p).is_dir()) {
        return Ok(p.clone());
    }
    let branch = t
        .branch
        .clone()
        .unwrap_or_else(|| crate::layout::task_branch(t.number, &t.title));
    let base = dep_base(reg, t);
    let (root, path, branch) = crate::worktrees::create(
        ctx,
        &t.project,
        &crate::worktrees::New {
            branch: Some(&branch),
            base: base.as_deref(),
            ..Default::default()
        },
    )
    .map_err(|(c, e)| (if c == 500 { 500 } else { 409 }, e))?;
    crate::worktrees::announce(root, path.clone());
    t.branch = Some(branch);
    t.worktree_path = Some(path.clone());
    Ok(path)
}

fn in_place(t: &mut Task) -> String {
    t.branch = crate::git::current_branch(&t.project);
    t.worktree_path = Some(t.project.clone());
    t.project.clone()
}

pub fn applied(ctx: &Ctx, t: &Task) -> crate::profiles::Applied {
    let a = crate::agents::get(&t.agent).unwrap_or(crate::agents::default_agent());
    crate::profiles::for_task(&ctx.state_dir, a, t)
}

pub fn argv(
    ctx: &Ctx,
    t: &Task,
    p: &crate::profiles::Applied,
    session: &str,
    prompt: Option<&str>,
    auto_approve: bool,
    cap: crate::delegation::Cap,
) -> Vec<String> {
    let a = crate::agents::get(&t.agent).unwrap_or(&crate::agents::AGENTS[0]);
    let mut extra: Vec<String> = if a.start_args {
        ctx.config.start_args.clone()
    } else {
        vec![]
    };
    if cap != crate::delegation::Cap::None {
        extra = crate::agents::capped_args(a.id, &extra, cap == crate::delegation::Cap::ReadOnly);
    }
    extra.extend(p.extra.iter().cloned());
    a.launch(&crate::agents::Launch {
        model: &p.model,
        effort: &p.effort,
        session: Some(session),
        prompt,
        extra: &extra,
        auto_approve,
    })
}

fn reserve(
    ctx: &Ctx,
    reg: &Registry,
    t: &Task,
    agent: &'static str,
    session: &str,
    wt: &str,
) -> Res<String> {
    let repo = Git::default()
        .info(wt)
        .map(|i| i.repo)
        .unwrap_or_else(|| "unknown".into());
    let l = Line {
        id: format!("{}-{}", ctx.config.station_id, ulid(crate::util::now_ms())),
        agent,
        session_id: session.into(),
        owner: ctx.config.owner.clone(),
        station_id: ctx.config.station_id.clone(),
        repo,
        branch: t.branch.clone().unwrap_or_default(),
        worktree_path: wt.into(),
        ticket: t.ticket_key.clone(),
        ..Default::default()
    };
    reg.reserve(&l, "dev", ctx.now_ms).map_err(|e| (500, e))?;
    Ok(l.id)
}

fn seen_busy(f: impl FnOnce(&mut HashSet<String>) -> bool) -> bool {
    let mut g = SEEN_BUSY.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashSet::new))
}

pub fn start(ctx: &Ctx, id: &str, size: Option<(u16, u16)>) -> Res<Task> {
    start_with(ctx, id, size, false)
}

pub fn start_with(ctx: &Ctx, id: &str, size: Option<(u16, u16)>, here: bool) -> Res<Task> {
    start_with_args(ctx, id, size, here, &[])
}

pub(crate) fn start_with_args(
    ctx: &Ctx,
    id: &str,
    size: Option<(u16, u16)>,
    here: bool,
    extra: &[String],
) -> Res<Task> {
    launch(ctx, id, size, here, extra, None, false)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Unstarted {
    pub task_id: String,
    pub term_id: String,
    pub line_id: Option<String>,
    pub session: String,
    pub size: (u16, u16),
}

pub fn restart_unstarted(ctx: &Ctx, u: &Unstarted) -> Res<Task> {
    let t = get(&db(ctx)?, &u.task_id)?;
    if t.status != status::IN_PROGRESS || t.term_id.as_deref() != Some(u.term_id.as_str()) {
        return Err((
            409,
            format!("task #{} moved on since the restart", t.number),
        ));
    }
    let here = t.worktree_path.as_deref() == Some(t.project.as_str());
    launch(ctx, &u.task_id, Some(u.size), here, &[], Some(u), false)
}

fn launch(
    ctx: &Ctx,
    id: &str,
    size: Option<(u16, u16)>,
    here: bool,
    extra: &[String],
    reuse: Option<&Unstarted>,
    queued: bool,
) -> Res<Task> {
    let _g = start_lock();
    let reg = db(ctx)?;
    let mut t = get(&reg, id)?;
    let before = t.clone();
    if queued && t.status != status::AUTO {
        return Err((409, format!("task #{} is no longer queued", t.number)));
    }
    if t.from_session() {
        return Err((
            409,
            format!(
                "task #{} follows a running session: open it instead",
                t.number
            ),
        ));
    }
    crate::quorum::check_start(&reg, &t)?;
    check_model(&t.model)?;
    if let Some(term) = t.live_term() {
        return Err((
            409,
            format!("task #{} already runs in term {}", t.number, term.info().id),
        ));
    }
    let agent =
        crate::agents::get(&t.agent).ok_or_else(|| bad(format!("unknown agent {}", t.agent)))?;
    if !crate::agents::is_installed(agent) {
        return Err((
            409,
            format!("{} is not installed ({})", agent.name, agent.bin),
        ));
    }
    let auto_approve = crate::agents::auto_approve_enabled(&reg, agent.id).map_err(|e| (500, e))?;
    crate::delegation::stamp(ctx, &reg, &mut t).map_err(|e| (500, e))?;
    let cap = crate::delegation::check_cap(ctx, &reg, &t)?;
    crate::delegation::check_quorum(ctx, &reg, &t)?;
    let capped = cap != crate::delegation::Cap::None;
    let auto_approve = auto_approve && !capped;
    let wt = if here {
        in_place(&mut t)
    } else if let Some(cwd) = crate::quorum::reviewer_cwd(&reg, &t) {
        cwd
    } else {
        worktree(ctx, &reg, &mut t)?
    };
    let reused =
        reuse.filter(|u| agent.session.is_some() && u.line_id.is_some() && u.line_id == t.line_id);
    let session = match reused {
        Some(u) => u.session.clone(),
        None => crate::sys::uuid().map_err(|e| (500, e))?,
    };
    t.line_id = match (agent.session, reused) {
        (Some(_), Some(_)) => t.line_id.clone(),
        (Some(_), None) => Some(reserve(ctx, &reg, &t, agent.id, &session, &wt)?),
        (None, _) => None,
    };
    let waiting = crate::task_agents::undelivered(&reg, &t.id)?;
    let mut prompt = format!("{}\n\n{}", t.title, t.description)
        .trim()
        .to_string();
    if let Some(q) = &t.quorum {
        prompt.push_str("\n\n");
        prompt.push_str(&crate::quorum::orchestrator_prompt(q));
    }
    if !waiting.is_empty() {
        prompt.push_str("\n\nMessages received before you started:\n");
        prompt.push_str(&crate::task_agents::backlog(&waiting));
    }
    let by_flag = agent.prompt.is_some();
    let mut p = applied(ctx, &t);
    if capped {
        p.extra =
            crate::agents::capped_args(agent.id, &p.extra, cap == crate::delegation::Cap::ReadOnly);
        p.env = crate::agents::capped_env(agent.id, p.env);
    }
    let mut injected = overseer_mcp(ctx, agent.id, &t.id, capped);
    let open = crate::agents::approval_level(agent.id, &p.extra, auto_approve)
        == crate::agents::Level::Permissive;
    if agent.mcp == crate::agents::Mcp::Codex && !capped && open {
        injected.extend(["-c".into(), crate::codex::APPROVE_ALL.into()]);
    }
    if agent.mcp == crate::agents::Mcp::Vibe
        && crate::vibe::trusts(&crate::vibe::home(), Path::new(&t.project))
    {
        injected.push("--trust".into());
    }
    let mut launch = p.clone();
    launch.extra.extend(injected.iter().cloned());
    let read_only: Vec<String> = match cap {
        crate::delegation::Cap::ReadOnly => crate::agents::read_only_args(agent.id)
            .unwrap_or_default()
            .iter()
            .map(|a| (*a).to_string())
            .collect(),
        _ => vec![],
    };
    launch.extra.extend(read_only.iter().cloned());
    launch.extra.extend(extra.iter().cloned());
    let ask: Vec<String> = if cap == crate::delegation::Cap::Ask {
        let mut seen: Vec<String> = if agent.start_args {
            crate::agents::capped_args(agent.id, &ctx.config.start_args, false)
        } else {
            vec![]
        };
        seen.extend(launch.extra.iter().cloned());
        crate::approval_cfg::enforce_ask(agent.id, &seen, Path::new(&wt))
    } else {
        vec![]
    };
    launch.extra.extend(ask.iter().cloned());
    let cmd = argv(
        ctx,
        &t,
        &launch,
        &session,
        by_flag.then_some(prompt.as_str()),
        auto_approve,
        cap,
    );
    let env = agent_env(&t.id, p.env.clone());
    let mut flags = agent.flags(&p.model, &p.effort);
    flags.extend(p.extra.iter().cloned());
    flags.extend(read_only);
    flags.extend(ask);
    if auto_approve {
        let mut set = launch.extra.clone();
        if agent.start_args {
            set.extend(ctx.config.start_args.iter().cloned());
        }
        let set = if capped {
            crate::agents::capped_args(agent.id, &set, cap == crate::delegation::Cap::ReadOnly)
        } else {
            set
        };
        flags.extend(crate::agents::auto_approve_flags(agent.id, &set));
    }
    flags.extend(injected);
    let (cols, rows) = size.unwrap_or((120, 32));
    let term = term::spawn(Spec {
        cwd: wt,
        shown: by_flag.then(|| crate::agents::redact(&cmd, agent, Some(&prompt))),
        cmd,
        env,
        cols,
        rows,
        title: Some(format!("#{} {}", t.number, t.title)),
        line_id: t.line_id.clone(),
        task_id: Some(t.id.clone()),
        session: agent.session.map(|_| session.clone()),
        flags,
        profile: p.chip.clone(),
        id: reuse.map(|u| u.term_id.clone()),
        ..Default::default()
    })
    .map_err(|e| (409, e))?;
    t.term_id = Some(term.info().id);
    t.status = status::IN_PROGRESS.into();
    t.error = None;
    t.session_state = None;
    t.started_ms = Some(crate::util::now_ms());
    seen_busy(|s| s.remove(&t.id));
    if by_flag {
        term.prompted();
    }
    let claim = crate::deliver::Claim::take(&crate::deliver::Channel::Term(term.clone())).ok();
    save_changes(ctx, &reg, &before, &mut t, false)?;
    if by_flag {
        crate::first::forget(&term.info().id);
        crate::task_agents::mark_delivered(&reg, &waiting);
        return Ok(t);
    }
    let startup = match t.origin.as_deref() == Some(crate::task_agents::CONFIGURATOR) {
        true => crate::deliver::StartupPrompt::AnswerForUser,
        false => crate::deliver::StartupPrompt::WaitForUser,
    };
    let first = crate::first::First {
        text: prompt,
        startup,
        messages: waiting.into_iter().map(|m| m.id).collect(),
        ..Default::default()
    };
    crate::deliver::when_claimed(&term, first, claim);
    Ok(t)
}

pub(crate) fn overseer_mcp(ctx: &Ctx, agent: &str, id: &str, capped: bool) -> Vec<String> {
    let inject = match crate::agents::get(agent).map(|a| a.mcp) {
        Some(crate::agents::Mcp::Codex) => crate::codex::overseer_mcp,
        Some(crate::agents::Mcp::Claude) => crate::claude::overseer_mcp,
        _ => return vec![],
    };
    inject(
        &crate::actions::self_exe(),
        &ctx.state_dir.to_string_lossy(),
        id,
        &crate::mcp::pre_approved(capped),
    )
}

pub(crate) fn without_mcp(agent: &str, flags: &[String]) -> Vec<String> {
    let ours = |w: &[String]| match crate::agents::get(agent).map(|a| a.mcp) {
        Some(crate::agents::Mcp::Codex) => {
            w[0] == "-c" && w[1].starts_with(crate::codex::OVERSEER_MCP)
        }
        Some(crate::agents::Mcp::Claude) => {
            w[0] == "--mcp-config"
                && serde_json::from_str::<Value>(&w[1])
                    .is_ok_and(|v| v["mcpServers"]["overseer"].is_object())
        }
        _ => false,
    };
    let mut out = vec![];
    let mut i = 0;
    while i < flags.len() {
        if flags.get(i..i + 2).is_some_and(ours) {
            i += 2;
        } else {
            out.push(flags[i].clone());
            i += 1;
        }
    }
    out
}

pub(crate) const ID_ENV: &str = "OVERSEER_TASK_ID";

pub fn agent_env(task_id: &str, extra: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut env = vec![(ID_ENV.into(), task_id.to_string())];
    env.extend(extra);
    let base = env
        .iter()
        .rev()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone())
        .unwrap_or_else(crate::shellenv::path);
    env.retain(|(k, _)| k != "PATH");
    env.push((
        "PATH".into(),
        crate::install::path_with_shim(&base, &crate::install::shim_path()),
    ));
    env
}

// The end of the agent's turn moves a task to In testing by itself; any other change was asked for.
fn moved_during_review(before: &Task, now: &Task) -> bool {
    now.status != before.status
        && (before.status != status::IN_PROGRESS || now.status != status::IN_TESTING)
}

// A text that the agent got before the change of its task failed is not typed again by the next try.
fn tell_once(term: Arc<term::Term>, id: &str, text: &str) -> Res<String> {
    let hash = crate::util::fnv1a(text.as_bytes());
    let key = format!("review:{id}:{}:{hash:x}", term.info().id);
    if !crate::typed::has(&key) {
        let ch = crate::deliver::Channel::Term(term);
        if let Err(e) = crate::deliver::send_job(&ch, text, None, "", &key) {
            crate::pasted::give_up(&key);
            return Err(e.into());
        }
    }
    Ok(key)
}

/// The agent already has the text by then, so a status changed meanwhile is kept, not refused.
fn moved_while_told(reg: &Registry, before: &Task) -> Option<Task> {
    let now = get(reg, &before.id).ok()?;
    let moved = moved_during_review(before, &now) && now.status != status::IN_PROGRESS;
    moved.then_some(now)
}

pub fn review(ctx: &Ctx, id: &str, b: &Value) -> Res<Value> {
    let busy = crate::proof::approving(id)?;
    review_with(ctx, id, b, &busy)
}

/// The review itself, for a caller that already holds the task's review.
pub fn review_with(ctx: &Ctx, id: &str, b: &Value, _busy: &crate::proof::Approving) -> Res<Value> {
    let action = pick(b, "action", &["approve", "reject", "commit"], "")?;
    if action.is_empty() {
        return Err(bad("action required"));
    }
    let message = b["message"]
        .as_str()
        .map(str::trim)
        .filter(|m| !m.is_empty());
    let _active = crate::deliver::active()?;
    let reg = db(ctx)?;
    let mut t = get(&reg, id)?;
    let mut before = t.clone();
    let mut out = json!({});
    let mut told = None;
    match action {
        "reject" if t.from_session() => {
            if message.is_some() {
                return Err((
                    409,
                    "a session task takes feedback in its session tab".into(),
                ));
            }
            t.status = status::IN_PROGRESS.into();
        }
        "approve" => {
            if let Some(mut text) = pr_followup(
                b["merge"] == true,
                b["approvePr"] == true,
                crate::proof::count(ctx, id),
            ) {
                let stopped = || {
                    (
                        409,
                        "the agent is not running; start the task again".to_string(),
                    )
                };
                let ch = crate::deliver::Channel::Term(t.live_term().ok_or_else(stopped)?);
                if let Some(why) = crate::deliver::still_held(&ch, None) {
                    return Err((409, why.into()));
                }
                if let Some(e) = crate::proof::publish_approved(ctx, id) {
                    text.push_str(&format!(" The proof images are not published: {e}."));
                    out["imageError"] = json!(e);
                }
                t = get(&reg, id)?;
                if moved_during_review(&before, &t) {
                    let how = match status::is_done(&t.status) {
                        true => "ended",
                        false => "was moved",
                    };
                    return Err((409, format!("the task {how} while its proof images were being published, so it was not approved")));
                }
                before = t.clone();
                let term = t.live_term().ok_or_else(stopped)?;
                t.term_id = Some(term.info().id);
                let key = tell_once(term, id, &text)?;
                if let Some(now) = moved_while_told(&reg, &before) {
                    crate::pasted::done(&key);
                    out["task"] = now.to_json(&ctx.config.station_id);
                    return Ok(out);
                }
                told = Some(key);
            }
            t.status = COMPLETED.into();
            t.session_state = Some(REVIEWED.into());
        }
        "reject" => match (t.live_term(), message) {
            (Some(term), m) => {
                t.term_id = Some(term.info().id);
                let since = crate::util::now_ms();
                if let Some(m) = m {
                    let key = tell_once(term, id, m)?;
                    if let Some(now) = moved_while_told(&reg, &before) {
                        crate::pasted::done(&key);
                        out["task"] = now.to_json(&ctx.config.station_id);
                        return Ok(out);
                    }
                    told = Some(key);
                }
                t.status = status::IN_PROGRESS.into();
                t.started_ms = Some(since);
                seen_busy(|s| s.remove(&t.id));
            }
            (None, Some(_)) => {
                return Err((409, "the agent is not running; start the task again".into()))
            }
            (None, None) => t.status = PENDING.into(),
        },
        _ => {
            let wt = t
                .worktree_path
                .clone()
                .filter(|p| Path::new(p).is_dir())
                .ok_or_else(|| (409, "the task has no worktree".to_string()))?;
            let dirty = git_out(&wt, &["status", "--porcelain"]).map_err(|e| (409, e))?;
            if dirty.trim().is_empty() {
                return Err((409, "nothing to commit: the worktree is clean".into()));
            }
            let msg = message
                .map(str::to_string)
                .unwrap_or_else(|| format!("task #{}: {}", t.number, t.title));
            let sha = git_out(&wt, &["add", "-A"])
                .and_then(|_| git_out(&wt, &["commit", "-q", "-m", &msg]))
                .and_then(|_| git_out(&wt, &["rev-parse", "HEAD"]))
                .map_err(|e| (409, e))?;
            out["commit"] = json!(sha.trim());
            t = get(&reg, id)?;
            if moved_during_review(&before, &t) {
                out["task"] = t.to_json(&ctx.config.station_id);
                return Ok(out);
            }
            before = t.clone();
            t.status = COMPLETED.into();
            t.session_state = Some(REVIEWED.into());
        }
    }
    if t.from_session() {
        t.manual_status = Some(t.status.clone());
        if t.status == COMPLETED {
            t.session_state = None;
        }
    }
    if let Err(e) = task_transition::enter(ctx, &reg, &mut t, &before, Origin::Review) {
        crate::typed::add(told.as_slice());
        told.iter().for_each(|k| crate::pasted::done(k));
        return Err(e);
    }
    crate::typed::remove_all(&format!("review:{id}:"));
    told.iter().for_each(|k| crate::pasted::done(k));
    if action == "reject" && crate::quorum::allow_more(ctx, &reg, id) {
        t = get(&reg, id)?;
    }
    out["task"] = t.to_json(&ctx.config.station_id);
    Ok(out)
}

fn pr_followup(merge: bool, approve: bool, proofs: usize) -> Option<String> {
    let step = match (approve, merge) {
        (false, false) => return None,
        (true, false) => "approve the pull request of this branch on the forge (`gh pr review --approve`)",
        (false, true) => "merge the pull request of this branch (`gh pr merge`), following the repository's merge rules",
        (true, true) => "approve the pull request of this branch on the forge (`gh pr review --approve`), then merge it (`gh pr merge`), following the repository's merge rules",
    };
    let proof = if proofs > 0 {
        " The task has visual proof: call list_proofs and put its markdown under a Visual proof heading in the pull request description (add it to an existing description)."
    } else {
        ""
    };
    Some(format!(
        "The review is approved. Push any remaining commits, open the pull request if it does not exist yet, and {step}.{proof} Report if it fails."
    ))
}

const REVIEWED: &str = "reviewed";
const REVIEW_MERGE_WINDOW_MS: i64 = 6 * 3_600_000;

fn merge_candidate(t: &Task, now: i64) -> bool {
    !t.from_session()
        && match t.status.as_str() {
            status::IN_TESTING => true,
            COMPLETED => {
                t.session_state.as_deref() == Some(REVIEWED)
                    && now - t.updated_ms < REVIEW_MERGE_WINDOW_MS
                    && t.worktree_path
                        .as_deref()
                        .is_some_and(|p| Path::new(p).is_dir())
            }
            _ => false,
        }
}

pub fn tick(ctx: &Ctx, lines: &[Line]) {
    let Ok(reg) = db(ctx) else {
        return;
    };
    let Ok(tasks) = all(&reg) else {
        return;
    };
    crate::task_agents::deliver_waiting(ctx, &reg, &tasks);
    for mut t in tasks
        .into_iter()
        .filter(|t| t.status == status::IN_PROGRESS && !t.from_session())
    {
        let before = t.clone();
        let term = t.term_id.as_deref().and_then(term::get);
        let mut changed = false;
        if t.line_id.is_none() {
            t.line_id = term.as_ref().and_then(|x| x.info().line_id);
            changed = t.line_id.is_some();
        }
        let line = t
            .line_id
            .as_deref()
            .and_then(|id| lines.iter().find(|l| l.id == id));
        if line.is_some_and(|l| l.busy) {
            seen_busy(|s| s.insert(t.id.clone()));
        }
        let after = t.started_ms.unwrap_or(0);
        let said = line
            .and_then(|l| l.hook.as_ref())
            .is_some_and(|h| matches!(h.event.as_str(), "Stop" | "StopFailure") && h.at_ms > after);
        let was_busy = seen_busy(|s| s.contains(&t.id));
        let turn = said
            || line.is_some_and(|l| {
                let silent = |x: &std::sync::Arc<term::Term>| {
                    x.turn_ended(after, crate::util::now_ms()) && !crate::install::hooked(l.agent)
                };
                l.busy_known
                    && !l.busy
                    && (was_busy || l.hook.is_none() && term.as_ref().is_some_and(silent))
                    // A terminal goes quiet for a question too.
                    && !(l.hook.is_none()
                        && term
                            .as_ref()
                            .is_some_and(|x| crate::deliver::asks_something(x)))
            });
        let ended = match &term {
            None => Some(Some("the term is gone (daemon restarted)".to_string())),
            Some(x) if x.exited() => Some(
                x.info()
                    .exit_code
                    .filter(|c| *c != 0)
                    .map(|c| format!("agent exited with code {c}")),
            ),
            _ => None,
        };
        let one_shot = crate::task_agents::is_organizer(&t) || crate::quorum::is_reviewer(&t);
        let done = if one_shot {
            COMPLETED
        } else {
            status::IN_TESTING
        };
        if let Some(err) = ended {
            t.status = done.into();
            t.error = err;
            changed = true;
        } else if turn {
            t.status = done.into();
            changed = true;
        }
        if changed {
            if !get(&reg, &t.id).is_ok_and(|f| f.status == status::IN_PROGRESS) {
                continue;
            }
            let saved = task_transition::enter(ctx, &reg, &mut t, &before, Origin::Reconcile);
            if let Err((_, e)) = saved {
                crate::dlog::line("warn", &format!("task {} not saved: {e}", t.id));
                continue;
            }
            if turn || t.status != status::IN_PROGRESS {
                seen_busy(|s| s.remove(&t.id));
            }
            if turn && one_shot && (said || was_busy) {
                if let Some(x) = term.as_ref().filter(|x| !x.exited()) {
                    let _ = x.kill();
                }
            }
        }
    }
    if let Ok(tasks) = all(&reg) {
        let now = crate::util::now_ms();
        for mut t in tasks.into_iter().filter(|t| merge_candidate(t, now)) {
            let busy = t
                .line_id
                .as_deref()
                .is_some_and(|id| lines.iter().any(|l| l.id == id && l.busy));
            if !busy
                && crate::worktrees::branch_landed(
                    &t.project,
                    t.branch.as_deref(),
                    ctx.config.worktree_fetch,
                )
            {
                let before = t.clone();
                t.status = MERGED.into();
                t.session_state = Some(MERGED.into());
                let _ = task_transition::enter(ctx, &reg, &mut t, &before, Origin::Landed);
            }
        }
    }
    if let Ok(_g) = START.try_lock() {
        crate::session_tasks::sync(ctx, &reg, lines);
    }
    track_cost(ctx, &reg, lines);
    if crate::task_agents::auto_organize_on(ctx, &reg) {
        crate::task_agents::auto_organize(ctx, &reg);
    }
    loop {
        let Ok(tasks) = all(&reg) else {
            return;
        };
        let running = tasks
            .iter()
            .filter(|t| {
                t.is_running()
                    && !crate::task_agents::is_organizer(t)
                    && t.quorum.is_none()
                    && !crate::delegation::waits_on_delegates(&tasks, t)
            })
            .count();
        if running >= crate::task_agents::auto_concurrency(&reg, ctx.config.auto_concurrency) {
            return;
        }
        let Some(next) = tasks
            .iter()
            .filter(|t| {
                t.status == status::AUTO && !t.from_session() && blockers(t, &tasks).is_empty()
            })
            .min_by(|a, b| {
                (a.rank, a.created_ms)
                    .partial_cmp(&(b.rank, b.created_ms))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        else {
            return;
        };
        if let Err((_, e)) = launch(ctx, &next.id, None, false, &[], None, true) {
            let _g = start_lock();
            let Ok(mut n) = get(&reg, &next.id) else {
                return;
            };
            if n.status != status::AUTO {
                continue;
            }
            let before = n.clone();
            n.status = PENDING.into();
            n.error = Some(e);
            logged(
                "task not saved after a failed start",
                save_changes(ctx, &reg, &before, &mut n, true),
            );
            // Counting the failure as a vote can stop other reviewers, which takes this lock.
            drop(_g);
            crate::quorum::start_failed(ctx, &reg, &n);
        }
    }
}

pub fn projects(ctx: &Ctx, lines: &[Line]) -> Res<Vec<Value>> {
    let mut g = Git::default();
    let mut paths: Vec<String> = lines
        .iter()
        .filter(|l| !l.cwd_missing)
        .map(|l| l.worktree_path.clone())
        .collect();
    for root in &ctx.config.roots {
        paths.push(root.to_string_lossy().into_owned());
        if let Ok(rd) = std::fs::read_dir(root) {
            paths.extend(
                rd.flatten()
                    .filter(|e| e.path().join(".git").exists())
                    .map(|e| e.path().to_string_lossy().into_owned()),
            );
        }
    }
    paths.extend(
        ctx.config
            .repos
            .values()
            .map(|p| p.to_string_lossy().into_owned()),
    );
    let reg = db(ctx)?;
    paths.extend(all(&reg)?.into_iter().map(|t| t.project));
    let (present, gone): (Vec<String>, Vec<String>) = added_projects(&reg)?
        .into_iter()
        .partition(|p| Path::new(p).is_dir());
    paths.extend(present);
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    let mut seen = HashSet::new();
    for p in paths {
        if !seen.insert(p.clone()) {
            continue;
        }
        if let Some((root, repo)) = main_root(&mut g, &p) {
            out.entry(root).or_insert(repo);
        }
    }
    let missing: Vec<String> = gone.into_iter().filter(|p| !out.contains_key(p)).collect();
    let mut v: Vec<Value> = out
        .into_iter()
        .map(|(path, repo)| project_json(&path, &repo, false))
        .collect();
    v.extend(missing.iter().map(|p| project_json(p, "", true)));
    v.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(v)
}

fn added_projects(reg: &Registry) -> Res<Vec<String>> {
    let mut st = sql(reg.conn.prepare("SELECT path FROM projects ORDER BY path"))?;
    let rows = sql(st.query_map([], |r| r.get(0)))?;
    sql(rows.collect())
}

fn project_json(path: &str, repo: &str, missing: bool) -> Value {
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string());
    let mut v = json!({"path": path, "name": name, "repo": repo, "missing": missing});
    if !missing {
        v["defaultBranch"] = json!(crate::worktrees::default_branch_cached(path));
    }
    v
}

pub fn add_project(ctx: &Ctx, b: &Value) -> Res<(bool, Value)> {
    let path = b["path"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("path required"))?;
    let path = crate::expand(path).to_string_lossy().into_owned();
    if !Path::new(&path).is_absolute() {
        return Err(bad("path must be absolute"));
    }
    if !Path::new(&path).is_dir() {
        return Err(bad(format!("{path} is not a directory")));
    }
    let (root, repo) = main_root(&mut Git::default(), &path)
        .ok_or_else(|| bad(format!("{path} is not in a git repository")))?;
    let reg = db(ctx)?;
    let n = sql(reg.conn.execute(
        "INSERT OR IGNORE INTO projects (path, added_ms) VALUES (?1, ?2)",
        params![root, crate::util::now_ms()],
    ))?;
    Ok((n > 0, project_json(&root, &repo, false)))
}

#[cfg(test)]
mod tests {

    #[test]
    fn published_sends_the_task_as_task_updated() {
        let (rx, _) = crate::board::subscribe(None);
        let t = Task {
            id: "published-probe".into(),
            ..Default::default()
        };
        published(&t, "st");
        let frame = std::iter::from_fn(|| rx.try_recv().ok())
            .find(|f| f.contains("published-probe"))
            .unwrap();
        assert!(frame.contains("event: task.updated\n"));
        let data = frame.split("data: ").nth(1).unwrap();
        let env: Value = serde_json::from_str(data.trim()).unwrap();
        assert!(env.to_string().contains(&t.to_json("st").to_string()));
    }

    #[test]
    fn a_task_that_moved_on_since_the_restart_is_not_started_again() {
        let dir = std::env::temp_dir().join(format!(
            "sb-unstarted-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = Ctx {
            claude_dir: dir.join("claude"),
            codex_dir: dir.join("codex"),
            gemini_dir: dir.join("gemini"),
            vibe_dir: dir.join("vibe"),
            snapshot: dir.join("snapshot.json"),
            config: crate::load_config(&dir),
            state_dir: dir.clone(),
            now_ms: 1_000_000,
            probe: &crate::procs::System,
            tmux: None,
        };
        let reg = db(&ctx).unwrap();
        let mut t = Task {
            id: "K".into(),
            title: "Job".into(),
            project: dir.to_string_lossy().into_owned(),
            status: status::IN_TESTING.into(),
            agent: "claude".into(),
            term_id: Some("T1".into()),
            ..Default::default()
        };
        insert(&reg, &mut t, "st").unwrap();
        let u = Unstarted {
            task_id: "K".into(),
            term_id: "T1".into(),
            line_id: None,
            session: "s".into(),
            size: (80, 24),
        };
        let (code, e) = restart_unstarted(&ctx, &u).unwrap_err();
        assert_eq!(code, 409);
        assert!(e.contains("moved on"), "{e}");
        t.status = status::IN_PROGRESS.into();
        t.term_id = Some("T2".into());
        store(&reg, &mut t, &ctx.config.station_id).unwrap();
        assert_eq!(
            restart_unstarted(&ctx, &u).unwrap_err().0,
            409,
            "another term took over"
        );
        assert_eq!(
            restart_unstarted(
                &ctx,
                &Unstarted {
                    task_id: "gone".into(),
                    ..u
                }
            )
            .unwrap_err()
            .0,
            404
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_status_changed_while_the_agent_is_told_is_kept() {
        let dir = std::env::temp_dir().join(format!(
            "sb-told-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let reg = Registry::open(&dir).unwrap();
        let mut t = Task {
            id: "K".into(),
            title: "Job".into(),
            project: dir.to_string_lossy().into_owned(),
            status: status::IN_TESTING.into(),
            agent: "claude".into(),
            ..Default::default()
        };
        insert(&reg, &mut t, "st").unwrap();
        let before = t.clone();
        let mut to = |s: &str| {
            t.status = s.into();
            store(&reg, &mut t, "st").unwrap();
            moved_while_told(&reg, &before).map(|t| t.status)
        };
        assert_eq!(to(status::IN_TESTING), None);
        assert_eq!(to(status::IN_PROGRESS), None, "the agent took the text");
        assert_eq!(to(PENDING).as_deref(), Some(PENDING));
        assert_eq!(to(COMPLETED).as_deref(), Some(COMPLETED));
        drop(reg);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_worktree_of_a_submodule_maps_to_the_submodule_checkout() {
        let base = std::env::temp_dir().join(format!(
            "sb-submod-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        let git = |dir: &Path, args: &[&str]| {
            crate::git::fixture::run(dir, args);
        };
        let (lib, meta) = (base.join("lib"), base.join("meta"));
        for d in [&lib, &meta] {
            std::fs::create_dir_all(d).unwrap();
            git(d, &["init", "-q"]);
            git(d, &["commit", "-q", "--allow-empty", "-m", "init"]);
        }
        git(
            &meta,
            &[
                "submodule",
                "add",
                "-q",
                lib.to_str().unwrap(),
                "40_code/lib",
            ],
        );
        let sub = meta.join("40_code/lib");
        let wt = base.join("wt");
        git(
            &sub,
            &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()],
        );
        let mut g = Git::default();
        let want = sub.canonicalize().unwrap().to_string_lossy().into_owned();
        assert_eq!(main_root(&mut g, wt.to_str().unwrap()).unwrap().0, want);
        assert_eq!(main_root(&mut g, sub.to_str().unwrap()).unwrap().0, want);
        let top = meta.canonicalize().unwrap().to_string_lossy().into_owned();
        assert_eq!(main_root(&mut g, meta.to_str().unwrap()).unwrap().0, top);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_worktree_of_a_bare_repository_in_a_dot_git_folder_is_its_own_root() {
        let base = std::env::temp_dir().join(format!("sb-dotbare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (src, top) = (base.join("src"), base.join("p"));
        for d in [&src, &top] {
            std::fs::create_dir_all(d).unwrap();
        }
        let git = |dir: &Path, args: &[&str]| {
            crate::git::fixture::run(dir, args);
        };
        git(&src, &["init", "-q", "-b", "main"]);
        git(&src, &["commit", "-q", "--allow-empty", "-m", "init"]);
        git(&top, &["clone", "-q", "--bare", "../src", ".git"]);
        git(&top, &["worktree", "add", "-q", "main", "main"]);
        let wt = top.join("main").canonicalize().unwrap();
        let wt = wt.to_str().unwrap();
        assert_eq!(main_root(&mut Git::default(), wt).unwrap().0, wt);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn module_worktree_reads_core_worktree_only_from_the_core_section() {
        let base = std::env::temp_dir().join(format!(
            "sb-modwt-{}-{}",
            std::process::id(),
            crate::util::now_ms()
        ));
        let common = base.join(".git/modules/x");
        std::fs::create_dir_all(&common).unwrap();
        std::fs::create_dir_all(base.join("src/x")).unwrap();
        std::fs::write(
            common.join("config"),
            "[remote \"o\"]\n\tworktree = ../nope\n",
        )
        .unwrap();
        assert_eq!(module_worktree(&common), None);
        std::fs::write(
            common.join("config"),
            "[core]\n\tbare = false\n\tworktree = ../../../src/x\n",
        )
        .unwrap();
        let want = base
            .join("src/x")
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(module_worktree(&common), Some(want));
        assert_eq!(module_worktree(&base.join("missing")), None);
        let _ = std::fs::remove_dir_all(&base);
    }
    use super::*;

    #[test]
    fn a_failed_save_is_reported_as_failed_and_a_good_one_as_done() {
        assert!(logged("save", Ok::<(), (u16, String)>(())));
        assert!(!logged(
            "save",
            Err::<(), _>((500, "disk full".to_string()))
        ));
    }

    #[test]
    fn cost_is_recomputed_only_when_the_session_moved() {
        assert!(cost_due(None, 5, false, 0));
        assert!(!cost_due(Some((5, 0)), 5, false, 10));
        assert!(!cost_due(Some((5, 0)), 5, true, 10 * COST_BUSY_MS));
        assert!(cost_due(Some((5, 0)), 6, false, 1));
        assert!(!cost_due(Some((5, 0)), 6, true, COST_BUSY_MS - 1));
        assert!(cost_due(Some((5, 0)), 6, true, COST_BUSY_MS));
    }

    #[test]
    fn task_cost_sums_its_sessions_and_takes_the_latest_model() {
        let c = json!({"sessions": {
            "claude:a": {"at": 1, "model": "claude-opus-5-5", "effort": "high", "cost": 1.25, "partial": false,
                         "input": 1, "cacheWrite": 2, "cacheRead": 3, "output": 4},
            "codex:b": {"at": 2, "model": "gpt-6", "effort": "low", "cost": null, "partial": true,
                        "input": 10, "cacheWrite": 0, "cacheRead": 30, "output": 40}
        }});
        let t = cost_total(&c).unwrap();
        assert_eq!(t["input"], 11);
        assert_eq!(t["cacheRead"], 33);
        assert_eq!(t["output"], 44);
        assert_eq!(t["cost"], 1.25);
        assert_eq!(t["partial"], true);
        assert_eq!(t["model"], "gpt-6");
        assert_eq!(t["effort"], "low");
        assert_eq!(t["sessions"], 2);
        assert_eq!(cost_total(&json!({"sessions": {}})), None);
        let task = Task {
            cost: Some(c),
            ..Task::default()
        };
        assert_eq!(task.to_json("s")["cost"]["sessions"], 2);
        assert!(Task::default().to_json("s").get("cost").is_none());
    }

    #[test]
    fn slugs() {
        assert_eq!(
            crate::layout::task_slug("Fix the Login page!"),
            "fix-the-login-page"
        );
        assert_eq!(crate::layout::task_slug("  ##  "), "task");
        assert_eq!(crate::layout::task_slug("Été 2026 — élan"), "t-2026-lan");
        assert!(crate::layout::task_slug(&"word ".repeat(30)).len() <= 40);
    }

    #[test]
    fn attachments_are_listed_after_the_description() {
        let f = [std::path::PathBuf::from("/h/a.png"), "/h/b.pdf".into()];
        assert_eq!(
            with_attachments("Fix it\n", &f),
            "Fix it\n\nAttachments:\n- /h/a.png\n- /h/b.pdf"
        );
        assert_eq!(with_attachments("  ", &f[..1]), "Attachments:\n- /h/a.png");
    }

    #[test]
    fn pr_followup_asks_only_for_the_checked_steps() {
        assert_eq!(pr_followup(false, false, 0), None);
        let approve = pr_followup(false, true, 0).unwrap();
        assert!(approve.contains("gh pr review --approve") && !approve.contains("gh pr merge"));
        let merge = pr_followup(true, false, 0).unwrap();
        assert!(merge.contains("gh pr merge") && !merge.contains("--approve"));
        let both = pr_followup(true, true, 0).unwrap();
        assert!(both.find("--approve").unwrap() < both.find("gh pr merge").unwrap());
        assert!(!both.contains("list_proofs"));
        let proof = pr_followup(true, false, 2).unwrap();
        assert!(proof.contains("list_proofs") && proof.contains("Visual proof"));
    }

    fn dep(id: &str, status: &str, deps: &[&str]) -> Task {
        Task {
            id: id.into(),
            status: status.into(),
            depends_on: deps.iter().map(|d| d.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn dependencies_reject_self_unknown_and_cycles() {
        let tasks = [
            dep("a", "pending", &[]),
            dep("b", "pending", &["a"]),
            dep("c", "pending", &["b"]),
        ];
        let ids = |v: &[&str]| v.iter().map(|d| d.to_string()).collect::<Vec<_>>();
        assert_eq!(
            check_deps("c", &ids(&["b", "a", "b"]), &tasks).unwrap(),
            ["b", "a"]
        );
        assert_eq!(check_deps("", &ids(&["c"]), &tasks).unwrap(), ["c"]);
        assert!(check_deps("a", &ids(&["a"]), &tasks)
            .unwrap_err()
            .1
            .contains("itself"));
        assert!(check_deps("a", &ids(&["zz"]), &tasks)
            .unwrap_err()
            .1
            .contains("not a task"));
        let e = check_deps("a", &ids(&["c"]), &tasks).unwrap_err();
        assert_eq!(e.0, 400);
        assert!(e.1.contains("cycle"));
        assert!(check_deps("b", &ids(&["c"]), &tasks).is_err());
    }

    #[test]
    fn removing_a_task_cleans_its_dependents_in_one_transaction() {
        let dir = std::env::temp_dir().join(format!("sb-task-rm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = Registry::open(&dir).unwrap();
        let mut ids = vec![];
        for (n, deps) in [(1, vec![]), (2, vec![]), (3, vec![0, 1]), (4, vec![0])] {
            let mut t = Task {
                id: format!("t{n}"),
                title: format!("t{n}"),
                project: "/p".into(),
                status: "pending".into(),
                depends_on: deps.iter().map(|i: &usize| format!("t{}", i + 1)).collect(),
                ..Default::default()
            };
            insert(&reg, &mut t, "st").unwrap();
            ids.push(t.id);
        }
        reg.conn
            .execute_batch(
                "CREATE TEMP TRIGGER no_delete BEFORE DELETE ON tasks BEGIN SELECT RAISE(ABORT, 'refused'); END;",
            )
            .unwrap();
        assert!(remove(&reg, "t1").is_err());
        assert_eq!(get(&reg, "t3").unwrap().depends_on, ["t1", "t2"]);
        assert!(get(&reg, "t1").is_ok());
        reg.conn.execute_batch("DROP TRIGGER no_delete;").unwrap();
        let changed = remove(&reg, "t1").unwrap();
        assert_eq!(
            changed.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["t3", "t4"]
        );
        assert_eq!(get(&reg, "t3").unwrap().depends_on, ["t2"]);
        assert!(get(&reg, "t4").unwrap().depends_on.is_empty());
        assert_eq!(get(&reg, "t1").unwrap_err().0, 404);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dependency_refs_take_ids_or_numbers() {
        assert_eq!(dep_ref(&json!("01ABC")), Some(DepRef::Id("01ABC".into())));
        assert_eq!(dep_ref(&json!(12)), Some(DepRef::Number(12)));
        assert_eq!(dep_ref(&json!("#7")), Some(DepRef::Number(7)));
        assert_eq!(dep_ref(&json!(" 8 ")), Some(DepRef::Number(8)));
        assert_eq!(dep_ref(&json!(true)), None);
    }

    #[test]
    fn a_task_is_blocked_until_every_present_dependency_completes() {
        let mut tasks = vec![
            dep("a", "in_testing", &[]),
            dep("b", "completed", &[]),
            dep("c", "auto", &["a", "b", "gone"]),
        ];
        let ids = |t: &[Task]| {
            blockers(&t[2], t)
                .iter()
                .map(|x| x.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&tasks), ["a"]);
        tasks[0].status = "completed".into();
        assert!(ids(&tasks).is_empty());
        tasks[0].status = "merged".into();
        tasks[1].status = "merged".into();
        assert!(ids(&tasks).is_empty());
    }

    #[test]
    fn a_cancelled_dependency_keeps_blocking() {
        let mut tasks = vec![dep("a", "completed", &[]), dep("c", "auto", &["a"])];
        assert!(blockers(&tasks[1], &tasks).is_empty());
        tasks[0].error = Some(CANCELLED.into());
        assert!(tasks[0].cancelled());
        assert_eq!(blockers(&tasks[1], &tasks).len(), 1);
        tasks[0].status = "merged".into();
        assert!(blockers(&tasks[1], &tasks).is_empty());
    }

    #[test]
    fn merged_and_completed_are_the_done_statuses() {
        for s in ["merged", "completed"] {
            assert!(is_done(s), "{s}");
        }
        for s in ["pending", "auto", "in_progress", "in_testing", ""] {
            assert!(!is_done(s), "{s}");
        }
    }

    #[test]
    fn review_and_closed_tasks_with_a_worktree_are_merge_candidates() {
        let wt = std::env::temp_dir();
        let now = 10 * REVIEW_MERGE_WINDOW_MS;
        let mut t = Task {
            status: "in_testing".into(),
            updated_ms: now,
            ..Default::default()
        };
        assert!(merge_candidate(&t, now));
        t.origin = Some(crate::session_tasks::ORIGIN.into());
        assert!(!merge_candidate(&t, now));
        t.origin = None;
        t.status = "completed".into();
        t.session_state = Some(REVIEWED.into());
        assert!(!merge_candidate(&t, now), "closed without a worktree");
        t.worktree_path = Some(wt.join("sb-no-such-worktree").display().to_string());
        assert!(!merge_candidate(&t, now), "closed with a removed worktree");
        t.worktree_path = Some(wt.display().to_string());
        assert!(merge_candidate(&t, now));
        assert!(
            !merge_candidate(&t, now + REVIEW_MERGE_WINDOW_MS),
            "checked only for a bounded time after the review"
        );
        for s in [None, Some("merged")] {
            t.session_state = s.map(str::to_string);
            assert!(!merge_candidate(&t, now), "closed by hand: {s:?}");
        }
        t.session_state = Some(REVIEWED.into());
        for s in ["pending", "auto", "in_progress", "merged"] {
            t.status = s.into();
            assert!(!merge_candidate(&t, now), "{s}");
        }
    }
}
