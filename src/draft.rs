#[derive(Default, Clone, Copy, PartialEq, Debug)]
enum At {
    #[default]
    Text,
    Esc,
    Csi,
    Str,
    StrEsc,
    One,
}

// How many visible characters were sent to a terminal since the last Enter, whoever sent them.
// Only the number is kept, never the text.
#[derive(Default, Debug)]
pub struct Draft {
    count: usize,
    /// Lengths of the last words, for the key that deletes one.
    words: Vec<usize>,
    between: bool,
    unknown: bool,
    at: At,
    csi: Vec<u8>,
    paste: bool,
    loose: bool,
    word: u8,
    last: u8,
    sent: Option<usize>,
}

impl Draft {
    pub fn with(count: Option<usize>, loose: bool) -> Draft {
        Draft {
            count: count.unwrap_or(0),
            unknown: count.is_none(),
            loose,
            ..Default::default()
        }
    }

    pub fn count(&self) -> Option<usize> {
        (!self.unknown).then_some(self.count)
    }

    /// True when a key was pressed that can fill the input box by itself: a recalled prompt, a
    /// completion. The count then says nothing about what the box holds.
    pub fn loose(&self) -> bool {
        self.loose
    }

    /// How many characters the last Enter sent, when they are known to have left the input box.
    pub fn sent(&self) -> Option<usize> {
        self.sent
    }

    /// How many characters a pasted text adds to the count.
    pub fn of_paste(text: &str) -> usize {
        let mut d = Draft {
            paste: true,
            ..Default::default()
        };
        d.feed(text.as_bytes());
        d.count
    }

    pub fn feed(&mut self, b: &[u8]) {
        for &c in b {
            self.byte(c);
        }
    }

    fn byte(&mut self, c: u8) {
        self.at = match (self.at, c) {
            (At::Text, 0x1b) => At::Esc,
            (At::Text, _) => {
                self.text(c);
                At::Text
            }
            (At::Esc, b'[') => {
                self.csi.clear();
                At::Csi
            }
            (At::Esc, b'O') => At::One,
            (At::Esc, b']' | b'P' | b'_' | b'^') => At::Str,
            (At::Esc, 0x1b) => At::Esc,
            (At::Esc | At::One, _) => {
                self.loose |= match self.at {
                    At::One => matches!(c, b'A' | b'B'),
                    _ => c != b'\\',
                };
                At::Text
            }
            (At::Csi, 0x40..=0x7e) => {
                match (c, self.csi.as_slice()) {
                    (b'~', b"200") => self.paste = true,
                    (b'~', b"201") => self.paste = false,
                    (b'A' | b'B' | b'~', _) => self.loose = true,
                    (b'u', b"13") => self.text(b'\r'),
                    (b'u', b"99;5") => self.text(0x03),
                    (b'u', b"117;5") => self.text(0x15),
                    (b'u', b"119;5") => self.text(0x17),
                    (b'u', p) if !p.starts_with(b"?") => self.loose = true,
                    _ => {}
                }
                At::Text
            }
            (At::Csi, _) => {
                if self.csi.len() < 8 {
                    self.csi.push(c);
                }
                At::Csi
            }
            (At::Str, 0x07) | (At::StrEsc, b'\\') => At::Text,
            (At::Str, 0x1b) => At::StrEsc,
            (At::Str | At::StrEsc, _) => At::Str,
        };
    }

