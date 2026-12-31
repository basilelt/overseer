mod common;

use common::{bin, output, read_until, send, wait_for, App};
use serde_json::{json, Value};
use std::process::Command;

fn quorum_app(tag: &str) -> (App, String) {
    let app = App::new(tag, json!({"autoConcurrency": 0}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    (app, wt)
}

fn id(v: &Value) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn children(app: &App, parent: &str) -> Vec<Value> {
    app.ok("GET", "/v1/tasks", Value::Null)
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["parentId"] == parent)
        .cloned()
        .collect()
}

fn messages(app: &App, task: &str) -> Vec<String> {
    app.ok("GET", &format!("/v1/tasks/{task}/messages"), Value::Null)
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_quorum_is_created_validated_and_edited_before_start() {
    let (app, wt) = quorum_app("quorum-create");
    let q = json!({"workers": ["codex", "gemini"], "reviewers": ["claude", "codex"]});
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Big job", "project": wt, "agent": "claude", "quorum": q}),
    );
    assert_eq!(root["quorum"], q);
    for (body, msg) in [
        (json!({"quorum": "x"}), "quorum must be an object or null"),
        (
            json!({"quorum": {"workers": [], "reviewers": ["codex"]}}),
            "quorum.workers must be a non-empty array of agent ids",
        ),
        (
            json!({"quorum": {"workers": ["codex"], "reviewers": []}}),
            "quorum.reviewers must list 1 or 2 agent ids",
        ),
        (
            json!({"quorum": {"workers": ["nope"], "reviewers": ["codex"]}}),
            "unknown agent nope",
        ),
        (
            json!({"quorum": {"workers": ["shell"], "reviewers": ["codex"]}}),
            "shell cannot join a quorum",
        ),
        (
            json!({"quorum": {"workers": ["codex", "codex"], "reviewers": ["claude"]}}),
            "quorum.workers lists codex twice",
        ),
        (
            json!({"agent": "shell", "quorum": {"workers": ["codex"], "reviewers": ["claude"]}}),
            "agent must be one of claude, codex, gemini, agy, opencode, amp, copilot, cursor, vibe, pi, maki",
        ),
        (
            json!({"parentId": id(&root), "agent": "claude"}),
            "agent claude is not a worker of this quorum (workers: codex, gemini)",
        ),
    ] {
        let mut b = body.clone();
        b["title"] = json!("x");
        b["project"] = json!(wt);
        let (code, v) = app.req("POST", "/v1/tasks", b);
        assert_eq!(
            (code, v["error"].as_str().unwrap_or_default()),
            (400, msg),
            "{body}"
        );
    }
    let (code, v) = app.req(
        "POST",
        "/v1/tasks",
        json!({"title": "x", "project": wt, "parentId": id(&root), "agent": "codex",
               "quorum": {"workers": ["codex"], "reviewers": ["claude"]}}),
    );
    assert_eq!(
        (code, v["error"].as_str().unwrap()),
        (400, "a subtask cannot run a quorum")
    );
    let path = format!("/v1/tasks/{}", id(&root));
    let p = app.ok(
        "PATCH",
        &path,
        json!({"quorum": {"workers": ["gemini"], "reviewers": ["codex"]}}),
    );
    assert_eq!(
        p["quorum"],
        json!({"workers": ["gemini"], "reviewers": ["codex"]})
    );
    let p = app.ok("PATCH", &path, json!({"agent": "gemini"}));
    assert_eq!(p["agent"], "gemini");
    assert_eq!(
        p["quorum"],
        json!({"workers": ["gemini"], "reviewers": ["codex"]})
    );
    let (code, v) = app.req("PATCH", &path, json!({"agent": "shell"}));
    assert_eq!(code, 400);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("agent must be one of"),
        "{v}"
    );
    let p = app.ok("PATCH", &path, json!({"quorum": null}));
    assert!(p.get("quorum").is_none());
    app.ok("PATCH", &path, json!({"status": "in_testing"}));
    let (code, v) = app.req("PATCH", &path, json!({"quorum": q}));
    assert_eq!(
        (code, v["error"].as_str().unwrap()),
        (409, "the quorum can only change before the task starts")
    );
}

