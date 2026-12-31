use crate::pi::Session;
use crate::registry::HookState;
use crate::{agents, hooks, term, Ctx, Found};
use std::collections::{HashMap, HashSet};

const SLACK_MS: i64 = 2000;

/// An agent whose session files do not say which process writes them.
pub struct Cli {
    pub id: &'static str,
    pub is_session: fn(&[String]) -> bool,
    pub headless: fn(&[String]) -> bool,
    pub flags: fn(&[String]) -> Vec<String>,
    /// Whether a process goes on with the sessions it no longer shows.
    pub several: bool,
}

pub const PI: Cli = Cli {
    id: agents::PI,
    is_session: crate::pi::is_session,
    headless: |_| false,
    flags: crate::pi::launch_flags,
    several: false,
};

pub const MAKI: Cli = Cli {
    id: agents::MAKI,
    is_session: crate::maki::is_session,
    headless: crate::maki::headless,
    flags: crate::maki::launch_flags,
    several: true,
};

struct Running {
    pid: u32,
    argv: Vec<String>,
    start_ms: Option<i64>,
    cwd: Option<String>,
    term: Option<term::Info>,
    session: Option<String>,
}

/// `argv` from the program on, past what runs it when it is a script.
pub fn command(argv: &[String]) -> &[String] {
    let runs = |a: &String| {
        let bin = a.rsplit(['/', '\\']).next().unwrap_or(a);
        ["node", "bun", "sh", "bash", "dash"].contains(&bin.trim_end_matches(".exe"))
    };
    match argv {
        [a, rest @ ..] if runs(a) => rest,
        _ => argv,
    }
}

fn names(argv: &[String], id: &str) -> bool {
    argv.iter()
        .any(|a| a == id || a.split_once('=').is_some_and(|(_, v)| v == id))
}

fn running(ctx: &Ctx, cli: &Cli) -> Vec<Running> {
    let procs: Vec<(u32, Vec<String>)> = ctx
        .probe
        .list()
        .into_iter()
        .filter(|(_, argv)| (cli.is_session)(argv))
        .collect();
    let pids: HashSet<u32> = procs.iter().map(|p| p.0).collect();
    procs
        .into_iter()
        .filter(|(pid, _)| ctx.probe.ppid(*pid).is_none_or(|p| !pids.contains(&p)))
        .map(|(pid, argv)| Running {
            pid,
            argv,
            start_ms: ctx.probe.info(pid).and_then(|i| i.start_ms),
            cwd: ctx.probe.cwd(pid),
            term: term::of_pid(pid, ctx.probe).map(|t| t.info()),
            session: None,
        })
        .collect()
}

