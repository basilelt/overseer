use std::path::Path;

pub const SHELL_FALLBACK: &str = r#"exec "${SHELL:-/bin/sh}""#;

pub struct Running(pub &'static std::sync::atomic::AtomicBool);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

pub fn safe_session_id(id: &str) -> bool {
    !(id.is_empty() || id.contains('/') || id.contains(".."))
}

pub fn ticket(s: &str) -> Option<String> {
    static KEYS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    let keys = KEYS.get_or_init(|| {
        std::env::var("OVERSEER_TICKET_KEYS")
            .unwrap_or_default()
            .split(',')
            .map(|k| k.trim().to_ascii_uppercase())
            .filter(|k| !k.is_empty())
            .collect()
    });
    ticket_in(s, keys)
}

pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Text for a terminal: lines and tabs stay, other control characters are shown as \u{fffd}.
pub fn printable_text(s: &str) -> String {
    clean_text(s, false)
}

pub fn coloured_text(s: &str) -> String {
    clean_text(s, true)
}

#[macro_export]
macro_rules! say {
    ($($a:tt)*) => { println!("{}", $crate::util::printable_text(&format!($($a)*))) };
}

#[macro_export]
macro_rules! complain {
    ($($a:tt)*) => { eprintln!("{}", $crate::util::printable_text(&format!($($a)*))) };
}

fn clean_text(s: &str, colours: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut coloured = false;
    let mut rest = s;
    while let Some(i) = rest.find(|c: char| c == '\r' || (c.is_control() && !"\n\t".contains(c))) {
        out.push_str(&printable_part(&rest[..i]));
        rest = &rest[i..];
        if let Some(n) = colour_len(rest).filter(|_| colours) {
            out.push_str(&rest[..n]);
            coloured = true;
            rest = &rest[n..];
            continue;
        }
        let mut c = rest.chars();
        if c.next() != Some('\r') {
            out.push(char::REPLACEMENT_CHARACTER);
        } else if !c.as_str().starts_with('\n') {
            out.push('\n');
        }
        rest = c.as_str();
    }
    out.push_str(&printable_part(rest));
    if coloured {
        out.push_str("\x1b[0m");
    }
    out
}

fn printable_part(s: &str) -> String {
    s.replace(TEXT_OVERRIDES, "")
}

fn colour_len(s: &str) -> Option<usize> {
    let body = s.strip_prefix("\x1b[")?;
    let end = body.find(|c: char| !(c.is_ascii_digit() || c == ';' || c == ':'))?;
    body[end..].starts_with('m').then_some(end + 3)
}

const TEXT_OVERRIDES: [char; 2] = ['\u{202d}', '\u{202e}'];

pub fn printable(s: &str) -> String {
    s.chars()
        .filter(|c| !TEXT_OVERRIDES.contains(c))
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => char::REPLACEMENT_CHARACTER,
            c => c,
        })
        .collect()
}

// Opening a pipe or a device can block forever, so only regular files are read.
pub fn read_small(path: &Path, max: u64) -> std::io::Result<String> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() || meta.len() > max {
        let why = format!("not a file of at most {} KiB", max >> 10);
        return Err(std::io::Error::other(why));
    }
    std::fs::read_to_string(path)
}