#[test]
fn a_ready_subtask_gets_reviewers_and_a_majority_accepts_it() {
    let (app, wt) = quorum_app("quorum-vote");
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Big job", "project": wt, "agent": "claude",
               "quorum": {"workers": ["codex", "gemini"], "reviewers": ["gemini", "codex"]}}),
    );
    let rid = id(&root);
    let w = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Parser", "description": "write the parser", "project": wt,
               "parentId": rid, "origin": "agent"}),
    );
    assert_eq!(
        (w["agent"].as_str(), w["status"].as_str()),
        (Some("codex"), Some("auto"))
    );
    let wid = id(&w);
    let (code, v) = app.req(
        "POST",
        &format!("/v1/tasks/{wid}/votes"),
        json!({"from": rid, "approve": true, "reason": "ok"}),
    );
    assert_eq!(
        (code, v["error"].as_str().unwrap()),
        (409, "no vote is open on task #2")
    );

    app.ok(
        "PATCH",
        &format!("/v1/tasks/{wid}"),
        json!({"status": "in_testing"}),
    );
    let w = app.ok("GET", &format!("/v1/tasks/{wid}"), Value::Null);
    let reviewers = children(&app, &wid);
    assert_eq!(reviewers.len(), 2);
    assert_eq!(
        w["votes"],
        json!({"round": 1, "voters": 3, "needed": 2, "votes": [], "outcome": null,
               "reviewers": [id(&reviewers[0]), id(&reviewers[1])],
               "work": null, "allowedFrom": 0})
    );
    for (r, agent) in reviewers.iter().zip(["gemini", "codex"]) {
        assert_eq!(r["origin"], "reviewer");
        assert_eq!(r["status"], "auto");
        assert_eq!(r["agent"], agent);
        assert!(r["description"]
            .as_str()
            .unwrap()
            .contains("write the parser"));
        assert!(r["description"]
            .as_str()
            .unwrap()
            .contains("overseer vote approve"));
    }
    let ready = messages(&app, &rid);
    assert!(
        ready[0].starts_with("Quorum: subtask #2 \"Parser\" (codex) is ready for review, round 1"),
        "{ready:?}"
    );

    let vote = |from: &str, approve: bool, reason: &str| {
        app.req(
            "POST",
            &format!("/v1/tasks/{wid}/votes"),
            json!({"from": from, "approve": approve, "reason": reason}),
        )
    };
    let (code, v) = vote(&wid, true, "me");
    assert_eq!(
        (code, v["error"].as_str().unwrap()),
        (403, "task #2 is not a voter on task #2")
    );
    for (body, msg) in [
        (
            json!({"from": rid, "reason": "x"}),
            "approve must be a boolean",
        ),
        (
            json!({"from": rid, "approve": true, "reason": " "}),
            "reason required",
        ),
        (
            json!({"approve": true, "reason": "x"}),
            "from must be the voter's task id",
        ),
    ] {
        let (code, v) = app.req("POST", &format!("/v1/tasks/{wid}/votes"), body);
        assert_eq!((code, v["error"].as_str().unwrap()), (400, msg));
    }
    let r1 = id(&reviewers[0]);
    let after = vote(&r1, false, "missing tests").1;
    assert_eq!(after["votes"]["outcome"], Value::Null);
    let (code, v) = vote(&r1, true, "again");
    assert_eq!(
        (code, v["error"].as_str().unwrap()),
        (409, "task #3 already voted")
    );
    vote(&rid, true, "looks right");
    let done = vote(&id(&reviewers[1]), true, "good").1;
    assert_eq!(done["votes"]["outcome"], "accepted");
    assert_eq!(done["votes"]["votes"].as_array().unwrap().len(), 3);
    assert_eq!(done["votes"]["votes"][1]["role"], "orchestrator");
    let verdict = messages(&app, &rid).pop().unwrap();
    assert!(
        verdict.contains("is accepted in round 1 (2 of 3 approve, 2 needed)"),
        "{verdict}"
    );
    assert!(verdict.contains("reject - missing tests"), "{verdict}");
    for r in children(&app, &wid) {
        assert_eq!(r["status"], "completed");
    }
    let (code, v) = vote(&rid, false, "late");
    assert_eq!(
        (code, v["error"].as_str().unwrap()),
        (409, "the vote on task #2 is closed (accepted)")
    );

    app.ok(
        "PATCH",
        &format!("/v1/tasks/{wid}"),
        json!({"status": "pending"}),
    );
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{wid}"),
        json!({"status": "in_testing"}),
    );
    let w = app.ok("GET", &format!("/v1/tasks/{wid}"), Value::Null);
    assert_eq!(w["votes"]["round"], 2);
    assert_eq!(children(&app, &wid).len(), 4);
}

