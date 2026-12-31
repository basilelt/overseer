use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
    pub unknown: bool,
}

fn check(name: &'static str, ok: bool, detail: impl Into<String>) -> Check {
    Check {
        name,
        ok,
        detail: if ok { String::new() } else { detail.into() },
        unknown: false,
    }
}

fn check_unknown(name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        ok: false,
        detail: detail.into(),
        unknown: true,
    }
}

#[derive(Default, Clone)]
pub struct HoldInput {
    pub agent: String,
    pub alive: bool,
    pub busy: Option<bool>,
    pub last_event: Option<String>,
    pub pane: Option<String>,
    pub term: Option<String>,
    pub screen: Option<String>,
    pub children: Vec<Vec<String>>,
    pub mcp_hints: Vec<String>,
    pub subagents: i64,
    pub tasks: i64,
    pub pinned: bool,
    pub needs_input: bool,
    pub duplicate: bool,
}

pub fn alive(alive: bool, duplicate: bool) -> Check {
    if duplicate {
        return check("alive", false, "two live processes share this session id");
    }
    check("alive", alive, "no live agent process for this line")
}

pub fn in_tmux(pane: Option<&str>, term: Option<&str>) -> Check {
    check(
        "inTmux",
        pane.is_some() || term.is_some(),
        "agent is neither in a tmux pane nor in an Overseer terminal",
    )
}

pub fn at_prompt(busy: Option<bool>, last_event: Option<&str>) -> Check {
    match busy {
        None => check(
            "atPrompt",
            false,
            "turn state unknown (no hook event or status)",
        ),
        Some(true) => check("atPrompt", false, "agent is mid-turn"),
        Some(false) => check(
            "atPrompt",
            last_event != Some("UserPromptSubmit"),
            "agent is mid-turn",
        ),
    }
}

pub fn not_pinned(pinned: bool) -> Check {
    check("notPinned", !pinned, "line is pinned")
}

pub fn not_needs_input(needs_input: bool) -> Check {
    check("notNeedsInput", !needs_input, "agent is waiting for you")
}

pub fn is_tool_child(argv: &[String]) -> bool {
    argv.iter().any(|a| a.contains("shell-snapshots"))
}

pub fn is_mcp_child(argv: &[String], hints: &[String]) -> bool {
    let joined = argv.join(" ");
    let lower = joined.to_ascii_lowercase();
    lower.contains("mcp")
        || hints
            .iter()
            .any(|h| !h.is_empty() && joined.contains(h.as_str()))
}

pub fn no_tool_running(
    children: &[Vec<String>],
    hints: &[String],
    subagents: i64,
    tasks: i64,
) -> Check {
    if subagents > 0 {
        return check("noToolRunning", false, "a subagent is running");
    }
    if tasks > 0 {
        return check("noToolRunning", false, "a background task is running");
    }
    for c in children {
        if is_tool_child(c) {
            return check("noToolRunning", false, "a tool subprocess is running");
        }
        if !is_mcp_child(c, hints) {
            let name = c
                .first()
                .map(|a| a.rsplit('/').next().unwrap_or(a))
                .unwrap_or("?");
            return check(
                "noToolRunning",
                false,
                format!("unknown child process '{name}' is running"),
            );
        }
    }
    check("noToolRunning", true, "")
}

#[derive(Clone, Copy, PartialEq)]
struct Cell {
    c: char,
    dim: bool,
    inverse: bool,
}

/// What tells a hint from typed text on a drawn screen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Look {
    pub dim: bool,
    pub inverse: bool,
}

impl Look {
    pub const PLAIN: Look = Look {
        dim: false,
        inverse: false,
    };

    pub fn sgr(&mut self, params: &str) {
        sgr_dim(params, &mut self.dim);
        sgr_inverse(params, &mut self.inverse);
    }
}

fn sgr_dim(params: &str, dim: &mut bool) {
    let ps: Vec<u32> = params.split(';').map(|p| p.parse().unwrap_or(0)).collect();
    let mut i = 0;
    while i < ps.len() {
        match ps[i] {
            0 | 22 | 39 => *dim = false,
            2 | 90 => *dim = true,
            30..=37 | 91..=97 => *dim = false,
            38 if ps.get(i + 1) == Some(&5) => {
                let n = ps.get(i + 2).copied().unwrap_or(0);
                *dim = n == 8 || (237..=250).contains(&n);
                i += 2;
            }
            38 if ps.get(i + 1) == Some(&2) => {
                let (r, g, b) = (
                    ps.get(i + 2).copied().unwrap_or(0),
                    ps.get(i + 3).copied().unwrap_or(0),
                    ps.get(i + 4).copied().unwrap_or(0),
                );
                *dim = r == g && g == b && (60..170).contains(&r);
                i += 4;
            }
            _ => {}
        }
        i += 1;
    }
}

