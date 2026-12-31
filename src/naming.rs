use std::collections::{HashMap, VecDeque};

pub const TITLE_MAX: usize = 60;

#[cfg(test)]
thread_local! {
    static SEARCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Remembers the last hit, so the calls for growing positions read the text once in total.
pub(crate) struct Next<'a> {
    text: &'a str,
    pattern: &'static str,
    hit: Option<Option<usize>>,
}

impl<'a> Next<'a> {
    pub(crate) fn new(text: &'a str, pattern: &'static str) -> Next<'a> {
        Next {
            text,
            pattern,
            hit: None,
        }
    }

    pub(crate) fn from(&mut self, pos: usize) -> Option<usize> {
        if self.hit.is_none_or(|h| h.is_some_and(|i| i < pos)) {
            let found = self.text[pos..].find(self.pattern).map(|i| pos + i);
            #[cfg(test)]
            SEARCHED.set(SEARCHED.get() + found.unwrap_or(self.text.len()) - pos);
            self.hit = Some(found);
        }
        self.hit.flatten()
    }
}

pub(crate) fn name_len(s: &str) -> usize {
    s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(s.len())
}

fn closing_tags(s: &str) -> HashMap<&str, VecDeque<usize>> {
    let mut out: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (i, _) in s.match_indices("</") {
        let rest = &s[i + 2..];
        let end = name_len(rest);
        if rest[end..].starts_with('>') {
            out.entry(&rest[..end]).or_default().push_back(i);
        }
    }
    out
}

fn tag_name(s: &str) -> Option<&str> {
    let rest = s.strip_prefix('<')?;
    let end = name_len(rest);
    let name = &rest[..end];
    if is_html_tag(name) {
        return None;
    }
    let next = rest[end..].chars().next();
    (name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && matches!(next, Some('>' | ' ' | '\n' | '/')))
    .then_some(name)
}

fn strip_tags(s: &str) -> String {
    strip(s, false)
}

/// Without the tags; `keep` leaves the text inside those the user made up.
fn strip(s: &str, keep: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut closing = closing_tags(s);
    let mut gt = Next::new(s, ">");
    let mut at = 0;
    while let Some(i) = s[at..].find('<').map(|i| at + i) {
        out.push_str(&s[at..i]);
        at = i;
        if let Some(name) = tag_name(&s[at..]) {
            let ends = closing.get_mut(name).and_then(|q| {
                while q.front().is_some_and(|j| *j < at) {
                    q.pop_front();
                }
                q.front().copied()
            });
            let own = keep
                && !name.starts_with("command-")
                && crate::chat::machine_tag(&s[at..]).is_none();
            if let Some(j) = ends.filter(|_| own).and_then(|_| gt.from(at)) {
                at = j + 1;
                out.push('\n');
                continue;
            }
            if let Some(j) = ends {
                at = j + name.len() + 3;
                out.push('\n');
                continue;
            }
            if let Some(j) = gt.from(at).filter(|j| s[..*j].ends_with('/')) {
                at = j + 1;
                continue;
            }
        }
        if let Some(rest) = s[at..].strip_prefix("</").filter(|_| keep) {
            let n = name_len(rest);
            if n > 0 && !is_html_tag(&rest[..n]) && rest[n..].starts_with('>') {
                at += n + 3;
                out.push('\n');
                continue;
            }
        }
        out.push('<');
        at += 1;
    }
    out.push_str(&s[at..]);
    out
}

fn strip_placeholders(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut close, mut newline) = (Next::new(s, "]"), Next::new(s, "\n"));
    let mut at = 0;
    while let Some(i) = s[at..].find('[').map(|i| at + i) {
        out.push_str(&s[at..i]);
        let named = ["Pasted text", "Image", "Pasted image", "File"]
            .iter()
            .any(|p| s[i + 1..].starts_with(p));
        let end = close
            .from(i)
            .filter(|j| named && newline.from(i).is_none_or(|n| n > *j));
        match end {
            Some(j) => at = j + 1,
            None => {
                out.push('[');
                at = i + 1;
            }
        }
    }
    out.push_str(&s[at..]);
    out
}

