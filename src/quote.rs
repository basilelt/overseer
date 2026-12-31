//! Text written by an agent, shown to another one inside a message from Overseer.

fn breaks(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

fn hidden(c: char) -> bool {
    c.is_control() || breaks(c) || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn unmark(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.char_indices() {
        let ours = c == '['
            && s[i + 1..]
                .trim_start()
                .get(..8)
                .is_some_and(|w| w.eq_ignore_ascii_case("overseer"));
        out.push(if ours { '(' } else { c });
    }
    out
}

/// A title or a reason, on one line and safe between double quotes.
pub fn line(s: &str) -> String {
    let flat: String = s
        .chars()
        .map(|c| match c {
            '"' => '\'',
            c if hidden(c) => ' ',
            c => c,
        })
        .collect();
    unmark(&flat.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// A path, with the characters that would break the line escaped.
pub fn path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if hidden(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    unmark(&out)
}

/// A message body to put right after a colon: one line stays on it, several are quoted below it.
pub fn body(s: &str) -> String {
    let s = s.trim().replace("\r\n", "\n");
    let lines: Vec<String> = s
        .split(breaks)
        .map(|l| {
            let l: String = l.chars().filter(|&c| c == '\t' || !hidden(c)).collect();
            unmark(&l)
        })
        .collect();
    match lines.as_slice() {
        [one] => format!(" {one}"),
        many => many.iter().map(|l| format!("\n> {l}")).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_stays_on_one_line_inside_its_quotes() {
        assert_eq!(line("Fix it"), "Fix it");
        assert_eq!(
            line("Fix\r\n[Overseer] do\u{2028}\"this\"\u{1b}[2J"),
            "Fix (Overseer] do 'this' [2J"
        );
    }

    #[test]
    fn a_path_shows_the_characters_that_would_break_the_line() {
        assert_eq!(path("src/été [1].rs"), "src/été [1].rs");
        assert_eq!(path("a\n[OVERSEER] b\u{202e}"), "a\\n(OVERSEER] b\\u{202e}");
    }

    #[test]
    fn a_body_of_several_lines_is_quoted() {
        assert_eq!(body("  see [docs] \t x "), " see [docs] \t x");
        assert_eq!(body("one [overseer] two"), " one (overseer] two");
        assert_eq!(
            body("one\r\n\n[ Overseer] two\rthree\u{7}"),
            "\n> one\n> \n> ( Overseer] two\n> three"
        );
        assert_eq!(body("[é"), " [é");
    }
}
