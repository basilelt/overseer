use overseer::http::Request;
use overseer::procs::{Probe, ProcInfo};
use overseer::registry::Registry;
use overseer::{organize, review, Config, Ctx};
use serde_json::json;
use std::path::Path;

struct Nobody;

impl Probe for Nobody {
    fn info(&self, _: u32) -> Option<ProcInfo> {
        None
    }
    fn list(&self) -> Vec<(u32, Vec<String>)> {
        vec![]
    }
    fn cwd(&self, _: u32) -> Option<String> {
        None
    }
}

fn ctx<'a>(base: &Path, probe: &'a Nobody) -> Ctx<'a> {
    Ctx {
        claude_dir: base.join("claude"),
        codex_dir: base.join("codex"),
        gemini_dir: base.join("gemini"),
        vibe_dir: base.join("vibe"),
        pi_dir: base.join("pi"),
        maki_dir: base.join("maki"),
        state_dir: base.join("state"),
        snapshot: base.join("snapshot.json"),
        now_ms: 0,
        probe,
        tmux: None,
        config: Config {
            station_id: "test".into(),
            owner: "t@example.com".into(),
            roots: vec![],
            idle_after_ms: 600_000,
            mcp_hints: vec![],
            accept_remote_commands: false,
            ssh: Default::default(),
            remote_command: "overseer".into(),
            repos: Default::default(),
            worktree_dir: base.join("store"),
            start_args: vec![],
            memory_policy: None,
            auto_concurrency: 0,
            auto_organize: false,
            worktree_fetch: false,
            worktree_stale_days: 0,
            session_tasks_days: 0,
            discover_roots: vec![],
        },
    }
}

fn dump(base: &Path, open: impl Fn(&Ctx)) -> serde_json::Value {
    let _ = std::fs::remove_dir_all(base);
    let probe = Nobody;
    let ctx = ctx(base, &probe);
    std::fs::create_dir_all(&ctx.state_dir).unwrap();
    open(&ctx);
    let reg = Registry::open(&ctx.state_dir).unwrap();
    let mut stmt = reg
        .conn
        .prepare("SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name")
        .unwrap();
    let rows: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    serde_json::Value::Object(rows.into_iter().map(|(n, s)| (n, json!(s))).collect())
}

fn paths() -> serde_json::Value {
    let base =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("schema-{}", std::process::id()));
    let registry = dump(&base.join("registry"), |c| {
        drop(Registry::open(&c.state_dir).unwrap());
    });
    let review = dump(&base.join("review"), |c| {
        drop(review::open(c).unwrap());
    });
    let organize = dump(&base.join("organize"), |c| {
        let r = Request {
            method: "GET".into(),
            path: "/v1/organize/proposals".into(),
            query: vec![],
            headers: vec![],
            body: vec![],
        };
        let (status, _) =
            organize::routes(c, &r, &["v1", "organize", "proposals"], &json!({})).unwrap();
        assert_eq!(status, 200);
    });
    let _ = std::fs::remove_dir_all(&base);
    json!({"registry": registry, "review": review, "organize": organize})
}

#[test]
fn every_open_path_creates_the_recorded_schema() {
    let got = paths();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/schema_paths.json");
    if std::env::var_os("OVERSEER_RECORD_SCHEMA").is_some() {
        std::fs::write(&path, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
    }
    let want: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(got, want);
}

fn released() -> Vec<String> {
    let all: std::collections::BTreeMap<String, String> =
        serde_json::from_str(include_str!("golden/schema_0_40_5.json")).unwrap();
    let (tables, rest): (Vec<_>, Vec<_>) = all
        .into_values()
        .partition(|s| s.starts_with("CREATE TABLE"));
    tables.into_iter().chain(rest).collect()
}

type Column = (String, String, bool, Option<String>);

fn columns(conn: &rusqlite::Connection) -> std::collections::BTreeMap<String, Vec<Column>> {
    let mut names = conn
        .prepare("SELECT name FROM sqlite_master WHERE sql IS NOT NULL")
        .unwrap();
    let names: Vec<String> = names
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let of = |name: String| {
        let mut st = conn
            .prepare("SELECT name, type, \"notnull\", dflt_value FROM pragma_table_info(?1)")
            .unwrap();
        let mut cols: Vec<Column> = st
            .query_map([&name], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap()
            .map(Result::unwrap)
            .collect();
        cols.sort();
        (name, cols)
    };
    names.into_iter().map(of).collect()
}

#[test]
fn a_database_of_the_last_release_is_upgraded_in_place_and_still_opens_there() {
    let base =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("schema-old-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (old, new) = (base.join("old"), base.join("new"));
    std::fs::create_dir_all(&old).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let rows = |id: &str| {
        format!(
            "INSERT INTO lines (id, agent, session_id, owner, station_id, repo, branch, worktree_path, cwd, state, last_activity_at, launch_args, first_seen_at, updated_at)
               VALUES ('L{id}', 'codex', 's{id}', 'o', 'st', 'r', 'b', '/w', '/w', 'idle', '2026-01-01T00:00:00Z', '[\"-m\",\"x\"]', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
             INSERT INTO tasks (id, number, title, description, project, status, agent, model, effort, line_id, created_ms, updated_ms)
               VALUES ('T{id}', {id}, 't', '', '/p', 'in_progress', 'codex', '', 'high', 'L{id}', 5, 5);"
        )
    };
    let file = old.join("overseer.db");
    let conn = rusqlite::Connection::open(&file).unwrap();
    for sql in released() {
        conn.execute_batch(&sql).unwrap();
    }
    conn.execute_batch(&rows("1")).unwrap();
    drop(conn);

    let reg = Registry::open(&old).unwrap();
    let fresh = Registry::open(&new).unwrap();
    assert_eq!(columns(&reg.conn), columns(&fresh.conn));
    let task = |line: &str| overseer::tasks::of_line(&reg, line).unwrap().unwrap().id;
    assert_eq!(task("L1"), "T1");
    assert_eq!(
        reg.home("codex", "s1"),
        Ok(None),
        "nothing is assumed about it"
    );
    assert_eq!(reg.sessions_of("L1").unwrap().2, ["-m", "x"]);

    // The last release adds what it misses and writes by column name.
    let conn = rusqlite::Connection::open(&file).unwrap();
    for sql in released() {
        let sql = sql
            .replacen("CREATE TABLE ", "CREATE TABLE IF NOT EXISTS ", 1)
            .replacen("CREATE INDEX ", "CREATE INDEX IF NOT EXISTS ", 1)
            .replacen(
                "CREATE UNIQUE INDEX ",
                "CREATE UNIQUE INDEX IF NOT EXISTS ",
                1,
            );
        conn.execute_batch(&sql).unwrap();
    }
    conn.execute_batch(&rows("2")).unwrap();
    assert_eq!(task("L2"), "T2");
    drop((conn, reg, fresh));
    std::fs::remove_dir_all(&base).unwrap();
}