pub fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 3 <= b.len() => match s
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                Some(x) => {
                    out.push(x);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn ticket_any(s: &str) -> Option<String> {
    ticket(&s.to_ascii_uppercase())
}

pub fn ticket_exact(k: &str) -> Result<String, String> {
    ticket_any(k)
        .filter(|t| t.eq_ignore_ascii_case(k))
        .ok_or_else(|| format!("'{k}' is not a ticket key (PROJECT-123)"))
}

fn ticket_in(s: &str, keys: &[String]) -> Option<String> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
            let digits = b
                .get(j + 1..)
                .map_or(0, |r| r.iter().take_while(|c| c.is_ascii_digit()).count());
            if j - i >= 2 && j < b.len() && b[j] == b'-' && digits > 0 {
                let project = &s[i..j];
                let upper = project.bytes().all(|c| !c.is_ascii_lowercase());
                if upper || keys.iter().any(|k| k.eq_ignore_ascii_case(project)) {
                    let key = project.to_ascii_uppercase();
                    return Some(format!("{key}-{}", &s[j + 1..j + 1 + digits]));
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

pub fn normalize_remote(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let (host, path) = if let Some(i) = url.find("://") {
        let scheme = &url[..i];
        let rest = &url[i + 3..];
        if scheme == "file" {
            return Some(format!("local:{}", strip_git(rest)));
        }
        let (auth, path) = rest.split_once('/').unwrap_or((rest, ""));
        (auth.to_string(), path.to_string())
    } else if url.starts_with('/') || url.starts_with('.') {
        return Some(format!("local:{}", strip_git(url)));
    } else if let Some((auth, path)) = url.split_once(':') {
        (auth.to_string(), path.to_string())
    } else {
        return Some(format!("local:{}", strip_git(url)));
    };
    let odd = |c: char| matches!(c, '?' | '#') || c.is_control();
    if host.contains(|c: char| odd(c) || c == '\\' || c.is_whitespace()) || path.contains(odd) {
        return None;
    }
    let host = host.rsplit('@').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    let path = strip_git(path.trim_matches('/'));
    if host.is_empty() || path.is_empty() {
        return None;
    }
    Some(format!("{host}/{path}"))
}

fn strip_git(p: &str) -> String {
    let p = p.trim_end_matches('/');
    p.strip_suffix(".git").unwrap_or(p).to_string()
}

// fish reads `\\` and `\'` inside single quotes, so both characters are escaped outside them.
pub fn shell_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && !s.starts_with(['=', '%'])
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:=@%+,-".contains(c));
    if safe {
        return s.to_string();
    }
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\'' => out.push_str("'\\''"),
            '\\' => out.push_str("'\\\\'"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

fn powershell_quote(s: &str) -> String {
    let safe = !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:\\-".contains(c));
    if safe || is_flag(s) {
        return s.to_string();
    }
    let mut out = String::from("'");
    for c in s.chars() {
        // PowerShell ends a string at a typographic quote too.
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

fn is_flag(s: &str) -> bool {
    s.strip_prefix("--")
        .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

pub fn answers_yes(question: &str) -> bool {
    eprint!("{question} [y/N] ");
    let mut s = String::new();
    std::io::stdin().read_line(&mut s).is_ok() && s.trim().eq_ignore_ascii_case("y")
}

pub fn uses_powershell() -> bool {
    cfg!(windows)
        || std::env::var_os("SHELL").is_some_and(|s| {
            Path::new(&s)
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("pwsh"))
        })
}

pub fn shell_line(cwd: Option<&str>, argv: &[String], powershell: bool) -> Result<String, String> {
    let mut parts = argv.iter().map(String::as_str).chain(cwd);
    if parts.any(|s| s.contains(|c: char| c.is_control() || TEXT_OVERRIDES.contains(&c))) {
        return Err("the folder or an argument of this command contains control characters or characters a terminal does not show, so it cannot be printed; run it without --print".into());
    }
    let folder = cwd.is_some_and(|d| d.starts_with('/') && d.contains('\\'));
    if powershell && (folder || argv.iter().any(|a| a == "--%")) {
        return Err("PowerShell cannot take a backslash in a folder name or the argument --%; run this command without --print".into());
    }
    if !powershell {
        let words: Vec<String> = argv.iter().map(|a| shell_quote(a)).collect();
        let cd = cwd.map_or(String::new(), |d| format!("cd {} && ", shell_quote(d)));
        return Ok(format!("{cd}{}", words.join(" ")));
    }
    let words: Vec<String> = argv.iter().map(|a| powershell_quote(a)).collect();
    let call = if words.first().is_some_and(|w| w.starts_with('\'')) {
        "& "
    } else {
        ""
    };
    let run = format!("{call}{}", words.join(" "));
    Ok(match cwd {
        Some(d) => format!(
            "Set-Location -LiteralPath {}; if ($?) {{ {run} }}",
            powershell_quote(d)
        ),
        None => run,
    })
}

pub fn shell_line_with(
    env: &[(String, String)],
    cwd: &str,
    argv: &[String],
    powershell: bool,
) -> Result<String, String> {
    if env.is_empty() {
        return shell_line(Some(cwd), argv, powershell);
    }
    let set = env.iter().map(|(k, v)| format!("{k}={v}"));
    let words: Vec<String> = std::iter::once("env".into()).chain(set).collect();
    let line = shell_line(Some(cwd), &[&words, argv].concat(), false);
    if !powershell {
        return line;
    }
    line?;
    let each =
        |f: &dyn Fn(&(String, String)) -> String| env.iter().map(f).collect::<Vec<_>>().join("; ");
    Ok(format!(
        "{}; try {{ {} }} finally {{ {} }}",
        each(&|(k, v)| format!("$env:{k} = '{}'", v.replace('\'', "''"))),
        shell_line(Some(cwd), argv, true)?,
        each(&|(k, _)| format!("Remove-Item Env:{k}"))
    ))
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (
        if m <= 2 {
            yoe + era * 400 + 1
        } else {
            yoe + era * 400
        },
        m,
        d,
    )
}

pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let days = days_from_civil(n(0..4)?, n(5..7)?, n(8..10)?);
    let mut ms = ((days * 24 + n(11..13)?) * 60 + n(14..16)?) * 60_000 + n(17..19)? * 1000;
    let mut rest = &s[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        let digits: String = frac.chars().take_while(|c| c.is_ascii_digit()).collect();
        let padded = format!("{:0<3}", &digits[..digits.len().min(3)]);
        ms += padded.parse::<i64>().ok()?;
        rest = &frac[digits.len()..];
    }
    if rest == "Z" || rest == "z" {
        return Some(ms);
    }
    let sign = match rest.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let off = rest.get(1..3)?.parse::<i64>().ok()? * 60 + rest.get(4..6)?.parse::<i64>().ok()?;
    Some(ms - sign * off * 60_000)
}

pub fn format_rfc3339(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (y, m, d) = civil_from_days(secs.div_euclid(86400));
    let t = secs.rem_euclid(86400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        t / 3600,
        t / 60 % 60,
        t % 60
    )
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn ulid(ms: i64) -> String {
    const A: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut rnd = [0u8; 10];
    if crate::sys::random(&mut rnd).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
            ^ (std::process::id() as u128) << 64;
        rnd.copy_from_slice(&nanos.to_le_bytes()[..10]);
    }
    let mut v: u128 = (ms as u128 & 0xFFFF_FFFF_FFFF) << 80;
    for (i, b) in rnd.iter().enumerate() {
        v |= (*b as u128) << (8 * (9 - i));
    }
    (0..26)
        .map(|i| A[((v >> (125 - 5 * i)) & 31) as usize] as char)
        .collect()
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    let c = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    c(a) == c(b)
}

pub fn same_dir(a: &str, b: &str) -> bool {
    a == b
        || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

pub fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

#[cfg(all(test, unix))]
pub(crate) fn make_fifo(path: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let p = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(p.as_ptr(), 0o600) }, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_printed_command_sets_its_environment_for_that_command_only() {
        let env = [("A".to_string(), "x y".to_string())];
        let argv = ["c".to_string(), "-r".into()];
        let line = |env: &[_], ps| shell_line_with(env, "/w", &argv, ps).unwrap();
        assert_eq!(line(&[], false), "cd /w && c -r");
        assert_eq!(line(&env, false), "cd /w && env 'A=x y' c -r");
        assert_eq!(
            line(&env, true),
            "$env:A = 'x y'; try { Set-Location -LiteralPath /w; if ($?) { c '-r' } } finally { Remove-Item Env:A }"
        );
        assert!(shell_line_with(&[("A".into(), "a\nb".into())], "/w", &argv, true).is_err());
    }

    #[test]
    fn same_dir_follows_links_and_spellings() {
        let d = std::env::temp_dir().join(format!("sb-same-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a")).unwrap();
        let (a, dotted) = (d.join("a"), d.join("a/../a"));
        assert!(same_path(&a, &dotted) && !same_path(&a, &d));
        assert!(same_dir(a.to_str().unwrap(), dotted.to_str().unwrap()));
        assert!(!same_dir(a.to_str().unwrap(), d.to_str().unwrap()));
        assert!(same_dir("/no/such", "/no/such") && !same_dir("/no/such", "/no/other"));
        assert!(same_path(Path::new("/no/such"), Path::new("/no/such")));
        #[cfg(unix)]
        {
            let link = d.join("link");
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&a, &link).unwrap();
            assert!(same_path(&a, &link));
            assert!(same_dir(a.to_str().unwrap(), link.to_str().unwrap()));
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn session_ids_with_path_parts_are_unsafe() {
        assert!(safe_session_id("abc-123"));
        for bad in ["", "a/b", "..", "a..b", "../x"] {
            assert!(!safe_session_id(bad), "{bad}");
        }
    }

    #[test]
    fn the_shell_fallback_is_the_login_shell_or_sh() {
        assert_eq!(SHELL_FALLBACK, "exec \"${SHELL:-/bin/sh}\"");
    }

    #[test]
    fn percent_encode_keeps_unreserved_and_escapes_the_rest() {
        assert_eq!(percent_encode("aZ09-._~"), "aZ09-._~");
        assert_eq!(percent_encode("a b/é&"), "a%20b%2F%C3%A9%26");
    }

    #[test]
    fn percent_decode_inverts_encode_and_reads_plus_as_space() {
        assert_eq!(percent_decode("a%20b%67"), "a bg");
        assert_eq!(percent_decode("a+b"), "a b");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz%4"), "%zz%4");
        let s = "a b/é&~";
        assert_eq!(percent_decode(&percent_encode(s)), s);
    }

    #[test]
    fn panic_text_reads_str_string_and_other_payloads() {
        assert_eq!(panic_text(&"x"), "x");
        assert_eq!(panic_text(&String::from("y")), "y");
        assert_eq!(panic_text(&5u8), "unknown panic");
    }

    #[test]
    fn tickets() {
        assert_eq!(ticket("feature/AS-1234-login").as_deref(), Some("AS-1234"));
        assert_eq!(ticket("feat/PROJ-12-x").as_deref(), Some("PROJ-12"));
        assert_eq!(ticket("fix/OPS2_X-7").as_deref(), Some("OPS2_X-7"));
        assert_eq!(ticket("CLASS-12").as_deref(), Some("CLASS-12"));
        assert_eq!(ticket("fix/issue-57-open-files"), None);
        assert_eq!(ticket("build/as-10844-version"), None);
        assert_eq!(ticket("X-12"), None);
        assert_eq!(ticket("feat/aCLASS-12"), None);
        assert_eq!(ticket("as-x12"), None);
        assert_eq!(ticket("main"), None);
        assert_eq!(ticket("AS-"), None);
        assert_eq!(ticket("AS-x"), None);
        assert_eq!(ticket_any("proj-9").as_deref(), Some("PROJ-9"));
    }

    #[test]
    fn exact_ticket_keys_only() {
        assert_eq!(ticket_exact("proj-9").as_deref(), Ok("PROJ-9"));
        assert_eq!(
            ticket_exact("feat/AS-1"),
            Err("'feat/AS-1' is not a ticket key (PROJECT-123)".to_string())
        );
        assert!(ticket_exact("").is_err());
    }

    #[test]
    fn configured_keys_match_lowercase_branches() {
        let keys = vec!["AS".to_string()];
        assert_eq!(
            ticket_in("build/as-10844-version", &keys).as_deref(),
            Some("AS-10844")
        );
        assert_eq!(ticket_in("feedback/As-7", &keys).as_deref(), Some("AS-7"));
        assert_eq!(ticket_in("fix/issue-57", &keys), None);
        assert_eq!(ticket_in("feat/OPS-3", &keys).as_deref(), Some("OPS-3"));
    }

    #[test]
    fn remotes() {
        let n = |u| normalize_remote(u);
        for odd in [
            "https://evil.example?x@github.com/o/r",
            "https://evil.example#@github.com/o/r",
            "https://evil.example\\@github.com/o/r",
            "https://github.com/o/r?x=1",
            "https://github.com/o/r#x",
            "evil example@github.com:o/r",
        ] {
            assert_eq!(n(odd), None, "{odd}");
        }
        assert_eq!(
            n("git@github.com:Acme/widget.git").as_deref(),
            Some("github.com/Acme/widget")
        );
        assert_eq!(
            n("ssh://git@host:2222/A/b.git").as_deref(),
            Some("host/A/b")
        );
        assert_eq!(
            n("https://user:tok@GitHub.com/A/b.git/").as_deref(),
            Some("github.com/A/b")
        );
        assert_eq!(n("https://host:443/A/b").as_deref(), Some("host/A/b"));
        assert_eq!(n("/srv/git/x.git").as_deref(), Some("local:/srv/git/x"));
        assert_eq!(n("file:///srv/x.git").as_deref(), Some("local:/srv/x"));
        assert_eq!(n(""), None);
    }

    #[cfg(unix)]
    #[test]
    fn only_regular_files_up_to_the_limit_are_read() {
        let d = std::env::temp_dir().join(format!("ov-readsmall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (file, link, fifo) = (d.join("a"), d.join("b"), d.join("pipe"));
        std::fs::write(&file, "1234").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        make_fifo(&fifo);
        assert_eq!(read_small(&file, 4).unwrap(), "1234");
        assert_eq!(read_small(&link, 4).unwrap(), "1234");
        assert!(read_small(&file, 3).is_err());
        assert!(read_small(&fifo, 4).is_err());
        assert!(read_small(&d, 4).is_err());
        assert!(read_small(Path::new("/dev/zero"), 4).is_err());
        let gone = read_small(&d.join("none"), 4).unwrap_err();
        assert_eq!(gone.kind(), std::io::ErrorKind::NotFound);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn printable_text_has_no_control_characters_and_keeps_every_language() {
        assert_eq!(
            printable("a\u{1b}[2Jb\r\nc\td\u{9b}1me\u{7f}\u{202e}f"),
            "a\u{fffd}[2Jb  c d\u{fffd}1me\u{fffd}f"
        );
        for s in [
            "été ñ",
            "日本語",
            "👩‍💻 ❤️",
            "שלום עולם",
            "مرحبا\u{200f}!",
            "می‌خواهم",
        ] {
            assert_eq!(printable(s), s);
        }
    }

    #[test]
    fn printable_output_keeps_lines_and_colours_only() {
        assert_eq!(
            coloured_text("a\tb\r\nc\rd\u{1b}[2J\u{1b}]0;t\u{7}\u{9b}e\u{8}"),
            "a\tb\nc\nd\u{fffd}[2J\u{fffd}]0;t\u{fffd}\u{fffd}e\u{fffd}"
        );
        assert_eq!(
            coloured_text("\u{1b}[1;38;5;208mété\u{1b}[0m 👩‍💻 שלום"),
            "\u{1b}[1;38;5;208mété\u{1b}[0m 👩‍💻 שלום\u{1b}[0m"
        );
        assert_eq!(
            coloured_text("\u{1b}[31\u{1b}[mx"),
            "\u{fffd}[31\u{1b}[mx\u{1b}[0m"
        );
        assert_eq!(coloured_text("plain\n"), "plain\n");
        assert_eq!(
            printable_text("a\n\u{1b}[8mété\u{1b}[0m"),
            "a\n\u{fffd}[8mété\u{fffd}[0m"
        );
    }

    const WORDS: [&str; 17] = [
        "/a b/c",
        "it's",
        "\\",
        "a\\",
        "\\\\x\\'y",
        "=ls",
        "$HOME `id` $(id)",
        "!x !!",
        "~",
        "*?[a]{b,c}",
        "a;b&c|d<e>f#g",
        "\"q\"",
        "",
        "été 👩‍💻 שלום",
        "-n",
        "%self ^ @x",
        "%self",
    ];

    #[cfg(unix)]
    #[test]
    fn quoted_words_come_back_unchanged_from_every_shell() {
        let words: Vec<String> = WORDS.iter().map(|w| w.to_string()).collect();
        let line: Vec<String> = words.iter().map(|w| shell_quote(w)).collect();
        let script = format!("printf '<%s>' {}", line.join(" "));
        let want: String = words.iter().map(|w| format!("<{w}>")).collect();
        let mut ran = 0;
        for shell in ["sh", "bash", "zsh", "dash", "fish"] {
            let Ok(o) = std::process::Command::new(shell)
                .args(["-c", &script])
                .output()
            else {
                continue;
            };
            assert_eq!(String::from_utf8_lossy(&o.stdout), want, "{shell}");
            ran += 1;
        }
        assert!(ran > 0);
    }

    #[test]
    fn no_quoted_backslash_is_left_inside_single_quotes() {
        for w in WORDS {
            let q = shell_quote(w);
            let mut inside = false;
            let mut it = q.chars();
            while let Some(c) = it.next() {
                match c {
                    '\'' => inside = !inside,
                    '\\' => {
                        assert!(!inside, "{q}");
                        it.next();
                    }
                    _ => {}
                }
            }
            assert!(!inside, "{q}");
        }
    }

    #[test]
    fn a_printed_command_fits_the_shell() {
        let argv: Vec<String> = ["claude", "--resume", "abc-1", "it's"]
            .map(String::from)
            .into();
        let line = |cwd, argv: &[String], ps| shell_line(cwd, argv, ps).unwrap();
        assert_eq!(
            line(Some("/w/a b"), &argv, false),
            "cd '/w/a b' && claude --resume abc-1 'it'\\''s'"
        );
        assert_eq!(line(None, &argv[..2], false), "claude --resume");
        assert!(shell_line(Some("/w/a\\b"), &argv, true).is_err());
        assert!(shell_line(None, &["claude".into(), "--%".into()], true).is_err());
        assert_eq!(
            line(Some("C:\\Users\\Zoé\\it's"), &argv, true),
            "Set-Location -LiteralPath 'C:\\Users\\Zoé\\it''s'; if ($?) { claude --resume abc-1 'it''s' }"
        );
        assert_eq!(
            line(
                Some("C:\\w"),
                &["C:\\a b\\x.exe".into(), "$(id)".into(), "’q".into()],
                true
            ),
            "Set-Location -LiteralPath C:\\w; if ($?) { & 'C:\\a b\\x.exe' '$(id)' '’’q' }"
        );
        assert!(shell_line(Some("/w/\u{1b}]0;x"), &argv, false).is_err());
        assert!(shell_line(None, &["a\nb".into()], true).is_err());
        assert!(shell_line(Some("/w/\u{202e}x"), &argv, false).is_err());
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("/a/b-c"), "/a/b-c");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn times() {
        let ms = parse_rfc3339("2026-10-28T09:00:00.000Z").unwrap();
        assert_eq!(format_rfc3339(ms), "2026-10-28T09:00:00Z");
        assert_eq!(parse_rfc3339("2026-10-28T11:00:00+02:00"), Some(ms));
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00.5Z"), Some(500));
        assert_eq!(parse_rfc3339("nope"), None);
    }

    #[test]
    fn ulids() {
        let a = ulid(1_793_178_000_000);
        assert_eq!(a.len(), 26);
        assert_ne!(a, ulid(1_793_178_000_000));
        assert!(ulid(1) < ulid(2));
    }
}