#[test]
fn a_reviewer_attaches_files_from_the_worktree_it_reviews() {
    let (app, wt) = quorum_app("quorum-proof");
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Big job", "project": wt, "agent": "claude",
               "quorum": {"workers": ["codex"], "reviewers": ["claude"]}}),
    );
    let w = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Parser", "project": wt, "parentId": id(&root), "origin": "agent"}),
    );
    let w = app.ok(
        "POST",
        &format!("/v1/tasks/{}/start", id(&w)),
        json!({"inPlace": false}),
    );
    let tree = std::path::PathBuf::from(w["worktreePath"].as_str().unwrap());
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{}", id(&w)),
        json!({"status": "in_testing"}),
    );
    let reviewer = id(&children(&app, &id(&w))[0]);
    let attach = |p: &std::path::Path| {
        std::fs::write(p, b"\x89PNG\r\n\x1a\n0000").unwrap();
        let out = common::mcp(
            &app,
            Some(&reviewer),
            &[json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": "attach_proof", "arguments": {"path": p}}})],
        );
        let r = &out[0]["result"];
        (
            r["isError"] == false,
            r["content"][0]["text"].as_str().unwrap().to_string(),
        )
    };
    let (ok, text) = attach(&tree.join("seen.png"));
    assert!(ok, "{text}");
    let (ok, text) = attach(&app.fx.base.join("elsewhere.png"));
    assert!(
        !ok && text.contains(&format!("copy the file into {}", tree.display())),
        "{text}"
    );
}

#[test]
fn one_reviewer_and_the_orchestrator_must_both_approve_and_vote_from_the_cli() {
    let (app, wt) = quorum_app("quorum-cli");
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Job", "project": wt, "agent": "codex",
               "quorum": {"workers": ["gemini"], "reviewers": ["opencode"]}}),
    );
    let w = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Part", "project": wt, "parentId": id(&root), "agent": "gemini"}),
    );
    let wid = id(&w);
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{wid}"),
        json!({"status": "in_testing"}),
    );
    let r = children(&app, &wid).pop().unwrap();
    let vote = |task: &str, args: &[&str]| {
        let mut c = Command::new(bin());
        app.fx.env(&mut c);
        c.env("OVERSEER_TASK_ID", task).arg("vote").args(args);
        output(&mut c, None)
    };
    let o = vote(&id(&r), &["maybe", "x"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("usage: overseer vote"));
    let o = vote(&id(&r), &["reject", "breaks", "the", "build"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "vote recorded on task #2: rejected"
    );
    let w = app.ok("GET", &format!("/v1/tasks/{wid}"), Value::Null);
    assert_eq!(w["votes"]["votes"][0]["reason"], "breaks the build");
    assert_eq!(w["votes"]["outcome"], "rejected");
    let o = vote(&id(&root), &["approve", "late", "--task", &wid]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("is closed (rejected)"));
    let verdict = app
        .ok(
            "GET",
            &format!("/v1/tasks/{}/messages", id(&root)),
            Value::Null,
        )
        .as_array()
        .unwrap()
        .last()
        .unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        verdict.contains(&format!("send_message (to: {wid})")),
        "{verdict}"
    );
}