/// The sessions of `cli`, each with the process that shows it: the one its hooks name, else the
/// one started with its id, else the one that runs where the session was last written.
pub(crate) fn found(
    ctx: &Ctx,
    cli: &Cli,
    hooks: &HashMap<String, HookState>,
    mut sessions: Vec<Session>,
) -> Vec<Found> {
    let open = hooks
        .values()
        .any(|h| h.pid.is_some() && h.event != "SessionEnd");
    let ours = |i: &term::Info| i.agent.as_deref() == Some(cli.id);
    if sessions.is_empty() && !open && !term::all().iter().any(|t| ours(&t.info())) {
        return vec![];
    }
    let owned = crate::acp::owned_agent_sessions(&ctx.state_dir);
    sessions.sort_by_key(|s| -s.activity_ms);
    let mut procs = running(ctx, cli);
    let mut taken: HashSet<String> = HashSet::new();
    let mut behind: HashSet<String> = HashSet::new();
    for p in &mut procs {
        let own: Vec<_> = hooks
            .iter()
            .filter(|(_, h)| h.pid == Some(p.pid) && h.event != "SessionEnd")
            .filter(|(_, h)| p.start_ms.is_none_or(|s| h.at_ms + SLACK_MS >= s))
            .collect();
        let shown = own.iter().filter(|(_, h)| h.shown_ms.is_some());
        p.session = shown
            .max_by_key(|(_, h)| (h.shown_ms, h.at_ms))
            .map(|(id, _)| id.to_string());
        taken.extend(p.session.clone());
        if cli.several {
            let rest = own.iter().map(|(id, _)| id.to_string());
            behind.extend(rest.filter(|id| p.session.as_ref() != Some(id)));
        }
    }
    taken.extend(behind.iter().cloned());
    for p in procs.iter_mut().filter(|p| p.session.is_none()) {
        let term = p.term.as_ref().filter(|i| ours(i));
        let named = sessions
            .iter()
            .map(|s| &s.id)
            .find(|id| names(&p.argv, id))
            .or(term.and_then(|i| i.session.as_ref()))
            .filter(|id| !taken.contains(*id))
            .cloned();
        taken.extend(named.clone());
        p.session = named;
    }
    for p in procs.iter_mut().filter(|p| p.session.is_none()) {
        let here = |s: &&Session| {
            s.cwd.is_some()
                && s.cwd == p.cwd
                && !taken.contains(&s.id)
                && p.start_ms.is_none_or(|at| s.activity_ms + SLACK_MS >= at)
        };
        p.session = sessions.iter().find(here).map(|s| s.id.clone());
        taken.extend(p.session.clone());
    }
    let mut by_session: HashMap<String, Running> = procs
        .into_iter()
        .filter_map(|mut p| Some((p.session.take()?, p)))
        .collect();
    // The process of an ACP session is bound too, so that no other session gets it.
    sessions.retain(|s| !owned.contains(&s.id));
    by_session.retain(|id, _| !owned.contains(id));
    let mut out: Vec<Found> = sessions
        .into_iter()
        .map(|s| {
            let p = by_session.remove(&s.id);
            let mut f = one(ctx, cli, hooks, p, s);
            if f.alive.is_none() && behind.contains(&f.session_id) {
                f.behind = true;
                f.busy = hooks.get(&f.session_id).is_some_and(|h| h.busy);
                f.busy_known = true;
            }
            f
        })
        .collect();
    // Neither tool writes a file before the first message.
    let begun = by_session.into_iter().map(|(id, p)| {
        let created = p.term.as_ref().map(|t| t.created_ms).or(p.start_ms);
        let s = Session {
            id,
            cwd: p.cwd.clone(),
            started_ms: created,
            activity_ms: created.unwrap_or(0),
            path: Default::default(),
            title: None,
            turn: None,
        };
        one(ctx, cli, hooks, Some(p), s)
    });
    out.extend(begun);
    out
}

