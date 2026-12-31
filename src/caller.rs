use crate::http::Request;
use serde_json::{json, Value};

type Res<T> = Result<T, (u16, String)>;

const MAX_ANCESTORS: usize = 64;

const CREATE_KEYS: &[&str] = &[
    "title",
    "description",
    "project",
    "status",
    "urgent",
    "important",
    "agent",
    "taskType",
    "dependsOn",
    "inheritBranch",
    "model",
    "effort",
    "origin",
    "parentId",
];
const PATCH_KEYS: &[&str] = &[
    "status",
    "progress",
    "dependsOn",
    "inheritBranch",
    "urgent",
    "important",
    "rank",
    "from",
];

#[cfg(target_os = "linux")]
pub fn peer(s: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    let ok = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    };
    (ok == 0 && cred.pid > 0).then_some(cred.pid as u32)
}

#[cfg(target_os = "macos")]
pub fn peer(s: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    let mut len = size_of::<libc::pid_t>() as libc::socklen_t;
    let ok = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    };
    (ok == 0 && pid > 0).then_some(pid as u32)
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub fn peer(_: &std::os::unix::net::UnixStream) -> Option<u32> {
    None
}

#[cfg(windows)]
pub mod win {
    use std::net::SocketAddr;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::NetworkManagement::IpHelper::TCP_TABLE_OWNER_PID_CONNECTIONS;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub fn peer(client: SocketAddr, daemon: SocketAddr) -> Option<u32> {
        let (SocketAddr::V4(client), SocketAddr::V4(daemon)) = (client, daemon) else {
            return None;
        };
        let ip = |a: &std::net::SocketAddrV4| u32::from_ne_bytes(a.ip().octets());
        let port = |raw: u32| u16::from_be(raw as u16);
        crate::peer::win::table(TCP_TABLE_OWNER_PID_CONNECTIONS)
            .iter()
            .find(|r| {
                (r.dwLocalAddr, port(r.dwLocalPort)) == (ip(&client), client.port())
                    && (r.dwRemoteAddr, port(r.dwRemotePort)) == (ip(&daemon), daemon.port())
            })
            .map(|r| r.dwOwningPid)
    }

    fn started(pid: u32) -> Option<u64> {
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            return None;
        }
        let mut t = [FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        }; 4];
        let [a, b, c, d] = &mut t;
        let ok = unsafe { GetProcessTimes(h, a, b, c, d) };
        unsafe { CloseHandle(h) };
        (ok != 0).then(|| (t[0].dwHighDateTime as u64) << 32 | t[0].dwLowDateTime as u64)
    }

    pub struct Parents(std::collections::HashMap<u32, u32>);

    impl Parents {
        pub fn now() -> Parents {
            let mut all = std::collections::HashMap::new();
            let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
            if snap == INVALID_HANDLE_VALUE {
                return Parents(all);
            }
            let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
            e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
            let mut more = unsafe { Process32FirstW(snap, &mut e) };
            while more != 0 {
                all.insert(e.th32ProcessID, e.th32ParentProcessID);
                more = unsafe { Process32NextW(snap, &mut e) };
            }
            unsafe { CloseHandle(snap) };
            Parents(all)
        }

        // Windows keeps the id of a parent that ended, and gives ids out again.
        pub fn of(&self, pid: u32) -> Option<u32> {
            let up = *self.0.get(&pid)?;
            (started(up)? <= started(pid)?).then_some(up)
        }
    }
}

#[cfg(unix)]
fn groups(pid: u32) -> [Option<u32>; 2] {
    let Some(p) = i32::try_from(pid).ok().filter(|p| *p > 0) else {
        return [None, None];
    };
    [unsafe { libc::getsid(p) }, unsafe { libc::getpgid(p) }]
        .map(|v| u32::try_from(v).ok().filter(|v| *v > 1))
}

#[cfg(not(unix))]
fn groups(_pid: u32) -> [Option<u32>; 2] {
    [None, None]
}

/// Who a process works for. A line is a running agent that may have a task.
#[derive(Clone, Debug, PartialEq)]
pub enum Acts {
    Task(String),
    Line(String),
}