fn is_slash_command(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('/') else {
        return false;
    };
    let word = rest.split_whitespace().next().unwrap_or("");
    !word.is_empty()
        && !word.contains('/')
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
}

pub fn clean_prompt(s: &str) -> Option<String> {
    clean(s, false)
}

/// Only for what the user is known to have typed: agents write to themselves in tags of their own.
pub fn clean_typed(s: &str) -> Option<String> {
    clean(s, true)
}

fn clean(s: &str, by_user: bool) -> Option<String> {
    let (typed, pastes) = crate::chat::unwrap_pastes(s, (0, 0));
    let mut text = strip_placeholders(&strip_tags(&typed));
    if by_user && strip(&text, true).trim().is_empty() {
        text = strip_placeholders(&strip(&typed, true));
    }
    if text.trim().is_empty() {
        text = strip_placeholders(&strip_tags(
            &pastes.iter().map(|p| p.text).collect::<Vec<_>>().join("\n"),
        ));
    }
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .skip_while(|l| l.trim().is_empty())
        .collect();
    let first = lines.first()?.trim();
    if first.starts_with("Caveat:")
        || first.starts_with("# AGENTS.md instructions")
        || is_slash_command(first)
        || first.starts_with("This session is being continued from a previous conversation")
    {
        return None;
    }
    let out = lines.join("\n").trim().to_string();
    (!out.is_empty()).then_some(out)
}

fn is_path(w: &str) -> bool {
    let w = w.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '(' | ')' | ',' | ';'));
    (w.starts_with('/') && w[1..].contains('/'))
        || w.starts_with("~/")
        || w.starts_with("./")
        || w.starts_with("../")
        || w.starts_with("file://")
        || w.starts_with("http://")
        || w.starts_with("https://")
}

fn first_sentence(s: &str) -> &str {
    let mut prev: Option<char> = None;
    for (i, c) in s.char_indices() {
        if c.is_whitespace() && matches!(prev, Some('.' | '!' | '?' | '…')) {
            return &s[..i];
        }
        prev = Some(c);
    }
    s
}

fn sentence_case(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

pub fn shorten(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let cut: String = flat.chars().take(max).collect();
    let cut = match cut.rfind(' ') {
        Some(i) if i > max / 2 => &cut[..i],
        _ => &cut[..],
    };
    format!(
        "{}…",
        cut.trim_end_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace())
    )
}

const HTML_TAGS: &[&str] = &[
    "a",
    "b",
    "i",
    "u",
    "s",
    "p",
    "br",
    "hr",
    "em",
    "strong",
    "code",
    "pre",
    "span",
    "div",
    "kbd",
    "sub",
    "sup",
    "small",
    "mark",
    "del",
    "ins",
    "li",
    "ul",
    "ol",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "img",
    "blockquote",
];

fn is_html_tag(name: &str) -> bool {
    HTML_TAGS.iter().any(|t| t.eq_ignore_ascii_case(name))
}

fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut gt = Next::new(s, ">");
    let mut at = 0;
    while let Some(i) = s[at..].find('<').map(|i| at + i) {
        out.push_str(&s[at..i]);
        let body = &s[i + 1..];
        let body = body.strip_prefix('/').unwrap_or(body);
        let name_end = body
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(body.len());
        match gt.from(i) {
            Some(e) if is_html_tag(&body[..name_end]) => at = e + 1,
            _ => {
                out.push('<');
                at = i + 1;
            }
        }
    }
    out.push_str(&s[at..]);
    out
}

fn strip_heading(line: &str) -> &str {
    let t = line.trim_start_matches('#');
    match t.strip_prefix(' ') {
        Some(r) if t.len() < line.len() => r,
        _ => line,
    }
}

fn backtick_run(s: &str) -> usize {
    s.bytes().take_while(|b| *b == b'`').count()
}

fn code_span(rest: &str) -> Option<(usize, usize)> {
    let n = backtick_run(rest);
    let mut at = n;
    while let Some(i) = rest[at..].find('`') {
        let start = at + i;
        #[cfg(test)]
        SEARCHED.set(SEARCHED.get() + start - at);
        let run = backtick_run(&rest[start..]);
        if run == n {
            return Some((n, start));
        }
        at = start + run;
    }
    None
}

