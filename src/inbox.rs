use crate::actions::{self, log_action, Launch, Report};
use crate::procs::{identity, System};
use crate::sync::{complete, done, inbox, private_file, sync_dir};
use crate::wire::*;
use crate::{mkdir_private, scan, Ctx};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const NO_OWNER: &str = "unknown";
pub const DISABLED: &str = "disabled: acceptRemoteCommands is false on this station";

const MAX_AGE_MS: i64 = 5 * 60_000;

pub fn trusted_requesters(state_dir: &Path) -> Vec<String> {
    read(&state_dir.join("config.json"))["trustedRequesters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

fn check_requester(ctx: &Ctx, cmd: &Value) -> Result<(), String> {
    let by = cmd["requestedBy"].as_str().unwrap_or_default();
    let owner = ctx.config.owner.as_str();
    if !by.is_empty()
        && ((by == owner && owner != NO_OWNER)
            || trusted_requesters(&ctx.state_dir).iter().any(|t| t == by))
    {
        return Ok(());
    }
    Err(format!(
        "{by:?} may not run commands on station {}, whose owner is {owner:?}: in {}, set \"owner\": {by:?} if the station is yours, or add {by:?} to \"trustedRequesters\"",
        ctx.config.station_id,
        ctx.state_dir.join("config.json").display(),
    ))
}

fn check_age(ctx: &Ctx, cmd: &Value) -> Result<(), String> {
    let at = cmd["requestedAt"].as_str().unwrap_or_default();
    match crate::util::parse_rfc3339(at) {
        None => Err("the command has no valid requestedAt".into()),
        Some(ms) if ctx.now_ms - ms > MAX_AGE_MS => Err(format!(
            "the command is too old: requested at {at}, and it is {} on this station; send it again, or check the clocks of the station and the api",
            crate::util::format_rfc3339(ctx.now_ms)
        )),
        Some(_) => Ok(()),
    }
}

pub fn running(state_dir: &Path) -> PathBuf {
    state_dir
        .join(crate::paths::COMMANDS_DIR)
        .join(crate::paths::RUNNING_DIR)
}

#[derive(Debug)]
pub struct Outcome {
    pub id: String,
    pub status: &'static str,
    pub reason: Option<String>,
}

fn json_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

type Result3 = (&'static str, Option<String>);
/// The commands this process claimed: `None` while one runs, its result while that is not saved.
static CLAIMED: std::sync::Mutex<BTreeMap<PathBuf, Option<Result3>>> =
    std::sync::Mutex::new(BTreeMap::new());

fn claimed_here() -> std::sync::MutexGuard<'static, BTreeMap<PathBuf, Option<Result3>>> {
    CLAIMED.lock().unwrap_or_else(|e| e.into_inner())
}

fn save(ctx: &Ctx, claimed: &Path, id: &str, r: &Result3) -> Result<(), String> {
    complete(&ctx.state_dir, id, r.0, r.1.as_deref(), ctx.now_ms)?;
    let _ = std::fs::remove_file(claimed);
    Ok(())
}

fn id_of(claimed: &Path) -> Option<(u32, &str)> {
    let (pid, id) = claimed.file_stem()?.to_str()?.split_once('-')?;
    Some((pid.parse().ok()?, id))
}

/// Frees a command whose run ended without a result (a panic), so that it is reported.
struct Running<'a>(&'a Path);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut all = claimed_here();
        if all.get(self.0) == Some(&None) {
            all.remove(self.0);
        }
    }
}

fn save_again(ctx: &Ctx, run_dir: &Path) {
    claimed_here().retain(|claimed, r| match (r, id_of(claimed)) {
        (Some(r), Some((_, id))) if claimed.starts_with(run_dir) => {
            save(ctx, claimed, id, r).is_err()
        }
        _ => true,
    });
}

/// Whether a command waits, runs or has a result here. The folders are read in the order a command
/// goes through them, so one that moves meanwhile is still seen.
pub fn known(state_dir: &Path, id: &str) -> bool {
    let name = format!("{id}.json");
    let is_running = || {
        json_files(&running(state_dir))
            .iter()
            .any(|p| id_of(p).is_some_and(|(_, i)| i == id))
    };
    inbox(state_dir).join(&name).exists() || is_running() || done(state_dir).join(&name).exists()
}

