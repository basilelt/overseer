use super::client::{self, Ask, Asker, Passwords, Session};
use super::hosts::{Auth as HostAuth, Endpoint, SavedHost};
use super::keys;
use super::known::{KnownHosts, Verdict};
use crate::install::{Platform, SERVER_VERSION};
use crate::mux::BANNER;
use crate::ssh::{Fetch, FetchFuture};
use russh::keys::{PrivateKey, PublicKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, VerifiedPublicKey};
use russh::{Channel, ChannelId, MethodKind, MethodSet};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone)]
struct Fake {
    allowed: Arc<Mutex<Vec<PublicKey>>>,
    installable: Vec<PublicKey>,
    script: Arc<Mutex<(u32, String)>>,
    password: Option<String>,
    installed: bool,
    commands: Arc<Mutex<Vec<String>>>,
    input: Arc<Mutex<Vec<u8>>>,
    uploads: Arc<Mutex<Vec<Vec<u8>>>>,
    exec: Option<ChannelId>,
}

enum Request {
    Run,
    Install(Vec<u8>),
    Bad,
}

fn request(buf: &[u8]) -> Option<Request> {
    if buf.starts_with(b"RUN\n") {
        return Some(Request::Run);
    }
    let nl = buf.iter().position(|b| *b == b'\n')?;
    let head = String::from_utf8_lossy(&buf[..nl]).into_owned();
    let mut words = head.split_whitespace();
    let (Some("INSTALL"), Some(size), Some(hash)) = (
        words.next(),
        words.next().and_then(|n| n.parse::<usize>().ok()),
        words.next(),
    ) else {
        return Some(Request::Bad);
    };
    let body = buf.get(nl + 1..nl + 1 + size)?;
    Some(if crate::install::sha256_hex(body) == hash {
        Request::Install(body.to_vec())
    } else {
        Request::Bad
    })
}

impl server::Handler for Fake {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        _: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        if self
            .allowed
            .lock()
            .unwrap()
            .iter()
            .any(|k| k.key_data() == key.public_key.key_data())
        {
            return Ok(Auth::Accept);
        }
        let next: &[MethodKind] = if self.password.is_some() {
            &[MethodKind::PublicKey, MethodKind::Password]
        } else {
            &[MethodKind::PublicKey]
        };
        Ok(Auth::Reject {
            proceed_with_methods: Some(MethodSet::from(next)),
            partial_success: false,
        })
    }

    async fn auth_password(&mut self, _: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if self.password.as_deref() == Some(password) {
            Auth::Accept
        } else {
            Auth::Reject {
                proceed_with_methods: Some(MethodSet::from(&[MethodKind::Password][..])),
                partial_success: false,
            }
        })
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let target = format!("{host}:{port}");
        reply.accept().await;
        tokio::spawn(async move {
            if let Ok(mut tcp) = tokio::net::TcpStream::connect(target).await {
                let mut ch = channel.into_stream();
                let _ = tokio::io::copy_bidirectional(&mut ch, &mut tcp).await;
            }
        });
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        let cmd = String::from_utf8_lossy(data).into_owned();
        self.commands.lock().unwrap().push(cmd.clone());
        if cmd.starts_with("sh -c ") {
            if !cmd.contains("grep -vF") {
                for k in &self.installable {
                    let blob = k.to_openssh().unwrap();
                    if cmd.contains(blob.split(' ').nth(1).unwrap()) {
                        self.allowed.lock().unwrap().push(k.clone());
                    }
                }
            }
            let (status, out) = self.script.lock().unwrap().clone();
            session.channel_success(channel)?;
            session.data(channel, out.into_bytes())?;
            session.exit_status_request(channel, status)?;
            session.eof(channel)?;
            session.close(channel)?;
            return Ok(());
        }
        self.input.lock().unwrap().clear();
        self.exec = Some(channel);
        session.channel_success(channel)?;
        let v = if self.installed { "0.0.1" } else { "-" };
        session.data(
            channel,
            format!("Welcome\nSB:HELLO Linux x86_64 {v}\n").into_bytes(),
        )?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut server::Session,
    ) -> Result<(), Self::Error> {
        if self.exec != Some(channel) {
            return Ok(());
        }
        let req = {
            let mut input = self.input.lock().unwrap();
            input.extend_from_slice(data);
            let req = request(&input);
            if req.is_some() {
                input.clear();
            }
            req
        };
        match req {
            Some(Request::Run) => session.data(channel, format!("{BANNER}\n").into_bytes())?,
            Some(Request::Install(body)) => {
                self.uploads.lock().unwrap().push(body);
                session.data(channel, format!("{BANNER}\n").into_bytes())?;
            }
            Some(Request::Bad) => session.data(
                channel,
                b"SB:ERROR checksum mismatch after upload\n".to_vec(),
            )?,
            None => {}
        }
        Ok(())
    }
}