    fn text(&mut self, c: u8) {
        let (word, last) = (self.word, self.last);
        if self.paste {
            (self.word, self.last) = (0, 0);
        } else {
            self.last = c;
            match c {
                0..=b' ' => self.word = 0,
                _ if word == 0 => self.word = c,
                _ => {}
            }
        }
        if c == b'\r' && !self.paste {
            let stays = matches!(word, b'@' | b'/') || last == b'\\';
            self.sent = self.count().filter(|_| !self.loose && !stays);
        }
        match c {
            // Enter after "@file" or "/command" can pick a completion, and after a backslash it
            // starts a new line: the text is then still in the box.
            b'\r' if !self.paste && (matches!(word, b'@' | b'/') || last == b'\\') => {
                self.loose = true;
            }
            // Some agents delete only the current line, or only what is before the cursor.
            b'\r' | 0x03 | 0x15 if !self.paste => {
                self.count = 0;
                self.words.clear();
                self.unknown = false;
                self.loose = c == 0x15;
            }
            0x08 | 0x7f => {
                self.count = self.count.saturating_sub(1);
                match self.words.last_mut() {
                    Some(n) if *n > 1 => *n -= 1,
                    _ => drop(self.words.pop()),
                }
            }
            // Some agents delete only back to a "/" or a "-".
            0x17 if !self.paste => {
                let gone = self.words.pop().unwrap_or(0);
                self.count = self.count.saturating_sub(gone);
                self.loose = true;
            }
            0x01..=0x1a if !self.paste => self.loose = true,
            0x80..=0xbf => {}
            0..=b' ' => self.between = true,
            _ => {
                self.count += 1;
                match self.words.last_mut() {
                    Some(n) if !self.between => *n += 1,
                    _ => {
                        if self.words.len() >= 64 {
                            self.words.remove(0);
                        }
                        self.words.push(1);
                    }
                }
                self.between = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(parts: &[&str]) -> usize {
        let mut d = Draft::default();
        for p in parts {
            d.feed(p.as_bytes());
        }
        d.count().unwrap()
    }

    #[test]
    fn a_count_that_was_not_handed_over_is_unknown_until_the_next_enter() {
        let mut d = Draft::with(None, false);
        d.feed(b"abc");
        assert_eq!(d.count(), None);
        d.feed(b"\rab");
        assert_eq!(d.count(), Some(2));
        assert_eq!(Draft::with(Some(3), false).count(), Some(3));
    }

    #[test]
    fn counts_what_was_typed_since_the_last_enter() {
        assert_eq!(after(&["fix it"]), 5);
        assert_eq!(after(&["héé", "\x7f"]), 2);
        assert_eq!(after(&["fix it\r"]), 0);
        assert_eq!(after(&["fix it\ragain"]), 5);
        assert_eq!(after(&["fix", "\x15"]), 0);
        assert_eq!(after(&["fix", "\x03"]), 0);
        assert_eq!(after(&["\x7f\x7fab"]), 2);
    }

    #[test]
    fn deleting_a_word_takes_its_letters_off() {
        assert_eq!(after(&["fix the login", "\x17"]), 6);
        assert_eq!(after(&["fix it", "\x17\x17"]), 0);
        assert_eq!(after(&["fix it", "\x7f\x7f", "\x17"]), 0);
        assert_eq!(after(&["fix \x1b[200~one two\x1b[201~", "\x17"]), 6);
        let mut d = Draft::default();
        d.feed(b"src/foo\x17");
        assert!(d.loose(), "an agent can keep the text before the slash");
        d.feed(b"\r");
        assert!(!d.loose());
        for clear in [&b"one\x15"[..], b"one\x1b[117;5u"] {
            d.feed(clear);
            assert!(d.loose(), "an agent can keep the other lines");
            d.feed(b"\x03");
            assert!(!d.loose());
        }
    }

    #[test]
    fn what_the_last_enter_sent_is_only_known_after_plain_typing() {
        let sent = |t: &str| {
            let mut d = Draft::default();
            d.feed(t.as_bytes());
            d.sent()
        };
        assert_eq!(sent("go on"), None);
        assert_eq!(sent("go on\r"), Some(4));
        assert_eq!(sent("go on\rand"), Some(4));
        assert_eq!(sent("go on\r\r"), Some(0));
        assert_eq!(sent("go \x1b[A\r"), None);
        assert_eq!(sent("see @src/a\r"), None);
        let mut d = Draft::with(None, false);
        d.feed(b"go on\r");
        assert_eq!(d.sent(), None);
    }

    #[test]
    fn keys_sent_as_codes_count_like_their_plain_form() {
        for k in ["\x1b[99;5u", "\x1b[117;5u", "\x1b[13u"] {
            assert_eq!(after(&["fix it", k]), 0, "{k:?}");
        }
        assert_eq!(after(&["fix it", "\x1b[119;5u"]), 3);
    }

    #[test]
    fn a_paste_keeps_its_line_breaks_as_text() {
        assert_eq!(after(&["\x1b[200~one\rtwo\x1b[201~"]), 6);
        assert_eq!(after(&["\x1b[200~one\rtwo\x1b[201~\r"]), 0);
        assert_eq!(after(&["\x1b[20", "0~one\rtwo\x1b", "[201~", "x"]), 7);
    }

    #[test]
    fn keys_that_fill_the_box_by_themselves_make_the_count_loose() {
        let loose = |s: &str| {
            let mut d = Draft::default();
            d.feed(s.as_bytes());
            d.loose()
        };
        for s in [
            "\x1b[A",
            "\x1bOB",
            "\x10",
            "\t",
            "\x1b[1;5A",
            "a\x1bp",
            "\n",
        ] {
            assert!(loose(s), "{s:?}");
            assert!(!loose(&format!("{s}\r")), "{s:?} sent");
        }
        assert!(loose("fix @src/ma\r") && !loose("fix @src/main.rs\r\r"));
        assert!(loose("one \\\r"));
        assert_eq!(after(&["one \\\r"]), 4);
        for s in [
            "fix it",
            "\x1b[C",
            "\x1b[<0;12;9M",
            "\x1b[I",
            "\x1b[?62;22c",
            "\x1b[?0u",
        ] {
            assert!(!loose(s), "{s:?}");
        }
        assert!(!loose("\x1b[200~see @a\nb\x1b[201~\r"));
        assert_eq!(Draft::of_paste("a b\r\ncd"), 4);
    }

    #[test]
    fn keys_and_terminal_replies_are_not_text() {
        assert_eq!(after(&["\x1b[A\x1b[1;5C\x1bOP\x1bb\x1b[<0;12;9M"]), 0);
        assert_eq!(after(&["\x1b]11;rgb:ffff/ffff/ffff\x1b\\"]), 0);
        assert_eq!(after(&["\x1b]11;rgb:ffff/ffff/ffff\x07a"]), 1);
        assert_eq!(after(&["\x1bP>|xterm\x1b\\\x1b[?62;22c"]), 0);
    }
}