fn one(
    ctx: &Ctx,
    cli: &Cli,
    hooks: &HashMap<String, HookState>,
    p: Option<Running>,
    s: Session,
) -> Found {
    let mut f = Found::new(cli.id, s.id.clone());
    let hook = hooks.get(&s.id);
    f.headless = hook.is_some_and(|h| h.event == hooks::HEADLESS);
    f.cwd = s.cwd.unwrap_or_default();
    f.title = s.title;
    f.activity_ms = s
        .activity_ms
        .max(s.started_ms.unwrap_or(0))
        .max(hook.map_or(0, |h| h.at_ms));
    let Some(p) = p else {
        return f;
    };
    f.headless |= (cli.headless)(&p.argv);
    let term = p
        .term
        .as_ref()
        .filter(|i| i.agent.as_deref() == Some(cli.id));
    // Pi leaves nothing but its name on its command line.
    let args = hook
        .filter(|h| h.pid == Some(p.pid))
        .and_then(|h| h.args.clone())
        .or_else(|| {
            let args = command(&p.argv).get(1..)?;
            (!args.is_empty()).then(|| args.to_vec())
        })
        .or_else(|| term.map(|t| t.flags.clone()))
        .unwrap_or_default();
    f.alive = Some((p.pid, (cli.flags)(&args)));
    // A turn that an earlier process left open died with it.
    let own_turn = |at: i64| p.start_ms.is_none_or(|start| at + SLACK_MS >= start);
    let turn = s.turn.map(|t| (t.running && own_turn(t.at_ms), t.at_ms));
    let own = hook.map(|h| (h.busy, h.at_ms)).or(turn);
    let live = p.term.as_ref().and_then(|t| term::get(&t.id));
    let detector = live.as_ref().and_then(|t| t.turn_busy(ctx.now_ms));
    f.busy = match own {
        Some((busy, at)) => {
            let typed = live.as_ref().map_or(0, |t| t.submit_ms());
            term::effective_busy(busy, at, typed, detector)
        }
        None => detector == Some(true),
    };
    f.busy_known = own.is_some() || detector.is_some();
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pi::Turn;
    use crate::procs::{Probe, ProcInfo};

    struct Proc {
        pid: u32,
        parent: Option<u32>,
        argv: &'static str,
        cwd: &'static str,
        start_ms: i64,
    }

    struct Fake(Vec<Proc>);

    impl Fake {
        fn at(&self, pid: u32) -> Option<&Proc> {
            self.0.iter().find(|p| p.pid == pid)
        }
    }

    impl Probe for Fake {
        fn info(&self, pid: u32) -> Option<ProcInfo> {
            self.at(pid).map(|p| ProcInfo {
                start: None,
                argv: vec![],
                start_ms: Some(p.start_ms),
            })
        }
        fn list(&self) -> Vec<(u32, Vec<String>)> {
            let words = |p: &Proc| p.argv.split(' ').map(str::to_string).collect();
            self.0.iter().map(|p| (p.pid, words(p))).collect()
        }
        fn cwd(&self, pid: u32) -> Option<String> {
            self.at(pid).map(|p| p.cwd.to_string())
        }
        fn ppid(&self, pid: u32) -> Option<u32> {
            self.at(pid)?.parent
        }
    }

    fn proc(pid: u32, argv: &'static str, start_ms: i64) -> Proc {
        Proc {
            pid,
            parent: None,
            argv,
            cwd: "/w",
            start_ms,
        }
    }

    fn session(id: &str, activity_ms: i64) -> Session {
        Session {
            id: id.into(),
            cwd: Some("/w".into()),
            started_ms: None,
            activity_ms,
            path: Default::default(),
            title: None,
            turn: Some(Turn {
                running: true,
                at_ms: activity_ms,
            }),
        }
    }

    fn hook(event: &str, pid: u32, at_ms: i64) -> HookState {
        HookState {
            event: event.into(),
            pid: Some(pid),
            at_ms,
            shown_ms: Some(at_ms),
            ..Default::default()
        }
    }

    fn look(
        cli: &Cli,
        procs: Vec<Proc>,
        hooks: &[(&str, HookState)],
        sessions: Vec<Session>,
    ) -> HashMap<String, Found> {
        let probe = Fake(procs);
        let mut ctx = Ctx::from_env(&probe);
        ctx.state_dir = std::env::temp_dir().join(format!("ov-bind-{}", std::process::id()));
        ctx.now_ms = 100_000;
        let hooks = hooks
            .iter()
            .map(|(id, h)| (id.to_string(), h.clone()))
            .collect();
        found(&ctx, cli, &hooks, sessions)
            .into_iter()
            .map(|f| (f.session_id.clone(), f))
            .collect()
    }

    fn pid(f: &HashMap<String, Found>, id: &str) -> Option<u32> {
        f[id].alive.as_ref().map(|a| a.0)
    }

    #[test]
    fn the_hooks_say_which_session_a_process_shows() {
        let hooks = [
            ("old", hook("Stop", 7, 60_000)),
            ("new", hook("SessionStart", 7, 70_000)),
            ("gone", hook("SessionEnd", 7, 80_000)),
        ];
        let sessions = vec![session("old", 90_000), session("gone", 95_000)];
        let f = look(&PI, vec![proc(7, "pi", 50_000)], &hooks, sessions);
        assert_eq!(pid(&f, "new"), Some(7), "a session without a file yet");
        assert_eq!((pid(&f, "old"), pid(&f, "gone")), (None, None));
        assert_eq!(f["new"].cwd, "/w");
    }

    #[test]
    fn a_session_that_goes_on_out_of_sight_does_not_take_the_terminal() {
        let mut back = hook("UserPromptSubmit", 7, 80_000);
        back.busy = true;
        back.shown_ms = Some(60_000);
        let mut never = back.clone();
        never.shown_ms = None;
        let hooks = [
            ("back", back),
            ("never", never),
            ("front", hook("SessionStart", 7, 70_000)),
        ];
        let sessions = || {
            ["back", "never", "front"]
                .map(|id| session(id, 80_000))
                .to_vec()
        };
        let f = look(&MAKI, vec![proc(7, "maki", 50_000)], &hooks, sessions());
        assert_eq!(pid(&f, "front"), Some(7));
        assert!(!f["front"].behind);
        for id in ["back", "never"] {
            assert_eq!(pid(&f, id), None, "{id}");
            assert!(f[id].behind && f[id].busy && f[id].busy_known, "{id}");
        }
        let f = look(&MAKI, vec![], &hooks, sessions());
        assert!(!f["back"].behind && !f["back"].busy);
        let f = look(&PI, vec![proc(7, "pi", 50_000)], &hooks, sessions());
        assert!(
            !f["back"].behind,
            "Pi leaves the session it no longer shows"
        );
    }

    #[test]
    fn a_hook_of_a_process_that_had_the_same_pid_before_is_ignored() {
        let hooks = [("old", hook("Stop", 7, 10_000))];
        let sessions = vec![session("old", 10_000)];
        let f = look(&PI, vec![proc(7, "pi", 50_000)], &hooks, sessions);
        assert_eq!(pid(&f, "old"), None);
    }

    #[test]
    fn without_hooks_a_process_shows_the_session_it_names_or_the_last_one_written_there() {
        let sessions = || {
            vec![
                session("named1", 20_000),
                session("last1", 90_000),
                session("before1", 30_000),
            ]
        };
        let procs = vec![
            proc(1, "maki --yolo --resume named1", 50_000),
            proc(2, "maki -m a/b fix", 50_000),
            proc(3, "maki acp", 50_000),
        ];
        let f = look(&MAKI, procs, &[], sessions());
        assert_eq!((pid(&f, "named1"), pid(&f, "last1")), (Some(1), Some(2)));
        assert_eq!(pid(&f, "before1"), None);
        assert_eq!(f["named1"].alive.as_ref().unwrap().1, ["--yolo"]);
        assert_eq!(f["last1"].alive.as_ref().unwrap().1, ["-m", "a/b"]);
        assert!(f["last1"].busy && f["last1"].busy_known);
    }

    #[test]
    fn a_turn_cut_by_the_end_of_an_earlier_process_is_over() {
        let procs = || vec![proc(1, "maki --resume cut1", 50_000)];
        let busy = |at: i64| look(&MAKI, procs(), &[], vec![session("cut1", at)])["cut1"].busy;
        assert!(!busy(20_000));
        assert!(busy(60_000));
    }

    #[test]
    fn the_flags_of_pi_come_from_its_extension() {
        let mut h = hook("Stop", 7, 60_000);
        h.args = Some(vec!["--tools".into(), "read".into()]);
        let f = look(
            &PI,
            vec![proc(7, "pi", 50_000)],
            &[("s", h)],
            vec![session("s", 60_000)],
        );
        assert_eq!(f["s"].alive.as_ref().unwrap().1, ["--tools", "read"]);
        assert!(!f["s"].busy, "its hook says that the turn is over");
    }

    #[test]
    fn a_run_no_one_can_type_in_is_headless() {
        let hooks = [("sub", hook(hooks::HEADLESS, 8, 60_000))];
        let mut child = proc(9, "pi", 55_000);
        child.parent = Some(7);
        let procs = vec![proc(7, "pi", 50_000), proc(8, "pi", 55_000), child];
        let f = look(&PI, procs, &hooks, vec![session("main", 70_000)]);
        assert!(f["sub"].headless && !f["main"].headless);
        assert_eq!(pid(&f, "main"), Some(7));
        let f = look(
            &MAKI,
            vec![proc(1, "maki -p hello", 50_000)],
            &[],
            vec![session("s", 60_000)],
        );
        assert!(f["s"].headless);
    }

    #[test]
    fn nothing_is_probed_when_the_agent_has_no_session() {
        struct Never;
        impl Probe for Never {
            fn info(&self, _: u32) -> Option<ProcInfo> {
                panic!("probed")
            }
            fn list(&self) -> Vec<(u32, Vec<String>)> {
                panic!("listed")
            }
            fn cwd(&self, _: u32) -> Option<String> {
                panic!("probed")
            }
        }
        let ctx = Ctx::from_env(&Never);
        assert!(found(&ctx, &PI, &HashMap::new(), vec![]).is_empty());
    }
}
