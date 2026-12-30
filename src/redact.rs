// Shared by the server and the desktop app (diag.rs includes this file); app/src/lib/feedback/redact.ts is its port.
const MASK: &str = "***";
const KEYS: [&str; 19] = [
    "token",
    "password",
    "passwd",
    "passphrase",
    "secret_key",
    "secret-key",
    "secretkey",
    "secret",
    "api_key",
    "api-key",
    "apikey",
    "access_key",
    "access-key",
    "accesskey",
    "private_key",
    "private-key",
    "privatekey",
    "authorization",
    "cookie",
];
const SCHEMES: [&str; 6] = ["bearer", "basic", "token", "negotiate", "ntlm", "apikey"];
const PREFIXES: [(&str, usize); 13] = [
    ("github_pat_", 1),
    ("ghp_", 1),
    ("gho_", 1),
    ("ghu_", 1),
    ("ghs_", 1),
    ("ghr_", 1),
    ("glpat-", 16),
    ("xoxa-", 10),
    ("xoxb-", 10),
    ("xoxp-", 10),
    ("xoxr-", 10),
    ("xoxs-", 10),
    ("sk-", 16),
];

struct Hit {
    span: Option<(usize, usize)>,
    next: usize,
}

/// Masks credentials in one pass, so that a long line costs no more than its length.
pub fn redact(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i < b.len() {
        let hit = match b[i] {
            b':' => userinfo(b, i),
            c if c.is_ascii_alphabetic() => bearer(b, i)
                .or_else(|| keyed(b, i))
                .or_else(|| prefixed(b, i)),
            _ => None,
        };
        let Some(hit) = hit else {
            i += 1;
            continue;
        };
        if let Some((start, end)) = hit.span.filter(|(start, end)| end > start) {
            out.push_str(&s[last..start]);
            out.push_str(MASK);
            last = end;
        }
        i = hit.next;
    }
    out.push_str(&s[last..]);
    out
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn is_blank(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

fn is_quote(c: u8) -> bool {
    c == b'"' || c == b'\''
}

fn run(b: &[u8], from: usize, keep: impl Fn(u8) -> bool) -> usize {
    from + b[from..].iter().take_while(|c| keep(**c)).count()
}

fn starts(b: &[u8], i: usize, word: &str) -> bool {
    b.get(i..i + word.len())
        .is_some_and(|w| w.eq_ignore_ascii_case(word.as_bytes()))
}

fn value_end(b: &[u8], mut j: usize) -> usize {
    while j < b.len()
        && !b[j].is_ascii_whitespace()
        && !is_quote(b[j])
        && !matches!(b[j], b',' | b';' | b'&' | b'}')
        && !(b[j] == b'\\' && b.get(j + 1).is_some_and(|c| is_quote(*c)))
    {
        j += 1;
    }
    j
}

/// The end of the line, or of the quoted argument the key at `key` stands in.
fn rest_end(b: &[u8], key: usize, value: usize) -> usize {
    let from = key.saturating_sub(40);
    let quote = b[from..key]
        .iter()
        .rfind(|c| !c.is_ascii_alphabetic() && **c != b'-')
        .copied()
        .filter(|c| is_quote(*c));
    let mut end = run(b, value, |c| c != b'\n' && c != b'\r' && Some(c) != quote);
    if quote.is_some() && b.get(end) == quote.as_ref() {
        while end > value && b[end - 1] == b'\\' {
            end -= 1;
        }
    }
    end
}

/// Text quoted inside a quoted text has its quotes behind `depth` backslashes.
fn quoted_end(b: &[u8], start: usize, quote: u8, depth: usize) -> usize {
    let mut slashes = 0;
    for (j, c) in b.iter().copied().enumerate().skip(start) {
        match c {
            b'\n' | b'\r' => return j,
            _ if c == quote && slashes % (2 * depth + 2) == depth => return j - depth,
            b'\\' => slashes += 1,
            _ => slashes = 0,
        }
    }
    b.len()
}

fn userinfo(b: &[u8], i: usize) -> Option<Hit> {
    if !b[i..].starts_with(b"://") {
        return None;
    }
    let start = i + 3;
    let end = run(b, start, |c| {
        !c.is_ascii_whitespace() && !b"/?#\"'<>".contains(&c)
    });
    let Some(at) = b[start..end].iter().rposition(|c| *c == b'@') else {
        return Some(Hit {
            span: None,
            next: start,
        });
    };
    let web = ["http", "https", "ws", "wss"]
        .iter()
        .any(|w| i >= w.len() && starts(b, i - w.len(), w));
    let from = if web {
        Some(start)
    } else {
        b[start..start + at]
            .iter()
            .position(|c| *c == b':')
            .map(|c| start + c + 1)
    };
    Some(Hit {
        span: from.map(|f| (f, start + at)),
        next: start + at,
    })
}

fn masked(start: usize, end: usize) -> Option<Hit> {
    Some(Hit {
        span: Some((start, end)),
        next: end,
    })
}

fn bearer(b: &[u8], i: usize) -> Option<Hit> {
    let e = i + 6;
    if !starts(b, i, "bearer")
        || !b.get(e).is_some_and(|c| is_blank(*c))
        || (i > 0 && is_word(b[i - 1]))
    {
        return None;
    }
    let start = run(b, e, is_blank);
    masked(start, value_end(b, start))
}

fn after_scheme(b: &[u8], j: usize) -> usize {
    SCHEMES
        .iter()
        .find(|w| starts(b, j, w) && b.get(j + w.len()).is_some_and(|c| is_blank(*c)))
        .map_or(j, |w| run(b, j + w.len(), is_blank))
}

fn header_end(b: &[u8], key: usize, value: usize) -> usize {
    let name = run(b, value, |c| c.is_ascii_alphanumeric() || c == b'-');
    let next = run(b, name, is_blank);
    if name == value || next == name {
        return value_end(b, value);
    }
    let end = value_end(b, next);
    let params = ["digest", "aws4-", "oauth"]
        .iter()
        .any(|w| starts(b, value, w));
    if params || b[next..end].contains(&b'=') {
        return rest_end(b, key, value);
    }
    end
}

/// `Token token="x"` holds named values, `Basic eA==` only padding.
fn has_params(b: &[u8], value: usize) -> bool {
    let end = value_end(b, value);
    let named = b[value..end].iter().position(|c| *c == b'=');
    named.is_some_and(|n| {
        b[value + n..end].iter().any(|c| *c != b'=') || b.get(end).is_some_and(|c| is_quote(*c))
    })
}

fn has_pairs(b: &[u8], value: usize) -> bool {
    b[value..b.len().min(value + 1024)]
        .iter()
        .take_while(|c| **c != b'\n' && **c != b'\r')
        .any(|c| *c == b'=')
}

fn keyed(b: &[u8], i: usize) -> Option<Hit> {
    let k = KEYS.iter().find(|k| starts(b, i, k))?;
    let e = i + k.len();
    let quote = run(b, e, |c| c == b'\\');
    let named = if b.get(quote).is_some_and(|c| is_quote(*c)) {
        quote + 1
    } else {
        e
    };
    let sep = run(b, named, is_blank);
    let assigned = b.get(sep).is_some_and(|c| *c == b'=' || *c == b':');
    let arrow = b
        .get(sep..sep + 2)
        .is_some_and(|w| w == b"=>" || w == b":=");
    let value = run(
        b,
        sep + usize::from(assigned) + usize::from(arrow),
        is_blank,
    );
    let flag = || {
        let from = i.saturating_sub(40);
        let name = b[from..i]
            .iter()
            .rposition(|c| !is_word(*c) && *c != b'-')
            .map_or(from, |n| from + n + 1);
        b[name..].starts_with(b"--") && sep > e && b.get(value).is_some_and(|c| *c != b'-')
    };
    if !assigned && !flag() {
        return Some(Hit {
            span: None,
            next: e,
        });
    }
    let start = after_scheme(b, value);
    let slashes = run(b, start, |c| c == b'\\');
    if let Some(q) = b.get(slashes).copied().filter(|c| is_quote(*c)) {
        let text = slashes + 1;
        return masked(text, quoted_end(b, text, q, slashes - start));
    }
    let end = match *k {
        "authorization" if start == value => header_end(b, i, value),
        "authorization" if has_params(b, start) => rest_end(b, i, start),
        "cookie" if has_pairs(b, value) => rest_end(b, i, value),
        _ => value_end(b, start),
    };
    masked(start, end).map(|h| Hit {
        next: end.max(e),
        ..h
    })
}

fn prefixed(b: &[u8], i: usize) -> Option<Hit> {
    if i > 0 && b[i - 1].is_ascii_alphanumeric() {
        return None;
    }
    if b[i..].starts_with(b"AKIA") || b[i..].starts_with(b"ASIA") {
        let end = run(b, i, |c| c.is_ascii_uppercase() || c.is_ascii_digit());
        let whole = end == i + 20 && !b.get(end).is_some_and(|c| is_word(*c));
        return whole.then(|| masked(i, end)).flatten();
    }
    let (p, least) = PREFIXES
        .iter()
        .find(|(p, _)| b[i..].starts_with(p.as_bytes()))?;
    if *p == "sk-" && i > 0 && b[i - 1] == b'_' {
        return None;
    }
    let start = i + p.len();
    let dashes = p.ends_with('-');
    let end = run(b, start, |c| is_word(c) || (dashes && c == b'-'));
    if end - start < *least {
        return None;
    }
    masked(start, end)
}