fn sgr_inverse(params: &str, on: &mut bool) {
    let mut ps = params.split(';');
    while let Some(p) = ps.next() {
        match p {
            "" | "0" | "27" => *on = false,
            "7" => *on = true,
            "38" | "48" | "58" => {
                let skip = if ps.next() == Some("5") { 1 } else { 3 };
                ps.by_ref().take(skip).for_each(drop);
            }
            _ => {}
        }
    }
}

fn cells(screen: &str) -> Vec<Vec<Cell>> {
    let mut lines = vec![];
    let mut cur = vec![];
    let mut look = Look::PLAIN;
    let mut it = screen.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => match it.next() {
                Some('[') => {
                    let mut params = String::new();
                    for d in it.by_ref() {
                        if ('\x40'..='\x7e').contains(&d) {
                            if d == 'm' {
                                look.sgr(&params);
                            }
                            break;
                        }
                        params.push(d);
                    }
                }
                Some(']') => {
                    while let Some(d) = it.next() {
                        if d == '\x07' || (d == '\x1b' && it.peek() == Some(&'\\')) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\n' => lines.push(std::mem::take(&mut cur)),
            '\r' => {}
            c => cur.push(Cell {
                c,
                dim: look.dim,
                inverse: look.inverse,
            }),
        }
    }
    lines.push(cur);
    lines
}

const MARKERS: &[char] = &['>', '❯', '›'];
const BOX: &[char] = &['│', '┃', '|', '╭', '╮', '╰', '╯', '▌'];

fn trim_box(l: &[Cell]) -> &[Cell] {
    let mut s = 0;
    let mut e = l.len();
    while s < e && (l[s].c.is_whitespace() || BOX.contains(&l[s].c)) {
        s += 1;
    }
    while e > s && (l[e - 1].c.is_whitespace() || BOX.contains(&l[e - 1].c)) {
        e -= 1;
    }
    &l[s..e]
}

fn is_rule(l: &[Cell]) -> bool {
    let t = trim_box(l);
    t.len() >= 10 && t.iter().all(|c| matches!(c.c, '─' | '━' | '-' | '╌' | '═'))
}

fn prompt_input(screen: &str) -> Result<String, &'static str> {
    typed_text(screen, false, MARKERS, 15, &|_| false)
}

// Codex draws no line under its input box: with `skip_footer`, the lines after the last blank
// one are its footer and not typed text.
fn typed_text(
    screen: &str,
    skip_footer: bool,
    markers: &[char],
    height: usize,
    quoted: &dyn Fn(&str) -> bool,
) -> Result<String, &'static str> {
    let lines = cells(screen);
    let last = lines.iter().rposition(|l| !trim_box(l).is_empty());
    let Some(last) = last else {
        return Err("prompt not found on screen");
    };
    let from = last.saturating_sub(height);
    let prompt = (from..=last).rev().find(|&i| {
        let t = trim_box(&lines[i]);
        let dim_codex_composer = t.first().is_some_and(|c| c.c == '›')
            && t.iter()
                .map(|c| c.c)
                .collect::<String>()
                .contains("Ask Codex to do anything");
        !t.is_empty()
            && markers.contains(&t[0].c)
            // Claude's footer says "! for bash mode": the input is the line between the rules.
            && (t[0].c != '!'
                || i > 0
                    && is_rule(&lines[i - 1])
                    && lines[i + 1..].iter().any(|l| is_rule(l)))
            // Codex renders its idle composer marker in dim gray. Accept that style
            // only with Codex's empty-composer placeholder; typed text remains guarded below.
            && (!t[0].dim || dim_codex_composer)
            && t.get(1)
                .is_none_or(|c| c.c.is_whitespace() || c.c == '\u{a0}')
            && !quoted(&t.iter().map(|c| c.c).collect::<String>())
    });
    let Some(p) = prompt else {
        return Err("prompt not found on screen");
    };
    let mut rest: Vec<Cell> = trim_box(&lines[p])[1..].to_vec();
    let end = match skip_footer && trim_box(&lines[p])[0].c == '›' {
        true => (p + 1..=last)
            .rev()
            .find(|&i| trim_box(&lines[i]).is_empty())
            .map_or(last, |i| i - 1),
        false => last,
    };
    for l in &lines[p + 1..=end] {
        if is_rule(l) {
            break;
        }
        rest.extend_from_slice(trim_box(l));
    }
    // The cursor stands on the first letter of a hint: one inverse cell with dim text behind it.
    let on_hint = |i: usize| {
        let before = i.checked_sub(1).is_some_and(|b| rest[b].inverse);
        rest[i].inverse && !before && rest.get(i + 1).is_some_and(|n| n.dim && !n.inverse)
    };
    Ok((0..rest.len())
        .filter(|&i| !rest[i].dim && !on_hint(i))
        .map(|i| rest[i])
        .map(|c| if c.c == '\u{a0}' { ' ' } else { c.c })
        .collect::<String>()
        .trim()
        .to_string())
}