#[test]
fn subtasks_and_reviewers_start_on_their_own_and_a_silent_reviewer_rejects() {
    let app = App::new("quorum-live", json!({"autoConcurrency": 1}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let log = || std::fs::read_to_string(app.fx.base.join("stub.log")).unwrap_or_default();
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Job", "project": wt, "agent": "claude",
               "quorum": {"workers": ["gemini"], "reviewers": ["opencode"]}}),
    );
    let o = app.ok("POST", &format!("/v1/tasks/{}/start", id(&root)), json!({}));
    let mut ws = app.ws(o["termId"].as_str().unwrap());
    read_until(&mut ws, "Quorum mode: you are the orchestrator");
    let w = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Part", "project": wt, "parentId": id(&root)}),
    );
    let wid = id(&w);
    let w = wait_for(|| {
        let t = app.ok("GET", &format!("/v1/tasks/{wid}"), Value::Null);
        (t["status"] == "in_progress").then_some(t)
    });
    assert_eq!(w["agent"], "gemini");
    let wtp = w["worktreePath"].as_str().unwrap().to_string();
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{wid}"),
        json!({"status": "in_testing"}),
    );
    let line = wait_for(|| {
        log()
            .lines()
            .find(|l| l.contains(" opencode "))
            .map(str::to_string)
    });
    let pid = line.split(' ').next().unwrap();
    let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap();
    assert_eq!(cwd.to_string_lossy(), wtp);
    let r = children(&app, &wid).pop().unwrap();
    let term = wait_for(|| {
        let t = app.ok("GET", &format!("/v1/tasks/{}", id(&r)), Value::Null);
        t["termId"].as_str().map(str::to_string)
    });
    app.ok(
        "POST",
        &format!("/v1/terms/{term}/kill"),
        json!({"confirm": true}),
    );
    let w = wait_for(|| {
        let t = app.ok("GET", &format!("/v1/tasks/{wid}"), Value::Null);
        (t["votes"]["outcome"] == "rejected").then_some(t)
    });
    assert_eq!(w["votes"]["votes"][0]["reason"], "ended without voting");
    assert_eq!(w["votes"]["votes"][0]["voted"], false);
    assert_eq!(
        app.ok("GET", &format!("/v1/tasks/{}", id(&r)), Value::Null)["status"],
        "completed"
    );
}

#[test]
fn a_rejected_worker_goes_back_to_work_and_its_next_turn_starts_round_two() {
    let app = App::new("quorum-round", json!({"autoConcurrency": 2}));
    let wt = app.fx.wt.to_string_lossy().into_owned();
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Job", "project": wt, "agent": "claude",
               "quorum": {"workers": ["claude"], "reviewers": ["opencode"]}}),
    );
    let w = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Part", "project": wt, "parentId": id(&root)}),
    );
    let wid = id(&w);
    let get = || app.ok("GET", &format!("/v1/tasks/{wid}"), Value::Null);
    let term = wait_for(|| get()["termId"].as_str().map(str::to_string));
    let mut ws = app.ws(&term);
    read_until(&mut ws, "❯");
    let turn = |ws: &mut _| {
        send(ws, "busy\n");
        send(ws, "done\n");
    };
    turn(&mut ws);
    wait_for(|| (get()["votes"]["round"] == 1).then_some(()));
    let r = wait_for(|| children(&app, &wid).pop());
    let mut c = Command::new(bin());
    app.fx.env(&mut c);
    c.env("OVERSEER_TASK_ID", id(&r))
        .args(["vote", "reject", "no", "tests"]);
    assert!(output(&mut c, None).status.success());
    let w = get();
    assert_eq!(w["votes"]["outcome"], "rejected");
    assert_eq!(w["status"], "in_progress");
    let (code, v) = app.req("POST", &format!("/v1/tasks/{}/start", id(&r)), json!({}));
    assert_eq!(
        (code, v["error"].as_str().unwrap_or_default()),
        (
            409,
            format!(
                "task #{} reviews a closed round of task #{}",
                r["number"], w["number"]
            )
            .as_str()
        )
    );
    assert_eq!(
        app.ok("GET", &format!("/v1/tasks/{}", id(&r)), Value::Null)["status"],
        "completed"
    );
    turn(&mut ws);
    let told = |what: &str| {
        wait_for(|| {
            messages(&app, &id(&root))
                .iter()
                .any(|m| m.contains(what))
                .then_some(())
        })
    };
    told("without changing the work that was rejected");
    assert_eq!(get()["votes"]["round"], 1, "nothing new to review");
    assert_eq!(get()["status"], "in_progress", "the work is still to do");

    let dir = get()["worktreePath"].as_str().unwrap().to_string();
    let write = |text: &str| std::fs::write(format!("{dir}/part.txt"), text).unwrap();
    write("two");
    turn_from(&app, &wid, &mut ws);
    wait_for(|| (get()["votes"]["round"] == 2).then_some(()));
    assert_eq!(get()["status"], "in_testing");
    wait_for(|| (children(&app, &wid).len() == 2).then_some(()));

    let work = get()["votes"]["work"].clone();
    let path = format!("/v1/tasks/{wid}");
    let ready_again = || {
        for status in ["pending", "in_testing"] {
            app.ok("PATCH", &path, json!({"status": status}));
        }
    };
    ready_again();
    let v = get()["votes"].clone();
    assert_eq!(
        (&v["round"], &v["work"]),
        (&json!(2), &work),
        "an open round goes on"
    );
    let open = children(&app, &wid);
    assert_eq!(open.len(), 2, "with the same reviewers");
    let reviewer = open.iter().find(|t| id(t) != id(&r)).unwrap();
    app.ok(
        "POST",
        &format!("/v1/tasks/{}/cancel", id(reviewer)),
        json!({}),
    );
    ready_again();
    assert_eq!(
        get()["votes"]["round"],
        3,
        "a reviewer that is gone never votes"
    );

    let db = rusqlite::Connection::open(app.fx.state.join("overseer.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute(
        "UPDATE tasks SET status = 'in_progress', votes = json_set(votes, '$.round', 5, '$.outcome', 'rejected') WHERE id = ?1",
        [&wid],
    )
    .unwrap();
    write("five");
    turn_from(&app, &wid, &mut ws);
    told("had 5 review rounds without being accepted");
    let v = get()["votes"].clone();
    assert_eq!((&v["round"], &v["limit"]), (&json!(5), &json!(true)));

    app.ok(
        "POST",
        &format!("/v1/tasks/{wid}/messages"),
        json!({"body": "try once more"}),
    );
    assert_eq!(get()["votes"]["limit"], false);
    assert_eq!(get()["status"], "in_progress");
    write("six");
    turn_from(&app, &wid, &mut ws);
    wait_for(|| (get()["votes"]["round"] == 6).then_some(()));

    db.execute(
        "UPDATE tasks SET votes = json_set(votes, '$.limit', json('true')) WHERE id = ?1",
        [&wid],
    )
    .unwrap();
    let back = app.ok(
        "POST",
        &format!("{path}/review"),
        json!({"action": "reject"}),
    );
    assert_eq!(
        back["task"]["votes"]["limit"], false,
        "sent back by the user"
    );
    assert_eq!(back["task"]["votes"]["allowedFrom"], 6);
}

