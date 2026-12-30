use super::hosts::{self, Auth, Endpoint, SavedHost};
use super::known::{KnownHosts, Verdict};
use crate::install::SERVER_VERSION;
use crate::ssh::{self, BootFail, Fetch, Install, Link, Tunnel};
use russh::client::{self, AuthResult, Handle};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{kex, ChannelMsg, MethodKind};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::sync::{oneshot, watch};

pub const KEEPALIVE: Duration = Duration::from_secs(15);
const TCP_TIMEOUT: Duration = Duration::from_secs(20);
pub const KEX_TIMEOUT: Duration = Duration::from_secs(30);
/// What a script says last explains why it failed.
const EXEC_KEEP: usize = 16 * 1024;

pub enum Ask {
    HostKey { host: String, fingerprint: String },
    Password { who: String },
}

pub type Asker =
    Arc<dyn Fn(Ask) -> Pin<Box<dyn Future<Output = Option<String>> + Send>> + Send + Sync>;

pub trait Passwords: Send + Sync {
    fn known(&self, who: &str) -> Option<String>;
    fn accepted(&self, who: &str, password: &str);
    fn rejected(&self, who: &str);
}

pub struct Session {
    pub keys: Vec<Arc<PrivateKey>>,
    pub previous: Vec<Arc<PrivateKey>>,
    pub known: Arc<KnownHosts>,
    pub ask: Asker,
    pub passwords: Arc<dyn Passwords>,
    pub server: Option<Arc<Fetch>>,
    pub kex_timeout: Duration,
}

pub struct Checker {
    asking: Arc<watch::Sender<bool>>,
    host: String,
    port: u16,
    known: Arc<KnownHosts>,
    ask: Asker,
    rejection: Arc<Mutex<Option<String>>>,
}

pub fn host_key_changed(host: &str, port: u16) -> String {
    format!(
        "REMOTE HOST IDENTIFICATION HAS CHANGED for {}: the server offered another host key than the trusted one. Refusing to connect. If the server was reinstalled, remove its trusted key in the host's settings and connect again.",
        hosts::describe(&Endpoint { host: host.into(), port, user: String::new() }).trim_start_matches('@')
    )
}

impl client::Handler for Checker {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let pk = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(c) => PublicKey::new(c.public_key().clone(), ""),
        };
        let verdict = match self.known.check(&self.host, self.port, &pk) {
            Verdict::Trusted => Ok(()),
            Verdict::Changed => Err(host_key_changed(&self.host, self.port)),
            Verdict::Unknown => {
                let fingerprint = super::keys::fingerprint(&pk);
                let host = super::known::pattern(&self.host, self.port);
                self.asking.send_replace(true);
                let answer = tokio::select! {
                    a = (self.ask)(Ask::HostKey { host, fingerprint }) => a,
                    _ = self.asking.closed() => None,
                };
                self.asking.send_replace(false);
                match answer.as_deref() {
                    Some("yes") => self
                        .known
                        .trust(&self.host, self.port, &pk)
                        .map_err(|e| format!("cannot save the host key: {e}")),
                    _ => Err(format!("Host key of {} not trusted (cancelled)", self.host)),
                }
            }
        };
        match verdict {
            Ok(()) => Ok(true),
            Err(msg) => {
                *self.rejection.lock().unwrap() = Some(msg);
                Ok(false)
            }
        }
    }
}

fn config() -> Arc<client::Config> {
    let mut config = client::Config::default();
    config.inactivity_timeout = None;
    config.keepalive_interval = Some(KEEPALIVE);
    config.keepalive_max = 3;
    config.nodelay = true;
    config.preferred.kex = with_large_dh_groups(&config.preferred.kex).into();
    Arc::new(config)
}

// russh stopped offering groups 15-18 by default to spare servers the CPU cost; some servers accept nothing else.
fn with_large_dh_groups(defaults: &[kex::Name]) -> Vec<kex::Name> {
    let large = [
        kex::DH_G18_SHA512,
        kex::DH_G17_SHA512,
        kex::DH_G16_SHA512,
        kex::DH_G15_SHA512,
    ];
    let mut names: Vec<kex::Name> = defaults
        .iter()
        .filter(|n| !large.contains(n))
        .copied()
        .collect();
    let at = names
        .iter()
        .position(|n| *n == kex::DH_G14_SHA256)
        .unwrap_or(names.len());
    names.splice(at..at, large);
    names
}