fn between_rules(screen: &str) -> Result<String, &'static str> {
    framed(screen).ok_or("prompt not found on screen")
}

pub fn has_framed_box(agent: &str) -> bool {
    [crate::agents::PI, crate::agents::MAKI].contains(&agent)
}

/// What is typed in Pi and Maki: they draw their input box as the lines between two rules, with no
/// marker or a grey one.
pub fn framed(screen: &str) -> Option<String> {
    let lines = cells(screen);
    let mut rules = (0..lines.len()).rev().filter(|&i| is_rule(&lines[i]));
    let (end, start) = (rules.next()?, rules.next()?);
    let below = lines[end + 1..].iter().filter(|l| !trim_box(l).is_empty());
    if below.count() > 5 {
        return None;
    }
    let typed: String = lines[start + 1..end]
        .iter()
        .flat_map(|l| trim_box(l))
        .map(|c| c.c)
        .collect();
    let typed = typed.trim();
    let typed = typed.strip_prefix('❯').unwrap_or(typed).trim();
    // Maki writes in a light grey, so only its words tell its hint from a draft.
    let hint = typed.starts_with("Ask maki to ") && typed.ends_with("...");
    Some(if hint { "" } else { typed }.to_string())
}

pub fn input_text(screen: &str) -> Option<String> {
    typed_text(screen, true, MARKERS, 15, &|_| false).ok()
}

// Like `input_text`, for a box as tall as the screen that holds a text with quoted lines:
// a line of that text that starts with a marker ("> code") is not the prompt.
pub fn box_text(screen: &str, tall: bool, quoted: &dyn Fn(&str) -> bool) -> Option<String> {
    let height = if tall { usize::MAX } else { 15 };
    typed_text(screen, true, MARKERS, height, quoted).ok()
}

pub fn shell_text(screen: &str) -> Option<String> {
    typed_text(screen, true, &['!'], 15, &|_| false).ok()
}

pub fn above_footer(screen: &str) -> Vec<String> {
    let lines = cells(screen);
    let Some(last) = lines.iter().rposition(|l| !trim_box(l).is_empty()) else {
        return vec![];
    };
    let text = |end: usize| {
        lines[..end]
            .iter()
            .flat_map(|l| trim_box(l).iter().map(|c| c.c))
            .collect::<String>()
    };
    let rule = lines[..=last].iter().rposition(|l| is_rule(l));
    let gap = lines[..=last].iter().rposition(|l| trim_box(l).is_empty());
    [rule, gap.filter(|_| rule.is_none()), Some(last + 1)]
        .into_iter()
        .flatten()
        .map(text)
        .collect()
}

pub fn is_marker(c: char) -> bool {
    MARKERS.contains(&c)
}

// For each marker line: the text up to the next one, and all the text from it.
pub fn echoes(screen: &str) -> Vec<(String, String)> {
    let lines = cells(screen);
    let starts: Vec<usize> = (0..lines.len())
        .filter(|&i| {
            let t = trim_box(&lines[i]);
            t.first().is_some_and(|c| MARKERS.contains(&c.c))
                && t.get(1).is_some_and(|c| c.c.is_whitespace())
        })
        .collect();
    let text = |from: usize, to: usize| {
        lines[from..to]
            .iter()
            .flat_map(|l| trim_box(l).iter().map(|c| c.c).chain([' ']))
            .skip(1)
            .collect::<String>()
    };
    starts
        .iter()
        .enumerate()
        .map(|(n, &i)| {
            let next = starts.get(n + 1).copied().unwrap_or(lines.len());
            (text(i, next), text(i, lines.len()))
        })
        .collect()
}

pub fn plain_text(screen: &str) -> String {
    cells(screen)
        .iter()
        .flat_map(|l| trim_box(l).iter().map(|c| c.c))
        .collect()
}