fn owner_of(
    pid: u32,
    roots: &[(u32, Acts)],
    parent: impl Fn(u32) -> Option<u32>,
    task_of_line: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let mut own = vec![];
    let mut at = |p: u32| {
        for (_, acts) in roots.iter().filter(|r| r.0 == p) {
            match acts {
                Acts::Task(id) => return Some(id.clone()),
                Acts::Line(l) if own.contains(l) => {}
                Acts::Line(l) => match task_of_line(l) {
                    Some(id) => return Some(id),
                    None => own.push(l.clone()),
                },
            }
        }
        None
    };
    let mut p = pid;
    for _ in 0..MAX_ANCESTORS {
        let found = at(p).or_else(|| groups(p).into_iter().flatten().find_map(&mut at));
        if found.is_some() {
            return found;
        }
        p = parent(p).filter(|q| *q > 1 && *q != p)?;
    }
    None
}

fn roots() -> Vec<(u32, Acts)> {
    let mut all = crate::term::agent_roots();
    let sessions = crate::acp::roots();
    all.extend(sessions.into_iter().map(|(p, id)| (p, Acts::Task(id))));
    let agents = crate::scanner::agents();
    all.extend(agents.into_iter().map(|(p, id)| (p, Acts::Line(id))));
    all.retain(|r| r.0 > 1);
    all
}

fn task_of_line(line: &str) -> Option<String> {
    let reg = crate::registry::Registry::open(&crate::default_state_dir()).ok()?;
    let t = crate::tasks::of_line(&reg, line).ok()??;
    (!t.from_session()).then_some(t.id)
}

fn known(id: &str) -> bool {
    let state = crate::default_state_dir();
    crate::acp::exists(&state, id)
        || crate::registry::Registry::open(&state)
            .is_ok_and(|reg| crate::tasks::get(&reg, id).is_ok())
}

/// The task this process was started for, by its environment: a program its agent left behind keeps
/// it once nothing else ties the two together. Another daemon's task is nobody here. In a terminal
/// it says nothing: a tmux server an agent started hands it to every pane the user opens later.
#[cfg(unix)]
fn named(pid: u32) -> Option<String> {
    let id = crate::procs::env_var(pid, crate::tasks::ID_ENV)?;
    (!crate::procs::in_terminal(pid) && known(&id)).then_some(id)
}

#[cfg(not(unix))]
fn named(_pid: u32) -> Option<String> {
    None
}

const AS_AGENT: &str = "is for the user, and this command runs for a task's agent";

/// Says no to a command that acts without the daemon when a task's agent runs it.
pub fn user_only(what: &str) -> Result<(), String> {
    let by_agent = asked().unwrap_or_else(|| named(std::process::id()).is_some());
    match by_agent {
        true => Err(format!(
            "{what} {AS_AGENT}: ask the user to run it in their own terminal or in the app. Do not retry."
        )),
        false => Ok(()),
    }
}

/// Whether the daemon sees this process as a task's agent; `None` when no daemon can say.
fn asked() -> Option<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let sock = crate::daemon::socket_path(&crate::default_state_dir());
        let _ = tx.send(crate::daemon::request(&sock, "GET", ROUTE, None));
    });
    match rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(Ok((200, v))) => Some(v["task"].is_string()),
        _ => None,
    }
}

pub const ROUTE: &str = "/v1/caller";

/// The task or ACP session the program at the other end works for; `None` is the owner.
pub fn task_of(peer: impl FnOnce() -> Option<u32>) -> Option<String> {
    let roots = roots();
    // The environment is not read on Windows, so without an agent there is nothing to look for.
    if cfg!(windows) && roots.is_empty() {
        return None;
    }
    let pid = peer().filter(|p| *p > 0)?;
    below(pid, &roots).or_else(|| named(pid))
}

fn below(pid: u32, roots: &[(u32, Acts)]) -> Option<String> {
    if roots.is_empty() {
        return None;
    }
    #[cfg(windows)]
    let parents = win::Parents::now();
    #[cfg(windows)]
    let parent = |p| parents.of(p);
    #[cfg(not(windows))]
    let parent = |p| crate::procs::Probe::ppid(&crate::procs::System, p);
    owner_of(pid, roots, parent, task_of_line)
}

fn owner_only(r: &Request) -> (u16, String) {
    (
        403,
        format!(
            "{} {} is for the user, not for an agent running a task: ask the user to do it in the app or in their own terminal. Do not retry.",
            r.method, r.path
        ),
    )
}

fn not_you(k: &str, me: &str) -> (u16, String) {
    (
        403,
        format!("{k} must be your own task ({me}). Do not retry."),
    )
}

