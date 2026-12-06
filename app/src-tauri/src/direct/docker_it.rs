use super::client::{self, Ask, Asker, Login, Passwords};
use super::hosts::{Auth, SavedHost};
use super::keys;
use super::{make_session, remove_old_key, send_key, Store};
use russh::keys::{PrivateKey, PublicKey};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, Once};

const NEW: &str = "overseer-sshd-new";
const STOCK: &str = "overseer-sshd-stock";

fn enabled() -> bool {
    if std::env::var("OVERSEER_DOCKER_TESTS").as_deref() == Ok("1") {
        return true;
    }
    eprintln!("skipped: set OVERSEER_DOCKER_TESTS=1");
    false
}

fn docker(args: &[&str]) -> (bool, String) {
    let out = Command::new("docker")
        .args(args)
        .output()
        .expect("docker is not available");
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

fn build(target: &str, tag: &str) {
    let ctx = Path::new(env!("CARGO_MANIFEST_DIR")).join("docker/sshd");
    let (ok, out) = docker(&[
        "build",
        "--target",
        target,
        "-t",
        tag,
        ctx.to_str().unwrap(),
    ]);
    assert!(ok, "docker build {target}: {out}");
}

fn images() {
    static BUILT: Once = Once::new();
    BUILT.call_once(|| {
        build("new", NEW);
        build("stock", STOCK);
    });
}

struct Sshd {
    name: String,
    port: u16,
}

impl Sshd {
    fn start(image: &str) -> Sshd {
        images();
        let (ok, id) = docker(&["run", "-d", "--rm", "-p", "127.0.0.1::22", image]);
        assert!(ok, "docker run: {id}");
        let name = id.trim().to_string();
        let mut sshd = Sshd { port: 0, name };
        let port = (0..50)
            .find_map(|_| {
                let (ok, out) = docker(&["port", &sshd.name, "22/tcp"]);
                let p = out.trim().rsplit(':').next()?.parse::<u16>().ok();
                (ok && p.is_some()).then_some(p).flatten()
            })
            .expect("no mapped port");
        sshd.port = port;
        for _ in 0..100 {
            if sshd.logs().contains("Server listening on") {
                return sshd;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("sshd did not start: {}", sshd.logs());
    }

    fn logs(&self) -> String {
        docker(&["logs", &self.name]).1
    }

    fn sh(&self, script: &str) -> String {
        let (ok, out) = docker(&["exec", &self.name, "sh", "-c", script]);
        assert!(ok, "{script}: {out}");
        out
    }

    fn host_key(&self) -> PublicKey {
        let line = self.sh("cat /etc/ssh/ssh_host_ed25519_key.pub");
        PublicKey::from_openssh(line.trim()).unwrap()
    }

    fn seed(&self, user: &str, lines: &[String]) {
        let body = lines.join("\n");
        self.sh(&format!(
            "mkdir -p /home/{user}/.ssh && printf '%s\\n' '{body}' > /home/{user}/.ssh/authorized_keys && chown -R {user}:{user} /home/{user}/.ssh && chmod 700 /home/{user}/.ssh && chmod 600 /home/{user}/.ssh/authorized_keys"
        ));
    }

    fn authorized(&self, user: &str) -> Vec<String> {
        self.sh(&format!("cat /home/{user}/.ssh/authorized_keys"))
            .lines()
            .map(String::from)
            .collect()
    }

    fn version(&self) -> String {
        self.sh("sshd -V 2>&1 | head -1; ssh -V 2>&1")
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = docker(&["rm", "-f", &self.name]);
    }
}

struct Phone {
    dir: PathBuf,
    store: Store,
}

impl Phone {
    fn new(name: &str) -> Phone {
        let dir = std::env::temp_dir().join(format!("sb-docker-it-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Phone {
            store: Store::new(&dir),
            dir,
        }
    }

    fn host(&self, sshd: &Sshd, user: &str, trusted: bool) -> String {
        let id = self
            .store
            .hosts()
            .save(SavedHost {
                host: "127.0.0.1".into(),
                port: sshd.port,
                user: user.into(),
                auth: Auth::Key,
                ..Default::default()
            })
            .unwrap()
            .last()
            .unwrap()
            .id
            .clone();
        if trusted {
            self.store
                .known()
                .trust("127.0.0.1", sshd.port, &sshd.host_key())
                .unwrap();
        }
        id
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn lines(keys: &[PrivateKey]) -> Vec<String> {
    keys.iter()
        .map(|k| keys::public_line(k.public_key()))
        .collect()
}

fn kinds(keys: &[PrivateKey]) -> Vec<String> {
    keys.iter().map(|k| keys::kind_of(k.public_key())).collect()
}

fn answering(password: &'static str) -> (Asker, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let ask: Asker = Arc::new(move |a| {
        let (what, answer) = match a {
            Ask::HostKey { host, .. } => (format!("hostkey {host}"), None),
            Ask::Password { who } => (format!("password {who}"), Some(password.to_string())),
        };
        seen.lock().unwrap().push(what);
        Box::pin(async move { answer })
    });
    (ask, asked)
}

async fn login(
    phone: &Phone,
    id: &str,
    current: Vec<PrivateKey>,
    previous: Vec<PrivateKey>,
    ask: Asker,
) -> Result<(), String> {
    let host = phone.store.hosts().get(id).unwrap();
    let s = make_session(&phone.store, &host, current, previous, ask, None);
    let conn = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        client::open(&host, &s, &Login::Any),
    )
    .await
    .expect("login timed out")?;
    let out = client::exec(&conn.main, "echo hello; id -un").await?;
    assert!(out.ok() && out.output.contains("hello"), "{}", out.detail());
    Ok(())
}

fn accepted<'a>(logs: &'a str, user: &str) -> Vec<&'a str> {
    logs.lines()
        .filter(|l| l.contains(&format!("Accepted publickey for {user}")))
        .collect()
}

#[tokio::test]
async fn mldsa44_ed25519_logs_in_on_openssh_10_6() {
    if !enabled() {
        return;
    }
    let sshd = Sshd::start(NEW);
    eprintln!("VERSION {}", sshd.version().trim());
    let q = sshd.sh("ssh -Q key");
    assert!(q.lines().any(|l| l == "ssh-mldsa44-ed25519"), "{q}");
    let phone = Phone::new("mldsa44");
    let set = phone.store.new_device_key("mldsa44-ed25519").unwrap();
    assert_eq!(kinds(&set), ["mldsa44-ed25519", "rsa-3072"]);
    sshd.seed("alice", &lines(&set[..1]));
    let id = phone.host(&sshd, "alice", true);
    let (ask, asked) = answering("unused");
    login(&phone, &id, set, vec![], ask).await.unwrap();
    assert!(asked.lock().unwrap().is_empty());
    let logs = sshd.logs();
    let ok = accepted(&logs, "alice");
    eprintln!("EVIDENCE {}", ok.join("\n"));
    assert!(ok.len() == 1 && ok[0].contains("MLDSA44-ED25519"), "{logs}");
}

#[tokio::test]
async fn mldsa87_p384_is_unknown_to_openssh_10_6_so_the_rsa_compat_key_logs_in() {
    if !enabled() {
        return;
    }
    let sshd = Sshd::start(NEW);
    let phone = Phone::new("mldsa87");
    let set = phone.store.new_device_key("mldsa87-p384").unwrap();
    assert_eq!(kinds(&set), ["mldsa87-p384", "rsa-3072"]);
    let id = phone.host(&sshd, "alice", true);
    sshd.seed("alice", &lines(&set[..1]));
    let (ask, _) = answering("unused");
    let err = login(&phone, &id, set.clone(), vec![], ask)
        .await
        .unwrap_err();
    assert!(
        err.contains("Permission denied") || err.contains("password"),
        "{err}"
    );
    sshd.seed("alice", &lines(&set));
    let (ask, _) = answering("unused");
    login(&phone, &id, set, vec![], ask).await.unwrap();
    let logs = sshd.logs();
    let ok = accepted(&logs, "alice");
    eprintln!("EVIDENCE {}", ok.join("\n"));
    assert_eq!(ok.len(), 1, "{logs}");
    assert!(ok[0].contains("RSA"), "{}", ok[0]);
}

#[tokio::test]
async fn stock_openssh_skips_the_mldsa_line_and_logs_in_with_the_rsa_compat_key() {
    if !enabled() {
        return;
    }
    let sshd = Sshd::start(STOCK);
    eprintln!("VERSION {}", sshd.version().trim());
    assert!(!sshd.sh("ssh -Q key").contains("mldsa"));
    let phone = Phone::new("stock-compat");
    let set = phone.store.new_device_key("mldsa44-ed25519").unwrap();
    let id = phone.host(&sshd, "alice", true);
    sshd.seed("alice", &lines(&set));
    let (ask, asked) = answering("unused");
    login(&phone, &id, set, vec![], ask).await.unwrap();
    assert!(asked.lock().unwrap().is_empty());
    let logs = sshd.logs();
    let ok = accepted(&logs, "alice");
    eprintln!("EVIDENCE {}", ok.join("\n"));
    assert_eq!(ok.len(), 1, "{logs}");
    assert!(ok[0].contains("RSA"), "{}", ok[0]);
}

async fn full_flow(image: &str, user: &str, expect_accepted: &[&str]) {
    let sshd = Sshd::start(image);
    let phone = Phone::new(&format!("flow-{image}-{user}"));
    let old_set = phone.store.new_device_key("ed25519").unwrap();
    let old_line = lines(&old_set);
    sshd.seed(user, &old_line);
    let id = phone.host(&sshd, user, true);
    let current = phone.store.new_device_key("mldsa44-ed25519").unwrap();

    let d = send_key(&phone.dir, &id).await.unwrap();
    assert_eq!(d.hosts.len(), 1);
    assert!(d.hosts[0].sent && !d.hosts[0].old_removed);
    assert_eq!(d.hosts[0].accepted, expect_accepted);
    let after_send = sshd.authorized(user);
    eprintln!(
        "AUTHORIZED after send ({image}, {user}): {} lines",
        after_send.len()
    );
    assert_eq!(after_send.len(), 3, "{after_send:?}");
    assert_eq!(after_send[0], old_line[0]);
    assert_eq!(after_send[1..], lines(&current)[..]);
    assert_eq!(
        sshd.sh(&format!("stat -c %a /home/{user}/.ssh/authorized_keys"))
            .trim(),
        "600"
    );

    let again = send_key(&phone.dir, &id).await.unwrap();
    assert_eq!(again.hosts[0].accepted, expect_accepted);
    assert_eq!(sshd.authorized(user).len(), 3, "idempotent");

    let d = remove_old_key(&phone.dir, &id).await.unwrap();
    assert!(d.hosts[0].old_removed && d.hosts[0].sent);
    let left = sshd.authorized(user);
    assert_eq!(left, lines(&current));
    let stat = sshd.sh(&format!(
        "stat -c '%a %U' /home/{user}/.ssh/authorized_keys; ls -A /home/{user}/.ssh"
    ));
    eprintln!(
        "AFTER REMOVE ({image}, {user}): {}",
        stat.trim().replace('\n', " | ")
    );
    assert!(stat.starts_with(&format!("600 {user}\n")), "{stat}");
    assert_eq!(stat.lines().count(), 2, "temp file left behind: {stat}");
    let err = login(&phone, &id, old_set, vec![], answering("x").0).await;
    assert!(err.is_err(), "the old key must be gone");
    let logs = sshd.logs();
    eprintln!(
        "EVIDENCE {image}/{user}\n{}",
        accepted(&logs, user).join("\n")
    );
}

#[tokio::test]
async fn sends_then_removes_the_old_key_on_openssh_10_6() {
    if !enabled() {
        return;
    }
    full_flow(NEW, "alice", &["mldsa44-ed25519", "rsa-3072"]).await;
}

#[tokio::test]
async fn sends_then_removes_the_old_key_on_stock_openssh() {
    if !enabled() {
        return;
    }
    full_flow(STOCK, "alice", &["rsa-3072"]).await;
}

#[tokio::test]
async fn sends_then_removes_the_old_key_for_a_fish_login_shell() {
    if !enabled() {
        return;
    }
    let sshd = Sshd::start(NEW);
    assert!(sshd.sh("getent passwd fisher").contains("/usr/bin/fish"));
    drop(sshd);
    full_flow(NEW, "fisher", &["mldsa44-ed25519", "rsa-3072"]).await;
}

#[tokio::test]
async fn refuses_an_unpaired_host_without_touching_the_server() {
    if !enabled() {
        return;
    }
    let sshd = Sshd::start(STOCK);
    let phone = Phone::new("unpaired");
    phone.store.new_device_key("ed25519").unwrap();
    let id = phone.host(&sshd, "alice", false);
    let err = send_key(&phone.dir, &id).await.unwrap_err();
    assert!(
        err.ends_with("is not paired yet: connect to it once from this phone first"),
        "{err}"
    );
    assert!(phone.store.known().path().metadata().is_err());
    assert!(!sshd.logs().contains("Accepted"));
}

async fn four_identities_without_an_installed_key(image: &str) {
    let sshd = Sshd::start(image);
    let phone = Phone::new(&format!("four-{image}"));
    phone.store.new_device_key("ed25519").unwrap();
    phone.store.new_device_key("ecdsa-p384").unwrap();
    phone.store.new_device_key("mldsa44-ed25519").unwrap();
    let (current, previous) = phone.store.device_keys().unwrap();
    assert_eq!(current.len() + previous.len(), 3);
    let mut previous = previous;
    previous.push(keys::generate("rsa-4096", "extra").unwrap());
    assert_eq!(current.len() + previous.len(), 4);
    let id = phone.host(&sshd, "alice", true);

    let (ask, asked) = answering("s3cret");
    login(&phone, &id, current.clone(), previous.clone(), ask)
        .await
        .unwrap();
    assert_eq!(asked.lock().unwrap().len(), 1);
    let logs = sshd.logs();
    assert!(logs.contains("Accepted password for alice"), "{logs}");
    assert!(!logs.contains("Too many authentication failures"), "{logs}");
    super::PasswordCache {
        remember: false,
        secrets: phone.store.secrets(),
    }
    .rejected(&format!("alice@127.0.0.1:{}", sshd.port));
    let failed = logs.matches("Failed publickey for alice").count();
    eprintln!("EVIDENCE {image}: {failed} publickey failures before 'Accepted password for alice'");

    let (ask, _) = answering("wrong");
    let err = login(&phone, &id, current, previous, ask)
        .await
        .unwrap_err();
    assert!(err.contains("wrong password"), "{err}");
    let logs = sshd.logs();
    assert!(!logs.contains("Too many authentication failures"), "{logs}");
    assert!(!logs.contains("maximum authentication attempts"), "{logs}");
}

#[tokio::test]
async fn a_host_without_the_key_still_reaches_the_password_with_four_identities_on_openssh_10_6() {
    if !enabled() {
        return;
    }
    four_identities_without_an_installed_key(NEW).await;
}

#[tokio::test]
async fn a_host_without_the_key_still_reaches_the_password_with_four_identities_on_stock_openssh() {
    if !enabled() {
        return;
    }
    four_identities_without_an_installed_key(STOCK).await;
}