pub fn numbered(text: &str) -> bool {
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    (1..3).contains(&digits) && text[digits..].starts_with(['.', ')'])
}

/// A numbered list of choices the agent waits on. A numbered line above the input box is an
/// earlier message, so only the last line with a marker counts.
pub fn menu_open(screen: &str) -> bool {
    let lines = cells(screen);
    let Some(last) = lines.iter().rposition(|l| !trim_box(l).is_empty()) else {
        return false;
    };
    let near = &lines[last.saturating_sub(20)..=last];
    let text = |l: &[Cell]| trim_box(l).iter().map(|c| c.c).collect::<String>();
    let chosen = |l: &Vec<Cell>, marks: &[char]| {
        text(l)
            .strip_prefix(marks)
            .is_some_and(|rest| numbered(rest.trim_start()))
    };
    let framed = |l: &Vec<Cell>| {
        l.iter()
            .find(|c| !c.c.is_whitespace())
            .is_some_and(|c| BOX.contains(&c.c))
    };
    let marked = near.iter().rev().find(|l| {
        let t = trim_box(l);
        t.first().is_some_and(|c| MARKERS.contains(&c.c))
            && t.get(1).is_none_or(|c| c.c.is_whitespace())
    });
    marked.is_some_and(|l| chosen(l, &['❯', '›']))
        || near.iter().any(|l| framed(l) && chosen(l, &['●']))
        || near.iter().rev().take(12).any(|l| {
            let t = text(l).to_lowercase();
            t.contains("allow once") && (t.contains("reject") || t.contains("deny"))
        })
}

/// Whether the last prompt on the screen is an input box, drawn under a rule, with nothing in it.
pub fn empty_box(screen: &str) -> bool {
    let lines = cells(screen);
    let prompt = lines
        .iter()
        .rposition(|l| trim_box(l).first().is_some_and(|c| MARKERS.contains(&c.c)));
    prompt.is_some_and(|i| i > 0 && is_rule(&lines[i - 1]))
        && input_text(screen).as_deref() == Some("")
}

/// A list of choices with the cursor on one of them: another choice sits right above or under it.
/// An input box holds a dim hint, or text between two rules.
pub fn choice_open(screen: &str) -> bool {
    let lines = cells(screen);
    let shown = (0..lines.len())
        .rev()
        .filter(|&i| !trim_box(&lines[i]).is_empty());
    let marked = shown
        .take(12)
        .find(|&i| MARKERS.contains(&trim_box(&lines[i])[0].c));
    let Some(at) = marked else {
        return false;
    };
    let start = |l: &[Cell]| {
        l.iter()
            .position(|c| !c.c.is_whitespace() && !BOX.contains(&c.c))
    };
    let text = |l: &[Cell]| trim_box(l).iter().map(|c| c.c).collect::<String>();
    let Some(marker) = start(&lines[at]) else {
        return false;
    };
    let after = &lines[at][marker + 1..];
    let Some(gap) = start(after) else {
        return false;
    };
    if trim_box(after).iter().all(|c| c.dim || c.c.is_whitespace()) {
        return false;
    }
    let col = marker + 1 + gap;
    if numbered(&text(after)) {
        let listed = |l: &&Vec<Cell>| start(l) == Some(col) && numbered(&text(l));
        // A choice can go on under its first line, further in.
        let same = |l: &&Vec<Cell>| start(l).is_none_or(|c| c >= col);
        let above = lines[..at].iter().rev().take(12).take_while(same);
        let below = lines[at + 1..].iter().take(12).take_while(same);
        return above.chain(below).any(|l| listed(&l));
    }
    // Codex numbers its choices: without a number this is its input box, and a draft goes on under it.
    let boxed = at > 0 && is_rule(&lines[at - 1]) && lines[at + 1..].iter().any(|l| is_rule(l));
    if boxed || lines[at][marker].c == '›' {
        return false;
    }
    let sibling = |l: &Vec<Cell>| start(l) == Some(col) && !numbered(&text(l));
    lines.get(at + 1).is_some_and(sibling) || at > 0 && sibling(&lines[at - 1])
}

/// A trust question that ends the screen.
pub fn trust_open(screen: &str) -> bool {
    let text: Vec<String> = cells(screen)
        .iter()
        .map(|l| trim_box(l).iter().map(|c| c.c).collect::<String>())
        .filter(|l| !l.is_empty())
        .collect();
    text.iter()
        .rev()
        .take(4)
        .any(|l| l.to_ascii_lowercase().contains("do you trust"))
}