fn unmark(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut mid, mut close, mut newline) =
        (Next::new(s, "]("), Next::new(s, ")"), Next::new(s, "\n"));
    let mut at = 0;
    while let Some(i) = s[at..].find('[').map(|i| at + i) {
        let head = &s[at..i];
        let link = mid
            .from(i)
            .filter(|m| newline.from(i).is_none_or(|n| n > *m))
            .and_then(|m| Some((m, close.from(m)?)));
        match link {
            Some((m, end)) => {
                out.push_str(head.strip_suffix('!').unwrap_or(head));
                out.push_str(&s[i + 1..m]);
                at = end + 1;
            }
            None => {
                out.push_str(head);
                out.push('[');
                at = i + 1;
            }
        }
    }
    out.push_str(&s[at..]);
    out.replace("**", "").replace("__", "")
}

fn last_runs(s: &str) -> HashMap<usize, usize> {
    let mut out = HashMap::new();
    let mut at = 0;
    while let Some(i) = s[at..].find('`') {
        let run = backtick_run(&s[at + i..]);
        out.insert(run, at + i);
        at += i + run;
    }
    out
}

pub fn plain(s: &str) -> String {
    let s = s.lines().map(strip_heading).collect::<Vec<_>>().join("\n");
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    let last = last_runs(&s);
    while let Some(i) = rest.find('`') {
        out.push_str(&unmark(&strip_html(&rest[..i])));
        rest = &rest[i..];
        let run = backtick_run(rest);
        let span = (last[&run] > s.len() - rest.len())
            .then(|| code_span(rest))
            .flatten();
        match span {
            Some((n, end)) => {
                out.push_str(&rest[n..end]);
                rest = &rest[end + n..];
            }
            None => {
                rest = &rest[run..];
            }
        }
    }
    out.push_str(&unmark(&strip_html(rest)));
    out
}

/// Marks as code the HTML tags that nothing closes: the prompt is about them, as in "<div> is misaligned".
fn quote_lone_tags(s: String) -> String {
    if s.contains('`') {
        return s;
    }
    let closing = closing_tags(&s);
    let (mut gt, mut newline) = (Next::new(&s, ">"), Next::new(&s, "\n"));
    let mut after = (usize::MAX, false);
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    while let Some(i) = s[at..].find('<').map(|i| at + i) {
        out.push_str(&s[at..=i]);
        at = i + 1;
        let name = &s[at..at + name_len(&s[at..])];
        let shown = is_html_tag(name)
            && !["br", "hr", "img"]
                .iter()
                .any(|t| t.eq_ignore_ascii_case(name));
        let closed = closing
            .get(name)
            .and_then(|q| q.back())
            .is_some_and(|j| *j > i);
        let end = gt
            .from(i)
            .filter(|e| shown && !closed && newline.from(i).is_none_or(|n| n > *e));
        // Many openings can share one ">".
        let mut markup_after = |e: usize| {
            if after.0 != e {
                let rest = s[e + 1..].trim_start();
                #[cfg(test)]
                SEARCHED.set(SEARCHED.get() + s.len() - e - rest.len());
                after = (e, rest.starts_with('<'));
            }
            after.1
        };
        let mut said = |e: &usize| match s[e + 1..].chars().next() {
            Some('\n') | None => {
                let before = s[..i].trim_end_matches([' ', '\t']);
                before.len() < i
                    && !before.is_empty()
                    && !before.ends_with(['\n', '>'])
                    && !markup_after(*e)
            }
            Some(c @ ('"' | '\'')) => s[..i].ends_with(c),
            Some(c) => " ,.;:!?)".contains(c) || s[e + 1..].starts_with("/<"),
        };
        if let Some(e) = end.filter(|e| said(e) && !s[..*e].ends_with('/')) {
            out.pop();
            out.push_str(&format!("`{}`", &s[i..=e]));
            at = e + 1;
        }
    }
    out.push_str(&s[at..]);
    out
}

