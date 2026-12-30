use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use crate::redact::redact;

pub const FILE: &str = "daemon.log";
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const KEEP: usize = 5;
const WINDOW: u64 = 1 << 20;
pub fn stamp(ms: i64) -> String {
    let s = crate::util::format_rfc3339(ms);
    format!("{}.{:03}Z", &s[..s.len() - 1], ms.rem_euclid(1000))
}

pub fn line(level: &str, msg: &str) {
    eprintln!(
        "{} {} {msg}",
        stamp(crate::util::now_ms()),
        level.to_ascii_uppercase()
    );
}

const SUPERVISE_MAX_BACKOFF: Duration = Duration::from_secs(60);
const SUPERVISE_HEALTHY: Duration = Duration::from_secs(300);

pub fn supervise<F>(name: &'static str, f: F) -> bool
where
    F: Fn() + Send + 'static,
{
    supervise_with(name, Duration::from_secs(1), f)
}

pub fn supervise_with<F>(name: &'static str, first: Duration, f: F) -> bool
where
    F: Fn() + Send + 'static,
{
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let mut backoff = first;
            loop {
                let began = Instant::now();
                let Err(p) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&f)) else {
                    return;
                };
                if began.elapsed() >= SUPERVISE_HEALTHY {
                    backoff = first;
                }
                line(
                    "error",
                    &format!(
                        "overseer daemon: {name} thread panicked ({}); restarting in {} ms",
                        crate::util::panic_text(p.as_ref()),
                        backoff.as_millis()
                    ),
                );
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(SUPERVISE_MAX_BACKOFF);
            }
        })
        .is_ok()
}

fn rotated(dir: &Path, i: usize) -> PathBuf {
    dir.join(format!("{FILE}.{i}"))
}

pub fn rotate(dir: &Path, max: u64, keep: usize) -> io::Result<bool> {
    let log = dir.join(FILE);
    match fs::metadata(&log) {
        Ok(m) if m.len() > max => {}
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    }
    if keep >= 2 {
        let _ = fs::remove_file(rotated(dir, keep - 1));
        for i in (1..keep - 1).rev() {
            let from = rotated(dir, i);
            if from.exists() {
                fs::rename(&from, rotated(dir, i + 1))?;
            }
        }
        fs::copy(&log, rotated(dir, 1))?;
    }
    OpenOptions::new().write(true).open(&log)?.set_len(0)?;
    Ok(true)
}

pub fn rotate_forever(dir: PathBuf) {
    loop {
        let _ = rotate(&dir, MAX_BYTES, KEEP);
        std::thread::sleep(Duration::from_secs(60));
    }
}

