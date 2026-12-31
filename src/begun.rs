use crate::agents::{Agent, Transcript};
use crate::codex::Thread;
use crate::lifecycle::Saved;
use crate::registry::Registry;
use crate::Ctx;
use std::collections::HashSet;

const SLACK_MS: i64 = 2_000;
const COMPARED: usize = 200;

/// The start of a first message, the same whether read from a command, a task or a session.
pub fn opening(text: &str) -> String {
    let clean = crate::naming::clean_prompt(text);
    let clean = clean.as_deref().unwrap_or(text);
    let words = clean.chars().filter(|c| !c.is_whitespace());
    words.take(COMPARED).collect()
}

fn first_said(ctx: &Ctx, agent: &str, session: &str) -> Option<String> {
    let path = crate::activity::find_transcript(
        &ctx.claude_dir,
        &ctx.codex_dir,
        &ctx.gemini_dir,
        agent,
        session,
    )?;
    let said = crate::activity::activity(agent, &path, None)?;
    said["goal"].as_str().map(opening)
}

pub fn of_codex(ctx: &Ctx, t: &Thread) -> Option<String> {
    match &t.first {
        Some(f) => Some(opening(f)),
        None => first_said(ctx, crate::agents::CODEX, &t.id),
    }
}

struct Session {
    id: String,
    opening: Option<String>,
}

// Sessions begun in the folder of a terminal since its agent was started.
fn since(ctx: &Ctx, threads: &[Thread], agent: &Agent, s: &Saved) -> Vec<Session> {
    let here = |cwd: &Option<String>, started: Option<i64>| {
        started.is_some_and(|at| at + SLACK_MS >= s.created_ms)
            && cwd
                .as_deref()
                .is_some_and(|c| crate::util::same_dir(c, &s.cwd))
    };
    let read = |id: String| Session {
        opening: first_said(ctx, agent.id, &id),
        id,
    };
    match agent.transcript {
        Some(Transcript::Codex) => {
            let listed = threads
                .iter()
                .filter(|t| !t.headless && !t.archived && here(&t.cwd, t.started_ms))
                .map(|t| Session {
                    id: t.id.clone(),
                    opening: of_codex(ctx, t),
                });
            let new = crate::codex::written_since(&ctx.codex_dir, s.created_ms)
                .into_iter()
                .filter(|(id, _)| threads.iter().all(|t| t.id != *id))
                .filter(|(_, at)| {
                    at.as_ref()
                        .is_none_or(|(cwd, ms)| here(&Some(cwd.clone()), Some(*ms)))
                })
                .map(|(id, _)| read(id));
            listed.chain(new).collect()
        }
        Some(Transcript::Claude) => crate::claude::transcripts(&ctx.claude_dir)
            .into_iter()
            .filter(|t| !t.headless && here(&t.cwd, t.started_ms))
            .map(|t| read(t.session_id))
            .collect(),
        Some(Transcript::Gemini) => crate::gemini::sessions(&ctx.gemini_dir)
            .into_iter()
            .filter(|t| here(&t.cwd, t.started_ms))
            .map(|t| read(t.id))
            .collect(),
        Some(Transcript::Vibe) => crate::vibe::sessions(&crate::vibe::home())
            .into_iter()
            .filter(|t| !t.archived && here(&t.cwd, t.started_ms))
            .map(|t| read(t.id))
            .collect(),
        None => vec![],
    }
}

fn unmatched(s: &Saved) -> bool {
    s.agent.is_none() && !s.launch.is_empty()
}

fn asked(reg: &Registry, s: &Saved) -> Option<String> {
    if let Some(p) = crate::codex::prompt_of(&s.launch) {
        return Some(opening(p));
    }
    let t = crate::tasks::get(reg, s.task_id.as_deref()?).ok()?;
    Some(opening(&format!("{}\n\n{}", t.title, t.description)))
}

/// Finds the session of each terminal that was not matched with one before the daemon stopped, and
/// takes the prompt out of its command: the agent has it already. Returns the terminals whose agent
/// did begin a session, which must not be started again.
pub fn settle(
    ctx: &Ctx,
    reg: &Registry,
    threads: &[Thread],
    mut saved: Vec<Saved>,
) -> (Vec<Saved>, HashSet<String>) {
    let taken: HashSet<String> = saved.iter().filter_map(|s| s.session.clone()).collect();
    let asks: Vec<Option<String>> = saved
        .iter()
        .map(|s| unmatched(s).then(|| asked(reg, s)).flatten())
        .collect();
    let twin = |saved: &[Saved], i: usize| {
        (0..saved.len()).any(|j| {
            j != i
                && asks[i].is_some()
                && asks[j] == asks[i]
                && crate::util::same_dir(&saved[j].cwd, &saved[i].cwd)
        })
    };
    let twins: Vec<bool> = (0..saved.len()).map(|i| twin(&saved, i)).collect();
    let mut begun = HashSet::new();
    for (i, s) in saved.iter_mut().enumerate() {
        let agent = crate::agents::of_launch_argv(&s.launch);
        let Some(agent) = agent.filter(|_| !crate::agents::chooses_session(&s.launch)) else {
            continue;
        };
        let launch = std::mem::take(&mut s.launch);
        s.launch = crate::agents::without_prompt(&launch);
        if s.agent.is_some() || s.launch.is_empty() {
            continue;
        }
        let told = asks[i].is_some() || s.told;
        if !told {
            continue;
        }
        let mut found = since(ctx, threads, agent, s);
        found.retain(|f| !taken.contains(&f.id));
        let mine = |f: &&Session| asks[i].is_some() && f.opening == asks[i];
        let mine: Vec<String> = found.iter().filter(mine).map(|f| f.id.clone()).collect();
        // Saved by an older version, without the time it was started: nothing is certain.
        let dated = s.created_ms > 0;
        if let ([id], true, false) = (&mine[..], dated, twins[i]) {
            s.flags = s.launch.split_off(1);
            s.launch = vec![];
            s.agent = Some(agent.id.to_string());
            s.session = Some(id.clone());
        } else if !mine.is_empty() || (dated && !found.is_empty()) {
            begun.insert(s.id.clone());
            let choose = crate::agents::choose_session(&s.launch[0], agent, &s.launch[1..]);
            s.launch = choose.unwrap_or_else(|| s.launch.clone());
        }
    }
    (saved, begun)
}
