//! Safe, explicitly requested removal of BAM-owned completed downloads.
//! A path alone is never sufficient evidence. Older jobs have no identity and
//! must remain eligible only for removing their queue/history entry.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    path: PathBuf,
    dev: u64,
    ino: u64,
    len: u64,
    uid: u32,
    nlink: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    created: Option<(u64, u32)>,
}

impl FileIdentity {
    /// Call immediately after the engine publishes and removes its scratch link.
    /// Never synthesize this proof retrospectively for historical records.
    pub fn capture(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("Cannot establish ownership of a relative file path.".into());
        }
        let before = fs::symlink_metadata(path).map_err(|_| missing())?;
        if !before.is_file() {
            return Err(changed());
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)
            .map_err(|_| changed())?;
        let canonical = fs::canonicalize(path).map_err(|_| changed())?;
        let fd_meta = file.metadata().map_err(|_| changed())?;
        let after = fs::symlink_metadata(&canonical).map_err(|_| changed())?;
        let actual = Self::from_metadata(canonical, &fd_meta)?;
        if !actual.same_metadata(&before, true) || !actual.same_metadata(&after, true) {
            return Err(changed());
        }
        Ok(actual)
    }

    pub fn verify(&self, path: &Path) -> Result<(), String> {
        if Self::capture(path)? != *self {
            return Err(changed());
        }
        Ok(())
    }

    fn from_metadata(path: PathBuf, m: &fs::Metadata) -> Result<Self, String> {
        if !m.is_file() || m.nlink() != 1 || m.uid() != unsafe { libc::geteuid() } {
            return Err("The file is no longer exclusively owned by this download.".into());
        }
        Ok(Self {
            path,
            dev: m.dev(),
            ino: m.ino(),
            len: m.len(),
            uid: m.uid(),
            nlink: m.nlink(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
            created: creation_time(m),
        })
    }

    fn same_metadata(&self, m: &fs::Metadata, compare_ctime: bool) -> bool {
        m.is_file()
            && m.dev() == self.dev
            && m.ino() == self.ino
            && m.len() == self.len
            && m.uid() == self.uid
            && m.nlink() == self.nlink
            && (m.mtime(), m.mtime_nsec()) == self.modified
            && (!compare_ctime || (m.ctime(), m.ctime_nsec()) == self.changed)
            && creation_time(m) == self.created
    }
}

fn creation_time(m: &fs::Metadata) -> Option<(u64, u32)> {
    let t = m.created().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((t.as_secs(), t.subsec_nanos()))
}

fn missing() -> String {
    "The downloaded file is missing. Nothing was moved to Trash.".into()
}
fn changed() -> String {
    "This file has changed or was replaced. Remove its BAM entry only.".into()
}

/// Move a verified completed download to native macOS Trash. No permanent
/// deletion fallback. This feature is unavailable for legacy/incomplete jobs.
#[cfg(target_os = "macos")]
pub fn trash_verified(path: &Path, identity: &FileIdentity) -> Result<(), String> {
    trash_with(path, identity, native_trash)
}
#[cfg(not(target_os = "macos"))]
pub fn trash_verified(_path: &Path, _identity: &FileIdentity) -> Result<(), String> {
    Err("Native Trash is not supported on this platform.".into())
}