/// None when `f` takes longer than `limit`, not counting the time a question is on screen.
async fn within<F: Future>(
    f: F,
    limit: Duration,
    asking: &watch::Sender<bool>,
) -> Option<F::Output> {
    let mut asked = asking.subscribe();
    tokio::pin!(f);
    loop {
        let waiting = *asked.borrow_and_update();
        tokio::select! {
            r = &mut f => return Some(r),
            _ = tokio::time::sleep(limit), if !waiting => return None,
            _ = asked.changed() => {}
        }
    }
}

enum Hold {
    Pending(oneshot::Receiver<()>),
    Kept,
    Cut,
}

/// russh runs the key exchange in a task of its own that outlives the future waiting for it: the
/// connection reads an error once the sender of `hold` is gone without a word.
struct Held<S> {
    stream: S,
    hold: Hold,
}

fn cut() -> std::io::Error {
    std::io::ErrorKind::ConnectionAborted.into()
}

impl<S: AsyncRead + Unpin> AsyncRead for Held<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if let Hold::Pending(rx) = &mut self.hold {
            match Pin::new(rx).poll(cx) {
                Poll::Ready(Ok(())) => self.hold = Hold::Kept,
                Poll::Ready(Err(_)) => self.hold = Hold::Cut,
                Poll::Pending => {}
            }
        }
        if matches!(self.hold, Hold::Cut) {
            return Poll::Ready(Err(cut()));
        }
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Held<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if matches!(self.hold, Hold::Cut) {
            return Poll::Ready(Err(cut()));
        }
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// None when the server did not finish the key exchange in time.
async fn exchange<S>(
    stream: S,
    checker: Checker,
    limit: Duration,
) -> Option<Result<Handle<Checker>, russh::Error>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let asking = checker.asking.clone();
    let (keep, hold) = oneshot::channel();
    let held = Held {
        stream,
        hold: Hold::Pending(hold),
    };
    let r = within(
        client::connect_stream(config(), held, checker),
        limit,
        &asking,
    )
    .await;
    if matches!(r, Some(Ok(_))) {
        let _ = keep.send(());
    }
    r
}

async fn handshake<S>(
    e: &Endpoint,
    s: &Session,
    stream: Option<S>,
) -> Result<Handle<Checker>, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let rejection = Arc::new(Mutex::new(None));
    let checker = Checker {
        asking: Arc::new(watch::channel(false).0),
        host: e.host.clone(),
        port: e.port,
        known: s.known.clone(),
        ask: s.ask.clone(),
        rejection: rejection.clone(),
    };
    let kex = match stream {
        Some(st) => exchange(st, checker, s.kex_timeout).await,
        None => {
            let tcp = match tokio::time::timeout(
                TCP_TIMEOUT,
                tokio::net::TcpStream::connect((e.host.as_str(), e.port)),
            )
            .await
            {
                Ok(Ok(t)) => t,
                Ok(Err(err)) => {
                    return Err(format!(
                        "ssh: connect to host {} port {}: {err}",
                        e.host, e.port
                    ))
                }
                Err(_) => {
                    return Err(format!(
                        "ssh: connect to host {} port {}: Connection timed out",
                        e.host, e.port
                    ))
                }
            };
            let _ = tcp.set_nodelay(true);
            exchange(tcp, checker, s.kex_timeout).await
        }
    };
    let Some(res) = kex else {
        return Err(format!(
            "ssh: {}:{}: Connection timed out during the key exchange",
            e.host, e.port
        ));
    };
    res.map_err(|err| {
        rejection
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| format!("ssh: {}:{}: {err}", e.host, e.port))
    })
}

pub const KEY_REFUSED: &str = "the server did not accept this device's key";

pub fn auth_failed(who: &str) -> String {
    format!(
        "Permission denied for {who}: {KEY_REFUSED}. Add the device key to ~/.ssh/authorized_keys on the server (Settings > Device key), or switch the host to password authentication."
    )
}

pub enum Login<'a> {
    Any,
    Keys(&'a [Arc<PrivateKey>]),
}

const MAX_AUTH_TRIES: usize = 6;