struct Server {
    port: u16,
    host_key: PublicKey,
    commands: Arc<Mutex<Vec<String>>>,
    uploads: Arc<Mutex<Vec<Vec<u8>>>>,
    allowed: Arc<Mutex<Vec<PublicKey>>>,
    script: Arc<Mutex<(u32, String)>>,
}

async fn serve(allowed: PublicKey, password: Option<&str>, installed: bool) -> Server {
    serve_with(vec![allowed], vec![], password, installed).await
}

async fn serve_with(
    allowed: Vec<PublicKey>,
    installable: Vec<PublicKey>,
    password: Option<&str>,
    installed: bool,
) -> Server {
    let host_key = keys::generate("ed25519", "host").unwrap();
    let public = host_key.public_key().clone();
    let mut config = server::Config::default();
    config.keys = vec![host_key];
    config.auth_rejection_time = Duration::from_millis(1);
    config.auth_rejection_time_initial = Some(Duration::ZERO);
    config.methods = MethodSet::from(&[MethodKind::PublicKey, MethodKind::Password][..]);
    let config = Arc::new(config);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let uploads = Arc::new(Mutex::new(Vec::new()));
    let allowed = Arc::new(Mutex::new(allowed));
    let script = Arc::new(Mutex::new((0, String::new())));
    let fake = Fake {
        allowed: allowed.clone(),
        installable,
        script: script.clone(),
        password: password.map(String::from),
        installed,
        commands: commands.clone(),
        input: Arc::default(),
        uploads: uploads.clone(),
        exec: None,
    };
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let _ = server::run_stream(config.clone(), socket, fake.clone()).await;
        }
    });
    Server {
        port,
        host_key: public,
        commands,
        uploads,
        allowed,
        script,
    }
}

#[derive(Default)]
struct Memory(Mutex<HashMap<String, String>>);

impl Passwords for Memory {
    fn known(&self, who: &str) -> Option<String> {
        self.0.lock().unwrap().get(who).cloned()
    }

    fn accepted(&self, who: &str, password: &str) {
        self.0.lock().unwrap().insert(who.into(), password.into());
    }

    fn rejected(&self, who: &str) {
        self.0.lock().unwrap().remove(who);
    }
}

type Asked = Arc<Mutex<Vec<String>>>;

fn asker(answers: &[&str]) -> (Asker, Asked) {
    let asked: Asked = Arc::default();
    let queue = Arc::new(Mutex::new(
        answers.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
    ));
    let seen = asked.clone();
    let ask: Asker = Arc::new(move |a| {
        seen.lock().unwrap().push(match &a {
            Ask::HostKey { host, fingerprint } => format!("hostkey {host} {fingerprint}"),
            Ask::Password { who } => format!("password {who}"),
        });
        let next = {
            let mut q = queue.lock().unwrap();
            (!q.is_empty()).then(|| q.remove(0))
        };
        Box::pin(async move { next })
    });
    (ask, asked)
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sb-direct-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn host(port: u16, auth: HostAuth) -> SavedHost {
    SavedHost {
        id: "h1".into(),
        label: "test".into(),
        host: "127.0.0.1".into(),
        port,
        user: "alice".into(),
        jump: None,
        auth,
        remember_password: false,
    }
}

fn session(key: &PrivateKey, known: &KnownHosts, ask: Asker) -> Session {
    Session {
        keys: vec![Arc::new(key.clone())],
        previous: vec![],
        known: Arc::new(KnownHosts::new(known.path())),
        ask,
        passwords: Arc::new(Memory::default()),
        server: None,
        kex_timeout: client::KEX_TIMEOUT,
    }
}

fn key_of(kind: &str) -> PrivateKey {
    static KEYS: Mutex<Vec<(String, PrivateKey)>> = Mutex::new(Vec::new());
    let mut all = KEYS.lock().unwrap();
    if let Some((_, k)) = all.iter().find(|(n, _)| n == kind) {
        return k.clone();
    }
    let k = keys::generate(kind, "overseer-test").unwrap();
    all.push((kind.to_string(), k.clone()));
    k
}

async fn connect(h: &SavedHost, s: &Session) -> Result<crate::ssh::Tunnel, String> {
    let steps = Mutex::new(Vec::new());
    let r = tokio::time::timeout(
        Duration::from_secs(20),
        client::connect(h, s, false, &|p: &'static str, _: Option<String>| {
            steps.lock().unwrap().push(p)
        }),
    )
    .await
    .expect("connect timed out");
    if r.is_ok() {
        assert_eq!(*steps.lock().unwrap(), vec!["checking", "starting"]);
    }
    r
}

