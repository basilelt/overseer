//! The log of an extension: what it writes to stderr, the newest `CAP` bytes of it.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

pub const CAP: u64 = 256 * 1024;
pub const RETRY: Duration = Duration::from_secs(5);

/// Which file it is, whatever its name.
type Id = (u64, u64);

/// Copies `err` until it ends. Once `removed`, it is still read but written nowhere: a child that
/// outlives its extension must neither block nor bring the log back.
/// A log that can't be written, on a full disk for instance, is tried again with a later line.
pub fn copy(path: &Path, mut err: impl Read, retry: Duration, removed: &Mutex<bool>) {
    let removed = || removed.lock().unwrap_or_else(PoisonError::into_inner);
    let first = removed();
    let mut log = if *first { None } else { open(path) };
    drop(first);
    let mut tried = Instant::now();
    let mut buf = [0u8; 8192];
    while let Ok(n) = err.read(&mut buf) {
        if n == 0 {
            break;
        }
        let gone = removed();
        if *gone {
            log = None;
            continue;
        }
        let there = look(path);
        // Somebody may have deleted or replaced the file.
        let moved = log
            .as_ref()
            .is_some_and(|(_, id)| there.map(|(id, _)| id) != Some(*id));
        if moved || log.is_none() && tried.elapsed() >= retry {
            log = open(path);
            tried = Instant::now();
        }
        let Some((file, _)) = log.as_mut() else {
            continue;
        };
        if there.is_some_and(|(_, len)| len + n as u64 > CAP) {
            keep_newest(path);
        }
        if file.write_all(&buf[..n]).is_err() {
            log = None;
        }
    }
}

fn open(path: &Path) -> Option<(File, Id)> {
    let _ = std::fs::create_dir_all(path.parent()?);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()?;
    let (id, _) = identify(&file)?;
    Some((file, id))
}

#[cfg(unix)]
pub(crate) fn look(path: &Path) -> Option<(Id, u64)> {
    std::fs::metadata(path).ok().map(described)
}

#[cfg(unix)]
fn identify(file: &File) -> Option<(Id, u64)> {
    file.metadata().ok().map(described)
}

#[cfg(unix)]
fn described(m: std::fs::Metadata) -> (Id, u64) {
    use std::os::unix::fs::MetadataExt;
    ((m.dev(), m.ino()), m.len())
}

#[cfg(windows)]
pub(crate) fn look(path: &Path) -> Option<(Id, u64)> {
    identify(&File::open(path).ok()?)
}

#[cfg(windows)]
fn identify(file: &File) -> Option<(Id, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for as long as `file` is borrowed, and `i` is ours to fill.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut i) } == 0 {
        return None;
    }
    let long = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    Some((
        (
            i.dwVolumeSerialNumber.into(),
            long(i.nFileIndexHigh, i.nFileIndexLow),
        ),
        long(i.nFileSizeHigh, i.nFileSizeLow),
    ))
}

fn keep_newest(path: &Path) {
    let all = std::fs::read(path).unwrap_or_default();
    let half = &all[all.len().saturating_sub(CAP as usize / 2)..];
    let line = half
        .iter()
        .position(|b| *b == b'\n')
        .map_or(half.len(), |i| i + 1);
    let _ = std::fs::write(path, &half[line..]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn log() -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let d = std::env::temp_dir().join(format!("ov-extlog-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("extension-logs/x.log")
    }

    type Step = Box<dyn FnMut() -> Vec<u8>>;

    struct Steps(std::vec::IntoIter<Step>);

    impl Read for Steps {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let out = self.0.next().map(|mut f| f()).unwrap_or_default();
            buf[..out.len()].copy_from_slice(&out);
            Ok(out.len())
        }
    }

    fn step(mut before: impl FnMut() + 'static, line: &'static str) -> Step {
        Box::new(move || {
            before();
            line.into()
        })
    }

    fn chunk() -> Step {
        Box::new(|| b"0123456\n".repeat(1024))
    }

    fn run(path: &Path, steps: Vec<Step>, retry: Duration) -> String {
        copy(path, Steps(steps.into_iter()), retry, &Mutex::new(false));
        std::fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn a_log_deleted_by_hand_is_written_again_and_stays_capped() {
        let path = log();
        let gone = path.clone();
        let mut steps = vec![
            chunk(),
            step(move || std::fs::remove_file(&gone).unwrap(), "x\n"),
        ];
        steps.extend((0..40).map(|_| chunk()));
        steps.push(step(|| (), "last\n"));
        let text = run(&path, steps, RETRY);
        assert!(text.ends_with("0123456\nlast\n"));
        assert!(text.len() as u64 <= CAP);
    }

    #[test]
    fn a_file_put_in_place_of_the_log_gets_the_next_line_and_stays_capped() {
        for size in [4, CAP as usize] {
            let path = log();
            let to = path.clone();
            let replace = move || {
                std::fs::remove_file(&to).unwrap();
                std::fs::write(&to, b"abc\n".repeat(size / 4)).unwrap();
            };
            let steps = vec![step(|| (), "one\n"), step(replace, "new\n")];
            let text = run(&path, steps, RETRY);
            assert!(text.ends_with("abc\nnew\n"), "{size}");
            assert!(text.len() as u64 <= CAP, "{size}: {}", text.len());
        }
    }

    #[test]
    fn a_removed_extension_is_read_to_its_end_without_a_log() {
        let path = log();
        let removed = std::sync::Arc::new(Mutex::new(false));
        let (file, set) = (path.clone(), removed.clone());
        let remove = move || {
            *set.lock().unwrap() = true;
            std::fs::remove_file(&file).unwrap();
        };
        let read = std::rc::Rc::new(std::cell::Cell::new(false));
        let end = read.clone();
        let steps = vec![
            step(|| (), "one\n"),
            step(remove, "late\n"),
            step(move || end.set(true), "later\n"),
        ];
        copy(&path, Steps(steps.into_iter()), Duration::ZERO, &removed);
        assert!(read.get());
        assert!(!path.exists());
        copy(&path, &b"never\n"[..], Duration::ZERO, &removed);
        assert!(!path.exists());
    }

    #[cfg(target_os = "linux")]
    fn full_disk(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/dev/full", path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_log_found_by_a_retry_is_trimmed_first() {
        let path = log();
        full_disk(&path);
        let to = path.clone();
        let back = move || {
            std::fs::remove_file(&to).unwrap();
            std::fs::write(&to, b"0123456\n".repeat(CAP as usize / 8)).unwrap();
        };
        let steps = vec![step(|| (), "one\n"), step(back, "new\n")];
        let text = run(&path, steps, Duration::ZERO);
        assert!(text.ends_with("0123456\nnew\n"));
        assert!(text.len() as u64 <= CAP);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_log_that_could_not_be_written_is_tried_again() {
        for (retry, want) in [(Duration::ZERO, "two\n"), (Duration::from_secs(3600), "")] {
            let path = log();
            full_disk(&path);
            let full = path.clone();
            let freed = step(move || std::fs::remove_file(&full).unwrap(), "two\n");
            assert_eq!(run(&path, vec![step(|| (), "one\n"), freed], retry), want);
        }
    }
}