pub fn input_empty(screen: Option<&str>) -> Check {
    box_empty(screen, prompt_input)
}

fn box_empty(screen: Option<&str>, typed: impl Fn(&str) -> Result<String, &'static str>) -> Check {
    let Some(screen) = screen else {
        return check_unknown("inputEmpty", "terminal content unavailable");
    };
    match typed(screen) {
        Ok(typed) => check("inputEmpty", typed.is_empty(), "input box is not empty"),
        Err(e) => check_unknown("inputEmpty", e),
    }
}

fn harness_child(agent: &str, argv: &[String]) -> bool {
    agent == crate::agents::VIBE
        && argv
            .first()
            .is_some_and(|a| a.rsplit('/').next() == Some("vibe-app-server"))
}

pub fn evaluate(i: &HoldInput) -> Vec<Check> {
    let children: Vec<Vec<String>> = i
        .children
        .iter()
        .filter(|c| !harness_child(&i.agent, c))
        .cloned()
        .collect();
    vec![
        alive(i.alive, i.duplicate),
        in_tmux(i.pane.as_deref(), i.term.as_deref()),
        at_prompt(i.busy, i.last_event.as_deref()),
        box_empty(
            i.screen.as_deref(),
            match has_framed_box(&i.agent) {
                true => between_rules,
                false => prompt_input,
            },
        ),
        no_tool_running(&children, &i.mcp_hints, i.subagents, i.tasks),
        not_pinned(i.pinned),
        not_needs_input(i.needs_input),
    ]
}