type Ws = tungstenite::WebSocket<std::os::unix::net::UnixStream>;

fn turn_from(app: &App, task: &str, ws: &mut Ws) {
    let is = |status: &str| {
        wait_for(|| (app.task(task)["status"] == status).then_some(()));
    };
    send(ws, "busy\n");
    is("in_progress");
    send(ws, "done\n");
    is("in_testing");
}

#[test]
fn a_vote_on_work_that_got_a_new_commit_starts_a_new_round() {
    let (app, wt) = quorum_app("quorum-commit");
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Job", "project": wt, "agent": "claude",
               "quorum": {"workers": ["claude"], "reviewers": ["opencode"]}}),
    );
    let w = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Part", "project": wt, "parentId": id(&root)}),
    );
    let path = format!("/v1/tasks/{}", id(&w));
    let get = || app.ok("GET", &path, Value::Null);
    app.ok("POST", &format!("{path}/start"), json!({}));
    app.ok("PATCH", &path, json!({"status": "in_testing"}));
    wait_for(|| (get()["votes"]["round"] == 1).then_some(()));
    let dir = get()["worktreePath"].as_str().unwrap().to_string();
    let commit = || {
        let who = ["-c", "user.name=Dev", "-c", "user.email=dev@example.com"];
        let what = ["commit", "-q", "--allow-empty", "-m", "later"];
        common::git(std::path::Path::new(&dir), &[&who[..], &what[..]].concat());
    };
    commit();
    let vote = |from: &Value| {
        app.req(
            "POST",
            &format!("{path}/votes"),
            json!({"from": id(from), "approve": true, "reason": "ok"}),
        )
    };
    let first = children(&app, &id(&w)).pop().unwrap();
    let (code, e) = vote(&first);
    assert_eq!(code, 409, "{e}");
    assert!(e["error"].as_str().unwrap().contains("new commit"), "{e}");
    let v = get()["votes"].clone();
    assert_eq!((&v["round"], &v["votes"]), (&json!(2), &json!([])));
    let head = common::git(std::path::Path::new(&dir), &["rev-parse", "HEAD"]);
    assert_eq!(v["work"]["commit"], head.trim());

    let second = children(&app, &id(&w))
        .into_iter()
        .find(|t| id(t) != id(&first))
        .unwrap();
    app.ok("PATCH", &path, json!({"status": "in_progress"}));
    commit();
    for voter in [&second, &root] {
        let (code, e) = vote(voter);
        assert_eq!(code, 409, "{e}");
        assert!(
            e["error"].as_str().unwrap().contains("when its turn ends"),
            "{e}"
        );
    }
    assert_eq!(get()["votes"]["round"], 2, "the worker is not done yet");
    app.ok("PATCH", &path, json!({"status": "in_testing"}));
    assert_eq!(get()["votes"]["round"], 3);
    let head = common::git(std::path::Path::new(&dir), &["rev-parse", "HEAD"]);

    let third = children(&app, &id(&w))
        .into_iter()
        .find(|t| ![id(&first), id(&second)].contains(&id(t)))
        .unwrap();
    std::fs::write(format!("{dir}/left.txt"), "x").unwrap();
    assert_eq!(vote(&third).0, 200);
    assert_eq!(vote(&root).0, 200);
    let said = messages(&app, &id(&root)).join("\n");
    assert!(
        said.contains(&format!("as reviewed at commit {}", &head.trim()[..12])),
        "{said}"
    );
    assert!(
        said.contains("Its worktree also has uncommitted changes"),
        "{said}"
    );
}

