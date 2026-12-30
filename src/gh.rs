use crate::forge::GH;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(60);
const TIMEOUT: Duration = Duration::from_secs(15);

type Cache = HashMap<(String, String), (Instant, Value)>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

pub fn ci(rollup: &Value) -> &'static str {
    let Some(items) = rollup.as_array().filter(|a| !a.is_empty()) else {
        return "none";
    };
    let up = |v: &Value| v.as_str().unwrap_or("").to_ascii_uppercase();
    let mut pending = false;
    for i in items {
        let (status, conclusion, state) = (up(&i["status"]), up(&i["conclusion"]), up(&i["state"]));
        let bad = [
            "FAILURE",
            "ERROR",
            "TIMED_OUT",
            "CANCELLED",
            "ACTION_REQUIRED",
            "STARTUP_FAILURE",
        ];
        if bad.contains(&conclusion.as_str()) || bad.contains(&state.as_str()) {
            return "failure";
        }
        if (!status.is_empty() && status != "COMPLETED")
            || matches!(state.as_str(), "PENDING" | "EXPECTED")
        {
            pending = true;
        }
    }
    if pending {
        "pending"
    } else {
        "success"
    }
}

fn fetch(repo: &str, branch: &str) -> Value {
    use crate::exec::RunError;
    let mut cmd = std::process::Command::new("gh");
    cmd.args([
        "pr",
        "list",
        "--state",
        "all",
        "--limit",
        "20",
        &format!("--repo={repo}"),
        &format!("--head={branch}"),
        "--json=number,url,state,isDraft,title,baseRefName,headRefOid,isCrossRepository,headRepositoryOwner,statusCheckRollup",
    ]);
    let host = repo.split('/').next().unwrap_or_default();
    GH.limit_tokens(&mut cmd, host);
    let out = match crate::exec::run_within(crate::git::gh_env(&mut cmd), TIMEOUT) {
        Ok(o) => o,
        Err(RunError::Spawn(e)) => {
            return json!({"pr": null, "error": format!("gh unavailable: {e}")})
        }
        Err(RunError::TimedOut(_)) => return json!({"pr": null, "error": "gh timed out"}),
        Err(e @ RunError::TooLarge(_)) => return json!({"pr": null, "error": e.to_string()}),
        Err(RunError::Wait(e)) => return json!({"pr": null, "error": e.to_string()}),
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return json!({"pr": null, "error": err.lines().next().unwrap_or("gh failed")});
    }
    let list: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    match own(&list, || GH.user(host)) {
        Some(p) => json!({"pr": {
            "number": p["number"], "url": p["url"], "state": p["state"], "isDraft": p["isDraft"],
            "title": p["title"], "base": p["baseRefName"], "head": p["headRefOid"], "ci": ci(&p["statusCheckRollup"]),
        }}),
        None => json!({"pr": null}),
    }
}

fn own(list: &Value, user: impl FnOnce() -> Option<String>) -> Option<&Value> {
    let prs = list.as_array()?;
    prs.iter()
        .find(|p| p["isCrossRepository"] != true)
        .or_else(|| {
            let owner = |p: &Value| p["headRepositoryOwner"]["login"].as_str().map(String::from);
            let me = prs.first().and_then(|_| user())?;
            prs.iter()
                .find(|p| owner(p).is_some_and(|o| o.eq_ignore_ascii_case(&me)))
        })
}

fn askable(repo: &str, branch: &str) -> bool {
    !(repo.is_empty()
        || branch.is_empty()
        || repo.starts_with('-')
        || repo.starts_with("local:")
        || repo.split('/').count() < 3)
        && GH.knows(repo.split('/').next().unwrap_or_default())
}

pub fn pr_fresh(repo: &str, branch: &str) -> Value {
    if let Some(m) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(&(repo.to_string(), branch.to_string()));
    }
    pr_info(repo, branch)
}

pub fn pr_info(repo: &str, branch: &str) -> Value {
    if !askable(repo, branch) {
        return json!({"pr": null});
    }
    let key = (repo.to_string(), branch.to_string());
    if let Some((at, v)) = CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .get(&key)
    {
        if at.elapsed() < TTL {
            return v.clone();
        }
    }
    let v = fetch(repo, branch);
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert(key, (Instant::now(), v.clone()));
    v
}

static INFLIGHT: Mutex<Vec<(String, String)>> = Mutex::new(vec![]);

pub fn cached_or_fetch(repo: &str, branch: &str, done: impl FnOnce() + Send + 'static) -> Value {
    if !askable(repo, branch) {
        return json!({"pr": null});
    }
    let key = (repo.to_string(), branch.to_string());
    if let Some((at, v)) = CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .get(&key)
    {
        if at.elapsed() < TTL {
            return v.clone();
        }
    }
    {
        let mut f = INFLIGHT.lock().unwrap_or_else(|e| e.into_inner());
        if f.contains(&key) {
            return json!({"pr": null, "pending": true});
        }
        f.push(key.clone());
    }
    std::thread::spawn(move || {
        pr_info(&key.0, &key.1);
        INFLIGHT
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|k| *k != key);
        done();
    });
    json!({"pr": null, "pending": true})
}

#[cfg(test)]
mod tests {
    use super::{ci, own};
    use serde_json::{json, Value};

    #[test]
    fn a_pull_request_of_someone_elses_fork_is_not_the_branch_of_the_user() {
        let pr = |n: u32, owner: &str, cross: bool| json!({"number": n, "isCrossRepository": cross, "headRepositoryOwner": {"login": owner}});
        let pick = |l: Value, me: Option<&str>| {
            own(&l, || me.map(String::from)).map(|p| p["number"].as_u64().unwrap())
        };
        let (eve, mine, here) = (pr(1, "eve", true), pr(2, "Me", true), pr(3, "acme", false));
        assert_eq!(pick(json!([eve]), Some("me")), None);
        assert_eq!(pick(json!([eve, mine]), Some("me")), Some(2));
        assert_eq!(pick(json!([eve, mine, here]), Some("me")), Some(3));
        assert_eq!(pick(json!([mine]), None), None);
        assert_eq!(pick(json!([]), Some("me")), None);
    }

    #[test]
    fn rollup_to_ci() {
        assert_eq!(ci(&json!([])), "none");
        assert_eq!(
            ci(&json!([{"status": "COMPLETED", "conclusion": "SUCCESS"}, {"state": "SUCCESS"}])),
            "success"
        );
        assert_eq!(
            ci(&json!([{"status": "IN_PROGRESS", "conclusion": ""}])),
            "pending"
        );
        assert_eq!(
            ci(&json!([{"status": "IN_PROGRESS"}, {"state": "FAILURE"}])),
            "failure"
        );
        assert_eq!(
            ci(&json!([{"status": "COMPLETED", "conclusion": "NEUTRAL"}, {"state": "PENDING"}])),
            "pending"
        );
    }
}
