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
    unknown: bool,
    at: At,
    csi: Vec<u8>,
    paste: bool,
}

impl Draft {
    pub fn with(count: Option<usize>) -> Draft {
        Draft {
            count: count.unwrap_or(0),
            unknown: count.is_none(),
            ..Default::default()
        }
    }

    pub fn count(&self) -> Option<usize> {
        (!self.unknown).then_some(self.count)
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
            (At::Esc | At::One, _) => At::Text,
            (At::Csi, 0x40..=0x7e) => {
                match (c, self.csi.as_slice()) {
                    (b'~', b"200") => self.paste = true,
                    (b'~', b"201") => self.paste = false,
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
        match c {
            b'\r' | 0x03 | 0x15 if !self.paste => {
                self.count = 0;
                self.unknown = false;
            }
            0x08 | 0x7f => self.count = self.count.saturating_sub(1),
            0x80..=0xbf | 0..=b' ' => {}
            _ => self.count += 1,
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
        let mut d = Draft::with(None);
        d.feed(b"abc");
        assert_eq!(d.count(), None);
        d.feed(b"\rab");
        assert_eq!(d.count(), Some(2));
        assert_eq!(Draft::with(Some(3)).count(), Some(3));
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
    fn a_paste_keeps_its_line_breaks_as_text() {
        assert_eq!(after(&["\x1b[200~one\rtwo\x1b[201~"]), 6);
        assert_eq!(after(&["\x1b[200~one\rtwo\x1b[201~\r"]), 0);
        assert_eq!(after(&["\x1b[20", "0~one\rtwo\x1b", "[201~", "x"]), 7);
    }

    #[test]
    fn keys_and_terminal_replies_are_not_text() {
        assert_eq!(after(&["\x1b[A\x1b[1;5C\x1bOP\x1bb\x1b[<0;12;9M"]), 0);
        assert_eq!(after(&["\x1b]11;rgb:ffff/ffff/ffff\x1b\\"]), 0);
        assert_eq!(after(&["\x1b]11;rgb:ffff/ffff/ffff\x07a"]), 1);
        assert_eq!(after(&["\x1bP>|xterm\x1b\\\x1b[?62;22c"]), 0);
    }
}