#[test]
fn every_cli_overseer_supports_can_orchestrate_a_quorum() {
    let (app, wt) = quorum_app("quorum-all-clis");
    let clis: Vec<&'static str> = overseer::agents::AGENTS
        .iter()
        .filter(|a| a.coding())
        .map(|a| a.id)
        .collect();
    assert!(clis.len() >= 9, "{clis:?}");
    assert!(!clis.contains(&"shell"));
    for cli in &clis {
        let q = json!({"workers": [cli], "reviewers": ["codex"]});
        let root = app.ok(
            "POST",
            "/v1/tasks",
            json!({"title": format!("Job for {cli}"), "project": wt, "agent": cli, "quorum": q}),
        );
        assert_eq!(root["agent"].as_str(), Some(*cli));
        assert_eq!(root["quorum"], q, "{cli}");
        let path = format!("/v1/tasks/{}", id(&root));
        for other in &clis {
            let p = app.ok("PATCH", &path, json!({"agent": other}));
            assert_eq!(p["agent"].as_str(), Some(*other), "{cli} -> {other}");
            assert_eq!(p["quorum"], q, "{cli} -> {other} keeps its quorum");
        }
        let (code, v) = app.req("PATCH", &path, json!({"agent": "shell"}));
        assert_eq!(code, 400, "{v}");
        assert!(
            v["error"]
                .as_str()
                .unwrap()
                .starts_with("agent must be one of"),
            "{v}"
        );
    }
}

#[test]
fn an_orchestrator_without_mcp_drives_its_quorum_with_the_tool_command() {
    let (app, wt) = quorum_app("quorum-tool-cli");
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Job", "project": wt, "agent": "gemini",
               "quorum": {"workers": ["codex"], "reviewers": ["claude"]}}),
    );
    let rid = id(&root);
    let run = |args: &[&str]| {
        let mut c = Command::new(bin());
        app.fx.env(&mut c);
        c.env("OVERSEER_TASK_ID", &rid).arg("tool").args(args);
        output(&mut c, None)
    };
    let o = run(&["create_task", r#"{"title": "Part one", "agent": "codex"}"#]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let kids = children(&app, &rid);
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["title"], "Part one");
    assert_eq!(kids[0]["agent"], "codex");
    let o = run(&[
        "send_message",
        &format!(r#"{{"to": "{}", "body": "go"}}"#, id(&kids[0])),
    ]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(messages(&app, &id(&kids[0])), ["go"]);
    let o = run(&["nope", "{}"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("unknown tool: nope"));
    let o = run(&["create_task", "{}"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("title is required"));
    let o = run(&["create_task", "not json"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("JSON object"));
}

#[test]
fn an_orchestrator_stays_in_its_project_and_has_a_limit_of_open_subtasks() {
    let (app, wt) = quorum_app("quorum-limits");
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Job", "project": wt, "agent": "claude",
               "quorum": {"workers": ["codex"], "reviewers": ["gemini"]}}),
    );
    let part = |project: &str| {
        app.req(
            "POST",
            "/v1/tasks",
            json!({"title": "part", "project": project, "parentId": id(&root), "origin": "agent"}),
        )
    };
    let other = app.fx.base.join("other");
    std::fs::create_dir_all(&other).unwrap();
    common::git(&other, &["init", "-q", "-b", "main"]);
    let (code, v) = part(&other.to_string_lossy());
    assert_eq!(code, 400, "{v}");
    assert!(v["error"].as_str().unwrap().contains("own project"), "{v}");
    for _ in 0..32 {
        let (code, v) = part(&wt);
        assert_eq!(code, 201, "{v}");
    }
    let (code, v) = part(&wt);
    assert_eq!(code, 429, "{v}");
    let first = id(&children(&app, &id(&root))[0]);
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{first}"),
        json!({"status": "in_testing"}),
    );
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{first}"),
        json!({"status": "completed"}),
    );
    assert_eq!(part(&wt).0, 201);
}

