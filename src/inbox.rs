use crate::actions::{self, log_action, Launch, Report};
use crate::sync::{complete, inbox};
use crate::wire::*;
use crate::{mkdir_private, scan, Ctx};
use serde_json::{json, Value};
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

fn finish(
    ctx: &Ctx,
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
    if let Err(e) = complete(&ctx.state_dir, id, status, reason.as_deref(), ctx.now_ms) {
        eprintln!("overseer: command {id}: {e}");
    }
    Outcome {
        id: id.into(),
        status,
        reason,
    }
}

fn recover(ctx: &Ctx, dir: &Path) -> Vec<Outcome> {
    let mut out = vec![];
    for f in json_files(dir) {
        let name = f
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let Some((pid, id)) = name.split_once('-') else {
            continue;
        };
        if pid.parse().ok().and_then(|p| ctx.probe.info(p)).is_some() {
            continue;
        }
        let cmd = read(&f);
        out.push(finish(
            ctx,
            &cmd,
            id,
            STATUS_FAILED,
            Some("interrupted before completion".into()),
        ));
        let _ = std::fs::remove_file(&f);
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
    let mut out = recover(ctx, &run_dir);
    let files = json_files(&inbox(&ctx.state_dir));
    if files.is_empty() || mkdir_private(&run_dir).is_err() {
        return out;
    }
    let me = std::process::id();
    for f in files {
        let id = f
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let claimed = run_dir.join(format!("{me}-{id}.json"));
        if std::fs::rename(&f, &claimed).is_err() {
            continue;
        }
        let cmd = read(&claimed);
        let (status, reason) = execute(ctx, &cmd);
        out.push(finish(ctx, &cmd, &id, status, reason));
        let _ = std::fs::remove_file(&claimed);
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
                assert!(r.contains(&part), "{part}: {r}");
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
