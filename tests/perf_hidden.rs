use overseer::procs::{Probe, ProcInfo};
use overseer::registry::Registry;
use overseer::{hide_passes, load_config, scan, Ctx};
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};

struct OneShell;

impl Probe for OneShell {
    fn info(&self, _: u32) -> Option<ProcInfo> {
        None
    }
    fn list(&self) -> Vec<(u32, Vec<String>)> {
        vec![(1, vec!["init".into()])]
    }
    fn cwd(&self, _: u32) -> Option<String> {
        None
    }
}

fn rollout(base: &Path, n: usize, parent: Option<usize>) -> PathBuf {
    let id = |n: usize| format!("01a00000-0000-7000-8000-{n:012}");
    let dir = base.join("codex/sessions/2026/10/28");
    std::fs::create_dir_all(&dir).unwrap();
    let mut meta = json!({"type": "session_meta", "timestamp": "2026-10-28T09:00:00Z", "payload":
        {"id": id(n), "cwd": base, "timestamp": "2026-10-28T09:00:00Z", "source": "cli"}});
    if let Some(p) = parent {
        meta["payload"]["source"] =
            json!({"subagent": {"thread_spawn": {"parent_thread_id": id(p)}}});
    }
    let path = dir.join(format!("rollout-2026-10-28T09-00-00-{}.jsonl", id(n)));
    std::fs::write(&path, format!("{meta}\n")).unwrap();
    path
}

#[test]
fn what_to_hide_is_worked_out_only_when_something_changed() {
    let base = std::env::temp_dir().join(format!("ov-perf-hidden-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let root = rollout(&base, 1, None);
    for n in 2..50 {
        rollout(&base, n, Some(1));
    }
    let look = || {
        let ctx = Ctx {
            claude_dir: base.join("claude"),
            codex_dir: base.join("codex"),
            gemini_dir: base.join("gemini"),
            vibe_dir: base.join("vibe"),
            state_dir: base.join("state"),
            snapshot: base.join("snapshot.json"),
            now_ms: overseer::util::now_ms(),
            probe: &OneShell,
            tmux: None,
            config: load_config(&base.join("state")),
        };
        let before = hide_passes();
        let lines = scan(&ctx).unwrap();
        (lines, hide_passes() - before)
    };
    let (lines, passes) = look();
    assert_eq!((lines.len(), passes), (1, 1));
    for i in 0..10 {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&root)
            .unwrap();
        writeln!(f, "{}", json!({"type": "event_msg", "payload": {"n": i}})).unwrap();
        assert_eq!(look().1, 0, "a session at work asks for no new answer");
    }
    rollout(&base, 50, Some(1));
    assert_eq!(look().1, 1, "a new sub-agent does");
    assert_eq!(look().1, 0);
    Registry::open(&base.join("state"))
        .unwrap()
        .set_mark(&lines[0].id, "title_override", Some("mine"))
        .unwrap();
    assert_eq!(look().1, 1, "and so does an edited row");
    assert_eq!(look().1, 0);
    let _ = std::fs::remove_dir_all(&base);
}
