use std::fs::{File, Metadata};
use std::io::{Error, ErrorKind, Read, Result};
use std::path::{Component, Path};

pub enum Entry {
    File(Opened),
    Link(String),
}

pub struct Opened {
    pub file: File,
    pub meta: Metadata,
    dir: sys::Dir,
    name: std::ffi::OsString,
}

fn split(path: &str) -> Result<(Vec<&std::ffi::OsStr>, &std::ffi::OsStr)> {
    let mut parts = vec![];
    for c in Path::new(path).components() {
        match c {
            Component::Normal(n) => parts.push(n),
            _ => return Err(Error::new(ErrorKind::InvalidInput, "not a relative path")),
        }
    }
    let name = parts
        .pop()
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "empty path"))?;
    Ok((parts, name))
}

pub fn open(root: &str, path: &str) -> Result<Entry> {
    let (parents, name) = split(path)?;
    let dir = sys::Dir::open(root, &parents)?;
    let Some(file) = dir.file(name)? else {
        return Ok(Entry::Link(dir.link(name)?));
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(Entry::File(Opened {
        file,
        meta,
        dir,
        name: name.to_owned(),
    }))
}

impl Opened {
    pub fn read(&self, cap: u64) -> Result<Vec<u8>> {
        use std::io::{Seek, SeekFrom};
        let mut out = vec![];
        (&self.file).seek(SeekFrom::Start(0))?;
        (&self.file).take(cap + 1).read_to_end(&mut out)?;
        if out.len() as u64 > cap {
            return Err(Error::new(ErrorKind::InvalidData, "too large"));
        }
        Ok(out)
    }

    pub fn replace(&self, was: &[u8], now: &[u8]) -> Result<()> {
        use std::io::Write;
        let tmp = format!(
            ".{}.overseer-{}",
            self.name.to_string_lossy(),
            crate::util::now_ms()
        );
        let mut f = self.dir.create(tmp.as_ref())?;
        let done = f
            .set_permissions(self.meta.permissions())
            .and_then(|_| f.write_all(now))
            .and_then(|_| {
                let mut cur = vec![];
                if let Some(c) = self.dir.file(&self.name)? {
                    if c.metadata()?.is_file() {
                        c.take(was.len() as u64 + 1).read_to_end(&mut cur)?;
                    }
                }
                if cur != was {
                    return Err(Error::new(
                        ErrorKind::ResourceBusy,
                        "the file changed in the meantime",
                    ));
                }
                self.dir.rename(tmp.as_ref(), &self.name)
            });
        if done.is_err() {
            self.dir.remove(tmp.as_ref());
        }
        done
    }
}

#[cfg(unix)]
mod sys {
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::io::{Error, ErrorKind, Result};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    pub struct Dir(File);

    fn c(name: &OsStr) -> Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| Error::from(ErrorKind::InvalidInput))
    }

    fn at(dir: &File, name: &OsStr, flags: i32) -> Result<File> {
        let name = c(name)?;
        let flags = flags | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o600) };
        if fd < 0 {
            return Err(Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    impl Dir {
        pub fn open(root: &str, parents: &[&OsStr]) -> Result<Dir> {
            let mut dir = File::open(root)?;
            for p in parents {
                dir = at(&dir, p, libc::O_RDONLY | libc::O_DIRECTORY)?;
            }
            Ok(Dir(dir))
        }

        pub fn file(&self, name: &OsStr) -> Result<Option<File>> {
            match at(&self.0, name, libc::O_RDONLY | libc::O_NONBLOCK) {
                Ok(f) => Ok(Some(f)),
                Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::EMLINK)) => Ok(None),
                Err(e) => Err(e),
            }
        }

        pub fn link(&self, name: &OsStr) -> Result<String> {
            let name = c(name)?;
            let mut buf = vec![0u8; libc::PATH_MAX as usize];
            let n = unsafe {
                libc::readlinkat(
                    self.0.as_raw_fd(),
                    name.as_ptr(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                )
            };
            if n < 0 {
                return Err(Error::last_os_error());
            }
            buf.truncate(n as usize);
            Ok(std::ffi::OsString::from_vec(buf)
                .to_string_lossy()
                .into_owned())
        }

        pub fn create(&self, name: &OsStr) -> Result<File> {
            at(&self.0, name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)
        }

        pub fn rename(&self, from: &OsStr, to: &OsStr) -> Result<()> {
            let (from, to, fd) = (c(from)?, c(to)?, self.0.as_raw_fd());
            match unsafe { libc::renameat(fd, from.as_ptr(), fd, to.as_ptr()) } {
                0 => Ok(()),
                _ => Err(Error::last_os_error()),
            }
        }

        pub fn remove(&self, name: &OsStr) {
            if let Ok(name) = c(name) {
                unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), 0) };
            }
        }
    }
}