#[test]
fn a_reviewer_that_could_not_be_added_does_not_count_as_a_voter() {
    let (app, wt) = quorum_app("quorum-noreviewer");
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Big job", "project": wt, "agent": "claude",
               "quorum": {"workers": ["codex"], "reviewers": ["gemini", "codex"]}}),
    );
    let rid = id(&root);
    let w = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Parser", "project": wt, "parentId": rid, "origin": "agent"}),
    );
    let wid = id(&w);
    let db = rusqlite::Connection::open(app.fx.state.join("overseer.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_reviewer BEFORE INSERT ON tasks WHEN NEW.origin = 'reviewer' AND NEW.agent = 'gemini' \
         BEGIN SELECT RAISE(ABORT, 'blocked'); END",
    )
    .unwrap();
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{wid}"),
        json!({"status": "in_testing"}),
    );
    let reviewers = children(&app, &wid);
    assert_eq!(reviewers.len(), 1);
    let votes = app.ok("GET", &format!("/v1/tasks/{wid}"), Value::Null)["votes"].clone();
    assert_eq!(votes["voters"], 2, "{votes}");
    assert_eq!(votes["needed"], 2, "{votes}");
    assert_eq!(votes["reviewers"], json!([id(&reviewers[0])]), "{votes}");
}

#[test]
fn a_reviewer_that_is_done_keeps_its_terminal_until_that_is_saved() {
    let (app, wt) = quorum_app("quorum-unsaved");
    let root = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Big job", "project": wt, "agent": "claude",
               "quorum": {"workers": ["codex"], "reviewers": ["claude"]}}),
    );
    let w = app.ok(
        "POST",
        "/v1/tasks",
        json!({"title": "Parser", "project": wt, "parentId": id(&root), "origin": "agent"}),
    );
    app.ok(
        "PATCH",
        &format!("/v1/tasks/{}", id(&w)),
        json!({"status": "in_testing"}),
    );
    let rid = id(&children(&app, &id(&w))[0]);
    let r = app.ok("POST", &format!("/v1/tasks/{rid}/start"), json!({}));
    let term = r["termId"].as_str().unwrap().to_string();
    let exited = || {
        app.ok("GET", "/v1/terms", Value::Null)
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == term.as_str())
            .is_none_or(|t| t["exited"] == true)
    };
    let mut ws = app.ws(&term);
    read_until(&mut ws, "got:");
    let db = rusqlite::Connection::open(app.fx.state.join("overseer.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute_batch(
        "CREATE TRIGGER stuck BEFORE UPDATE OF status ON tasks BEGIN SELECT RAISE(ABORT, 'blocked'); END",
    )
    .unwrap();
    send(&mut ws, "done\r");
    read_until(&mut ws, "❯");
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert!(!exited());
    assert_eq!(app.task(&rid)["status"], "in_progress");
    db.execute_batch("DROP TRIGGER stuck").unwrap();
    wait_for(|| (app.task(&rid)["status"] == "completed").then_some(()));
    wait_for(|| exited().then_some(()));
}