pub fn title_from_prompt(s: &str) -> Option<String> {
    let clean = plain(&quote_lone_tags(clean_prompt(s)?));
    let line = clean
        .lines()
        .map(|l| {
            l.split_whitespace()
                .filter(|w| !is_path(w))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .map(|l| {
            l.trim_start_matches(['#', '-', '*', '>', ' ', ':'])
                .to_string()
        })
        .find(|l| l.chars().any(char::is_alphanumeric))?;
    let sentence = first_sentence(&line)
        .trim()
        .trim_end_matches(['.', '!', ':', ';', ','])
        .trim();
    let title = shorten(sentence, TITLE_MAX);
    (!title.is_empty()).then(|| sentence_case(&title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaning_a_prompt_reads_it_a_fixed_number_of_times() {
        let steps = |s: &str| {
            SEARCHED.set(0);
            plain(s);
            title_from_prompt(s);
            SEARCHED.get()
        };
        let backticks = |n: usize| {
            let mut out = String::new();
            let mut len = 1;
            while out.len() < n {
                out.push_str(&"`".repeat(len));
                out.push('x');
                len += 1;
            }
            out
        };
        let far = |unit: &str, n: usize, end: &str| unit.repeat(n / unit.len()) + end;
        for n in [4_000, 40_000] {
            for s in [
                far("<ab ", n, ">"),
                far("<ab ", n, ""),
                far("<b ", n, ""),
                far("[", n, "\n](x)"),
                far("[Image ", n, "\n]"),
                far("[a](", n, ""),
                far("```", n, "x"),
                far("<div ", n, "> x"),
                far("<div> ", n, "</p>"),
                far("<div ", n / 5, &format!(">{}<b>", "\n".repeat(n))),
                far("<div ", n / 5, &format!("/>{}x", "\n".repeat(n))),
                far("<div ", n / 5, &format!(">\n{}x", " ".repeat(n))),
                far("<pasted_content id=\"1\">", n, ""),
                far("<pasted_content id=\"1\">", n, "</pasted_content id=\"2\">"),
                far("</pasted_content id=\"1\">", n, ""),
            ] {
                let done = steps(&s);
                assert!(done > 0 && done <= 12 * s.len(), "{:?}: {done}", &s[..8]);
            }
            let s = backticks(n);
            assert!(steps(&s) <= 12 * s.len(), "backticks: {}", steps(&s));
        }
        let distinct: String = (0..20_000).map(|i| format!("<t{i}>")).collect();
        assert_eq!(clean_prompt(&distinct).as_deref(), Some(distinct.as_str()));
        let pastes = |n: usize| {
            (0..n)
                .map(|i| format!("<pasted_content id=\"{i}\">\n"))
                .collect::<String>()
        };
        assert!(steps(&pastes(4_000)) <= 12 * pastes(4_000).len());
    }

    #[test]
    fn tags_and_placeholders_are_stripped_where_they_close() {
        assert_eq!(strip_tags("<a-b>x</a-b>y<c-d/>z<e-f>w"), "\nyz<e-f>w");
        assert_eq!(strip_tags("</x-y><x-y>1</x-y>2</x-y>"), "</x-y>\n2</x-y>");
        assert_eq!(strip_tags("a < b <x-y k=\"1\" /> c"), "a < b  c");
        assert_eq!(
            strip_placeholders("[Image #1] a [b] [File\n] [Pasted text #2 +3 lines]é["),
            " a [b] [File\n] é["
        );
        assert_eq!(unmark("[a](b) ![c](d) [e\n](f) [g]"), "a c [e\n](f) [g]");
    }

    #[test]
    fn plain_drops_markdown_links_emphasis_and_code() {
        assert_eq!(
            plain("Here: [docs](http://x.y/z) and **bold** `code`"),
            "Here: docs and bold code"
        );
        assert_eq!(plain("![shot](a.png) [broken(link"), "shot [broken(link");
        assert_eq!(
            title_from_prompt("fix [the login](http://a.b/c) loop").as_deref(),
            Some("Fix the login loop")
        );
    }

    #[test]
    fn plain_drops_heading_markers_and_html_tags_keeping_inner_text() {
        let p = "## Fix **bold** `code` [link](http://x.y) <b>tag</b> now";
        assert_eq!(plain(p), "Fix bold code link tag now");
        assert_eq!(plain("# One\n### Two\n#nospace"), "One\nTwo\n#nospace");
        assert_eq!(plain("a < b and <br/> c"), "a < b and  c");
        assert_eq!(
            title_from_prompt(p).as_deref(),
            Some("Fix bold code link tag now")
        );
        assert_eq!(
            clean_prompt("<system-reminder>x</system-reminder>\nhi <em>there</em>").as_deref(),
            Some("hi <em>there</em>")
        );
    }

    #[test]
    fn plain_keeps_html_tags_inside_code_spans() {
        assert_eq!(
            plain("Fix the `<div>` alignment"),
            "Fix the <div> alignment"
        );
        assert_eq!(
            plain("wrap it in `<code>` <b>now</b>"),
            "wrap it in <code> now"
        );
        assert_eq!(plain("a ``<b>x</b>`` b"), "a <b>x</b> b");
        assert_eq!(plain("```\n<p>hi</p>\n```\n<i>z</i>"), "\n<p>hi</p>\n\nz");
        assert_eq!(plain("open `<b> tick"), "open  tick");
        assert_eq!(
            title_from_prompt("Fix the `<div>` alignment").as_deref(),
            Some("Fix the <div> alignment")
        );
    }

    #[test]
    fn each_tag_is_quoted_for_what_follows_its_own_end() {
        for (text, want) in [
            (
                "fix <div>\nthen <ul>\n<li>one",
                "fix `<div>`\nthen <ul>\n<li>one",
            ),
            (
                "fix <ul>\n<li>one\nthen <div> x",
                "fix <ul>\n<li>one\nthen `<div>` x",
            ),
        ] {
            assert_eq!(quote_lone_tags(text.into()), want);
        }
    }

    #[test]
    fn a_title_keeps_the_html_tag_the_prompt_is_about() {
        for (prompt, title) in [
            ("<div> is misaligned", "<div> is misaligned"),
            (
                "why is <span class=\"a\"> too wide",
                "Why is <span class=\"a\"> too wide",
            ),
            ("<b>bold</b> is gone", "Bold is gone"),
            ("a line <br> break", "A line break"),
            ("<li>first", "First"),
            ("fix <div>", "Fix <div>"),
            ("fix <div>\nand more", "Fix <div>"),
            (
                "is <span>, or is it not, too wide",
                "Is <span>, or is it not, too wide",
            ),
            ("the <ul>/<ol> mismatch", "The <ul>/<ol> mismatch"),
            ("why \"<div>\" is wide", "Why \"<div>\" is wide"),
            ("<p>\"Hello\" she said", "\"Hello\" she said"),
            ("one<BR>\ntwo", "One"),
            ("one <BR> two", "One two"),
            ("a list:<ul>\n<li>one", "A list"),
            ("a list: <ul>\n<li>one", "A list"),
            ("text<p>/usr/bin x", "Text/usr/bin x"),
            ("<ul>\n<li>one", "One"),
            ("<ul><li>\none", "One"),
        ] {
            assert_eq!(title_from_prompt(prompt).as_deref(), Some(title));
        }
    }

    #[test]
    fn strips_system_reminders_and_command_blocks() {
        let p = "<system-reminder>\nYou are in plan mode.\n</system-reminder>\nfix the login redirect loop";
        assert_eq!(
            clean_prompt(p).as_deref(),
            Some("fix the login redirect loop")
        );
        assert_eq!(
            title_from_prompt(p).as_deref(),
            Some("Fix the login redirect loop")
        );
        let cmd = "<command-name>/clear</command-name>\n<command-message>clear</command-message>\n<command-args></command-args>";
        assert_eq!(clean_prompt(cmd), None);
        let caveat = "<local-command-caveat>Caveat: the messages below were generated by the user</local-command-caveat>";
        assert_eq!(clean_prompt(caveat), None);
        assert_eq!(clean_prompt("Caveat: The messages below"), None);
        let env = "<environment_context>\n  <cwd>/repo</cwd>\n</environment_context>";
        assert_eq!(clean_prompt(env), None);
    }

    #[test]
    fn a_typed_prompt_written_inside_its_own_tags_is_kept() {
        let paste = "<pasted_content id=\"1\">\na crash\n</pasted_content id=\"1\">";
        for (p, text) in [
            ("<task>fix the login</task>", Some("fix the login")),
            ("<task><task>fix the login</task></task>", Some("fix the login")),
            (
                "<system-reminder>x</system-reminder>\n<task id=\"1\">\n<goal>fix the login</goal>\n</task>",
                Some("fix the login"),
            ),
            (&format!("<task>fix the login</task>\n{paste}"), Some("fix the login")),
            ("<context>a page</context> fix the login", Some("fix the login")),
            ("<command-name>/x</command-name><command-args>fix</command-args>", None),
            ("<system-reminder><b>x</b></system-reminder>", None),
        ] {
            assert_eq!(clean_typed(p).as_deref(), text, "{p}");
        }
        assert_eq!(clean_prompt("<skill><name>demo</name></skill>"), None);
    }

    #[test]
    fn skips_slash_commands_but_keeps_paths() {
        assert_eq!(clean_prompt("/clear"), None);
        assert_eq!(clean_prompt("/code-review high"), None);
        assert_eq!(clean_prompt("/model opus"), None);
        assert!(clean_prompt("/home/me/shot.png what is wrong here").is_some());
    }

    #[test]
    fn drops_pasted_content_and_path_noise() {
        let p = "/home/alice/.local/state/overseer/uploads/20261029/694af0cb-Screenshot.png the naming on the kanban view is kinda shit how to improve this";
        assert_eq!(
            title_from_prompt(p).as_deref(),
            Some("The naming on the kanban view is kinda shit how to improve…")
        );
        let pasted = "[Pasted text #1 +42 lines] why does this panic? It worked yesterday.";
        assert_eq!(
            title_from_prompt(pasted).as_deref(),
            Some("Why does this panic?")
        );
        assert_eq!(
            title_from_prompt("[Image #1] [Image #2]\nalign the header with the sidebar")
                .as_deref(),
            Some("Align the header with the sidebar")
        );
        assert_eq!(title_from_prompt("[Image #1]"), None);
        let paste = |lines: usize| {
            let body = "the export button hides the totals\n".repeat(lines);
            format!("<pasted_content id=\"7a\">\n{body}</pasted_content id=\"7a\">\n")
        };
        for lines in [1, 30] {
            assert_eq!(
                title_from_prompt(&format!("{}\nexplain this crash", paste(lines))).as_deref(),
                Some("Explain this crash")
            );
            assert_eq!(
                title_from_prompt(&paste(lines)).as_deref(),
                Some("The export button hides the totals")
            );
        }
        assert_eq!(
            title_from_prompt("look at [the docs] please").as_deref(),
            Some("Look at [the docs] please")
        );
    }

    #[test]
    fn first_sentence_sentence_case_and_length() {
        assert_eq!(
            title_from_prompt("add a health endpoint. Then wire it in main.rs and test it.")
                .as_deref(),
            Some("Add a health endpoint")
        );
        assert_eq!(
            title_from_prompt("# Task\n\nrename daemon.rs helpers").as_deref(),
            Some("Task")
        );
        let long = "refactor the session task title chain so that every card on the board has a readable name";
        let t = title_from_prompt(long).unwrap();
        assert!(t.chars().count() <= TITLE_MAX + 1, "{t}");
        assert!(t.ends_with('…'));
        assert!(t.starts_with("Refactor the session task"));
    }

    #[test]
    fn french_text() {
        assert_eq!(
            title_from_prompt("élargis la colonne des tâches. Merci !").as_deref(),
            Some("Élargis la colonne des tâches")
        );
        assert_eq!(
            title_from_prompt("<system-reminder>x</system-reminder>\nça plante quand je redimensionne le terminal sur le téléphone, peux-tu regarder ?")
                .as_deref(),
            Some("Ça plante quand je redimensionne le terminal sur le…")
        );
    }

    #[test]
    fn keeps_comparisons_that_look_like_tags() {
        assert_eq!(
            clean_prompt("make sure a < b and c<d hold").as_deref(),
            Some("make sure a < b and c<d hold")
        );
        assert_eq!(
            clean_prompt("use <T> generics here").as_deref(),
            Some("use <T> generics here")
        );
    }
}