fn body(r: &Request) -> Res<Value> {
    let v = match r.body.is_empty() {
        true => json!({}),
        false => serde_json::from_slice(&r.body).map_err(|_| (400, "invalid JSON body".into()))?,
    };
    match v {
        Value::Object(_) => Ok(v),
        _ => Err((400, "JSON object expected".into())),
    }
}

fn sign(r: &mut Request, k: &str, me: &str, keys: Option<&[&str]>) -> Res<()> {
    let mut b = body(r)?;
    if let Some(other) = keys.and_then(|keys| {
        b.as_object()?
            .keys()
            .find(|x| !keys.contains(&x.as_str()))
            .cloned()
    }) {
        return Err((
            403,
            format!("only the user can set {other} on a task. Do not retry."),
        ));
    }
    match &b[k] {
        Value::Null => b[k] = json!(me),
        v if v == me => return Ok(()),
        _ => return Err(not_you(k, me)),
    }
    r.body = b.to_string().into_bytes();
    Ok(())
}

fn scoped_read(segs: &[&str]) -> bool {
    match segs {
        ["v1", "tasks", id, ..] => {
            !["auto-organize", "agent-tasks", "auto-concurrency"].contains(id)
        }
        ["v1", "tasks"]
        | ["v1", "projects", _, "worktrees"]
        | ["v1", "lines", _, "activity"]
        | ["v1", "organize", ..]
        | ["v1", "review", "comments"] => true,
        _ => false,
    }
}

