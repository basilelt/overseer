use crate::sys::OpenOptionsExt;
use crate::util::{format_rfc3339, ulid};
use crate::Line;
use rusqlite::{params, types::ValueRef, Connection, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub struct Registry {
    pub conn: Connection,
}

/// The task a session works for, empty for a session of the user's own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Home {
    pub task: String,
    pub args: Vec<String>,
}

#[derive(Default, Clone)]
pub struct Marks {
    pub id: Option<String>,
    pub ticket_override: Option<String>,
    pub title_override: Option<String>,
    pub pinned: bool,
    pub held_pid: i64,
    pub closed: bool,
    pub launch_args: Option<Vec<String>>,
    pub owner: Option<String>,
    pub origin: Option<String>,
    pub env_ref: Option<String>,
    pub workspace_id: Option<String>,
    pub hold_pending: bool,
    pub held_at: Option<String>,
    pub first_seen_ms: Option<i64>,
    pub notes: Vec<serde_json::Value>,
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct HookState {
    pub event: String,
    pub at_ms: i64,
    pub busy: bool,
    pub needs_input: bool,
    pub subagents: i64,
    pub tasks: i64,
    pub pid: Option<u32>,
    pub pane: Option<String>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS lines (
  id TEXT PRIMARY KEY,
  agent TEXT NOT NULL,
  session_id TEXT NOT NULL,
  owner TEXT NOT NULL,
  station_id TEXT NOT NULL,
  repo TEXT NOT NULL,
  branch TEXT NOT NULL,
  worktree_path TEXT NOT NULL,
  cwd TEXT NOT NULL,
  ticket_key TEXT,
  state TEXT NOT NULL,
  held_reason TEXT,
  last_activity_at TEXT NOT NULL,
  launch_args TEXT,
  first_seen_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  UNIQUE (agent, session_id)
);
CREATE TABLE IF NOT EXISTS worktrees (
  path TEXT PRIMARY KEY,
  repo TEXT NOT NULL,
  branch TEXT,
  ticket_key TEXT,
  volatile INTEGER NOT NULL,
  seen_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS hook_state (
  agent TEXT NOT NULL,
  session_id TEXT NOT NULL,
  event TEXT NOT NULL,
  at_ms INTEGER NOT NULL,
  busy INTEGER NOT NULL,
  needs_input INTEGER NOT NULL,
  subagents INTEGER NOT NULL,
  tasks INTEGER NOT NULL,
  pid INTEGER,
  pane TEXT,
  PRIMARY KEY (agent, session_id)
);
CREATE TABLE IF NOT EXISTS kept_sessions (
  agent TEXT NOT NULL,
  session_id TEXT NOT NULL,
  PRIMARY KEY (agent, session_id)
);
CREATE TABLE IF NOT EXISTS session_home (
  agent TEXT NOT NULL,
  session_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  launch_args TEXT NOT NULL,
  PRIMARY KEY (agent, session_id)
);
CREATE TABLE IF NOT EXISTS spool_offsets (
  file TEXT PRIMARY KEY,
  offset INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS tasks (
  id TEXT PRIMARY KEY,
  number INTEGER NOT NULL,
  title TEXT NOT NULL,
  description TEXT NOT NULL,
  project TEXT NOT NULL,
  status TEXT NOT NULL,
  agent TEXT NOT NULL,
  model TEXT NOT NULL,
  effort TEXT NOT NULL,
  ticket_key TEXT,
  line_id TEXT,
  term_id TEXT,
  branch TEXT,
  worktree_path TEXT,
  progress TEXT,
  error TEXT,
  started_ms INTEGER,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL,
  UNIQUE (project, number)
);
CREATE TABLE IF NOT EXISTS task_messages (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL,
  from_id TEXT,
  body TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  delivered INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS task_messages_task ON task_messages (task_id, created_ms);
CREATE TABLE IF NOT EXISTS task_numbers (
  project TEXT PRIMARY KEY,
  last INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS projects (
  path TEXT PRIMARY KEY,
  added_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS task_sources (
  id TEXT PRIMARY KEY,
  project TEXT NOT NULL,
  kind TEXT NOT NULL,
  target TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS workspaces (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  path TEXT NOT NULL UNIQUE,
  folder_id TEXT,
  pinned INTEGER NOT NULL DEFAULT 0,
  archived INTEGER NOT NULL DEFAULT 0,
  auto INTEGER NOT NULL DEFAULT 0,
  rank REAL NOT NULL,
  tabs TEXT NOT NULL DEFAULT '[]',
  notify_idle INTEGER NOT NULL DEFAULT 0,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS workspace_tombstones (
  path TEXT PRIMARY KEY,
  at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS folders (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  parent_id TEXT,
  rank REAL NOT NULL,
  collapsed INTEGER NOT NULL DEFAULT 0,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS kv (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS groups (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  rank REAL NOT NULL,
  members TEXT NOT NULL DEFAULT '[]',
  notify_idle INTEGER NOT NULL DEFAULT 0,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
";

const ADDED_COLUMNS: &[(&str, &str, &str)] = &[
    ("lines", "ticket_override", "TEXT"),
    ("lines", "pinned", "INTEGER NOT NULL DEFAULT 0"),
    ("lines", "held_by_user", "INTEGER NOT NULL DEFAULT 0"),
    ("lines", "closed_at", "TEXT"),
    ("lines", "owner_override", "TEXT"),
    ("lines", "origin", "TEXT"),
    ("lines", "env_ref", "TEXT"),
    ("lines", "session_now", "TEXT"),
    ("lines", "title_override", "TEXT"),
    ("lines", "workspace_id", "TEXT"),
    ("workspaces", "kind", "TEXT NOT NULL DEFAULT 'dir'"),
    ("workspaces", "cwd", "TEXT"),
    ("workspaces", "parent_id", "TEXT"),
    ("lines", "hold_pending", "INTEGER NOT NULL DEFAULT 0"),
    ("lines", "held_at", "TEXT"),
    ("lines", "notes", "TEXT"),
    ("tasks", "rank", "REAL"),
    ("tasks", "origin", "TEXT"),
    ("tasks", "manual_status", "TEXT"),
    ("tasks", "session_state", "TEXT"),
    ("tasks", "badge", "TEXT"),
    ("tasks", "profile", "TEXT"),
    ("tasks", "title_source", "TEXT"),
    ("tasks", "urgent", "INTEGER"),
    ("tasks", "important", "INTEGER"),
    ("tasks", "parent_id", "TEXT"),
    ("tasks", "depends_on", "TEXT"),
    ("tasks", "cost", "TEXT"),
    ("tasks", "inherit_branch", "INTEGER"),
    ("tasks", "quorum", "TEXT"),
    ("tasks", "votes", "TEXT"),
    ("tasks", "task_type", "TEXT"),
    ("tasks", "cap", "TEXT"),
    ("workspaces", "worktrees", "INTEGER"),
];

/// A column that holds JSON. A value that can't be read counts as none and is logged once, so that
/// it never hides the other rows.
pub(crate) fn json_col<T: serde::de::DeserializeOwned>(r: &Row, i: usize, of: &str) -> Option<T> {
    let v = r.get_ref(i).ok()?;
    if matches!(v, ValueRef::Null | ValueRef::Text(b"")) {
        return None;
    }
    let parsed = v
        .as_str()
        .map_err(|e| e.to_string())
        .and_then(|s| serde_json::from_str(s).map_err(|e| e.to_string()));
    parsed.unwrap_or_else(|e| {
        let column = r.as_ref().column_name(i).unwrap_or_default();
        if first_report(format!("{column} {of}")) {
            crate::dlog::line(
                "warn",
                &format!("unreadable {column} of {of}, read as empty: {e}"),
            );
        }
        None
    })
}

fn first_report(what: String) -> bool {
    static REPORTED: std::sync::Mutex<Option<HashSet<String>>> = std::sync::Mutex::new(None);
    let mut g = REPORTED.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashSet::new).insert(what)
}

pub const fn col(cols: &[&str], name: &str) -> usize {
    let mut i = 0;
    while i < cols.len() {
        let (a, b) = (cols[i].as_bytes(), name.as_bytes());
        if a.len() == b.len() {
            let mut j = 0;
            while j < a.len() && a[j] == b[j] {
                j += 1;
            }
            if j == a.len() {
                return i;
            }
        }
        i += 1;
    }
    panic!("unknown column")
}

macro_rules! columns {
    ($list:ident, $select:ident = $first:ident $(, $c:ident)* $(,)?) => {
        const $list: &[&str] = &[stringify!($first) $(, stringify!($c))*];
        const $select: &str = concat!(stringify!($first) $(, ", ", stringify!($c))*);
    };
}

macro_rules! col_at {
    ($list:ident, $name:literal) => {
        const { $crate::registry::col($list, $name) }
    };
}

macro_rules! insert_row {
    ($conn:expr, $verb:literal, $table:literal, $tail:literal; $first:ident = $fv:expr $(, $c:ident = $v:expr)* $(,)?) => {
        $conn.execute(
            concat!($verb, " ", $table, " (", stringify!($first) $(, ", ", stringify!($c))*,
                ") VALUES (:", stringify!($first) $(, ", :", stringify!($c))*, ")", $tail),
            &[(concat!(":", stringify!($first)), &$fv as &dyn rusqlite::ToSql)
                $(, (concat!(":", stringify!($c)), &$v as &dyn rusqlite::ToSql))*],
        )
    };
}

macro_rules! update_row {
    ($conn:expr, $table:literal, $key:ident = $kv:expr; $first:ident = $fv:expr $(, $c:ident = $v:expr)* $(,)?) => {
        $conn.execute(
            concat!("UPDATE ", $table, " SET ", stringify!($first), " = :", stringify!($first)
                $(, ", ", stringify!($c), " = :", stringify!($c))*,
                " WHERE ", stringify!($key), " = :", stringify!($key)),
            &[(concat!(":", stringify!($key)), &$kv as &dyn rusqlite::ToSql),
                (concat!(":", stringify!($first)), &$fv as &dyn rusqlite::ToSql)
                $(, (concat!(":", stringify!($c)), &$v as &dyn rusqlite::ToSql))*],
        )
    };
}

pub(crate) use {col_at, columns, insert_row, update_row};

pub fn sql<T>(r: rusqlite::Result<T>) -> Result<T, (u16, String)> {
    r.map_err(|e| (500, e.to_string()))
}

pub fn db(ctx: &crate::Ctx) -> Result<Registry, (u16, String)> {
    Registry::open(&ctx.state_dir).map_err(|e| (500, e))
}

pub fn db_with(ctx: &crate::Ctx, ddl: &str) -> Result<Registry, (u16, String)> {
    let reg = db(ctx)?;
    sql(reg.conn.execute_batch(ddl))?;
    Ok(reg)
}

impl Registry {
    pub fn open(state_dir: &Path) -> Result<Self, String> {
        let mut tries = 0;
        loop {
            match Self::open_once(state_dir) {
                Err(e) if e.contains("database is locked") && tries < 40 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(25 * tries.min(8)));
                }
                r => return r,
            }
        }
    }

    fn open_once(state_dir: &Path) -> Result<Self, String> {
        let path = state_dir.join(crate::paths::REGISTRY_DB);
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        let conn = Connection::open(&path).map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| e.to_string())?;
        conn.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        for table in ["lines", "tasks", "workspaces"] {
            let have: Vec<String> = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
                .map_err(|e| e.to_string())?;
            for (_, col, ty) in ADDED_COLUMNS.iter().filter(|c| c.0 == table) {
                if !have.iter().any(|h| h == col) {
                    match conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {ty}"))
                    {
                        Err(e) if !e.to_string().contains("duplicate column name") => {
                            return Err(e.to_string())
                        }
                        _ => {}
                    }
                }
            }
        }
        conn.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS tasks_session_line ON tasks (line_id) WHERE origin = 'session'",
        )
        .map_err(|e| e.to_string())?;
        static MIGRATED: std::sync::Mutex<Vec<std::path::PathBuf>> =
            std::sync::Mutex::new(Vec::new());
        let mut done = MIGRATED.lock().unwrap_or_else(|e| e.into_inner());
        if !done.contains(&path) {
            conn.execute(
                "UPDATE tasks SET status = 'merged' WHERE status = 'completed' AND session_state = 'merged'",
                [],
            )
            .map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM kv WHERE key = 'agentMessaging'", [])
                .map_err(|e| e.to_string())?;
            done.push(path.clone());
        }
        drop(done);
        Ok(Registry { conn })
    }

    pub fn marks(&self, agent: &str, session_id: &str) -> Result<Marks, String> {
        self.conn
            .query_row(
                "SELECT id, ticket_override, pinned, held_by_user, closed_at IS NOT NULL, launch_args,
                   owner_override, origin, env_ref, title_override, workspace_id, hold_pending, held_at, notes, first_seen_at
                 FROM lines WHERE agent = ?1 AND session_id = ?2",
                params![agent, session_id],
                |r| {
                    Ok(Marks {
                        id: r.get(0)?,
                        ticket_override: r.get(1)?,
                        pinned: r.get(2)?,
                        held_pid: r.get(3)?,
                        closed: r.get(4)?,
                        launch_args: json_col(r, 5, session_id),
                        owner: r.get(6)?,
                        origin: r.get(7)?,
                        env_ref: r.get(8)?,
                        title_override: r.get(9)?,
                        workspace_id: r.get(10)?,
                        hold_pending: r.get(11)?,
                        held_at: r.get(12)?,
                        first_seen_ms: crate::util::parse_rfc3339(&r.get::<_, String>(14)?),
                        notes: crate::notes::valid(json_col(r, 13, session_id)),
                    })
                },
            )
            .optional()
            .map(Option::unwrap_or_default)
            .map_err(|e| e.to_string())
    }

    pub fn keep_session(&self, agent: &str, session_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO kept_sessions (agent, session_id) VALUES (?1, ?2)",
                params![agent, session_id],
            )
            .map(drop)
            .map_err(|e| e.to_string())
    }

    pub fn keep_line(&self, id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO kept_sessions (agent, session_id)
                 SELECT agent, session_id FROM lines WHERE id = ?1",
                [id],
            )
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// Agent, sessions (the last one shown first, then the one the line began with) and launch
    /// arguments of a line.
    pub fn sessions_of(&self, line: &str) -> Option<(String, Vec<String>, Vec<String>)> {
        self.conn
            .query_row(
                "SELECT agent, session_now, session_id, launch_args FROM lines WHERE id = ?1",
                [line],
                |r| {
                    let first: String = r.get(2)?;
                    let mut sessions: Vec<String> =
                        r.get::<_, Option<String>>(1)?.into_iter().collect();
                    if !sessions.contains(&first) {
                        sessions.push(first);
                    }
                    let args = json_col(r, 3, line).unwrap_or_default();
                    Ok((r.get(0)?, sessions, args))
                },
            )
            .ok()
    }

    /// Whom a session belongs to, and the arguments it was last started with.
    pub fn home(&self, agent: &str, session: &str) -> Result<Option<Home>, String> {
        self.conn
            .prepare_cached(
                "SELECT task_id, launch_args FROM session_home WHERE agent = ?1 AND session_id = ?2",
            )
            .and_then(|mut q| {
                q.query_row([agent, session], |r| {
                    Ok(Home {
                        task: r.get(0)?,
                        args: json_col(r, 1, session).unwrap_or_default(),
                    })
                })
            })
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn set_home(&self, agent: &str, session: &str, h: &Home) -> Result<(), String> {
        let args = serde_json::to_string(&h.args).unwrap_or_default();
        self.conn
            .execute(
                "INSERT OR REPLACE INTO session_home (agent, session_id, task_id, launch_args)
                 VALUES (?1, ?2, ?3, ?4)",
                [agent, session, &h.task, &args],
            )
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// The line that began with a session, and when it was first seen.
    pub fn line_begun_with(
        &self,
        agent: &str,
        session: &str,
    ) -> Result<Option<(String, Option<i64>)>, String> {
        self.conn
            .query_row(
                "SELECT id, first_seen_at FROM lines WHERE agent = ?1 AND session_id = ?2",
                [agent, session],
                |r| {
                    let at: Option<String> = r.get(1)?;
                    Ok((r.get(0)?, at.and_then(|at| crate::util::parse_rfc3339(&at))))
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    /// Agent, first session and session shown now of a line.
    pub fn shown_by(&self, line: &str) -> Result<Option<(String, String, String)>, String> {
        self.conn
            .query_row(
                "SELECT agent, session_id, COALESCE(session_now, session_id) FROM lines WHERE id = ?1",
                [line],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn kept_sessions(&self) -> Result<HashSet<(String, String)>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT agent, session_id FROM kept_sessions UNION
                 SELECT agent, session_id FROM lines
                 WHERE IFNULL(pinned, 0) != 0 OR IFNULL(title_override, '') != ''
                   OR IFNULL(notes, '') NOT IN ('', '[]') OR ticket_override IS NOT NULL
                   OR env_ref IS NOT NULL OR IFNULL(workspace_id, '') != ''
                   OR (IFNULL(held_by_user, 0) != 0 AND closed_at IS NULL)
                   OR id IN (SELECT line_id FROM tasks WHERE line_id IS NOT NULL
                     AND (IFNULL(origin, '') != 'session' OR manual_status IS NOT NULL
                       OR urgent IS NOT NULL OR important IS NOT NULL
                       OR IFNULL(title_source, '') = 'user'
                       OR IFNULL(depends_on, '') NOT IN ('', '[]')))",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn session_tasks(&self) -> Result<Vec<(String, String, String)>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT t.id, l.agent, l.session_id FROM tasks t JOIN lines l ON l.id = t.line_id
                 WHERE t.origin = 'session'",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn divergent(&self, agent: &str) -> Result<HashMap<String, String>, String> {
        let mut st = self
            .conn
            .prepare(
                "SELECT session_id, session_now FROM lines
                 WHERE agent = ?1 AND session_now IS NOT NULL AND session_now != session_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map(params![agent], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    pub fn upsert_line(
        &self,
        l: &Line,
        alive_args: Option<&Vec<String>>,
        fallback_args: Option<&Vec<String>>,
        now_ms: i64,
    ) -> Result<(String, Vec<String>), String> {
        let now = format_rfc3339(now_ms);
        let enc = |a: Option<&Vec<String>>| a.map(|a| serde_json::to_string(a).unwrap_or_default());
        self.conn
            .query_row(
                "INSERT INTO lines (id, agent, session_id, owner, station_id, repo, branch, worktree_path, cwd,
                   ticket_key, state, held_reason, last_activity_at, launch_args, first_seen_at, updated_at,
                   session_now)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, COALESCE(?14, ?16), ?15, ?15, ?17)
                 ON CONFLICT (agent, session_id) DO UPDATE SET
                   owner = excluded.owner, station_id = excluded.station_id, repo = excluded.repo,
                   branch = excluded.branch, worktree_path = excluded.worktree_path, cwd = excluded.cwd,
                   ticket_key = excluded.ticket_key, state = excluded.state, held_reason = excluded.held_reason,
                   last_activity_at = excluded.last_activity_at,
                   launch_args = COALESCE(?14, lines.launch_args, ?16),
                   session_now = COALESCE(?17, lines.session_now),
                   updated_at = excluded.updated_at
                 RETURNING id, launch_args",
                params![
                    format!("{}-{}", l.station_id, ulid(now_ms)),
                    l.agent,
                    l.registry_key(),
                    l.owner,
                    l.station_id,
                    l.repo,
                    l.branch,
                    l.worktree_path,
                    l.cwd,
                    l.ticket,
                    l.state,
                    l.held_reason,
                    format_rfc3339(l.last_activity_ms),
                    enc(alive_args),
                    now,
                    enc(fallback_args),
                    alive_args.map(|_| l.session_id.as_str()),
                ],
                |r| Ok((r.get(0)?, json_col(r, 1, &l.session_id).unwrap_or_default())),
            )
            .map_err(|e| e.to_string())
    }

    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT value FROM kv WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn put(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO kv (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn claim_hold_pending(&self, id: &str) -> Result<bool, String> {
        self.conn
            .execute(
                "UPDATE lines SET hold_pending = 0 WHERE id = ?1 AND hold_pending = 1",
                params![id],
            )
            .map(|n| n == 1)
            .map_err(|e| e.to_string())
    }

    pub fn clear_stopped(&self, id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE lines SET held_by_user = 0, closed_at = NULL WHERE id = ?1",
                params![id],
            )
            .map_err(|e| e.to_string())
            .and_then(|n| match n {
                0 => Err(format!("no line {id}")),
                _ => Ok(()),
            })
    }

    pub fn set_mark(&self, id: &str, col: &str, value: Option<&str>) -> Result<(), String> {
        let sql = match col {
            "ticket_override" => "UPDATE lines SET ticket_override = ?2 WHERE id = ?1",
            "pinned" => "UPDATE lines SET pinned = COALESCE(?2, 0) WHERE id = ?1",
            "held_by_user" => "UPDATE lines SET held_by_user = COALESCE(?2, 0) WHERE id = ?1",
            "closed_at" => "UPDATE lines SET closed_at = ?2 WHERE id = ?1",
            "hold_pending" => "UPDATE lines SET hold_pending = COALESCE(?2, 0) WHERE id = ?1",
            "held_at" => "UPDATE lines SET held_at = ?2 WHERE id = ?1",
            "env_ref" => "UPDATE lines SET env_ref = ?2 WHERE id = ?1",
            "title_override" => "UPDATE lines SET title_override = ?2 WHERE id = ?1",
            "workspace_id" => "UPDATE lines SET workspace_id = ?2 WHERE id = ?1",
            "state" => "UPDATE lines SET state = ?2 WHERE id = ?1",
            _ => return Err(format!("unknown mark {col}")),
        };
        self.conn
            .execute(sql, params![id, value])
            .map_err(|e| e.to_string())
            .and_then(|n| match n {
                0 => Err(format!("no line {id}")),
                _ => Ok(()),
            })
    }

    pub fn reserve(&self, l: &Line, origin: &str, now_ms: i64) -> Result<(), String> {
        let now = format_rfc3339(now_ms);
        self.conn
            .execute(
                "INSERT INTO lines (id, agent, session_id, owner, station_id, repo, branch, worktree_path, cwd,
                   ticket_key, state, last_activity_at, first_seen_at, updated_at, owner_override, origin, ticket_override)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?9, 'active', ?10, ?10, ?10, ?4, ?11, ?9)",
                params![
                    l.id,
                    l.agent,
                    l.registry_key(),
                    l.owner,
                    l.station_id,
                    l.repo,
                    l.branch,
                    l.worktree_path,
                    l.ticket,
                    now,
                    origin
                ],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn upsert_worktree(
        &self,
        path: &str,
        repo: &str,
        branch: Option<&str>,
        ticket: Option<&str>,
        volatile: bool,
        now_ms: i64,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO worktrees (path, repo, branch, ticket_key, volatile, seen_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (path) DO UPDATE SET repo = excluded.repo, branch = excluded.branch,
                   ticket_key = excluded.ticket_key, volatile = excluded.volatile, seen_at = excluded.seen_at",
                params![path, repo, branch, ticket, volatile, format_rfc3339(now_ms)],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn hook_state(&self, agent: &str, session_id: &str) -> Result<Option<HookState>, String> {
        self.conn
            .query_row(
                "SELECT event, at_ms, busy, needs_input, subagents, tasks, pid, pane FROM hook_state
                 WHERE agent = ?1 AND session_id = ?2",
                params![agent, session_id],
                |r| {
                    Ok(HookState {
                        event: r.get(0)?,
                        at_ms: r.get(1)?,
                        busy: r.get(2)?,
                        needs_input: r.get(3)?,
                        subagents: r.get(4)?,
                        tasks: r.get(5)?,
                        pid: r.get(6)?,
                        pane: r.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn hook_sessions(&self, agent: &str) -> Result<Vec<(String, HookState)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT session_id FROM hook_state WHERE agent = ?1")
            .map_err(|e| e.to_string())?;
        let ids: Vec<String> = stmt
            .query_map([agent], |r| r.get(0))
            .and_then(|rows| rows.collect())
            .map_err(|e| e.to_string())?;
        ids.into_iter()
            .filter_map(|id| match self.hook_state(agent, &id) {
                Ok(Some(h)) => Some(Ok((id, h))),
                Ok(None) => None,
                Err(e) => Some(Err(e)),
            })
            .collect()
    }

    pub fn put_hook_state(
        &self,
        agent: &str,
        session_id: &str,
        h: &HookState,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO hook_state (agent, session_id, event, at_ms, busy, needs_input, subagents, tasks, pid, pane)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![agent, session_id, h.event, h.at_ms, h.busy, h.needs_input, h.subagents, h.tasks, h.pid, h.pane],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn spool_offsets(&self) -> Result<std::collections::HashMap<String, u64>, String> {
        self.conn
            .prepare("SELECT file, offset FROM spool_offsets")
            .and_then(|mut s| {
                s.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?
                    .collect()
            })
            .map_err(|e| e.to_string())
    }

    pub fn set_spool_offset(&self, file: &str, offset: Option<u64>) -> Result<(), String> {
        match offset {
            Some(o) => self.conn.execute(
                "INSERT OR REPLACE INTO spool_offsets (file, offset) VALUES (?1, ?2)",
                params![file, o as i64],
            ),
            None => self
                .conn
                .execute("DELETE FROM spool_offsets WHERE file = ?1", [file]),
        }
        .map(|_| ())
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_stopped_unholds_and_reopens_only_that_line() {
        let dir = std::env::temp_dir().join(format!("sb-reg-stopped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = Registry::open(&dir).unwrap();
        for id in ["a", "b"] {
            reg.conn
                .execute(
                    "INSERT INTO lines (id, agent, session_id, owner, station_id, repo, branch, worktree_path, cwd,
                       state, last_activity_at, first_seen_at, updated_at, held_by_user, closed_at)
                     VALUES (?1, 'claude', ?1, 'o', 's', 'r', 'b', '/w', '/w', 'idle', 't', 't', 't', 7, 't')",
                    params![id],
                )
                .unwrap();
        }
        reg.clear_stopped("a").unwrap();
        assert_eq!(reg.clear_stopped("gone"), Err("no line gone".to_string()));
        let marks = |id: &str| -> (i64, Option<String>) {
            reg.conn
                .query_row(
                    "SELECT held_by_user, closed_at FROM lines WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap()
        };
        assert_eq!(marks("a"), (0, None));
        assert_eq!(marks("b"), (7, Some("t".to_string())));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tasks_closed_on_a_merged_branch_upgrade_to_merged() {
        let dir = std::env::temp_dir().join(format!("sb-reg-merged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = Connection::open(dir.join("overseer.db")).unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.execute_batch("ALTER TABLE tasks ADD COLUMN session_state TEXT")
            .unwrap();
        for (id, n, status, state) in [
            ("a", 1, "completed", Some("merged")),
            ("b", 2, "completed", None),
            ("c", 3, "in_testing", Some("merged")),
        ] {
            old.execute(
                "INSERT INTO tasks (id, number, title, description, project, status, agent, model, effort, created_ms, updated_ms, session_state)
                 VALUES (?1, ?2, 't', '', '/p', ?3, 'claude', '', 'high', 0, 0, ?4)",
                params![id, n, status, state],
            )
            .unwrap();
        }
        drop(old);
        let reg = Registry::open(&dir).unwrap();
        let status = |id: &str| -> String {
            reg.conn
                .query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(status("a"), "merged");
        assert_eq!(status("b"), "completed");
        assert_eq!(status("c"), "in_testing");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn phase1_database_upgrades_in_place() {
        let dir = std::env::temp_dir().join(format!("sb-reg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = Connection::open(dir.join("overseer.db")).unwrap();
        old.execute_batch(
            "CREATE TABLE lines (id TEXT PRIMARY KEY, agent TEXT NOT NULL, session_id TEXT NOT NULL,
               owner TEXT NOT NULL, station_id TEXT NOT NULL, repo TEXT NOT NULL, branch TEXT NOT NULL,
               worktree_path TEXT NOT NULL, cwd TEXT NOT NULL, ticket_key TEXT, state TEXT NOT NULL,
               held_reason TEXT, last_activity_at TEXT NOT NULL, launch_args TEXT,
               first_seen_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE (agent, session_id));
             INSERT INTO lines VALUES ('st-1', 'claude', 's1', 'o', 'st', 'r', 'b', '/w', '/w', NULL,
               'idle', NULL, 't', '[\"--model\",\"opus\"]', 't', 't');",
        )
        .unwrap();
        drop(old);
        let reg = Registry::open(&dir).unwrap();
        let m = reg.marks("claude", "s1").unwrap();
        assert_eq!(m.id.as_deref(), Some("st-1"));
        assert_eq!(m.launch_args.unwrap(), ["--model", "opus"]);
        assert!(!m.pinned && m.held_pid == 0 && !m.closed);
        reg.set_mark("st-1", "pinned", Some("1")).unwrap();
        drop(reg);
        assert!(
            Registry::open(&dir)
                .unwrap()
                .marks("claude", "s1")
                .unwrap()
                .pinned
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_knows_the_session_it_shows_now_before_its_first_one() {
        let dir = std::env::temp_dir().join(format!("sb-reg-now-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = Registry::open(&dir).unwrap();
        let mut line = Line {
            agent: "claude",
            key: "first".into(),
            session_id: "first".into(),
            state: "idle",
            ..Default::default()
        };
        let args = vec!["--model".to_string(), "opus".to_string()];
        let (id, _) = reg.upsert_line(&line, Some(&args), None, 1000).unwrap();
        let of = |s: &[&str]| {
            let s = s.iter().map(|s| s.to_string()).collect();
            Some(("claude".to_string(), s, args.clone()))
        };
        assert_eq!(reg.sessions_of(&id), of(&["first"]));
        line.session_id = "after-clear".into();
        reg.upsert_line(&line, Some(&args), None, 2000).unwrap();
        assert_eq!(reg.sessions_of(&id), of(&["after-clear", "first"]));
        assert_eq!(reg.sessions_of("none"), None);
        drop(reg);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_works_for_the_task_of_the_session_it_shows() {
        let dir = std::env::temp_dir().join(format!("sb-reg-task-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = Registry::open(&dir).unwrap();
        let show = |key: &str, now: &str, at: i64| {
            let line = Line {
                agent: "claude",
                key: key.into(),
                session_id: now.into(),
                state: "idle",
                ..Default::default()
            };
            reg.upsert_line(&line, Some(&vec![]), None, at).unwrap().0
        };
        let task_of = |line: &str| {
            let t = crate::tasks::of_line(&reg, line).unwrap();
            t.map(|t| t.id)
        };
        let old = show("old", "old", 1_000);
        let first = show("first", "first", 100_000);
        let own = show("own", "own", 100_000);
        reg.conn
            .execute(
                "INSERT INTO tasks (id, number, title, description, project, status, agent, model, effort, created_ms, updated_ms, cap, line_id)
                   VALUES ('t1', 1, 'x', '', '/p', 'completed', 'claude', '', 'high', 5, 5, 'ask', ?1)",
                [&first],
            )
            .unwrap();
        let home = |task: &str| Home {
            task: task.into(),
            args: vec!["--model".into(), "opus".into()],
        };
        assert_eq!(task_of(&first).as_deref(), Some("t1"));
        assert_eq!((task_of(&own), task_of(&old)), (None, None));

        show("first", "cleared", 200_000);
        assert_eq!(
            task_of(&first).as_deref(),
            Some("t1"),
            "a session begun there"
        );
        reg.set_home("claude", "cleared", &home("t1")).unwrap();
        assert_eq!(reg.home("claude", "cleared"), Ok(Some(home("t1"))));
        show("own", "cleared", 300_000);
        assert_eq!(
            task_of(&own).as_deref(),
            Some("t1"),
            "opened in another line"
        );
        show("first", "first", 300_000);
        let alone = show("cleared", "cleared", 300_000);
        assert_eq!(
            task_of(&alone).as_deref(),
            Some("t1"),
            "on a line of its own"
        );
        show("own", "first", 300_000);
        assert_eq!(task_of(&own).as_deref(), Some("t1"));

        show("first", "old", 400_000);
        assert_eq!(task_of(&first), None, "it was there before the task");
        reg.set_home("claude", "own", &home("")).unwrap();
        show("first", "own", 400_000);
        assert_eq!(task_of(&first), None, "known as the user's own");
        assert_eq!(reg.home("claude", "none"), Ok(None));
        let limited = crate::tasks::limited_places(&reg).unwrap();
        assert!(limited.contains("claude/cleared") && limited.contains(&first));
        assert!(!limited.contains("claude/own"));
        reg.conn
            .execute_batch("ALTER TABLE session_home RENAME TO away")
            .unwrap();
        assert!(
            reg.home("claude", "none").is_err(),
            "unknown is not the user's own"
        );
        assert!(crate::tasks::of_line(&reg, &own).is_err());
        drop(reg);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pending_hold_and_held_at_persist_across_reopen_and_clear() {
        let dir = std::env::temp_dir().join(format!("sb-reg-pend-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = Registry::open(&dir).unwrap();
        let l = Line {
            agent: "claude",
            session_id: "s1".into(),
            key: "s1".into(),
            station_id: "st".into(),
            state: "idle",
            ..Default::default()
        };
        let (id, _) = reg.upsert_line(&l, None, None, 1_000).unwrap();
        assert!(!reg.marks("claude", "s1").unwrap().hold_pending);
        reg.set_mark(&id, "hold_pending", Some("1")).unwrap();
        reg.set_mark(&id, "held_at", Some("2026-01-02T03:04:05Z"))
            .unwrap();
        drop(reg);
        let reg = Registry::open(&dir).unwrap();
        let m = reg.marks("claude", "s1").unwrap();
        assert!(m.hold_pending);
        assert_eq!(m.held_at.as_deref(), Some("2026-01-02T03:04:05Z"));
        assert!(reg.claim_hold_pending(&id).unwrap(), "first claim wins");
        assert!(
            !reg.claim_hold_pending(&id).unwrap(),
            "a pending hold is taken once"
        );
        assert!(!reg.marks("claude", "s1").unwrap().hold_pending);
        reg.set_mark(&id, "held_at", None).unwrap();
        let m = reg.marks("claude", "s1").unwrap();
        assert!(!m.hold_pending && m.held_at.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unreadable_json_value_counts_as_none_and_is_reported_once() {
        let c = Connection::open_in_memory().unwrap();
        let read = |sql: &str, of: &str| {
            c.query_row(&format!("SELECT {sql} AS deps"), [], |r| {
                Ok(json_col::<Vec<String>>(r, 0, of))
            })
            .unwrap()
        };
        assert_eq!(read("'[\"a\"]'", "j1"), Some(vec!["a".to_string()]));
        for empty in ["NULL", "''", "'null'"] {
            assert_eq!(read(empty, "j1"), None, "{empty}");
        }
        assert!(first_report("deps j1".into()), "none of these is a fault");
        for bad in ["x'ff007b'", "CAST(x'ff' AS TEXT)", "'{'", "5", "1.5"] {
            assert_eq!(read(bad, "j2"), None, "{bad}");
        }
        assert!(!first_report("deps j2".into()));
    }

    #[test]
    fn tasks_gain_dependencies_on_an_existing_database() {
        let dir = std::env::temp_dir().join(format!("sb-reg-deps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = Connection::open(dir.join("overseer.db")).unwrap();
        old.execute_batch(
            "CREATE TABLE tasks (id TEXT PRIMARY KEY, number INTEGER NOT NULL, title TEXT NOT NULL,
               description TEXT NOT NULL, project TEXT NOT NULL, status TEXT NOT NULL, agent TEXT NOT NULL,
               model TEXT NOT NULL, effort TEXT NOT NULL, ticket_key TEXT, line_id TEXT, term_id TEXT,
               branch TEXT, worktree_path TEXT, progress TEXT, error TEXT, started_ms INTEGER,
               created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL, UNIQUE (project, number));
             INSERT INTO tasks (id, number, title, description, project, status, agent, model, effort, created_ms, updated_ms)
               VALUES ('t1', 1, 'old', '', '/p', 'auto', 'claude', '', 'high', 5, 5);",
        )
        .unwrap();
        drop(old);
        let reg = Registry::open(&dir).unwrap();
        let t = crate::tasks::get(&reg, "t1").unwrap();
        assert!(t.depends_on.is_empty() && t.inherit_branch.is_none());
        assert_eq!(t.to_json("st")["dependsOn"], serde_json::json!([]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn notes_survive_reopen_on_an_old_database() {
        let dir = std::env::temp_dir().join(format!("sb-reg-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = Connection::open(dir.join("overseer.db")).unwrap();
        old.execute_batch(
            "CREATE TABLE lines (id TEXT PRIMARY KEY, agent TEXT NOT NULL, session_id TEXT NOT NULL,
               owner TEXT NOT NULL, station_id TEXT NOT NULL, repo TEXT NOT NULL, branch TEXT NOT NULL,
               worktree_path TEXT NOT NULL, cwd TEXT NOT NULL, ticket_key TEXT, state TEXT NOT NULL,
               held_reason TEXT, last_activity_at TEXT NOT NULL, launch_args TEXT,
               first_seen_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE (agent, session_id));
             INSERT INTO lines VALUES ('st-1', 'claude', 's1', 'o', 'st', 'r', 'b', '/w', '/w', NULL,
               'idle', NULL, 't', NULL, 't', 't');",
        )
        .unwrap();
        drop(old);
        let mut reg = Registry::open(&dir).unwrap();
        assert!(reg.marks("claude", "s1").unwrap().notes.is_empty());
        let (n, _) = crate::notes::update(&mut reg, "st-1", |v| {
            crate::notes::add(v, "ask about CI", 0)
        })
        .unwrap();
        assert_eq!(
            crate::notes::update(&mut reg, "nope", |_| Ok(()))
                .unwrap_err()
                .0,
            404
        );
        drop(reg);
        let mut reg = Registry::open(&dir).unwrap();
        let notes = reg.marks("claude", "s1").unwrap().notes;
        assert_eq!(
            (notes.len(), notes[0]["text"].as_str()),
            (1, Some("ask about CI"))
        );
        let id = n["id"].as_str().unwrap();
        crate::notes::update(&mut reg, "st-1", |v| crate::notes::remove(v, id)).unwrap();
        let raw: Option<String> = reg
            .conn
            .query_row("SELECT notes FROM lines WHERE id = 'st-1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(raw, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn title_override_mark_survives_reopen_and_clears() {
        let dir = std::env::temp_dir().join(format!("sb-reg-title-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = Connection::open(dir.join("overseer.db")).unwrap();
        old.execute_batch(
            "CREATE TABLE lines (id TEXT PRIMARY KEY, agent TEXT NOT NULL, session_id TEXT NOT NULL,
               owner TEXT NOT NULL, station_id TEXT NOT NULL, repo TEXT NOT NULL, branch TEXT NOT NULL,
               worktree_path TEXT NOT NULL, cwd TEXT NOT NULL, ticket_key TEXT, state TEXT NOT NULL,
               held_reason TEXT, last_activity_at TEXT NOT NULL, launch_args TEXT,
               first_seen_at TEXT NOT NULL, updated_at TEXT NOT NULL, UNIQUE (agent, session_id));
             INSERT INTO lines VALUES ('st-1', 'claude', 's1', 'o', 'st', 'r', 'b', '/w', '/w', NULL,
               'idle', NULL, 't', NULL, 't', 't');",
        )
        .unwrap();
        drop(old);
        let reg = Registry::open(&dir).unwrap();
        assert_eq!(reg.marks("claude", "s1").unwrap().title_override, None);
        reg.set_mark("st-1", "title_override", Some("Payments refactor"))
            .unwrap();
        drop(reg);
        let reg = Registry::open(&dir).unwrap();
        assert_eq!(
            reg.marks("claude", "s1").unwrap().title_override.as_deref(),
            Some("Payments refactor")
        );
        reg.set_mark("st-1", "title_override", None).unwrap();
        assert_eq!(reg.marks("claude", "s1").unwrap().title_override, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_line_workspace_assignment_persists_until_cleared() {
        let dir = std::env::temp_dir().join(format!("sb-reg-wsid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let reg = Registry::open(&dir).unwrap();
        let l = Line {
            id: "st-9".into(),
            agent: "claude",
            session_id: "s9".into(),
            ..Default::default()
        };
        reg.reserve(&l, "dev", 0).unwrap();
        assert_eq!(reg.marks("claude", "s9").unwrap().workspace_id, None);
        let kept = |r: &Registry| r.kept_sessions().unwrap().len();
        assert_eq!(kept(&reg), 0);
        reg.set_mark("st-9", "workspace_id", Some("w1")).unwrap();
        assert_eq!(kept(&reg), 1);
        drop(reg);
        let reg = Registry::open(&dir).unwrap();
        assert_eq!(
            reg.marks("claude", "s9").unwrap().workspace_id.as_deref(),
            Some("w1")
        );
        reg.set_mark("st-9", "workspace_id", None).unwrap();
        assert_eq!(reg.marks("claude", "s9").unwrap().workspace_id, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_opens_create_the_workspace_tables_once() {
        let dir = std::env::temp_dir().join(format!("sb-reg-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let opens: Vec<_> = (0..8)
            .map(|_| {
                let d = dir.clone();
                std::thread::spawn(move || Registry::open(&d).map(|_| ()))
            })
            .collect();
        for o in opens {
            o.join().unwrap().unwrap();
        }
        let reg = Registry::open(&dir).unwrap();
        reg.conn
            .execute(
                "INSERT INTO groups (id, name, rank, created_ms, updated_ms) VALUES ('g', 'n', 1, 0, 0)",
                [],
            )
            .unwrap();
        let n: i64 = reg
            .conn
            .query_row(
                "SELECT COUNT(*) FROM groups g JOIN workspaces w ON w.id = g.id
                 UNION ALL SELECT COUNT(*) FROM folders
                 UNION ALL SELECT COUNT(*) FROM workspace_tombstones",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_old_workspaces_table_gains_kind_and_cwd_and_keeps_its_rows() {
        let dir = std::env::temp_dir().join(format!("sb-reg-subj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let c = Connection::open(dir.join("overseer.db")).unwrap();
        c.execute_batch(
            "CREATE TABLE workspaces (id TEXT PRIMARY KEY, name TEXT NOT NULL, path TEXT NOT NULL UNIQUE,
               folder_id TEXT, pinned INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0,
               auto INTEGER NOT NULL DEFAULT 0, rank REAL NOT NULL, tabs TEXT NOT NULL DEFAULT '[]',
               notify_idle INTEGER NOT NULL DEFAULT 0, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL);
             INSERT INTO workspaces (id, name, path, rank, created_ms, updated_ms) VALUES ('w1', 'old', '/a', 1, 0, 0);",
        )
        .unwrap();
        drop(c);
        let reg = Registry::open(&dir).unwrap();
        let row: (String, Option<String>, String) = reg
            .conn
            .query_row(
                "SELECT kind, cwd, path FROM workspaces WHERE id = 'w1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("dir".into(), None, "/a".into()));
        for id in ["s1", "s2"] {
            reg.conn
                .execute(
                    "INSERT INTO workspaces (id, name, path, rank, created_ms, updated_ms, kind, cwd)
                     VALUES (?1, 'n', ?2, 1, 0, 0, 'subject', '/same')",
                    params![id, format!("subject:{id}")],
                )
                .unwrap();
        }
        drop(reg);
        assert!(Registry::open(&dir).is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod column_tests {
    use super::*;

    columns!(COLUMNS, SELECT = id, name, rank);

    #[test]
    fn column_list_select_and_positions_come_from_one_list() {
        assert_eq!(SELECT, "id, name, rank");
        assert_eq!(col_at!(COLUMNS, "id"), 0);
        assert_eq!(col_at!(COLUMNS, "rank"), 2);
        assert_eq!(col(COLUMNS, "name"), 1);
    }

    #[test]
    fn insert_and_update_bind_each_column_by_name() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE t (id TEXT PRIMARY KEY, name TEXT, rank REAL)")
            .unwrap();
        let n =
            insert_row!(c, "INSERT INTO", "t", ""; rank = 2.5, id = "a", name = Some("x")).unwrap();
        assert_eq!(n, 1);
        let dup = insert_row!(c, "INSERT INTO", "t", " ON CONFLICT DO NOTHING"; id = "a", name = "y", rank = 1.0).unwrap();
        assert_eq!(dup, 0);
        update_row!(c, "t", id = "a"; name = None::<String>, rank = 9.0).unwrap();
        let got: (Option<String>, f64) = c
            .query_row(&format!("SELECT {SELECT} FROM t"), [], |r| {
                Ok((
                    r.get(col_at!(COLUMNS, "name"))?,
                    r.get(col_at!(COLUMNS, "rank"))?,
                ))
            })
            .unwrap();
        assert_eq!(got, (None, 9.0));
    }

    #[test]
    fn the_retired_agent_messaging_switch_is_purged_once_on_upgrade() {
        let dir = std::env::temp_dir().join(format!("sb-reg-msg-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = Connection::open(dir.join("overseer.db")).unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.execute(
            "INSERT INTO kv (key, value) VALUES ('agentMessaging', 'false'), ('agentTasks', 'false')",
            [],
        )
        .unwrap();
        drop(old);
        let r = Registry::open(&dir).unwrap();
        assert_eq!(r.get("agentMessaging").unwrap(), None);
        assert_eq!(r.get("agentTasks").unwrap().as_deref(), Some("false"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