// Use an exclusive same-volume rename into a random private staging directory.
// Reverify identity after rename; a concurrent replacement cannot be trashed.
// Rollback never overwrites a newly created original destination. The source
// filename is retained in Trash, but Finder Put Back may not remember the old
// directory (manual restoration from Trash is still possible).
#[cfg(target_os = "macos")]
fn trash_with(
    path: &Path,
    identity: &FileIdentity,
    trash: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    use std::{
        ffi::CString,
        io,
        os::unix::{
            ffi::OsStrExt,
            io::{AsRawFd, FromRawFd},
        },
    };
    identity.verify(path)?;
    let parent_path = identity.path.parent().ok_or_else(changed)?;
    let parent = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(parent_path)
        .map_err(|_| "Cannot access the download's parent folder.".to_owned())?;
    let file_name = identity.path.file_name().ok_or_else(changed)?;
    let name = CString::new(file_name.as_bytes()).map_err(|_| changed())?;
    let stage_name = CString::new(format!(".bam-trash-{}", uuid::Uuid::new_v4())).unwrap();
    let stage_path = parent_path.join(stage_name.to_str().unwrap());
    let staged_path = stage_path.join(file_name);
    let pfd = parent.as_raw_fd();

    if unsafe { libc::mkdirat(pfd, stage_name.as_ptr(), 0o700) } != 0 {
        return Err("Cannot create a private Trash staging folder. Nothing was moved.".into());
    }
    let fd = unsafe {
        libc::openat(
            pfd,
            stage_name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err("Cannot open private Trash staging folder. Nothing was moved.".into());
    }
    let stage = unsafe { File::from_raw_fd(fd) };
    let stage_meta = stage
        .metadata()
        .map_err(|_| "Cannot verify private Trash staging folder.".to_owned())?;
    if !stage_meta.is_dir()
        || stage_meta.uid() != unsafe { libc::geteuid() }
        || stage_meta.mode() & 0o077 != 0
    {
        return Err("Trash staging folder is not private. Nothing was moved.".into());
    }

    // Only remove the empty folder we created; never recursively remove it.
    let clean_empty = || {
        if fs::symlink_metadata(&stage_path)
            .is_ok_and(|m| m.is_dir() && m.dev() == stage_meta.dev() && m.ino() == stage_meta.ino())
        {
            unsafe { libc::unlinkat(pfd, stage_name.as_ptr(), libc::AT_REMOVEDIR) };
        }
    };

    if let Err(e) = identity.verify(path) {
        clean_empty();
        return Err(e);
    }

    // This operates using anchored directory FDs. Neither rename nor rollback
    // can overwrite an unrelated file even if one appears at a destination.
    let rename_exclusive = |from: i32, to: i32| {
        if unsafe { libc::renameatx_np(from, name.as_ptr(), to, name.as_ptr(), libc::RENAME_EXCL) }
            == 0
        {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    };
    if rename_exclusive(pfd, stage.as_raw_fd()).is_err() {
        clean_empty();
        return Err("Could not prepare the download for Trash. Nothing was moved.".into());
    }

    let rollback = |message: String| {
        if rename_exclusive(stage.as_raw_fd(), pfd).is_ok() {
            clean_empty();
            Err(format!("{message} The original file has been restored."))
        } else {
            // Never delete or overwrite either path. Provide a recovery location,
            // but don't say it exists if the Foundation operation moved it.
            let msg = if fs::symlink_metadata(&staged_path).is_ok() {
                format!(
                    "{message} File preserved at {}; restore manually. The original path was not overwritten.",
                    staged_path.display()
                )
            } else {
                format!(
                    "{message} Could not confirm the final location. Check Trash and the original folder; BAM did not overwrite another file."
                )
            };
            Err(msg)
        }
    };

    // Atomic rename can change ctime; inode, size, birthtime, ownership, link
    // count, modification time and regular-file kind must remain identical.
    let valid = fs::symlink_metadata(&staged_path).is_ok_and(|m| identity.same_metadata(&m, false))
        && fs::symlink_metadata(&stage_path).is_ok_and(|m| {
            m.is_dir() && m.dev() == stage_meta.dev() && m.ino() == stage_meta.ino()
        })
        && fs::canonicalize(&staged_path).is_ok_and(|p| p == staged_path);
    if !valid {
        return rollback(changed());
    }

    match trash(&staged_path) {
        Ok(()) => {
            clean_empty();
            Ok(())
        }
        Err(e) => rollback(e),
    }
}

#[cfg(target_os = "macos")]
fn native_trash(path: &Path) -> Result<(), String> {
    native_trash_path(path).map(|_| ())
}

#[cfg(target_os = "macos")]
fn native_trash_path(path: &Path) -> Result<Option<PathBuf>, String> {
    use std::{
        ffi::{CStr, CString, OsStr, c_char, c_void},
        os::unix::ffi::OsStrExt,
    };
    type Obj = *mut c_void;
    type Sel = *mut c_void;
    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {}
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Obj;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> Obj;
        fn objc_autoreleasePoolPop(pool: Obj);
    }
    let name = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| "Cannot represent the path as a native filesystem URL.".to_owned())?;
    struct Pool(Obj);
    impl Drop for Pool {
        fn drop(&mut self) {
            unsafe { objc_autoreleasePoolPop(self.0) };
        }
    }
    // The selectors and ABI signatures are defined by Foundation NSFileManager
    // and NSURL. No Objective-C strings are derived from network input.
    unsafe {
        let _pool = Pool(objc_autoreleasePoolPush());
        let manager_class = objc_getClass(c"NSFileManager".as_ptr());
        let url_class = objc_getClass(c"NSURL".as_ptr());
        if manager_class.is_null() || url_class.is_null() {
            return Err("Native Trash service unavailable.".into());
        }
        let object_call: unsafe extern "C" fn(Obj, Sel) -> Obj =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let file_url_call: unsafe extern "C" fn(Obj, Sel, *const c_char, bool, Obj) -> Obj =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let trash_call: unsafe extern "C" fn(Obj, Sel, Obj, *mut Obj, *mut Obj) -> bool =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let manager = object_call(manager_class, sel_registerName(c"defaultManager".as_ptr()));
        let url = file_url_call(
            url_class,
            sel_registerName(
                c"fileURLWithFileSystemRepresentation:isDirectory:relativeToURL:".as_ptr(),
            ),
            name.as_ptr(),
            false,
            std::ptr::null_mut(),
        );
        if manager.is_null() || url.is_null() {
            return Err("Could not get the native Trash service.".into());
        }
        let mut resulting = std::ptr::null_mut();
        let mut error = std::ptr::null_mut();
        if trash_call(
            manager,
            sel_registerName(c"trashItemAtURL:resultingItemURL:error:".as_ptr()),
            url,
            &mut resulting,
            &mut error,
        ) {
            if resulting.is_null() {
                return Ok(None);
            }
            let path_call: unsafe extern "C" fn(Obj, Sel) -> *const c_char =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let ptr = path_call(
                resulting,
                sel_registerName(c"fileSystemRepresentation".as_ptr()),
            );
            if ptr.is_null() {
                return Ok(None);
            }
            Ok(Some(PathBuf::from(OsStr::from_bytes(
                CStr::from_ptr(ptr).to_bytes(),
            ))))
        } else {
            Err("macOS could not move the file to Trash.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let p =
                std::env::temp_dir().join(format!("bam-removal-fixture-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&p).unwrap();
            Self(fs::canonicalize(&p).unwrap())
        }
        fn file(&self) -> PathBuf {
            let p = self.0.join("sample.zip");
            fs::write(&p, b"synthetic").unwrap();
            p
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn captures_and_verifies_owned_file_and_serializes() {
        let f = Fixture::new();
        let p = f.file();
        let identity = FileIdentity::capture(&p).unwrap();
        identity.verify(&p).unwrap();
        let mode = serde_json::to_vec(&identity).unwrap();
        let decoded: FileIdentity = serde_json::from_slice(&mode).unwrap();
        assert_eq!(identity, decoded);
    }
    #[test]
    fn rejects_changed_replaced_missing_and_symlink() {
        let f = Fixture::new();
        let p = f.file();
        let id = FileIdentity::capture(&p).unwrap();
        fs::write(&p, b"modified with another length").unwrap();
        assert!(id.verify(&p).is_err());
        let old = f.0.join("old.zip");
        fs::rename(&p, &old).unwrap();
        assert!(id.verify(&p).is_err());
        fs::write(&p, b"synthetic").unwrap();
        assert!(id.verify(&p).is_err());
        fs::remove_file(&p).unwrap();
        std::os::unix::fs::symlink(&old, &p).unwrap();
        assert!(FileIdentity::capture(&p).is_err());
        assert!(id.verify(&p).is_err());
        fs::remove_file(&p).unwrap();
        fs::hard_link(&old, &p).unwrap();
        assert!(FileIdentity::capture(&p).is_err());
        assert!(id.verify(&p).is_err());
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn mocked_trash_only_moves_verified_item() {
        let f = Fixture::new();
        let p = f.file();
        let identity = FileIdentity::capture(&p).unwrap();
        let mocked_trash = f.0.join("mock-trash.zip");
        trash_with(&p, &identity, |staged| {
            assert_eq!(staged.file_name(), p.file_name());
            assert_eq!(fs::read(staged).unwrap(), b"synthetic");
            fs::rename(staged, &mocked_trash).map_err(|e| e.to_string())
        })
        .unwrap();
        assert!(!p.exists());
        assert_eq!(fs::read(mocked_trash).unwrap(), b"synthetic");
        assert_eq!(fs::read_dir(&f.0).unwrap().count(), 1);
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn failed_trash_rolls_back_without_overwriting() {
        let f = Fixture::new();
        let p = f.file();
        let identity = FileIdentity::capture(&p).unwrap();
        let error = trash_with(&p, &identity, |_| Err("test failure".into())).unwrap_err();
        assert!(error.contains("restored"));
        assert_eq!(fs::read(&p).unwrap(), b"synthetic");
        // A rename updates ctime, so a failed operation requires new proof only
        // if BAM itself knows this was its restored file.
        let recovered = FileIdentity::capture(&p).unwrap();
        let error = trash_with(&p, &recovered, |_| {
            fs::write(&p, b"unrelated replacement").unwrap();
            Err("test failure".into())
        })
        .unwrap_err();
        assert!(error.contains("preserved at"));
        assert_eq!(fs::read(&p).unwrap(), b"unrelated replacement");
        let recovery_folder = fs::read_dir(&f.0)
            .unwrap()
            .filter_map(Result::ok)
            .find(|e| e.file_type().unwrap().is_dir())
            .unwrap()
            .path();
        assert_eq!(
            fs::read(recovery_folder.join("sample.zip")).unwrap(),
            b"synthetic"
        );
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn replacement_never_reaches_native_trash() {
        let f = Fixture::new();
        let p = f.file();
        let id = FileIdentity::capture(&p).unwrap();
        fs::rename(&p, f.0.join("old.zip")).unwrap();
        fs::write(&p, b"other").unwrap();
        assert!(trash_with(&p, &id, |_| panic!("Do not trash a replacement")).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"other");
    }

    /// Opt-in smoke against real Foundation, with only a unique synthetic
    /// fixture. It moves the test file back out of Trash before cleanup.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Touches native Trash with a synthetic fixture; run explicitly."]
    fn native_trash_synthetic_smoke() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let f = Fixture::new();
        let p = f.0.join(format!(
            "BAM-native-trash-test-{}.txt",
            uuid::Uuid::new_v4()
        ));
        fs::write(&p, b"BAM synthetic fixture").unwrap();
        let id = FileIdentity::capture(&p).unwrap();
        let mut resulting = None;
        trash_with(&p, &id, |staged| {
            resulting = native_trash_path(staged)?;
            Ok(())
        })
        .unwrap();
        assert!(!p.exists());
        let actual = resulting.expect("Foundation resultingItemURL was absent");
        assert_eq!(fs::read(&actual).unwrap(), b"BAM synthetic fixture");
        assert!(fs::symlink_metadata(&actual).is_ok_and(|m| id.same_metadata(&m, false)));
        let from = CString::new(actual.as_os_str().as_bytes()).unwrap();
        let to = CString::new(p.as_os_str().as_bytes()).unwrap();
        assert_eq!(
            unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) },
            0
        );
        assert_eq!(fs::read(&p).unwrap(), b"BAM synthetic fixture");
    }
}