#[tokio::test]
async fn trusts_the_host_once_then_runs_the_installed_server_over_the_mux() {
    let device = keys::generate("ed25519", "overseer-test").unwrap();
    let srv = serve(device.public_key().clone(), None, true).await;
    let d = dir("trust");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, asked) = asker(&["yes"]);
    let s = session(&device, &known, ask);
    let h = host(srv.port, HostAuth::Key);

    let t = connect(&h, &s).await.unwrap();
    assert!(!t.mux.is_dead());
    let fp = keys::fingerprint(&srv.host_key);
    assert_eq!(
        *asked.lock().unwrap(),
        vec![format!("hostkey [127.0.0.1]:{} {fp}", srv.port)]
    );
    assert_eq!(
        known.check("127.0.0.1", srv.port, &srv.host_key),
        Verdict::Trusted
    );
    let cmds = srv.commands.lock().unwrap().clone();
    assert_eq!(cmds.len(), 1);
    assert!(cmds[0].contains("proxy"), "{}", cmds[0]);
    assert!(srv.uploads.lock().unwrap().is_empty());
    drop(t);

    let t = connect(&h, &s).await.unwrap();
    assert_eq!(asked.lock().unwrap().len(), 1);
    drop(t);
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn falls_back_to_the_rsa_key_when_the_server_refuses_the_mldsa_one() {
    let mldsa = key_of("mldsa44-ed25519");
    let rsa = key_of("rsa-3072");
    let srv = serve(rsa.public_key().clone(), None, true).await;
    let d = dir("fallback");
    let known = KnownHosts::new(d.join("known_hosts"));
    known.trust("127.0.0.1", srv.port, &srv.host_key).unwrap();
    let (ask, asked) = asker(&[]);
    let mut s = session(&mldsa, &known, ask);
    s.keys = vec![Arc::new(mldsa.clone()), Arc::new(rsa.clone())];
    let h = host(srv.port, HostAuth::Key);

    let t = connect(&h, &s).await.unwrap();
    assert!(!t.mux.is_dead());
    assert!(asked.lock().unwrap().is_empty());
    drop(t);

    s.keys = vec![Arc::new(mldsa)];
    let err = connect(&h, &s).await.err().unwrap();
    assert!(err.contains("did not accept this device's key"), "{err}");
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn gives_up_on_a_silent_server_but_not_on_a_slow_answer() {
    let device = key_of("ed25519");
    let d = dir("kex");
    let known = KnownHosts::new(d.join("known_hosts"));
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (ask, _) = asker(&[]);
    let mut s = session(&device, &known, ask);
    s.kex_timeout = Duration::from_millis(200);
    let h = host(silent.local_addr().unwrap().port(), HostAuth::Key);
    let err = connect(&h, &s).await.err().unwrap();
    assert!(err.contains("timed out during the key exchange"), "{err}");
    assert!(!crate::ssh::permanent(&err));

    let srv = serve(device.public_key().clone(), None, true).await;
    let slow: Asker = Arc::new(|_| {
        Box::pin(async {
            tokio::time::sleep(Duration::from_millis(2500)).await;
            Some("yes".to_string())
        })
    });
    let mut s = session(&device, &known, slow);
    s.kex_timeout = Duration::from_secs(2);
    connect(&host(srv.port, HostAuth::Key), &s).await.unwrap();
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn closes_the_connection_of_an_exchange_it_gave_up() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let device = key_of("ed25519");
    let d = dir("stall");
    let known = KnownHosts::new(d.join("known_hosts"));
    let stalls = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let h = host(stalls.local_addr().unwrap().port(), HostAuth::Key);
    let (ask, _) = asker(&[]);
    let mut s = session(&device, &known, ask);
    for given_up_by_the_caller in [false, true] {
        s.kex_timeout = Duration::from_millis(if given_up_by_the_caller { 60_000 } else { 300 });
        let server = async {
            let (mut socket, _) = stalls.accept().await.unwrap();
            socket.write_all(b"SSH-2.0-stalls\r\n").await.unwrap();
            let mut sent = Vec::new();
            tokio::time::timeout(Duration::from_secs(10), socket.read_to_end(&mut sent))
                .await
                .expect("the connection stayed open")
                .unwrap();
        };
        let client = async {
            let r = tokio::time::timeout(
                Duration::from_millis(1500),
                client::open(&h, &s, &client::Login::Any),
            )
            .await;
            assert_eq!(r.is_err(), given_up_by_the_caller);
        };
        tokio::join!(server, client);
    }
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn keeps_only_the_end_of_a_long_answer() {
    let device = key_of("ed25519");
    let srv = serve(device.public_key().clone(), None, true).await;
    let d = dir("long");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, _) = asker(&["yes"]);
    let s = session(&device, &known, ask);
    *srv.script.lock().unwrap() = (3, format!("{}why it failed", "x".repeat(300_000)));
    let conn = client::open(&host(srv.port, HostAuth::Key), &s, &client::Login::Any)
        .await
        .unwrap();
    let out = client::exec(&conn.main, "sh -c true").await.unwrap();
    assert_eq!(out.status, Some(3));
    assert_eq!(out.output.len(), 16 * 1024);
    assert!(out.output.ends_with("why it failed"));
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn refuses_an_untrusted_or_changed_host_key() {
    let device = keys::generate("ed25519", "overseer-test").unwrap();
    let srv = serve(device.public_key().clone(), None, true).await;
    let d = dir("changed");
    let known = KnownHosts::new(d.join("known_hosts"));
    let h = host(srv.port, HostAuth::Key);

    let (ask, _) = asker(&["no"]);
    let err = connect(&h, &session(&device, &known, ask))
        .await
        .err()
        .unwrap();
    assert!(err.contains("not trusted (cancelled)"), "{err}");
    assert!(crate::ssh::permanent(&err));
    assert_eq!(
        known.check("127.0.0.1", srv.port, &srv.host_key),
        Verdict::Unknown
    );

    known
        .trust(
            "127.0.0.1",
            srv.port,
            keys::generate("ed25519", "other").unwrap().public_key(),
        )
        .unwrap();
    let (ask, asked) = asker(&["yes"]);
    let err = connect(&h, &session(&device, &known, ask))
        .await
        .err()
        .unwrap();
    assert!(
        err.contains("REMOTE HOST IDENTIFICATION HAS CHANGED"),
        "{err}"
    );
    assert!(crate::ssh::permanent(&err));
    assert!(asked.lock().unwrap().is_empty());

    std::fs::write(
        d.join("known_hosts"),
        format!(
            "{} ecdsa-sha2-nistp256 AAAAE2Vj\n",
            super::known::pattern("127.0.0.1", srv.port)
        ),
    )
    .unwrap();
    let (ask, asked) = asker(&["yes"]);
    let err = connect(&h, &session(&device, &known, ask))
        .await
        .err()
        .unwrap();
    assert!(
        err.contains("REMOTE HOST IDENTIFICATION HAS CHANGED"),
        "{err}"
    );
    assert!(asked.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn explains_a_missing_server_and_a_refused_key() {
    let device = keys::generate("ed25519", "overseer-test").unwrap();
    let d = dir("missing");
    let known = KnownHosts::new(d.join("known_hosts"));

    let srv = serve(device.public_key().clone(), None, false).await;
    let (ask, _) = asker(&["yes"]);
    let err = connect(
        &host(srv.port, HostAuth::Key),
        &session(&device, &known, ask),
    )
    .await
    .err()
    .unwrap();
    assert!(
        err.contains(crate::ssh::NOT_INSTALLED) && err.contains("desktop"),
        "{err}"
    );

    let srv = serve(
        keys::generate("ed25519", "someone else")
            .unwrap()
            .public_key()
            .clone(),
        None,
        true,
    )
    .await;
    let (ask, _) = asker(&["yes"]);
    let err = connect(
        &host(srv.port, HostAuth::Key),
        &session(&device, &known, ask),
    )
    .await
    .err()
    .unwrap();
    assert!(err.contains("did not accept this device's key"), "{err}");
    assert!(crate::ssh::permanent(&err));
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn falls_back_to_a_password_and_remembers_it_for_reconnects() {
    let device = keys::generate("ed25519", "overseer-test").unwrap();
    let srv = serve(
        keys::generate("ed25519", "someone else")
            .unwrap()
            .public_key()
            .clone(),
        Some("s3cret"),
        true,
    )
    .await;
    let d = dir("password");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, asked) = asker(&["yes", "wrong", "s3cret"]);
    let s = session(&device, &known, ask);
    let h = host(srv.port, HostAuth::Key);

    let t = connect(&h, &s).await.unwrap();
    let who = format!("alice@127.0.0.1:{}", srv.port);
    assert_eq!(
        asked.lock().unwrap()[1..],
        [format!("password {who}"), format!("password {who}")]
    );
    assert_eq!(s.passwords.known(&who).as_deref(), Some("s3cret"));
    drop(t);

    let t = connect(&host(srv.port, HostAuth::Password), &s)
        .await
        .unwrap();
    assert_eq!(asked.lock().unwrap().len(), 3);
    drop(t);
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn reaches_a_host_through_one_proxy_jump() {
    let device = keys::generate("ed25519", "overseer-test").unwrap();
    let bastion = serve(device.public_key().clone(), None, true).await;
    let target = serve(device.public_key().clone(), None, true).await;
    let d = dir("jump");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, asked) = asker(&["yes", "yes"]);
    let mut h = host(target.port, HostAuth::Key);
    h.jump = Some(Endpoint {
        host: "127.0.0.1".into(),
        port: bastion.port,
        user: "alice".into(),
    });

    let t = connect(&h, &session(&device, &known, ask)).await.unwrap();
    assert!(!t.mux.is_dead());
    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2);
    assert!(
        asked[0].contains(&format!(":{}", bastion.port))
            && asked[1].contains(&format!(":{}", target.port)),
        "{asked:?}"
    );
    assert!(bastion.commands.lock().unwrap().is_empty());
    assert_eq!(target.commands.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(d);
}

async fn connect_steps(
    h: &SavedHost,
    s: &Session,
) -> (Result<crate::ssh::Tunnel, String>, Vec<&'static str>) {
    let steps = Mutex::new(Vec::new());
    let r = tokio::time::timeout(
        Duration::from_secs(20),
        client::connect(h, s, false, &|p: &'static str, _: Option<String>| {
            steps.lock().unwrap().push(p)
        }),
    )
    .await
    .expect("connect timed out");
    (r, steps.into_inner().unwrap())
}

fn source(
    result: Result<&'static [u8], &'static str>,
    calls: Arc<Mutex<Vec<Platform>>>,
) -> Arc<Fetch> {
    Arc::new(move |p: Platform| -> FetchFuture {
        calls.lock().unwrap().push(p);
        Box::pin(async move { result.map(<[u8]>::to_vec).map_err(String::from) })
    })
}

#[tokio::test]
async fn installs_a_missing_server_from_the_release_download() {
    let device = keys::generate("ed25519", "overseer-test").unwrap();
    let srv = serve(device.public_key().clone(), None, false).await;
    let d = dir("fetch");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, _) = asker(&["yes"]);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let stub: &'static [u8] = b"#!/bin/sh\necho stub overseer\n";
    let mut s = session(&device, &known, ask);
    s.server = Some(source(Ok(stub), calls.clone()));
    let h = host(srv.port, HostAuth::Key);

    let (t, steps) = connect_steps(&h, &s).await;
    let t = t.unwrap();
    assert_eq!(
        steps,
        vec!["checking", "downloading", "installing", "starting"]
    );
    assert_eq!(*calls.lock().unwrap(), vec![Platform::LinuxX86_64]);
    assert_eq!(*srv.uploads.lock().unwrap(), vec![stub.to_vec()]);
    assert_eq!(t.installed.as_deref(), Some(SERVER_VERSION));
    assert!(!t.mux.is_dead());
    drop(t);

    s.server = Some(source(
        Err("cannot download the server from GitHub: connection refused"),
        calls.clone(),
    ));
    let (t, _) = connect_steps(&h, &s).await;
    let err = t.err().unwrap();
    assert!(
        err.contains(crate::ssh::NOT_INSTALLED) && err.contains("cannot download the server"),
        "{err}"
    );
    assert!(crate::ssh::permanent(&err));
    assert_eq!(srv.uploads.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn keeps_an_older_server_when_the_download_fails() {
    let device = keys::generate("ed25519", "overseer-test").unwrap();
    let srv = serve(device.public_key().clone(), None, true).await;
    let d = dir("fetch-old");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, _) = asker(&["yes"]);
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut s = session(&device, &known, ask);
    s.server = Some(source(Err("offline"), calls.clone()));

    let (t, steps) = connect_steps(&host(srv.port, HostAuth::Key), &s).await;
    let t = t.unwrap();
    assert_eq!(steps, vec!["checking", "downloading", "starting"]);
    assert_eq!(t.installed.as_deref(), Some("0.0.1"));
    assert!(srv.uploads.lock().unwrap().is_empty());
    assert_eq!(calls.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn logs_in_with_an_rsa_3072_key() {
    let device = key_of("rsa-3072");
    let srv = serve(device.public_key().clone(), None, true).await;
    let d = dir("rsa");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, _) = asker(&["yes"]);
    let t = connect(
        &host(srv.port, HostAuth::Key),
        &session(&device, &known, ask),
    )
    .await
    .unwrap();
    assert!(!t.mux.is_dead());
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn logs_in_with_a_p384_key() {
    let device = key_of("ecdsa-p384");
    let srv = serve(device.public_key().clone(), None, true).await;
    let d = dir("p384");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, _) = asker(&["yes"]);
    let t = connect(
        &host(srv.port, HostAuth::Key),
        &session(&device, &known, ask),
    )
    .await
    .unwrap();
    assert!(!t.mux.is_dead());
    let _ = std::fs::remove_dir_all(d);
}

fn rotated(current: &PrivateKey, previous: &PrivateKey, known: &KnownHosts, ask: Asker) -> Session {
    let mut s = session(current, known, ask);
    s.previous = vec![Arc::new(previous.clone())];
    s
}

#[tokio::test]
async fn falls_back_to_the_previous_key_when_the_server_only_knows_the_old_one() {
    let old = key_of("ed25519");
    let new = key_of("rsa-3072");
    let srv = serve(old.public_key().clone(), None, true).await;
    let d = dir("previous");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, asked) = asker(&["yes"]);
    let t = connect(
        &host(srv.port, HostAuth::Key),
        &rotated(&new, &old, &known, ask),
    )
    .await
    .unwrap();
    assert!(!t.mux.is_dead());
    assert_eq!(asked.lock().unwrap().len(), 1);
    drop(t);

    let srv = serve(new.public_key().clone(), None, true).await;
    let (ask, _) = asker(&["yes"]);
    connect(
        &host(srv.port, HostAuth::Key),
        &rotated(&new, &old, &known, ask),
    )
    .await
    .unwrap();

    let srv = serve(key_of("ecdsa-p384").public_key().clone(), None, true).await;
    let (ask, _) = asker(&["yes"]);
    let err = connect(
        &host(srv.port, HostAuth::Key),
        &rotated(&new, &old, &known, ask),
    )
    .await
    .err()
    .unwrap();
    assert!(err.contains("did not accept this device's key"), "{err}");

    let srv = serve(key_of("ecdsa-p384").public_key().clone(), Some("pw"), true).await;
    let (ask, asked) = asker(&["yes", "pw"]);
    connect(
        &host(srv.port, HostAuth::Key),
        &rotated(&new, &old, &known, ask),
    )
    .await
    .unwrap();
    assert_eq!(asked.lock().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(d);
}

#[tokio::test]
async fn reaches_a_host_through_a_jump_with_rsa_and_the_previous_key() {
    let old = key_of("ecdsa-p384");
    let new = key_of("rsa-3072");
    let bastion = serve(old.public_key().clone(), None, true).await;
    let target = serve(new.public_key().clone(), None, true).await;
    let d = dir("jump-rsa");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, _) = asker(&["yes", "yes"]);
    let mut h = host(target.port, HostAuth::Key);
    h.jump = Some(Endpoint {
        host: "127.0.0.1".into(),
        port: bastion.port,
        user: "alice".into(),
    });
    let t = connect(&h, &rotated(&new, &old, &known, ask))
        .await
        .unwrap();
    assert!(!t.mux.is_dead());
    assert_eq!(target.commands.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(d);
}

struct Rotated {
    store: super::Store,
    dir: PathBuf,
    id: String,
    old: PrivateKey,
    current: Vec<PrivateKey>,
}

fn rotated_store(
    name: &str,
    kind: &str,
    port: u16,
    jump: Option<u16>,
    trust: &[(u16, &PublicKey)],
) -> Rotated {
    let dir = dir(name);
    let store = super::Store::new(&dir);
    store.new_device_key("ed25519", false).unwrap();
    let old = store.device_keys().unwrap().0.remove(0);
    let current = store.new_device_key(kind, false).unwrap();
    let mut h = host(port, HostAuth::Key);
    h.id = String::new();
    h.jump = jump.map(|p| Endpoint {
        host: "127.0.0.1".into(),
        port: p,
        user: "alice".into(),
    });
    let id = store.hosts().save(h).unwrap()[0].id.clone();
    for (p, k) in trust {
        store.known().trust("127.0.0.1", *p, k).unwrap();
    }
    Rotated {
        store,
        dir,
        id,
        old,
        current,
    }
}

fn kinds_of(keys: &[PrivateKey]) -> Vec<String> {
    keys.iter().map(|k| keys::kind_of(k.public_key())).collect()
}

fn public_keys(keys: &[PrivateKey]) -> Vec<PublicKey> {
    keys.iter().map(|k| k.public_key().clone()).collect()
}

#[tokio::test]
async fn sends_every_current_key_through_the_old_one_and_records_what_the_server_accepts() {
    let r = rotated_store("send", "mldsa44-ed25519", 1, None, &[]);
    let srv = serve_with(
        vec![r.old.public_key().clone()],
        public_keys(&r.current),
        None,
        true,
    )
    .await;
    let mut h = r.store.hosts().get(&r.id).unwrap();
    h.port = srv.port;
    r.store.hosts().save(h).unwrap();
    r.store
        .known()
        .trust("127.0.0.1", srv.port, &srv.host_key)
        .unwrap();

    let d = super::send_key(&r.dir, &r.id).await.unwrap();
    assert_eq!(d.hosts.len(), 1);
    assert_eq!(d.hosts[0].id, r.id);
    assert!(d.hosts[0].sent && !d.hosts[0].old_removed);
    assert_eq!(d.hosts[0].accepted, kinds_of(&r.current));
    assert_eq!(d.keys.len(), 2);
    assert_eq!(d.previous.len(), 1);
    let cmds = srv.commands.lock().unwrap().clone();
    assert_eq!(cmds.len(), 1, "{cmds:?}");
    assert!(cmds[0].starts_with("sh -c '"), "{}", cmds[0]);
    for l in keys::install_exec(&super::lines_of(&r.current))
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("l="))
    {
        assert!(cmds[0].contains(l), "{l}");
    }
    assert_eq!(srv.allowed.lock().unwrap().len(), 3);
    assert_eq!(
        r.store.known().check("127.0.0.1", srv.port, &srv.host_key),
        Verdict::Trusted
    );
    let again = super::Store::new(&r.dir).describe_device_key().unwrap();
    assert_eq!(again.hosts, d.hosts);
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[tokio::test]
async fn refuses_to_pair_a_new_host_or_to_prompt_while_sending() {
    let old = key_of("ed25519");
    let srv = serve(old.public_key().clone(), Some("pw"), true).await;
    let r = rotated_store("send-refuse", "ecdsa-p384", srv.port, None, &[]);
    let err = super::send_key(&r.dir, &r.id).await.unwrap_err();
    assert_eq!(
        err,
        format!(
            "[127.0.0.1]:{} is not paired yet: connect to it once from this phone first",
            srv.port
        )
    );
    assert_eq!(
        r.store.known().check("127.0.0.1", srv.port, &srv.host_key),
        Verdict::Unknown
    );
    assert!(srv.commands.lock().unwrap().is_empty());

    r.store
        .known()
        .trust("127.0.0.1", srv.port, &srv.host_key)
        .unwrap();
    let err = super::send_key(&r.dir, &r.id).await.unwrap_err();
    assert_eq!(
        err,
        format!(
            "cannot sign in to alice@127.0.0.1:{} without a prompt: connect to it once, then send the key",
            srv.port
        )
    );
    assert!(srv.commands.lock().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[tokio::test]
async fn signs_in_with_the_session_password_then_checks_the_new_key_alone() {
    let pw = format!("{:016x}", rand::random::<u64>());
    let srv = serve_with(
        vec![key_of("ed25519").public_key().clone()],
        vec![],
        Some(&pw),
        true,
    )
    .await;
    let r = rotated_store(
        "send-pw",
        "ecdsa-p384",
        srv.port,
        None,
        &[(srv.port, &srv.host_key)],
    );
    srv.allowed.lock().unwrap().clear();
    let who = format!("alice@127.0.0.1:{}", srv.port);
    let cache = super::PasswordCache {
        remember: false,
        unsaved: Default::default(),
        secrets: r.store.secrets(),
    };
    cache.accepted(&who, &pw);
    let err = super::send_key(&r.dir, &r.id).await.unwrap_err();
    cache.rejected(&who);
    assert!(
        err.contains("did not accept the new key after it was added to ~/.ssh/authorized_keys"),
        "{err}"
    );
    assert_eq!(srv.commands.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[tokio::test]
async fn reports_an_unknown_host_a_failing_script_and_a_key_the_server_ignores() {
    let r = rotated_store("send-errs", "ecdsa-p384", 1, None, &[]);
    assert_eq!(
        super::send_key(&r.dir, "zz").await.unwrap_err(),
        "no saved host zz"
    );
    assert_eq!(
        super::remove_old_key(&r.dir, "zz").await.unwrap_err(),
        "no saved host zz"
    );
    let srv = serve_with(
        vec![r.old.public_key().clone()],
        public_keys(&r.current),
        None,
        true,
    )
    .await;
    let mut h = r.store.hosts().get(&r.id).unwrap();
    h.port = srv.port;
    r.store.hosts().save(h).unwrap();
    r.store
        .known()
        .trust("127.0.0.1", srv.port, &srv.host_key)
        .unwrap();
    *srv.script.lock().unwrap() = (1, "disk full\n".into());
    let err = super::send_key(&r.dir, &r.id).await.unwrap_err();
    assert_eq!(
        err,
        format!(
            "could not add the key on alice@127.0.0.1:{}: disk full",
            srv.port
        )
    );
    *srv.script.lock().unwrap() = (3, String::new());
    let err = super::send_key(&r.dir, &r.id).await.unwrap_err();
    assert!(err.ends_with(": exit status 3"), "{err}");
    assert!(r.store.host_states().is_empty());

    let ignoring = serve_with(vec![r.old.public_key().clone()], vec![], None, true).await;
    let mut h = r.store.hosts().get(&r.id).unwrap();
    h.port = ignoring.port;
    r.store.hosts().save(h).unwrap();
    r.store
        .known()
        .trust("127.0.0.1", ignoring.port, &ignoring.host_key)
        .unwrap();
    let err = super::send_key(&r.dir, &r.id).await.unwrap_err();
    assert_eq!(
        err,
        format!(
            "alice@127.0.0.1:{} did not accept the new key after it was added to ~/.ssh/authorized_keys",
            ignoring.port
        )
    );
    assert!(r.store.host_states().is_empty());
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[tokio::test]
async fn sends_through_a_jump_on_both_ends() {
    let r = rotated_store("send-jump", "ecdsa-p384", 1, None, &[]);
    let bastion = serve_with(
        vec![r.old.public_key().clone()],
        public_keys(&r.current),
        None,
        true,
    )
    .await;
    let target = serve_with(
        vec![r.old.public_key().clone()],
        public_keys(&r.current),
        None,
        true,
    )
    .await;
    let mut h = r.store.hosts().get(&r.id).unwrap();
    h.port = target.port;
    h.jump = Some(Endpoint {
        host: "127.0.0.1".into(),
        port: bastion.port,
        user: "alice".into(),
    });
    r.store.hosts().save(h).unwrap();
    r.store
        .known()
        .trust("127.0.0.1", target.port, &target.host_key)
        .unwrap();
    r.store
        .known()
        .trust("127.0.0.1", bastion.port, &bastion.host_key)
        .unwrap();

    let d = super::send_key(&r.dir, &r.id).await.unwrap();
    assert_eq!(d.hosts[0].accepted, ["ecdsa-p384"]);
    assert_eq!(bastion.commands.lock().unwrap().len(), 1);
    assert_eq!(target.commands.lock().unwrap().len(), 1);

    *bastion.script.lock().unwrap() = (1, "no space".into());
    let err = super::send_key(&r.dir, &r.id).await.unwrap_err();
    assert_eq!(
        err,
        format!(
            "could not add the key on alice@127.0.0.1:{}: no space",
            bastion.port
        )
    );
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[tokio::test]
async fn removes_the_old_key_only_once_the_new_one_logs_in() {
    let r = rotated_store("remove", "ecdsa-p384", 1, None, &[]);
    let srv = serve_with(vec![r.old.public_key().clone()], vec![], None, true).await;
    let mut h = r.store.hosts().get(&r.id).unwrap();
    h.port = srv.port;
    r.store.hosts().save(h).unwrap();
    r.store
        .known()
        .trust("127.0.0.1", srv.port, &srv.host_key)
        .unwrap();
    let who = format!("alice@127.0.0.1:{}", srv.port);

    let err = super::remove_old_key(&r.dir, &r.id).await.unwrap_err();
    assert_eq!(
        err,
        format!("the new key does not work on {who} yet: send it first")
    );
    assert!(srv.commands.lock().unwrap().is_empty());

    srv.allowed.lock().unwrap().extend(public_keys(&r.current));
    *srv.script.lock().unwrap() = (1, "the old key is still present\n".into());
    let err = super::remove_old_key(&r.dir, &r.id).await.unwrap_err();
    assert_eq!(
        err,
        format!("could not remove the old key on {who}: the old key is still present")
    );
    assert!(r.store.host_states().is_empty());

    *srv.script.lock().unwrap() = (0, String::new());
    r.store
        .update_host_state(&r.id, |s| {
            s.sent = true;
            s.accepted = vec!["ecdsa-p384".into()];
        })
        .unwrap();
    let d = super::remove_old_key(&r.dir, &r.id).await.unwrap();
    assert_eq!(
        d.hosts,
        vec![keys::HostKeyState {
            id: r.id.clone(),
            sent: true,
            accepted: vec!["ecdsa-p384".into()],
            old_removed: true
        }]
    );
    let cmds = srv.commands.lock().unwrap().clone();
    assert_eq!(cmds.len(), 2);
    let old_blob = keys::blob(&keys::public_line(r.old.public_key()))
        .unwrap()
        .to_string();
    let cur_blob = keys::blob(&keys::public_line(r.current[0].public_key()))
        .unwrap()
        .to_string();
    assert!(
        cmds[1].contains(&format!("-e \"{old_blob}\""))
            && cmds[1].contains(&format!("-e \"{cur_blob}\""))
    );
    assert!(cmds[1].contains("mv \"$t\" \"$f\""));
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[tokio::test]
async fn has_nothing_to_remove_without_a_previous_key() {
    let dir = dir("remove-none");
    let store = super::Store::new(&dir);
    store.new_device_key("ecdsa-p384", false).unwrap();
    let mut h = host(1, HostAuth::Key);
    h.id = String::new();
    let id = store.hosts().save(h).unwrap()[0].id.clone();
    assert_eq!(
        super::remove_old_key(&dir, &id).await.unwrap_err(),
        "no previous key to remove"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn removes_the_old_key_on_the_jump_and_the_target() {
    let r = rotated_store("remove-jump", "ecdsa-p384", 1, None, &[]);
    let bastion = serve_with(public_keys(&r.current), vec![], None, true).await;
    let target = serve_with(public_keys(&r.current), vec![], None, true).await;
    let mut h = r.store.hosts().get(&r.id).unwrap();
    h.port = target.port;
    h.jump = Some(Endpoint {
        host: "127.0.0.1".into(),
        port: bastion.port,
        user: "alice".into(),
    });
    r.store.hosts().save(h).unwrap();
    r.store
        .known()
        .trust("127.0.0.1", target.port, &target.host_key)
        .unwrap();
    r.store
        .known()
        .trust("127.0.0.1", bastion.port, &bastion.host_key)
        .unwrap();
    let d = super::remove_old_key(&r.dir, &r.id).await.unwrap();
    assert!(d.hosts[0].old_removed);
    assert_eq!(bastion.commands.lock().unwrap().len(), 1);
    assert_eq!(target.commands.lock().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&r.dir);
}

#[tokio::test]
async fn skips_an_unknown_key_type_and_still_reaches_the_password_with_four_identities() {
    let srv = serve_with(vec![], vec![], Some("pw"), true).await;
    let d = dir("many");
    let known = KnownHosts::new(d.join("known_hosts"));
    let (ask, asked) = asker(&["yes", "pw"]);
    let mut s = session(&key_of("ed25519"), &known, ask);
    s.keys.push(Arc::new(key_of("ecdsa-p384")));
    s.previous = vec![Arc::new(key_of("rsa-3072")), Arc::new(key_of("rsa-4096"))];
    let t = connect(&host(srv.port, HostAuth::Key), &s).await.unwrap();
    assert_eq!(asked.lock().unwrap().len(), 2);
    drop(t);
    let _ = std::fs::remove_dir_all(d);
}
