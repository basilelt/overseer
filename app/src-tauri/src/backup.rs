//! Keeps a folder out of the backups of an iPhone or iPad. Android has its own rules for this in
//! `gen/android`. Only the system library is used, so the macOS CI job can run it on its own.

use std::path::Path;

#[cfg(not(any(target_os = "ios", target_os = "macos")))]
#[allow(dead_code)]
pub fn exclude(_: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
#[allow(dead_code)]
pub fn exclude(dir: &Path) -> Result<(), String> {
    apple::set(dir, true)
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
mod apple {
    use std::ffi::c_void;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr::{null, null_mut};

    type Ref = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFURLIsExcludedFromBackupKey: Ref;
        static kCFBooleanTrue: Ref;
        static kCFBooleanFalse: Ref;
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: Ref,
            bytes: *const u8,
            len: isize,
            is_directory: u8,
        ) -> Ref;
        fn CFURLSetResourcePropertyForKey(url: Ref, key: Ref, value: Ref, error: *mut Ref) -> u8;
        fn CFRelease(object: Ref);
    }

    struct Url(Ref);

    impl Url {
        fn of(dir: &Path) -> Result<Self, String> {
            let path = dir.as_os_str().as_bytes();
            let url = unsafe {
                CFURLCreateFromFileSystemRepresentation(
                    null(),
                    path.as_ptr(),
                    path.len() as isize,
                    1,
                )
            };
            if url.is_null() {
                return Err(format!("{}: not a path", dir.display()));
            }
            Ok(Self(url))
        }
    }

    impl Drop for Url {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) };
        }
    }

    pub fn set(dir: &Path, on: bool) -> Result<(), String> {
        let url = Url::of(dir)?;
        let done = unsafe {
            let value = if on { kCFBooleanTrue } else { kCFBooleanFalse };
            CFURLSetResourcePropertyForKey(url.0, kCFURLIsExcludedFromBackupKey, value, null_mut())
        };
        if done == 0 {
            return Err(format!("{}: still in backups", dir.display()));
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn get(dir: &Path) -> bool {
        unsafe extern "C" {
            fn CFURLCopyResourcePropertyForKey(
                url: Ref,
                key: Ref,
                value: *mut Ref,
                error: *mut Ref,
            ) -> u8;
        }
        let url = Url::of(dir).unwrap();
        let mut value: Ref = null();
        let read = unsafe {
            CFURLCopyResourcePropertyForKey(
                url.0,
                kCFURLIsExcludedFromBackupKey,
                &mut value,
                null_mut(),
            )
        };
        assert_ne!(read, 0);
        value == unsafe { kCFBooleanTrue }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_leaves_the_backups_and_a_missing_one_is_an_error_on_apple_systems() {
        let dir = std::env::temp_dir().join(format!("sb-backup-é {}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        assert!(!apple::get(&dir));
        exclude(&dir).unwrap();
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        assert!(apple::get(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        assert!(exclude(&dir).is_err());
    }
}