#[cfg(not(unix))]
mod sys {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io::{Error, ErrorKind, Result};
    use std::path::PathBuf;

    pub struct Dir(PathBuf);

    impl Dir {
        pub fn open(root: &str, parents: &[&OsStr]) -> Result<Dir> {
            let root = std::path::Path::new(root).canonicalize()?;
            let mut dir = root.clone();
            dir.extend(parents);
            let dir = dir.canonicalize()?;
            if !dir.starts_with(&root) {
                return Err(Error::new(ErrorKind::InvalidInput, "outside the folder"));
            }
            Ok(Dir(dir))
        }

        pub fn file(&self, name: &OsStr) -> Result<Option<File>> {
            let p = self.0.join(name);
            let kind = std::fs::symlink_metadata(&p)?.file_type();
            if kind.is_symlink() {
                return Ok(None);
            }
            if !kind.is_file() {
                return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
            }
            File::open(p).map(Some)
        }

        pub fn link(&self, name: &OsStr) -> Result<String> {
            Ok(std::fs::read_link(self.0.join(name))?
                .to_string_lossy()
                .into_owned())
        }

        pub fn create(&self, name: &OsStr) -> Result<File> {
            File::options()
                .write(true)
                .create_new(true)
                .open(self.0.join(name))
        }

        pub fn rename(&self, from: &OsStr, to: &OsStr) -> Result<()> {
            std::fs::rename(self.0.join(from), self.0.join(to))
        }

        pub fn remove(&self, name: &OsStr) {
            let _ = std::fs::remove_file(self.0.join(name));
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn tmp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sb-inside-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("wt/sub")).unwrap();
        std::fs::write(d.join("secret"), "secret").unwrap();
        d
    }

    #[test]
    fn only_regular_files_of_the_folder_are_opened() {
        let d = tmp("open");
        let wt = d.join("wt");
        let root = wt.to_str().unwrap();
        std::fs::write(wt.join("sub/a"), "a").unwrap();
        symlink("../secret", wt.join("link")).unwrap();
        symlink(&d, wt.join("dir")).unwrap();
        let fifo = std::ffi::CString::new(wt.join("fifo").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let Ok(Entry::File(f)) = open(root, "sub/a") else {
            panic!("a regular file opens");
        };
        assert!(f.read(0).is_err());
        assert_eq!(f.read(1).unwrap(), b"a");
        let Ok(Entry::Link(to)) = open(root, "link") else {
            panic!("a link is not followed");
        };
        assert_eq!(to, "../secret");
        for p in [
            "dir/secret",
            "../secret",
            "/etc/passwd",
            "sub",
            "fifo",
            "",
            "gone",
        ] {
            assert!(open(root, p).is_err(), "{p}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_file_swapped_before_the_write_is_left_alone() {
        let d = tmp("swap");
        let wt = d.join("wt");
        let root = wt.to_str().unwrap();
        let a = wt.join("sub/a");
        std::fs::write(&a, "one").unwrap();
        std::fs::set_permissions(&a, std::fs::Permissions::from_mode(0o751)).unwrap();
        let get = || match open(root, "sub/a") {
            Ok(Entry::File(f)) => f,
            _ => panic!("opens"),
        };
        get().replace(b"one", b"two").unwrap();
        assert_eq!(std::fs::read(&a).unwrap(), b"two");
        let mode = std::fs::metadata(&a).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o751);

        let f = get();
        std::fs::write(&a, "newer").unwrap();
        assert!(f.replace(b"two", b"x").is_err());
        assert_eq!(std::fs::read(&a).unwrap(), b"newer");

        let f = get();
        std::fs::remove_file(&a).unwrap();
        symlink(d.join("secret"), &a).unwrap();
        assert!(f.replace(b"newer", b"x").is_err());

        std::fs::remove_file(&a).unwrap();
        std::fs::write(&a, "newer").unwrap();
        let f = get();
        std::fs::rename(wt.join("sub"), wt.join("old")).unwrap();
        symlink(&d, wt.join("sub")).unwrap();
        std::fs::write(d.join("a"), "outside").unwrap();
        f.replace(b"newer", b"x").unwrap();
        assert_eq!(std::fs::read(d.join("a")).unwrap(), b"outside");
        assert_eq!(std::fs::read(d.join("secret")).unwrap(), b"secret");
        assert_eq!(std::fs::read_dir(wt.join("old")).unwrap().count(), 1);
        std::fs::remove_dir_all(d).unwrap();
    }
}