async fn authenticate(
    handle: &mut Handle<Checker>,
    e: &Endpoint,
    prefer_password: bool,
    s: &Session,
    login: &Login<'_>,
) -> Result<(), String> {
    let who = hosts::describe(e);
    let fail = |err: russh::Error| format!("ssh: authentication of {who}: {err}");
    let mut password_allowed = prefer_password;
    let mut failures = 0usize;
    let keys_only = matches!(login, Login::Keys(_));
    if keys_only || !prefer_password {
        let ids: Vec<&Arc<PrivateKey>> = match login {
            Login::Any => s.keys.iter().chain(s.previous.iter()).collect(),
            Login::Keys(k) => k.iter().collect(),
        };
        let mut rsa_hash = None;
        for key in ids {
            let hash = if key.algorithm().is_rsa() {
                if rsa_hash.is_none() {
                    rsa_hash = Some(
                        handle
                            .best_supported_rsa_hash()
                            .await
                            .map_err(fail)?
                            .unwrap_or(Some(HashAlg::Sha512)),
                    );
                }
                rsa_hash.flatten()
            } else {
                None
            };
            match handle
                .authenticate_publickey(&e.user, PrivateKeyWithHashAlg::new(key.clone(), hash))
                .await
                .map_err(fail)?
            {
                AuthResult::Success => return Ok(()),
                AuthResult::Failure {
                    remaining_methods, ..
                } => {
                    failures += 1;
                    password_allowed = remaining_methods.contains(&MethodKind::Password);
                }
            }
        }
    }
    if keys_only || !password_allowed {
        return Err(auth_failed(&who));
    }
    let tries = MAX_AUTH_TRIES.saturating_sub(failures + 1).clamp(1, 3);
    let mut prompted = false;
    let mut password = s.passwords.known(&who);
    for _ in 0..tries {
        let pw = match password.take() {
            Some(p) => p,
            None => {
                prompted = true;
                match (s.ask)(Ask::Password { who: who.clone() }).await {
                    Some(p) => p,
                    None => return Err(format!("password for {who}: cancelled")),
                }
            }
        };
        if handle
            .authenticate_password(&e.user, &pw)
            .await
            .map_err(fail)?
            .success()
        {
            s.passwords.accepted(&who, &pw);
            return Ok(());
        }
        s.passwords.rejected(&who);
    }
    Err(if prompted {
        format!("Permission denied for {who}: wrong password (cancelled after {tries} tries)")
    } else {
        auth_failed(&who)
    })
}

pub struct Conn {
    pub main: Handle<Checker>,
    pub jump: Option<Handle<Checker>>,
}

pub async fn open(host: &SavedHost, s: &Session, login: &Login<'_>) -> Result<Conn, String> {
    let main = host.endpoint();
    let password = host.auth == Auth::Password;
    let (mut handle, jump) = match &host.jump {
        None => (
            handshake::<tokio::net::TcpStream>(&main, s, None).await?,
            None,
        ),
        Some(j) => {
            let mut jh = handshake::<tokio::net::TcpStream>(j, s, None).await?;
            authenticate(&mut jh, j, password, s, login).await?;
            let ch = jh
                .channel_open_direct_tcpip(main.host.clone(), u32::from(main.port), "127.0.0.1", 0)
                .await
                .map_err(|e| {
                    format!(
                        "ssh: ProxyJump {} to {}:{}: {e}",
                        hosts::describe(j),
                        main.host,
                        main.port
                    )
                })?;
            (handshake(&main, s, Some(ch.into_stream())).await?, Some(jh))
        }
    };
    authenticate(&mut handle, &main, password, s, login).await?;
    Ok(Conn { main: handle, jump })
}

const EXEC_TIMEOUT: Duration = Duration::from_secs(60);

pub struct Exec {
    pub status: Option<u32>,
    pub output: String,
}

impl Exec {
    pub fn ok(&self) -> bool {
        self.status == Some(0)
    }

    pub fn detail(&self) -> String {
        let out = self.output.trim();
        match (out.is_empty(), self.status) {
            (false, _) => out.to_string(),
            (true, Some(c)) => format!("exit status {c}"),
            (true, None) => "the command ended without an exit status".to_string(),
        }
    }
}

