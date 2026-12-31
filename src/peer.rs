//! Which process answers on a loopback port, for the daemon token that Windows sends over TCP.
//! The desktop app compiles this file too.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    pub addr: SocketAddrV4,
    pub pid: u32,
}

/// False only when another process is known to answer at `addr`. An empty list means the system
/// could not tell, which must not keep the owner out of their own daemon.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn belongs_to(listeners: &[Listener], addr: SocketAddrV4, pid: u32) -> bool {
    let at = |ip: Ipv4Addr| {
        listeners
            .iter()
            .filter(move |l| l.addr.port() == addr.port() && *l.addr.ip() == ip)
            .peekable()
    };
    let (mut exact, mut any) = (at(*addr.ip()), at(Ipv4Addr::UNSPECIFIED));
    if exact.peek().is_some() {
        return exact.any(|l| l.pid == pid);
    }
    any.peek().is_none() || any.any(|l| l.pid == pid)
}

/// The caller writes the token to the stream it opened, so the listener is checked before that.
#[cfg_attr(unix, allow(dead_code))]
pub fn check(
    at: SocketAddr,
    pid: Option<u32>,
    belongs: fn(SocketAddrV4, u32) -> bool,
) -> std::io::Result<()> {
    match (at, pid) {
        (SocketAddr::V4(v4), Some(pid)) if !belongs(v4, pid) => Err(std::io::Error::other(
            format!("another program answers at {at}, not the daemon"),
        )),
        _ => Ok(()),
    }
}

#[cfg(windows)]
pub fn verify(addr: SocketAddrV4, pid: u32) -> bool {
    belongs_to(&win::listeners(), addr, pid) && win::same_user(pid) != Some(false)
}

/// Elsewhere the daemon listens on a socket file that only its owner can open.
#[cfg(not(windows))]
pub fn verify(_: SocketAddrV4, _: u32) -> bool {
    true
}

#[cfg(windows)]
pub mod win {
    use super::Listener;
    use std::net::{Ipv4Addr, SocketAddrV4};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_CLASS, TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows_sys::Win32::Networking::WinSock::AF_INET;
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub fn listeners() -> Vec<Listener> {
        table(TCP_TABLE_OWNER_PID_LISTENER)
            .iter()
            .map(|row| Listener {
                addr: SocketAddrV4::new(
                    Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes()),
                    u16::from_be(row.dwLocalPort as u16),
                ),
                pid: row.dwOwningPid,
            })
            .collect()
    }

    pub fn table(class: TCP_TABLE_CLASS) -> Vec<MIB_TCPROW_OWNER_PID> {
        let mut size = 16 * 1024u32;
        for _ in 0..4 {
            let mut buf = vec![0u32; (size as usize).div_ceil(4)];
            size = (buf.len() * 4) as u32;
            let rc = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    0,
                    AF_INET as u32,
                    class,
                    0,
                )
            };
            if rc == 0 {
                return rows(&buf);
            }
        }
        Vec::new()
    }

    /// The table is a count followed by rows made only of 32-bit fields.
    fn rows(buf: &[u32]) -> Vec<MIB_TCPROW_OWNER_PID> {
        const FIELDS: usize = size_of::<MIB_TCPROW_OWNER_PID>() / 4;
        buf[1..]
            .as_chunks::<FIELDS>()
            .0
            .iter()
            .take(buf[0] as usize)
            .map(|r| unsafe { std::ptr::read(r.as_ptr().cast()) })
            .collect()
    }

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// The buffer is made of u64 so the TOKEN_USER at its start is aligned.
    fn user(process: HANDLE) -> Option<Vec<u64>> {
        let mut token = null_mut();
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        let token = Handle(token);
        let mut buf = vec![0u64; 32];
        let mut len = 0;
        let ok = unsafe {
            GetTokenInformation(
                token.0,
                TokenUser,
                buf.as_mut_ptr().cast(),
                (buf.len() * 8) as u32,
                &mut len,
            )
        };
        (ok != 0).then_some(buf)
    }

    /// None when the system does not say who runs `pid`.
    pub fn same_user(pid: u32) -> Option<bool> {
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return None;
        }
        let process = Handle(process);
        let theirs = user(process.0)?;
        let ours = user(unsafe { GetCurrentProcess() })?;
        let sid = |b: &[u64]| unsafe { (*b.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let (a, b) = (sid(&theirs), sid(&ours));
        Some(unsafe { EqualSid(a, b) } != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(addr: &str, pid: u32) -> Listener {
        Listener {
            addr: addr.parse().unwrap(),
            pid,
        }
    }

    #[test]
    fn only_another_known_listener_is_refused() {
        let at = "127.0.0.1:4100".parse().unwrap();
        for (listeners, ok) in [
            (vec![], true),
            (vec![on("127.0.0.1:4100", 7)], true),
            (vec![on("127.0.0.1:4100", 8)], false),
            (vec![on("127.0.0.1:4101", 8)], true),
            (vec![on("192.168.1.4:4100", 8)], true),
            (vec![on("0.0.0.0:4100", 8)], false),
            (vec![on("0.0.0.0:4100", 8), on("127.0.0.1:4100", 7)], true),
            (vec![on("0.0.0.0:4100", 7), on("127.0.0.1:4100", 8)], false),
        ] {
            assert_eq!(belongs_to(&listeners, at, 7), ok, "{listeners:?}");
        }
    }

    #[test]
    fn a_stream_is_refused_only_for_a_pid_that_does_not_match() {
        let at: SocketAddr = "127.0.0.1:4100".parse().unwrap();
        let err = check(at, Some(7), |_, _| false).unwrap_err().to_string();
        assert_eq!(
            err,
            "another program answers at 127.0.0.1:4100, not the daemon"
        );
        assert!(check(at, Some(7), |_, _| true).is_ok());
        assert!(check(at, None, |_, _| false).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn windows_names_the_process_behind_a_listener() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std::net::SocketAddr::V4(at) = l.local_addr().unwrap() else {
            unreachable!()
        };
        let me = std::process::id();
        assert!(win::listeners().contains(&Listener { addr: at, pid: me }));
        assert_eq!(win::same_user(me), Some(true));
        assert!(verify(at, me));
        assert!(!verify(at, me + 4));
    }
}
