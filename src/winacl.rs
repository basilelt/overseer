#[cfg(any(windows, test))]
fn sddl(user: &str, dir: bool) -> String {
    let inherit = if dir { "OICI" } else { "" };
    let allow: String = ["SY", "BA", user]
        .iter()
        .map(|who| format!("(A;{inherit};FA;;;{who})"))
        .collect();
    format!("D:P{allow}")
}

#[cfg(windows)]
mod imp {
    use std::io::{Error, Result};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    fn check(ok: i32) -> Result<()> {
        if ok == 0 {
            Err(Error::last_os_error())
        } else {
            Ok(())
        }
    }

    fn user_sid() -> Result<String> {
        let mut token: HANDLE = null_mut();
        check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
        let mut buf = [0u64; 64];
        let mut len = 0;
        let read = check(unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                std::mem::size_of_val(&buf) as u32,
                &mut len,
            )
        });
        unsafe { CloseHandle(token) };
        read?;
        let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
        let mut text = null_mut();
        check(unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) })?;
        let mut n = 0;
        while unsafe { *text.add(n) } != 0 {
            n += 1;
        }
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, n) });
        unsafe { LocalFree(text.cast()) };
        Ok(sid)
    }

    pub fn restrict(path: &Path, dir: bool) -> Result<()> {
        let text: Vec<u16> = super::sddl(&user_sid()?, dir)
            .encode_utf16()
            .chain([0])
            .collect();
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut sd = null_mut();
        check(unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        })?;
        let (mut present, mut defaulted) = (0, 0);
        let mut acl: *mut ACL = null_mut();
        let done =
            check(unsafe { GetSecurityDescriptorDacl(sd, &mut present, &mut acl, &mut defaulted) })
                .and_then(|()| {
                    let code = unsafe {
                        SetNamedSecurityInfoW(
                            name.as_ptr(),
                            SE_FILE_OBJECT,
                            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                            null_mut(),
                            null_mut(),
                            acl,
                            null(),
                        )
                    };
                    match code {
                        0 => Ok(()),
                        e => Err(Error::from_raw_os_error(e as i32)),
                    }
                });
        unsafe { LocalFree(sd) };
        done
    }
}

#[cfg(windows)]
fn profile() -> std::path::PathBuf {
    std::env::var_os("USERPROFILE").map_or_else(crate::home, Into::into)
}

// The access of a drive root would reach everything on the drive.
// A profile folder already admits only its user, SYSTEM and administrators; other folders often admit everyone.
#[cfg(any(windows, test))]
fn needs_own_access(path: &std::path::Path, home: &std::path::Path) -> bool {
    let real = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (path, home) = (real(path), real(home));
    path.parent().is_some() && !path.starts_with(&home) && !home.starts_with(&path)
}

#[cfg(windows)]
pub(crate) fn only_owner(path: &std::path::Path, dir: bool) {
    if !needs_own_access(path, &profile()) {
        return;
    }
    if let Err(e) = imp::restrict(path, dir) {
        crate::dlog::line(
            "warn",
            &format!(
                "overseer daemon: {} keeps the access of its folder: {e}",
                path.display()
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn access_is_for_the_user_the_system_and_administrators() {
        assert_eq!(
            sddl("S-1-5-21-1-2-3-1001", false),
            "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;S-1-5-21-1-2-3-1001)"
        );
        assert_eq!(
            sddl("S-1-5-21-7", true),
            "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;S-1-5-21-7)"
        );
    }

    #[test]
    fn only_folders_outside_the_profile_get_their_own_access() {
        let home = Path::new("/none/users/ann");
        for (p, own) in [
            ("/none/users/ann/AppData/overseer", false),
            ("/none/users/ann", false),
            ("/none/users", false),
            ("/", false),
            ("/none/data/overseer", true),
            ("/none/users/annie/state", true),
        ] {
            assert_eq!(needs_own_access(Path::new(p), home), own, "{p}");
        }
        assert!(!needs_own_access(Path::new("/"), Path::new("elsewhere")));
    }
}