fn finish(
    ctx: &Ctx,
    claimed: &Path,
    cmd: &Value,
    id: &str,
    status: &'static str,
    reason: Option<String>,
) -> Outcome {
    log_action(
        ctx,
        &json!({
            "action": "remote-command", "commandId": id, "kind": cmd["kind"],
            "lineId": cmd["lineId"], "requestedBy": cmd["requestedBy"],
            "status": status, "reason": reason,
        }),
    );
    let r = (status, reason);
    let mut mine = claimed_here();
    if let Err(e) = save(ctx, claimed, id, &r) {
        crate::complain!("overseer: command {id}: {e}");
        mine.insert(claimed.into(), Some(r.clone()));
    } else {
        mine.remove(claimed);
    }
    let (status, reason) = r;
    Outcome {
        id: id.into(),
        status,
        reason,
    }
}

/// Says which process of this pid claims commands: the pid can belong to another one later (a
/// restart in a container, a reboot).
fn owner_file(run_dir: &Path, pid: u32) -> PathBuf {
    run_dir.join(format!("{pid}.owner"))
}

fn owner(file: &Path) -> Option<i64> {
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

fn own(run_dir: &Path) {
    let me = std::process::id();
    let file = owner_file(run_dir, me);
    let id = identity(&System, me).unwrap_or(0);
    if owner(&file) != Some(id) {
        let _ = private_file(&file, id.to_string().as_bytes());
    }
}

/// Whether the process that claimed a command still runs it.
fn still_runs(ctx: &Ctx, claimed: &Path, pid: u32) -> bool {
    if claimed_here().contains_key(claimed) {
        return true;
    }
    if pid == std::process::id() {
        return false;
    }
    let Some(now) = identity(ctx.probe, pid) else {
        return false;
    };
    let file = claimed.with_file_name(format!("{pid}.owner"));
    owner(&file).is_none_or(|at| at == now || at == 0 || now == 0)
}

fn forget_owners(ctx: &Ctx, run_dir: &Path) {
    for e in std::fs::read_dir(run_dir).into_iter().flatten().flatten() {
        let f = e.path();
        let pid = f.extension().filter(|x| *x == "owner");
        let pid = pid.and_then(|_| f.file_stem()?.to_str()?.parse().ok());
        if pid.is_some_and(|p| identity(ctx.probe, p).is_none()) {
            let _ = std::fs::remove_file(f);
        }
    }
}

fn recover(ctx: &Ctx, dir: &Path) -> Vec<Outcome> {
    let mut out = vec![];
    for f in json_files(dir) {
        let Some((pid, id)) = id_of(&f) else {
            continue;
        };
        if still_runs(ctx, &f, pid) {
            continue;
        }
        if done(&ctx.state_dir).join(format!("{id}.json")).exists() {
            let _ = std::fs::remove_file(&f);
            continue;
        }
        let cmd = read(&f);
        out.push(finish(
            ctx,
            &f,
            &cmd,
            id,
            STATUS_FAILED,
            Some("interrupted before completion".into()),
        ));
    }
    out
}

fn read(path: &Path) -> Value {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

pub fn process(ctx: &Ctx) -> Vec<Outcome> {
    let run_dir = running(&ctx.state_dir);
    save_again(ctx, &run_dir);
    let mut out = recover(ctx, &run_dir);
    let files = json_files(&inbox(&ctx.state_dir));
    if files.is_empty() || mkdir_private(&run_dir).is_err() {
        return out;
    }
    own(&run_dir);
    forget_owners(ctx, &run_dir);
    let me = std::process::id();
    for f in files {
        let id = f
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let claimed = run_dir.join(format!("{me}-{id}.json"));
        claimed_here().insert(claimed.clone(), None);
        if std::fs::rename(&f, &claimed).is_err() {
            claimed_here().remove(&claimed);
            continue;
        }
        let _running = Running(&claimed);
        sync_dir(&run_dir);
        sync_dir(&inbox(&ctx.state_dir));
        let cmd = read(&claimed);
        let (status, reason) = execute(ctx, &cmd);
        out.push(finish(ctx, &claimed, &cmd, &id, status, reason));
    }
    out
}

fn report(r: Result<Report, String>) -> (&'static str, Option<String>) {
    match r {
        Err(e) => (STATUS_REFUSED, Some(e)),
        Ok(r) => r.outcome(),
    }
}

pub fn execute(ctx: &Ctx, cmd: &Value) -> (&'static str, Option<String>) {
    if !ctx.config.accept_remote_commands {
        return (STATUS_REFUSED, Some(DISABLED.into()));
    }
    if let Err(e) = check_requester(ctx, cmd).and_then(|_| check_age(ctx, cmd)) {
        return (STATUS_REFUSED, Some(e));
    }
    let line = cmd["lineId"].as_str().unwrap_or_default();
    let kind = cmd["kind"].as_str().unwrap_or_default();
    let args = &cmd["args"];
    let dry = args["dryRun"].as_bool().unwrap_or(true);
    if kind == CMD_START {
        return crate::runner::start(ctx, line, args, dry);
    }
    match scan(ctx) {
        Err(e) => return (STATUS_FAILED, Some(e)),
        Ok(lines) if line.is_empty() || !lines.iter().any(|l| l.id == line) => {
            return (
                STATUS_REFUSED,
                Some(format!("line {line} is not on this station")),
            )
        }
        Ok(_) => {}
    }
    match kind {
        CMD_HOLD => report(actions::hold(ctx, line, !dry)),
        CMD_CLOSE => report(actions::close(ctx, line, !dry, false, false)),
        CMD_RESUME => match actions::resume(ctx, line, dry, Launch::Detached) {
            Ok(p) if dry => (
                STATUS_SUCCEEDED,
                Some(format!("would resume in {}", p.r#where)),
            ),
            Ok(p) => (STATUS_SUCCEEDED, Some(format!("resumed in {}", p.r#where))),
            Err(e) => (STATUS_REFUSED, Some(e)),
        },
        CMD_LINK => match args["ticketKey"].as_str() {
            None => (STATUS_REFUSED, Some("link needs args.ticketKey".into())),
            Some(_) if dry => (STATUS_SUCCEEDED, Some("would link".into())),
            Some(k) => match actions::link(ctx, line, k) {
                Ok((_, t)) => (
                    STATUS_SUCCEEDED,
                    Some(format!(
                        "linked to {}",
                        t.as_deref().unwrap_or("branch ticket")
                    )),
                ),
                Err(e) => (STATUS_REFUSED, Some(e)),
            },
        },
        CMD_RELAUNCH => {
            crate::runner::relaunch(ctx, line, args["message"].as_str().unwrap_or_default(), dry)
        }
        _ => (
            STATUS_REFUSED,
            Some(format!("unknown command kind '{kind}'")),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{load_config, procs::System};

    fn ctx(name: &str, config: Value) -> Ctx<'static> {
        let dir = std::env::temp_dir().join(format!("sb-inbox-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), config.to_string()).unwrap();
        Ctx {
            claude_dir: dir.join("claude"),
            codex_dir: dir.join("codex"),
            gemini_dir: dir.join("gemini"),
            vibe_dir: dir.join("vibe"),
            pi_dir: dir.join("pi"),
            maki_dir: dir.join("maki"),
            snapshot: dir.join("snapshot"),
            now_ms: 1_793_000_000_000,
            probe: &System,
            tmux: None,
            config: load_config(&dir),
            state_dir: dir,
        }
    }

    fn run(ctx: &Ctx, by: Value, age_ms: i64) -> String {
        let at = crate::util::format_rfc3339(ctx.now_ms - age_ms);
        let cmd = json!({
            "id": "c", "lineId": "vm-1", "kind": "nope", "requestedBy": by, "requestedAt": at,
        });
        let (status, reason) = execute(ctx, &cmd);
        assert_eq!(status, STATUS_REFUSED);
        reason.unwrap()
    }

    const PASSED: &str = "line vm-1 is not on this station";

    #[test]
    fn a_run_that_panics_frees_its_command() {
        let f = PathBuf::from("/none/1-panics.json");
        claimed_here().insert(f.clone(), None);
        let run = std::panic::AssertUnwindSafe(|| {
            let _running = Running(&f);
            panic!("run");
        });
        assert!(std::panic::catch_unwind(run).is_err());
        assert!(!claimed_here().contains_key(&f));
    }

    #[test]
    fn a_command_of_an_earlier_process_with_the_same_pid_is_reported_as_interrupted_once() {
        let d = std::env::temp_dir().join(format!("sb-inbox-pid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        mkdir_private(&running(&d)).unwrap();
        let mut ctx = Ctx::from_env(&System);
        ctx.state_dir = d.clone();
        ctx.config = load_config(&d);
        let me = std::process::id();
        let claim = |pid: u32, id: &str, earlier: i64| {
            let f = running(&d).join(format!("{pid}-{id}.json"));
            std::fs::write(&f, format!(r#"{{"id":"{id}","kind":"hold"}}"#)).unwrap();
            let by = identity(&System, pid).unwrap() ^ earlier;
            std::fs::write(owner_file(&running(&d), pid), by.to_string()).unwrap();
        };
        let sleep = || {
            let mut c = std::process::Command::new("sleep");
            c.arg("60").spawn().unwrap()
        };
        let (mut other, mut reused) = (sleep(), sleep());
        claim(me, "mine", 1);
        claim(reused.id(), "reused", 1);
        claim(other.id(), "busy", 0);
        claim(reused.id(), "saved", 1);
        complete(&d, "saved", STATUS_SUCCEEDED, None, 0).unwrap();
        let ids: Vec<String> = process(&ctx).into_iter().map(|o| o.id).collect();
        assert_eq!(ids.len(), 2, "{ids:?}");
        assert!(ids.contains(&"mine".into()) && ids.contains(&"reused".into()));
        assert_eq!(read(&done(&d).join("saved.json"))["status"], "succeeded");
        assert_eq!(json_files(&running(&d)).len(), 1);
        for p in [&mut other, &mut reused] {
            p.kill().unwrap();
            p.wait().unwrap();
        }
        mkdir_private(&inbox(&d)).unwrap();
        std::fs::write(inbox(&d).join("next.json"), "{}").unwrap();
        process(&ctx);
        let mine = owner_file(&running(&d), me);
        assert_eq!(owner(&mine), identity(&System, me));
        assert!(!owner_file(&running(&d), reused.id()).exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_result_that_could_not_be_saved_is_saved_later_and_the_command_does_not_run_again() {
        let d = std::env::temp_dir().join(format!("sb-inbox-unsaved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        mkdir_private(&inbox(&d)).unwrap();
        std::fs::write(inbox(&d).join("c1.json"), r#"{"id":"c1","kind":"hold"}"#).unwrap();
        std::fs::write(done(&d), "in the way").unwrap();
        let mut ctx = Ctx::from_env(&System);
        ctx.state_dir = d.clone();
        ctx.config = load_config(&d);
        assert_eq!(process(&ctx).len(), 1);
        assert!(process(&ctx).is_empty(), "it is neither run nor recovered");
        assert!(known(&d, "c1"), "the command keeps a trace");
        std::fs::remove_file(done(&d)).unwrap();
        assert!(process(&ctx).is_empty());
        let v = read(&done(&d).join("c1.json"));
        assert_eq!(v["status"], "refused");
        assert!(json_files(&running(&d)).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_command_runs_only_for_the_owner_or_a_trusted_requester() {
        let c = ctx(
            "who",
            json!({"stationId": "vm", "owner": "alice", "acceptRemoteCommands": true, "trustedRequesters": ["hub"]}),
        );
        assert_eq!(run(&c, json!("alice"), 0), PASSED);
        assert_eq!(run(&c, json!("hub"), 0), PASSED);
        for by in [json!("bob"), json!("admin"), json!("")] {
            let r = run(&c, by.clone(), 0);
            for part in [
                "whose owner is \"alice\"".to_string(),
                c.state_dir.join("config.json").display().to_string(),
                format!("\"owner\": {by}"),
                format!("add {by} to \"trustedRequesters\""),
            ] {
                assert!(r.contains(&part));
            }
        }
        assert!(run(&c, Value::Null, 0).contains("may not run commands"));
        let _ = std::fs::remove_dir_all(&c.state_dir);
    }

    #[test]
    fn a_station_without_a_known_owner_trusts_nobody_by_default() {
        let c = ctx(
            "unknown",
            json!({"owner": "unknown", "acceptRemoteCommands": true}),
        );
        assert!(run(&c, json!("unknown"), 0).contains("may not run commands"));
        let _ = std::fs::remove_dir_all(&c.state_dir);
    }

    #[test]
    fn a_command_requested_too_long_ago_is_refused() {
        let c = ctx(
            "age",
            json!({"owner": "alice", "acceptRemoteCommands": true}),
        );
        assert_eq!(run(&c, json!("alice"), 60_000), PASSED);
        assert_eq!(run(&c, json!("alice"), -60_000), PASSED);
        assert!(run(&c, json!("alice"), 3_600_000).contains("too old"));
        let cmd = json!({ "lineId": "vm-1", "kind": "hold", "requestedBy": "alice" });
        assert!(execute(&c, &cmd).1.unwrap().contains("requestedAt"));
        let _ = std::fs::remove_dir_all(&c.state_dir);
    }
}
