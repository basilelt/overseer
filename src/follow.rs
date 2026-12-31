use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const WHOLE: u64 = 2 << 20;
const HEAD: u64 = 256 << 10;
const TAIL: u64 = 512 << 10;
const HEAD_MOST: u64 = 32 << 20;
const START: u64 = 256;

/// What a caller keeps of a session file, line by line.
pub trait Digest: Clone + Default {
    /// Whether it holds the first message, which only the start of a file has.
    fn begun(&self) -> bool;

    fn line(&mut self, line: &[u8]);
}

struct Slot<T> {
    file: u64,
    len: u64,
    mtime: i64,
    offset: u64,
    start: (u64, u64),
    kept: T,
}

/// Session files read once, then only where they grew.
pub struct Follow<T>(Mutex<Option<HashMap<PathBuf, Slot<T>>>>);

/// What tells a file from another one that took its name.
pub fn file_id(path: &Path) -> u64 {
    crate::extlog::look(path).map_or(0, |((_, id), _)| id)
}

fn feed<T: Digest>(f: &mut std::fs::File, from: u64, to: u64, kept: &mut T) -> Option<u64> {
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::with_capacity((to - from) as usize);
    f.take(to - from).read_to_end(&mut buf).ok()?;
    let end = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    for line in buf[..end].split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        kept.line(line);
    }
    Some(from + end as u64)
}

fn start_of(f: &mut std::fs::File, len: u64) -> Option<(u64, u64)> {
    f.seek(SeekFrom::Start(0)).ok()?;
    let mut buf = vec![];
    f.take(len).read_to_end(&mut buf).ok()?;
    Some((len, crate::review::diff::fnv(&buf)))
}

#[allow(clippy::new_without_default)]
impl<T: Digest> Follow<T> {
    pub const fn new() -> Follow<T> {
        Follow(Mutex::new(None))
    }

    pub fn read(&self, path: &Path, m: &std::fs::Metadata, mtime: i64) -> Option<T> {
        let len = m.len();
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let map = g.get_or_insert_with(HashMap::new);
        let known = map.get(path);
        if let Some(s) = known.filter(|s| s.len == len && s.mtime == mtime) {
            return Some(s.kept.clone());
        }
        if !m.is_file() {
            return None;
        }
        let file = file_id(path);
        let mut f = std::fs::File::open(path).ok()?;
        let known = known
            .filter(|s| s.file == file && s.len <= len)
            .filter(|s| start_of(&mut f, s.start.0) == Some(s.start));
        let (mut offset, mut kept) =
            known.map_or((0, T::default()), |s| (s.offset, s.kept.clone()));
        if offset == 0 && len > WHOLE {
            // A first message with a screenshot can be longer than the usual start.
            let mut to = HEAD;
            loop {
                offset = feed(&mut f, offset, to.min(len), &mut kept)?;
                if kept.begun() || to >= len.min(HEAD_MOST) {
                    break;
                }
                to *= 4;
            }
            offset = offset.max(len - TAIL);
        }
        offset = feed(&mut f, offset, len, &mut kept)?;
        let slot = Slot {
            file,
            len,
            mtime,
            offset,
            start: start_of(&mut f, offset.min(START))?,
            kept: kept.clone(),
        };
        map.insert(path.to_path_buf(), slot);
        Some(kept)
    }

    /// Forgets the files of `root` that `seen` no longer lists.
    pub fn retain(&self, root: &Path, seen: impl Fn(&Path) -> bool) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = g.as_mut() {
            map.retain(|p, _| !p.starts_with(root) || seen(p));
        }
    }
}

pub fn millis(m: &std::fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[derive(Clone, Default)]
    struct Lines(Vec<usize>);

    impl Digest for Lines {
        fn begun(&self) -> bool {
            self.0.iter().any(|n| *n > 100)
        }

        fn line(&mut self, line: &[u8]) {
            self.0.push(line.len());
        }
    }

    fn read(f: &Follow<Lines>, p: &Path) -> Vec<usize> {
        let m = std::fs::metadata(p).unwrap();
        f.read(p, &m, millis(&m)).unwrap().0
    }

    #[test]
    fn a_file_is_read_where_it_grew_and_again_when_it_was_replaced() {
        let d = std::env::temp_dir().join(format!("ov-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.jsonl");
        let f: Follow<Lines> = Follow::new();
        std::fs::write(&p, "a\nbb\nhal").unwrap();
        assert_eq!(read(&f, &p), [1, 2], "an unfinished line waits");
        let mut o = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        o.write_all(b"f\n").unwrap();
        assert_eq!(read(&f, &p), [1, 2, 4]);
        std::fs::write(d.join("b"), "cccccc\ncccccc\n").unwrap();
        std::fs::rename(d.join("b"), &p).unwrap();
        assert_eq!(read(&f, &p), [6, 6]);
        std::fs::write(&p, "d\n").unwrap();
        assert_eq!(read(&f, &p), [1]);
        f.retain(&d, |_| false);
        assert!(f.0.lock().unwrap().as_ref().unwrap().is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_first_line_longer_than_the_start_is_read_whole() {
        let p = std::env::temp_dir().join(format!("ov-follow-long-{}", std::process::id()));
        let long = 3 << 20;
        let rest = "y\n".repeat(1 << 20);
        std::fs::write(&p, format!("a\n{}\n{rest}", "x".repeat(long))).unwrap();
        let n = read(&Follow::new(), &p);
        assert_eq!(n[..2], [1, long]);
        assert!(n.len() < 1 << 20, "not all of what comes after it");
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn a_file_written_again_in_place_is_read_from_its_start() {
        let p = std::env::temp_dir().join(format!("ov-follow-again-{}", std::process::id()));
        let f: Follow<Lines> = Follow::new();
        std::fs::write(&p, "a\nbb\n").unwrap();
        assert_eq!(read(&f, &p), [1, 2]);
        std::fs::write(&p, "cccc\nbb\nddd\n").unwrap();
        assert_eq!(read(&f, &p), [4, 2, 3]);
        std::fs::remove_file(&p).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn what_is_not_a_file_is_never_opened() {
        let p = std::env::temp_dir().join(format!("ov-follow-pipe-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let made = std::process::Command::new("mkfifo").arg(&p).status();
        assert!(made.unwrap().success());
        let m = std::fs::metadata(&p).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let q = p.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Follow::<Lines>::new().read(&q, &m, 1).is_none());
        });
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(10)),
            Ok(true)
        );
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn only_the_two_ends_of_a_large_file_are_read() {
        let p = std::env::temp_dir().join(format!("ov-follow-big-{}", std::process::id()));
        let line = format!("{}\n", "x".repeat(1023));
        std::fs::write(&p, line.repeat(8 << 10)).unwrap();
        let n = read(&Follow::new(), &p).len() as u64;
        assert_eq!(n, (HEAD + TAIL) / 1024);
        std::fs::remove_file(&p).unwrap();
    }
}
