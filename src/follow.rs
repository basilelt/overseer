use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const WHOLE: u64 = 2 << 20;
const HEAD: u64 = 256 << 10;
const TAIL: u64 = 512 << 10;

/// What a caller keeps of a session file, line by line.
pub trait Digest: Clone + Default {
    fn line(&mut self, line: &[u8]);
}

struct Slot<T> {
    file: u64,
    len: u64,
    mtime: i64,
    offset: u64,
    kept: T,
}

/// Session files read once, then only where they grew.
pub struct Follow<T>(Mutex<Option<HashMap<PathBuf, Slot<T>>>>);

#[cfg(unix)]
pub fn file_id(m: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(m)
}

#[cfg(not(unix))]
pub fn file_id(_: &std::fs::Metadata) -> u64 {
    0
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

#[allow(clippy::new_without_default)]
impl<T: Digest> Follow<T> {
    pub const fn new() -> Follow<T> {
        Follow(Mutex::new(None))
    }

    pub fn read(&self, path: &Path, m: &std::fs::Metadata, mtime: i64) -> Option<T> {
        let (file, len) = (file_id(m), m.len());
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let map = g.get_or_insert_with(HashMap::new);
        let known = map.get(path).filter(|s| s.file == file && s.len <= len);
        if let Some(s) = known.filter(|s| s.len == len && s.mtime == mtime) {
            return Some(s.kept.clone());
        }
        let (mut offset, mut kept) =
            known.map_or((0, T::default()), |s| (s.offset, s.kept.clone()));
        let mut f = std::fs::File::open(path).ok()?;
        if offset == 0 && len > WHOLE {
            feed(&mut f, 0, HEAD, &mut kept)?;
            offset = len - TAIL;
        }
        offset = feed(&mut f, offset, len, &mut kept)?;
        let slot = Slot {
            file,
            len,
            mtime,
            offset,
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
        if cfg!(unix) {
            assert_eq!(read(&f, &p), [6, 6]);
        }
        std::fs::write(&p, "d\n").unwrap();
        assert_eq!(read(&f, &p), [1]);
        f.retain(&d, |_| false);
        assert!(f.0.lock().unwrap().as_ref().unwrap().is_empty());
        std::fs::remove_dir_all(&d).unwrap();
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