pub fn to_json(checks: &[Check]) -> Value {
    let mut m = serde_json::Map::new();
    for c in checks {
        let mut v = json!({ "ok": c.ok });
        if !c.ok {
            v["detail"] = json!(c.detail);
            if c.unknown {
                v["unknown"] = json!(true);
            }
        }
        m.insert(c.name.to_string(), v);
    }
    Value::Object(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    const RULE: &str = "────────────────────────────────────";

    #[test]
    fn a_hint_with_the_cursor_on_its_first_letter_is_not_typed_text() {
        let rule = "─".repeat(40);
        let screen = |t: &str| format!("{rule}\n❯ {t}\n{rule}\n  ? for shortcuts");
        for (shown, typed) in [
            ("\x1b[7mT\x1b[27m\x1b[2mry \"fix lint errors\"\x1b[22m", ""),
            ("\x1b[7mT\x1b[0m\x1b[2mry \"fix lint errors\"\x1b[0m", ""),
            ("\x1b[7m \x1b[27m", ""),
            ("fix\x1b[7m \x1b[27m", "fix"),
            ("fi\x1b[7mx\x1b[27m the login", "fix the login"),
            ("fix\x1b[7m \x1b[27m\x1b[2mthe login\x1b[22m", "fix"),
            ("fix t\x1b[7mh\x1b[27m\x1b[2me login\x1b[22m", "fix t"),
            ("\x1b[7mpicked\x1b[27m\x1b[2m rest\x1b[22m", "picked"),
        ] {
            let got = input_text(&screen(shown));
            assert_eq!(got.as_deref(), Some(typed), "{shown:?}");
        }
    }

    #[test]
    fn the_box_of_pi_and_maki_is_what_stands_between_the_last_two_rules() {
        let rule = "─".repeat(40);
        let pi = |t: &str| format!("answer\n\n{rule}\n{t}\n{rule}\n~/w (main)\n1.2%/100k\n");
        let maki = |t: &str| {
            format!("{rule}\nold\n{rule}\nanswer\n{rule}\n\x1b[38;5;241m❯ \x1b[0m{t}\n{rule}\n [BUILD]\n")
        };
        let check = |agent: &str, screen: &str| {
            let i = HoldInput {
                agent: agent.into(),
                screen: Some(screen.into()),
                ..Default::default()
            };
            let mut all = evaluate(&i).into_iter();
            let c = all.find(|c| c.name == "inputEmpty").unwrap();
            (c.ok, c.unknown)
        };
        assert_eq!(check("pi", &pi("\x1b[7m \x1b[0m")), (true, false));
        assert_eq!(check("pi", &pi("fix\nthis\x1b[7m \x1b[0m")), (false, false));
        assert_eq!(check("maki", &maki("")), (true, false));
        let grey = |t: &str| maki(&format!("\x1b[38;5;250m{t}"));
        assert_eq!(check("maki", &grey("half typed")), (false, false));
        assert_eq!(
            check("maki", &maki("Ask maki to \x1b[3mtidy up\x1b[0m...")),
            (true, false)
        );
        assert_eq!(check("pi", "no box here"), (false, true));
        assert_eq!(check("claude", &pi("")), (false, true));
    }

    #[test]
    fn near_black_text_is_a_draft_and_grey_text_is_a_hint() {
        let typed = |sgr: &str| input_text(&format!("❯ \x1b[{sgr}mdelete it\x1b[39m")).unwrap();
        for sgr in ["38;2;0;0;0", "38;5;232", "38;2;255;255;255", "30"] {
            assert_eq!(typed(sgr), "delete it", "{sgr}");
        }
        for sgr in ["38;2;153;153;153", "38;5;244", "2", "90"] {
            assert_eq!(typed(sgr), "", "{sgr}");
        }
    }

    #[test]
    fn a_numbered_message_above_the_input_box_is_not_a_menu() {
        assert!(!menu_open(
            "❯ 1. fix the login\n  2. add a test\n\n● Done\n\n❯ \n"
        ));
        assert!(!menu_open("❯ 1. fix the login\n\n > Type your message"));
        assert!(menu_open("❯ earlier\n● ok\nProceed?\n❯ 1. Yes\n  2. No\n"));
        assert!(menu_open(" Allow once   Allow always   Reject\n"));
        assert!(!menu_open("we allow once per day\n❯ "));
    }

    #[test]
    fn a_numbered_choice_under_the_cursor_is_an_open_menu() {
        assert!(menu_open("Allow this?\n│ ● 1. Allow once │\n│   2. No │"));
        assert!(menu_open("Do you want to proceed?\n❯ 1. Yes\n  2. No\n\n"));
        assert!(!menu_open("> 1. quoted item\n> "));
        assert!(!menu_open("● Done\n❯ fix 1. first\n"));
        assert!(!menu_open(
            "● 1. The first point of an answer\n  2. The second\n"
        ));
        assert!(!menu_open(""));
        let old = format!("❯ 1. Yes\n{}", "line\n".repeat(30));
        assert!(!menu_open(&old));
    }

    #[test]
    fn an_input_box_is_not_a_list_of_choices() {
        for idle in [
            "• Done\n\n› \x1b[2mAsk Codex to do anything\x1b[0m\n\n  gpt-5 · 97% left\n"
                .to_string(),
            "Done\n\n› half typed\n\n  gpt-5 · 97% left\n".into(),
            "Done\n\n› also check the tests and\n  the docs\n\n  gpt-5 · 97% left\n".into(),
            "Done\n> \x1b[2mType a message\x1b[0m\n  ? for help\n".into(),
            format!("Done\n{RULE}\n> also check the tests and\n  the docs\n{RULE}\n"),
            String::new(),
        ] {
            assert!(!choice_open(&idle), "{idle}");
        }
        assert!(choice_open("Go?\n> Yes, go on\n  No\n"));
        assert!(choice_open("Go?\n  Yes\n> No\n\n  esc Cancel\n"));
        assert!(choice_open("Go?\n│ > 1. Yes │\n│   2. No  │\n"));
        for asks in [
            "Go?\n> 1. Yes, and always allow commands\n     that start with git\n  2. No\n".to_string(),
            "Go?\n  1. Yes\n  2. Yes, and always allow commands\n     that start with git\n> 3. No\n".into(),
            "Log in\n> 1. Google\n     Opens the browser\n\n  2. API key\n".into(),
            format!("Go?\n{RULE}\n> 1. Yes\n  2. No\n{RULE}\n  esc Cancel\n"),
        ] {
            assert!(choice_open(&asks), "{asks}");
        }
        assert!(!choice_open("1. one\n2. two\n> 1. a quoted point\nDone\n"));
    }

    #[test]
    fn empty_prompt_passes() {
        let screen = format!(
            "answer text\n> quoted line in output\n{RULE}\n❯ \n{RULE}\n  ? for shortcuts\n\n"
        );
        assert!(input_empty(Some(&screen)).ok);
        assert!(input_empty(Some(&format!("{RULE}\n│ > \u{a0}  │\n{RULE}"))).ok);
        let boxed = "╭──────────────────────╮\n│ >                    │\n╰──────────────────────╯\n  status line";
        assert!(input_empty(Some(boxed)).ok);
    }

    #[test]
    fn claude_2_1_layout_with_status_lines() {
        let screen = format!(
            "● done\n\n{RULE}\n❯ \n{RULE}\n  [model] | [ctx] | xxx 1.2 | 5h 10%\n  ⏵⏵ accept edits on (shift+tab to cycle) · ← for agents\n{:>60}\n",
            "/ide"
        );
        assert!(input_empty(Some(&screen)).ok);
        let typed = screen.replace("❯ \n", "❯ fix the build\n");
        assert!(!input_empty(Some(&typed)).ok);
    }

    #[test]
    fn typed_text_refuses() {
        let screen = format!("{RULE}\n❯ half typed\n{RULE}\n  ? for shortcuts");
        let c = input_empty(Some(&screen));
        assert!(!c.ok);
        assert_eq!(c.detail, "input box is not empty");
        let multi = format!("{RULE}\n> \n  second line typed\n{RULE}");
        assert!(!input_empty(Some(&multi)).ok);
    }

    #[test]
    fn dim_placeholder_counts_as_empty() {
        let screen = format!("{RULE}\n❯ \x1b[2mTry \"fix lint errors\"\x1b[0m\n{RULE}");
        assert!(input_empty(Some(&screen)).ok);
        let gray = format!("{RULE}\n❯ \x1b[38;5;244msuggestion\x1b[39m\n{RULE}");
        assert!(input_empty(Some(&gray)).ok);
        let typed = format!("{RULE}\n❯ \x1b[2mhint\x1b[0m typed\n{RULE}");
        assert!(!input_empty(Some(&typed)).ok);
    }

    #[test]
    fn unknown_screen_refuses() {
        assert!(!input_empty(None).ok);
        assert!(!input_empty(Some("")).ok);
        assert!(!input_empty(Some("Do you want to proceed?\n 1. Yes\n 2. No")).ok);
        assert!(!input_empty(Some("$ ")).ok);
    }

    #[test]
    fn unreadable_input_is_marked_unknown_but_typed_text_is_not() {
        for c in [
            input_empty(None),
            input_empty(Some("")),
            input_empty(Some("$ ")),
            input_empty(Some("Do you want to proceed?\n 1. Yes\n 2. No")),
        ] {
            assert!(!c.ok && c.unknown, "{c:?}");
        }
        let typed = input_empty(Some(&format!("{RULE}\n❯ half typed\n{RULE}")));
        assert!(!typed.ok && !typed.unknown, "{typed:?}");
        assert_eq!(typed.detail, "input box is not empty");
        let ok = input_empty(Some(&format!("{RULE}\n❯ \n{RULE}")));
        assert!(ok.ok && !ok.unknown, "{ok:?}");
        let j = to_json(&[typed]);
        assert_eq!(j["inputEmpty"]["ok"], false);
        assert!(j["inputEmpty"]["unknown"].is_null(), "{j}");
        let j = to_json(&[input_empty(Some("$ "))]);
        assert_eq!(j["inputEmpty"]["unknown"], true, "{j}");
    }

    #[test]
    fn codex_prompt() {
        assert!(!input_empty(Some("› \n\n  ⏎ send")).ok);
        assert!(input_empty(Some("output\n› ")).ok);
        assert!(!input_empty(Some("output\n› typed")).ok);
        let footer = "\x1b[38;5;244m  ? for shortcuts\x1b[0m";
        assert!(!input_empty(Some(&format!("output\n\x1b[38;5;244m›\x1b[0m\n{footer}"))).ok);
        assert!(
            input_empty(Some(&format!(
                "output\n\x1b[38;5;244m›\x1b[0m \x1b[2mAsk Codex to do anything\x1b[0m\n{footer}"
            )))
            .ok
        );
        assert!(
            !input_empty(Some(&format!(
                "output\n\x1b[38;5;244m›\x1b[0m typed\n{footer}"
            )))
            .ok
        );
        assert!(
            !input_empty(Some(&format!(
                "output\n{footer}\n\x1b[38;5;244m›\x1b[0m \x1b[2mAsk Codex to do anything\x1b[0m typed"
            )))
            .ok
        );
    }

    #[test]
    fn the_codex_footer_is_not_typed_text() {
        let read = |s: &str| input_text(s).unwrap();
        assert_eq!(read("output\n› \x1b[2mAsk Codex to do anything\x1b[0m\n\n  \x1b[35mgpt-5\x1b[0m · 97% left"), "");
        assert_eq!(
            read("output\n› fix\n  it\n\n  now\n\n  gpt-5 · 97% left"),
            "fixitnow"
        );
        assert_eq!(read("output\n› typed"), "typed");
        assert_eq!(
            read(&format!("❯ typed\n\nmore\n{RULE}\n  footer")),
            "typedmore"
        );
    }

    #[test]
    fn mid_turn_refuses() {
        assert!(at_prompt(Some(false), Some("Stop")).ok);
        assert!(!at_prompt(Some(true), Some("Stop")).ok);
        assert!(!at_prompt(Some(false), Some("UserPromptSubmit")).ok);
        assert!(!at_prompt(None, None).ok);
        assert_eq!(at_prompt(Some(true), None).detail, "agent is mid-turn");
    }

    #[test]
    fn running_tool_refuses() {
        let tool = s(&[
            "/bin/zsh",
            "-c",
            "source ~/.claude/shell-snapshots/snapshot-zsh-1.sh && npm test",
        ]);
        let mcp = s(&["node", "/x/server-filesystem-mcp/index.js"]);
        let custom = s(&["/opt/tools/linear-server", "--stdio"]);
        assert!(no_tool_running(&[], &[], 0, 0).ok);
        assert!(no_tool_running(std::slice::from_ref(&mcp), &[], 0, 0).ok);
        assert!(!no_tool_running(&[mcp.clone(), tool], &[], 0, 0).ok);
        assert!(!no_tool_running(std::slice::from_ref(&custom), &[], 0, 0).ok);
        assert!(no_tool_running(&[custom], &s(&["linear-server"]), 0, 0).ok);
        assert_eq!(
            no_tool_running(&[], &[], 1, 0).detail,
            "a subagent is running"
        );
        assert_eq!(
            no_tool_running(&[], &[], 0, 2).detail,
            "a background task is running"
        );
    }

    #[test]
    fn pinned_and_needs_input_refuse() {
        assert!(not_pinned(false).ok);
        assert_eq!(not_pinned(true).detail, "line is pinned");
        assert!(not_needs_input(false).ok);
        assert!(!not_needs_input(true).ok);
        assert!(!alive(true, true).ok);
        assert!(!alive(false, false).ok);
        assert!(!in_tmux(None, None).ok);
        assert!(in_tmux(None, Some("t1")).ok);
    }

    #[test]
    fn evaluate_reports_every_predicate() {
        let i = HoldInput {
            alive: true,
            busy: Some(false),
            pane: Some("%1".into()),
            screen: Some(format!("{RULE}\n❯ \n{RULE}")),
            ..Default::default()
        };
        let r = evaluate(&i);
        assert_eq!(r.len(), 7);
        assert!(r.iter().all(|c| c.ok), "{r:?}");
        let j = to_json(&r);
        assert_eq!(j["inputEmpty"]["ok"], true);
    }

    #[test]
    fn a_vibe_line_is_not_blocked_by_its_own_app_server() {
        let rule = "\u{2500}".repeat(30);
        let i = HoldInput {
            agent: "vibe".into(),
            alive: true,
            busy: Some(false),
            term: Some("t1".into()),
            screen: Some(format!("{rule}\n> \n{rule}")),
            children: vec![vec!["vibe-app-server".into()]],
            ..Default::default()
        };
        assert!(evaluate(&i).iter().all(|c| c.ok), "{:?}", evaluate(&i));
        let other = HoldInput {
            agent: "codex".into(),
            ..i.clone()
        };
        assert!(!evaluate(&other).iter().all(|c| c.ok));
        let tool = HoldInput {
            children: vec![
                vec!["vibe-app-server".into()],
                vec!["sleep".into(), "9".into()],
            ],
            ..i
        };
        assert!(!evaluate(&tool).iter().all(|c| c.ok));
    }

    #[test]
    fn daemon_term_lines_pass_the_terminal_check() {
        let rule = "─".repeat(30);
        let raw = format!(
            "● Done.\r\n{rule}\r\n❯ \x1b[2mTry \"fix lint\"\x1b[0m\r\n{rule}\r\n  ? for shortcuts"
        );
        let i = HoldInput {
            alive: true,
            busy: Some(false),
            term: Some("t1".into()),
            screen: Some(crate::screen::render(raw.as_bytes(), 40, 8).ansi()),
            ..Default::default()
        };
        let r = evaluate(&i);
        assert!(r.iter().all(|c| c.ok), "{r:?}");
        for bad in [
            HoldInput {
                busy: Some(true),
                ..i.clone()
            },
            HoldInput {
                pinned: true,
                ..i.clone()
            },
            HoldInput {
                needs_input: true,
                ..i.clone()
            },
            HoldInput {
                term: None,
                ..i.clone()
            },
        ] {
            assert!(!evaluate(&bad).iter().all(|c| c.ok));
        }
    }
}
