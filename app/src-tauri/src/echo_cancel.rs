//! WebKitGTK accepts `echoCancellation` but cancels nothing, so hands-free voice hears the replies it
//! reads aloud. PipeWire ships the WebRTC canceller: while voice listens, a `pw-cli` process offers a
//! microphone without what the speakers play. Nothing is left behind: PipeWire drops it with the
//! process, and the process ends when its stdin closes, whether voice stops or the app dies.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

const SCRIPT: &str = r#"pw-cli -m load-module libpipewire-module-echo-cancel "$0" </dev/null >/dev/null 2>&1 & cat >/dev/null; kill $!"#;
const ARGS: &str = r#"{ library.name = aec/libspa-aec-webrtc monitor.mode = true node.description = "Overseer echo cancellation" capture.props = { node.name = overseer_echo_capture node.passive = true } source.props = { node.name = overseer_echo_free node.description = "NAME" } sink.props = { node.name = overseer_echo_playback } }"#;

#[derive(Default)]
struct Canceller {
    windows: HashSet<String>,
    child: Option<Child>,
    runs: u32,
}

static CANCELLER: Mutex<Option<Canceller>> = Mutex::new(None);

fn available(path: Option<&OsStr>, runtime: Option<&OsStr>) -> bool {
    runtime.is_some_and(|d| Path::new(d).join("pipewire-0").exists())
        && path.is_some_and(|p| std::env::split_paths(p).any(|d| d.join("pw-cli").is_file()))
}

fn spawn(path: &OsStr, name: &str) -> Option<Child> {
    Command::new("/bin/sh")
        .args(["-c", SCRIPT, &ARGS.replace("NAME", name)])
        .env("PATH", path)
        // An AppImage points it at its own libraries, which the system's PipeWire tools must not load.
        .env_remove("LD_LIBRARY_PATH")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

impl Canceller {
    /// A name of its own for each run: the page may still see the one that just ended.
    fn name(&self) -> String {
        format!("Overseer echo-free microphone {}", self.runs)
    }

    fn start(&mut self, label: &str, path: &OsStr) -> Option<String> {
        if !self
            .child
            .as_mut()
            .is_some_and(|c| matches!(c.try_wait(), Ok(None)))
        {
            self.runs += 1;
            self.child = spawn(path, &self.name());
        }
        self.child.as_ref()?;
        self.windows.insert(label.to_string());
        Some(self.name())
    }

    fn stop(&mut self, label: &str) {
        self.windows.remove(label);
        if !self.windows.is_empty() {
            return;
        }
        if let Some(mut child) = self.child.take() {
            drop(child.stdin.take());
            std::thread::spawn(move || child.wait());
        }
    }
}

fn with<T>(f: impl FnOnce(&mut Canceller) -> T) -> T {
    f(CANCELLER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Canceller::default))
}

/// The name of the microphone without the echo, which appears in a moment.
pub fn start(label: &str) -> Option<String> {
    let path = std::env::var_os("PATH");
    let runtime =
        std::env::var_os("PIPEWIRE_RUNTIME_DIR").or_else(|| std::env::var_os("XDG_RUNTIME_DIR"));
    available(path.as_deref(), runtime.as_deref())
        .then(|| with(|c| c.start(label, path.as_deref().unwrap_or_default())))
        .flatten()
}

pub fn stop(label: &str) {
    with(|c| c.stop(label));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    fn fake(name: &str) -> (PathBuf, std::ffi::OsString) {
        let dir = std::env::temp_dir().join(format!("sb-echo-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tool = dir.join("pw-cli");
        std::fs::write(
            &tool,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > {0}/args\necho $$ >> {0}/pids\nexec sleep 60\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths(
            std::iter::once(dir.clone())
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        (dir, path)
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(Instant::now() < end, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn pids(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("pids"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn alive(pid: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|s| !s.rsplit(')').next().unwrap_or("").starts_with(" Z"))
    }

    #[test]
    fn runs_once_for_all_windows_and_ends_with_the_last_one() {
        let (dir, path) = fake("windows");
        let mut c = Canceller::default();
        let name = c.start("main", &path).unwrap();
        until("started", || pids(&dir).len() == 1);
        assert_eq!(c.start("w-2", &path).as_ref(), Some(&name));
        c.stop("main");
        c.stop("main");
        let pid = pids(&dir)[0].clone();
        assert!(alive(&pid));
        assert_eq!(pids(&dir).len(), 1);
        c.stop("w-2");
        until("stopped", || !alive(&pid));
        let args = std::fs::read_to_string(dir.join("args")).unwrap();
        assert!(args.starts_with("-m\nload-module\nlibpipewire-module-echo-cancel\n{"));
        assert!(args.contains(&format!("node.description = \"{name}\"")));
        assert_ne!(c.start("main", &path).unwrap(), name);
        c.stop("main");
        until("stopped again", || {
            pids(&dir).len() < 2 || !alive(&pids(&dir)[1])
        });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ends_when_the_app_dies() {
        let (dir, path) = fake("dies");
        let mut child = spawn(&path, "x").unwrap();
        until("started", || pids(&dir).len() == 1);
        drop(child.stdin.take());
        let pid = pids(&dir)[0].clone();
        until("stopped", || !alive(&pid));
        child.wait().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn needs_a_pipewire_server_and_its_tool() {
        let (dir, path) = fake("needs");
        assert!(!available(Some(&path), Some(dir.as_os_str())));
        std::fs::write(dir.join("pipewire-0"), "").unwrap();
        assert!(available(Some(&path), Some(dir.as_os_str())));
        assert!(!available(
            Some(OsStr::new("/nowhere")),
            Some(dir.as_os_str())
        ));
        assert!(!available(Some(&path), None));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