/// Lets a request made from inside the task `me` through, signed with that task, or says why not.
pub fn admit(me: &str, r: &mut Request) -> Res<()> {
    let path = r.path.clone();
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    if r.method == "GET" || r.method == "HEAD" {
        if let ["v1", "terms", _, "io"] = segs.as_slice() {
            return Err(owner_only(r));
        }
        if scoped_read(&segs) {
            match r.param("from") {
                None => r.query.push(("from".into(), me.into())),
                Some(f) if f == me => {}
                Some(_) => return Err(not_you("from", me)),
            }
        }
        return Ok(());
    }
    let own = |id: &str| match crate::util::percent_decode(id) == me {
        true => Ok(()),
        false => Err(not_you("the task in the address", me)),
    };
    match (r.method.as_str(), segs.as_slice()) {
        ("POST", ["v1", "uploads"]) | ("POST", ["v1", "extensions", _, "tools", _]) => Ok(()),
        ("POST", ["v1", "tasks"]) => {
            let mut b = body(r)?;
            match &b["origin"] {
                Value::Null => {
                    b["origin"] = json!(crate::delegation::ORIGIN);
                    r.body = b.to_string().into_bytes();
                }
                v if v == crate::delegation::ORIGIN => {}
                _ => return Err((403, "origin must be agent. Do not retry.".into())),
            }
            sign(r, "parentId", me, Some(CREATE_KEYS))
        }
        ("PATCH", ["v1", "tasks", id]) => {
            match &body(r)?["status"] {
                Value::Null => {}
                s if crate::status::AGENT_SETTABLE.iter().any(|a| s == a) => own(id)?,
                _ => return Err(owner_only(r)),
            }
            sign(r, "from", me, Some(PATCH_KEYS))
        }
        ("POST", ["v1", "tasks", _, "messages" | "cancel" | "votes"])
        | ("POST", ["v1", "lines", _, "agent-message"]) => sign(r, "from", me, None),
        ("PATCH", ["v1", "review", "comments", _]) => {
            let b = body(r)?;
            let more = |k: &String| !["status", "note", "from"].contains(&k.as_str());
            if b["status"] != "addressed" || b.as_object().is_some_and(|b| b.keys().any(more)) {
                return Err(owner_only(r));
            }
            sign(r, "from", me, None)
        }
        ("POST", ["v1", "tasks", id, "proofs"])
        | ("POST", ["v1", "tasks", id, "proofs", "capture"])
        | ("POST", ["v1", "tasks", id, "acp-delegations", ..]) => own(id),
        ("POST", ["v1", "organize", "proposals"]) => sign(r, "taskId", me, None),
        _ => Err(owner_only(r)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn tree<const N: usize>(up: [(u32, u32); N]) -> impl Fn(u32) -> Option<u32> {
        let up = HashMap::from(up);
        move |p| up.get(&p).copied()
    }

    const FAR: u32 = 2_000_000_000;

    fn req(method: &str, target: &str, body: &str) -> Request {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        Request {
            method: method.into(),
            path: path.into(),
            query: query
                .split('&')
                .filter_map(|p| p.split_once('='))
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            headers: vec![],
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn a_process_belongs_to_the_task_above_it() {
        let tree = tree([
            (FAR + 3, FAR + 2),
            (FAR + 2, FAR + 1),
            (FAR + 1, 1),
            (FAR + 9, FAR + 8),
            (FAR + 8, 1),
        ]);
        let roots = [(FAR + 1, Acts::Task("T".into()))];
        let who = |p| owner_of(p, &roots, &tree, |_| None);
        assert_eq!(who(FAR + 3).as_deref(), Some("T"));
        assert_eq!(who(FAR + 1).as_deref(), Some("T"));
        assert_eq!(who(FAR + 9), None);
        assert_eq!(who(FAR + 7), None, "unknown is the owner");
    }

    #[test]
    fn an_agent_without_a_task_counts_as_what_is_above_it() {
        let tree = tree([(FAR + 3, FAR + 2), (FAR + 2, FAR + 1), (FAR + 1, 1)]);
        let line = |l: &str| Acts::Line(l.into());
        let of_line = |l: &str| (l == "resumed").then(|| "R".to_string());
        let who = |roots: &[(u32, Acts)]| owner_of(FAR + 3, roots, &tree, of_line);
        let task = (FAR + 1, Acts::Task("T".into()));
        let nested = [(FAR + 2, line("own")), task.clone()];
        assert_eq!(who(&nested).as_deref(), Some("T"));
        assert_eq!(who(&nested[..1]), None);
        let resumed = [(FAR + 2, line("resumed")), task];
        assert_eq!(who(&resumed).as_deref(), Some("R"));
    }

    #[test]
    fn a_loop_in_the_process_table_ends() {
        let tree = tree([(FAR + 1, FAR + 2), (FAR + 2, FAR + 1)]);
        assert_eq!(
            owner_of(FAR + 1, &[(FAR + 5, Acts::Task("T".into()))], &tree, |_| {
                None
            }),
            None
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_background_process_whose_parent_ended_still_belongs_to_the_task() {
        use std::os::unix::process::CommandExt;
        let mut root = std::process::Command::new("sh")
            .args(["-c", "(sleep 20 & echo $!); sleep 20"])
            .stdout(std::process::Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let mut line = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(root.stdout.take().unwrap()),
            &mut line,
        )
        .unwrap();
        let orphan: u32 = line.trim().parse().unwrap();
        let roots = [(root.id(), Acts::Task("T".into()))];
        let found = owner_of(orphan, &roots, |_| None, |_| None);
        unsafe { libc::kill(-(root.id() as i32), libc::SIGKILL) };
        root.wait().unwrap();
        assert_eq!(found.as_deref(), Some("T"));
    }

    #[test]
    fn every_owner_route_is_refused_to_a_task() {
        for (m, t) in [
            ("GET", "/v1/terms/x/io"),
            ("POST", "/v1/terms"),
            ("POST", "/v1/terms/x/kill"),
            ("DELETE", "/v1/terms/x"),
            ("PUT", "/v1/tasks/agent-tasks"),
            ("PUT", "/v1/tasks/auto-organize"),
            ("PUT", "/v1/proofs/pr-images"),
            ("PUT", "/v1/agents/settings"),
            ("DELETE", "/v1/tasks/ME"),
            ("POST", "/v1/tasks/ME/start"),
            ("POST", "/v1/tasks/ME/review"),
            ("POST", "/v1/lines/x/keys"),
            ("POST", "/v1/lines/x/resume"),
            ("POST", "/v1/upgrade"),
            ("POST", "/v1/uninstall"),
            ("POST", "/v1/extensions/x/approve"),
            ("POST", "/v1/acp/sessions"),
            ("POST", "/v1/organize/proposals/P/apply"),
            ("PATCH", "/v1/nowhere"),
            ("PATCH", "/v1/review/comments/R"),
            ("POST", "/v1/hook-events"),
        ] {
            let e = admit("ME", &mut req(m, t, "{}")).unwrap_err();
            assert_eq!(e.0, 403, "{m} {t}");
            assert!(e.1.contains("Do not retry"), "{m} {t}: {}", e.1);
        }
    }

    #[test]
    fn what_a_task_sends_carries_its_own_id() {
        for (m, t, k) in [
            ("POST", "/v1/tasks", "parentId"),
            ("PATCH", "/v1/tasks/T2", "from"),
            ("POST", "/v1/tasks/T2/messages", "from"),
            ("POST", "/v1/tasks/T2/cancel", "from"),
            ("POST", "/v1/tasks/T2/votes", "from"),
            ("POST", "/v1/lines/L/agent-message", "from"),
            ("POST", "/v1/organize/proposals", "taskId"),
        ] {
            let mut r = req(m, t, "");
            admit("ME", &mut r).unwrap();
            let b: Value = serde_json::from_slice(&r.body).unwrap();
            assert_eq!(b[k], "ME", "{m} {t}");
            admit("ME", &mut r).unwrap();
            let forged = json!({k: "OTHER"}).to_string();
            assert_eq!(admit("ME", &mut req(m, t, &forged)).unwrap_err().0, 403);
        }
    }

    #[test]
    fn a_task_reads_as_itself() {
        let mut r = req("GET", "/v1/tasks/T2", "");
        admit("ME", &mut r).unwrap();
        assert_eq!(r.param("from").as_deref(), Some("ME"));
        assert!(admit("ME", &mut req("GET", "/v1/tasks?from=OTHER", "")).is_err());
        let mut r = req("GET", "/v1/tasks/agent-tasks", "");
        admit("ME", &mut r).unwrap();
        assert_eq!(r.param("from"), None);
    }

    #[test]
    fn a_task_answers_a_review_and_leaves_the_threads_to_the_user() {
        let t = "/v1/review/comments/R";
        let mut r = req("PATCH", t, r#"{"status":"addressed","note":"done"}"#);
        admit("ME", &mut r).unwrap();
        let b: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(
            b,
            json!({"status": "addressed", "note": "done", "from": "ME"})
        );
        admit("ME", &mut r).unwrap();
        for b in [
            r#"{"status":"resolved"}"#,
            r#"{"status":"open"}"#,
            r#"{"body":"rewritten"}"#,
            r#"{"status":"addressed","body":"rewritten"}"#,
            r#"{"status":"addressed","from":"OTHER"}"#,
        ] {
            assert_eq!(admit("ME", &mut req("PATCH", t, b)).unwrap_err().0, 403);
        }
    }

    #[test]
    fn a_task_adds_proof_and_sessions_only_to_itself() {
        for t in [
            "proofs",
            "proofs/capture",
            "acp-delegations",
            "acp-delegations/S/cancel",
        ] {
            assert!(admit("ME", &mut req("POST", &format!("/v1/tasks/ME/{t}"), "{}")).is_ok());
            assert!(admit("ME", &mut req("POST", &format!("/v1/tasks/T2/{t}"), "{}")).is_err());
        }
    }

    #[test]
    fn a_task_cannot_set_what_only_the_user_chooses() {
        let quorum = r#"{"title":"x","quorum":{"voters":2}}"#;
        assert_eq!(
            admit("ME", &mut req("POST", "/v1/tasks", quorum))
                .unwrap_err()
                .0,
            403
        );
        let user = r#"{"title":"x","origin":"user"}"#;
        assert_eq!(
            admit("ME", &mut req("POST", "/v1/tasks", user))
                .unwrap_err()
                .0,
            403
        );
        let agent = r#"{"agent":"vibe"}"#;
        assert_eq!(
            admit("ME", &mut req("PATCH", "/v1/tasks/ME", agent))
                .unwrap_err()
                .0,
            403
        );
        let queue = r#"{"status":"auto"}"#;
        assert_eq!(
            admit("ME", &mut req("PATCH", "/v1/tasks/T2", queue))
                .unwrap_err()
                .0,
            403
        );
        let closed = r#"{"status":"completed"}"#;
        assert!(admit("ME", &mut req("PATCH", "/v1/tasks/ME", closed)).is_err());
        let review = r#"{"status":"in_testing"}"#;
        assert!(admit("ME", &mut req("PATCH", "/v1/tasks/ME", review)).is_ok());
        assert!(admit("ME", &mut req("PATCH", "/v1/tasks/T2", review)).is_err());
        assert_eq!(
            admit("ME", &mut req("PATCH", "/v1/tasks/ME", "[]"))
                .unwrap_err()
                .0,
            400
        );
    }
}