fn last_lines(p: &Path) -> Vec<String> {
    let Ok(mut f) = File::open(p) else {
        return vec![];
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let from = len.saturating_sub(WINDOW);
    if f.seek(SeekFrom::Start(from)).is_err() {
        return vec![];
    }
    let mut buf = Vec::new();
    if f.take(WINDOW).read_to_end(&mut buf).is_err() {
        return vec![];
    }
    let mut lines: Vec<String> = String::from_utf8_lossy(&buf)
        .lines()
        .map(String::from)
        .collect();
    if from > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    lines
}

pub fn tail(dir: &Path, n: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in [dir.join(FILE), rotated(dir, 1)] {
        if out.len() >= n {
            break;
        }
        let mut lines = last_lines(&p);
        let start = lines.len().saturating_sub(n - out.len());
        let mut lines = lines.split_off(start);
        lines.append(&mut out);
        out = lines;
    }
    out.iter().map(|l| redact(l)).collect()
}

pub fn api(dir: &Path, query: Option<&str>) -> Value {
    let n = query
        .and_then(|t| t.parse::<usize>().ok())
        .unwrap_or(300)
        .clamp(1, 5000);
    let path = dir.join(FILE);
    let path = std::path::absolute(&path).unwrap_or(path);
    json!({"path": path.to_string_lossy(), "lines": tail(dir, n)})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supervised_threads_restart_after_a_panic_and_stop_when_done() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        let runs = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = std::sync::mpsc::channel();
        let r = runs.clone();
        assert!(supervise_with(
            "sb-test-sup",
            Duration::from_millis(5),
            move || {
                let n = r.fetch_add(1, Ordering::SeqCst) + 1;
                if n < 3 {
                    panic!("boom {n}");
                }
                let _ = tx.send(n);
            }
        ));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(3));
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(runs.load(Ordering::SeqCst), 3);
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sb-dlog-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn read(d: &Path, name: &str) -> String {
        fs::read_to_string(d.join(name)).unwrap_or_default()
    }

    #[test]
    fn stamps() {
        assert_eq!(stamp(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(stamp(1_709_210_096_789), "2024-02-29T12:34:56.789Z");
    }

    #[test]
    fn rotation_shifts_keeps_and_truncates() {
        let d = dir("rotate");
        fs::write(d.join(FILE), "small\n").unwrap();
        assert!(!rotate(&d, 100, 5).unwrap());
        assert_eq!(read(&d, FILE), "small\n");
        for g in 1..=6 {
            fs::write(d.join(FILE), format!("gen{g}\n").repeat(21)).unwrap();
            assert!(rotate(&d, 100, 5).unwrap());
            assert_eq!(fs::metadata(d.join(FILE)).unwrap().len(), 0);
        }
        assert_eq!(read(&d, "daemon.log.1"), "gen6\n".repeat(21));
        assert_eq!(read(&d, "daemon.log.2"), "gen5\n".repeat(21));
        assert_eq!(read(&d, "daemon.log.4"), "gen3\n".repeat(21));
        assert!(!d.join("daemon.log.5").exists());
        let n = fs::read_dir(&d).unwrap().count();
        assert_eq!(n, 5);
        let missing = dir("missing");
        assert!(!rotate(&missing, 100, 5).unwrap());
        let _ = fs::remove_dir_all(&missing);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn rotation_keeps_appending_through_the_same_fd() {
        use std::io::Write;
        let d = dir("append");
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(d.join(FILE))
            .unwrap();
        f.write_all(&[b'x'; 200]).unwrap();
        assert!(rotate(&d, 100, 5).unwrap());
        f.write_all(b"after\n").unwrap();
        assert_eq!(read(&d, FILE), "after\n");
        let _ = fs::remove_dir_all(&d);
    }

    const CASES: &str = r#"Authorization: Bearer abc.def-123 => Authorization: Bearer ***
sent bearer xyz to host => sent bearer *** to host
token=abc123&x=1 => token=***&x=1
TOKEN: abc123 => TOKEN: ***
{"token":"abc","n":1} => {"token":"***","n":1}
{"password": "p\"w d"} => {"password": "***"}
passwd=hunter2 next => passwd=*** next
Secret = s3cr3t => Secret = ***
api_key=k1, apikey: k2 => api_key=***, apikey: ***
GITHUB_TOKEN=ghp_abc => GITHUB_TOKEN=***
authorization=Basic dXNlcjpw => authorization=Basic ***
push with ghp_A1b2C3_d4 ok => push with ghp_*** ok
gho_x ghu_y ghs_z ghr_w => gho_*** ghu_*** ghs_*** ghr_***
key AKIAIOSFODNN7EXAMPLE end => key *** end
tmp ASIAIOSFODNN7EXAMPLE end => tmp *** end
AKIA short and xAKIAIOSFODNN7EXAMPLE stay => AKIA short and xAKIAIOSFODNN7EXAMPLE stay
pat github_pat_11AB_cd => pat github_pat_***
key sk-abcdefghijklmnop-123 end => key sk-*** end
sk-short stays => sk-short stays
clone https://user:pa55@github.com/a/b.git => clone https://***@github.com/a/b.git
http://host:8080/x and ssh://git@h/r => http://host:8080/x and ssh://git@h/r"#;

    #[test]
    fn redaction_covers_the_table_shared_with_the_apps() {
        let table: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/redact.json")).unwrap();
        let list = |v: &serde_json::Value| -> Vec<String> {
            serde_json::from_value(v.clone()).unwrap_or_default()
        };
        for c in table["masked"].as_array().unwrap() {
            let input = c["in"].as_str().unwrap();
            let got = redact(input);
            if let Some(want) = c["out"].as_str() {
                assert_eq!(got, want, "{input}");
            }
            for s in list(&c["gone"]) {
                assert!(!got.contains(&s), "{input} => {got}");
            }
            for s in list(&c["kept"]) {
                assert!(got.contains(&s), "{input} => {got}");
            }
            assert_eq!(redact(&got), got);
        }
        for s in list(&table["plain"]) {
            assert_eq!(redact(&s), s);
        }
    }

    #[test]
    fn redacts_secrets() {
        for case in CASES.lines() {
            let (input, want) = case.split_once(" => ").unwrap();
            assert_eq!(redact(input), want, "{input}");
        }
        let plain = "overseer daemon: listening on /run/x.sock (tokens: 3, é ünïcode)";
        assert_eq!(redact(plain), plain);
    }

    #[test]
    fn tails_across_rotated_files() {
        let d = dir("tail");
        assert!(tail(&d, 10).is_empty());
        fs::write(d.join("daemon.log.1"), "a1\na2\na3 token=x\n").unwrap();
        fs::write(d.join("daemon.log.2"), "old\n").unwrap();
        fs::write(d.join(FILE), "b1\nb2\n").unwrap();
        assert_eq!(tail(&d, 1), ["b2"]);
        assert_eq!(tail(&d, 2), ["b1", "b2"]);
        assert_eq!(tail(&d, 4), ["a2", "a3 token=***", "b1", "b2"]);
        assert_eq!(tail(&d, 100).len(), 5);
        let v = api(&d, Some("3"));
        assert_eq!(v["lines"], json!(["a3 token=***", "b1", "b2"]));
        assert!(v["path"].as_str().unwrap().ends_with(FILE));
        assert_eq!(api(&d, Some("0"))["lines"], json!(["b2"]));
        assert_eq!(api(&d, Some("nope"))["lines"].as_array().unwrap().len(), 5);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn tail_reads_only_the_end_of_big_files() {
        let d = dir("big");
        let mut s = "x".repeat(WINDOW as usize + 10);
        s.push_str("\nlast\n");
        fs::write(d.join(FILE), s).unwrap();
        assert_eq!(tail(&d, 5000), ["last"]);
        let _ = fs::remove_dir_all(&d);
    }
}