pub async fn exec(handle: &Handle<Checker>, command: &str) -> Result<Exec, String> {
    let mut ch = handle
        .channel_open_session()
        .await
        .map_err(|e| format!("ssh: open session: {e}"))?;
    ch.exec(true, command)
        .await
        .map_err(|e| format!("ssh: exec: {e}"))?;
    let mut output = Vec::new();
    let mut status = None;
    let run = async {
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    output.extend_from_slice(&data);
                    let extra = output.len().saturating_sub(EXEC_KEEP);
                    output.drain(..extra);
                }
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
    };
    tokio::time::timeout(EXEC_TIMEOUT, run)
        .await
        .map_err(|_| "ssh: the remote command timed out".to_string())?;
    Ok(Exec {
        status,
        output: String::from_utf8_lossy(&output).into_owned(),
    })
}

struct SessionLink(Mutex<Option<Conn>>);

impl Link for SessionLink {
    fn exited(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_none_or(|c| c.main.is_closed() || c.jump.as_ref().is_some_and(|j| j.is_closed()))
    }

    fn kill(&self) {
        self.0.lock().unwrap().take();
    }
}

pub async fn connect(
    host: &SavedHost,
    s: &Session,
    replace: bool,
    on_step: &(dyn Fn(&'static str, Option<String>) + Send + Sync),
) -> Result<Tunnel, String> {
    let conn = open(host, s, &Login::Any).await?;
    let ch = conn
        .main
        .channel_open_session()
        .await
        .map_err(|e| format!("ssh: open session: {e}"))?;
    ch.exec(true, ssh::installed_command(SERVER_VERSION, replace))
        .await
        .map_err(|e| format!("ssh: exec: {e}"))?;
    let (r, w) = tokio::io::split(ch.into_stream());
    let mode = match &s.server {
        Some(fetch) => Install::Fetch(fetch.as_ref()),
        None => Install::RunInstalled,
    };
    let (mux, installed) = match ssh::bootstrap(BufReader::new(r), w, mode, on_step).await {
        Ok(m) => m,
        Err(BootFail::Closed) => {
            return Err(format!(
                "{} closed the session before the overseer server answered",
                host.describe()
            ))
        }
        Err(BootFail::Remote(e) | BootFail::Missing(e) | BootFail::Io(e)) => return Err(e),
    };
    Ok(Tunnel::new(mux, Box::new(SessionLink(Mutex::new(Some(conn))))).with_installed(installed))
}

#[cfg(test)]
mod tests {
    fn names<T: AsRef<str>>(v: impl Iterator<Item = T>) -> Vec<String> {
        v.map(|n| n.as_ref().to_string()).collect()
    }

    #[test]
    fn negotiates_post_quantum_kex_first_and_keeps_every_classic_algorithm() {
        let p = &super::config().preferred;
        let kex = names(p.kex.iter());
        assert_eq!(kex[0], "mlkem768x25519-sha256");
        for k in [
            "curve25519-sha256",
            "diffie-hellman-group-exchange-sha256",
            "diffie-hellman-group18-sha512",
            "diffie-hellman-group17-sha512",
            "diffie-hellman-group16-sha512",
            "diffie-hellman-group15-sha512",
            "diffie-hellman-group14-sha256",
            "kex-strict-c-v00@openssh.com",
        ] {
            assert!(kex.iter().any(|n| n == k), "kex {k} missing: {kex:?}");
        }
        let keys: Vec<String> = p.key.iter().map(|k| k.to_string()).collect();
        assert_eq!(keys[0], "ssh-ed25519", "host key order changed: {keys:?}");
        for k in [
            "ecdsa-sha2-nistp256",
            "ecdsa-sha2-nistp384",
            "ecdsa-sha2-nistp521",
            "rsa-sha2-512",
            "rsa-sha2-256",
            "ssh-mldsa44-ed25519",
            "ssh-mldsa87-p384",
        ] {
            assert!(keys.iter().any(|n| n == k), "key {k} missing: {keys:?}");
        }
        let ciphers = names(p.cipher.iter());
        for c in [
            "chacha20-poly1305@openssh.com",
            "aes256-gcm@openssh.com",
            "aes256-ctr",
            "aes128-ctr",
        ] {
            assert!(
                ciphers.iter().any(|n| n == c),
                "cipher {c} missing: {ciphers:?}"
            );
        }
        assert!(names(p.mac.iter())
            .iter()
            .any(|n| n == "hmac-sha2-256-etm@openssh.com"));
    }
}
