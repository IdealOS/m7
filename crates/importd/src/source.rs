//! Opening a source to read files from: a USB drive or a share mounted read-only
//! for as long as it's needed, or a directory under the root importd allows. Paths inside a
//! source are relative, `/`-separated and can't climb out of it; symbolic links
//! and hidden files (macOS's `.DS_Store` and `._` files) are passed over.

use std::path::{Component, Path, PathBuf};

use protocol::import::{Entry, Kind};

use crate::kinds::kind_of;

/// An open source, readable under `root` until dropped (a drive or share is
/// unmounted).
pub struct Opened {
    pub root: PathBuf,
    mounted: bool,
    /// A drive's mount, which unmounts it when dropped.
    _drive: Option<drives::Mounted>,
    /// A folder of importd's own, removed when dropped.
    scratch: bool,
}

impl Drop for Opened {
    fn drop(&mut self) {
        if self.mounted {
            sys::unmount(&self.root);
            let _ = std::fs::remove_dir(&self.root);
        }
        if self.scratch {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

impl Opened {
    /// A directory, which must be `allowed` or inside it.
    pub fn dir(path: &str, allowed: Option<&Path>) -> Result<Opened, String> {
        let Some(allowed) = allowed else {
            return Err("folders on this machine can't be imported from (importd has no --dir)".into());
        };
        let real = std::fs::canonicalize(path).map_err(|e| format!("{path}: {e}"))?;
        let root = std::fs::canonicalize(allowed).map_err(|e| format!("{}: {e}", allowed.display()))?;
        if !real.starts_with(&root) {
            return Err(format!("{path} isn't inside {}", root.display()));
        }
        Ok(Opened { root: real, mounted: false, _drive: None, scratch: false })
    }

    /// A folder of importd's own, holding a file another service sent: it's
    /// removed, with what's in it, when dropped.
    pub fn scratch(dir: PathBuf) -> Opened {
        Opened { root: dir, mounted: false, _drive: None, scratch: true }
    }

    /// A drive, mounted (read-only) at `mount.path`.
    pub fn drive(mount: drives::Mounted) -> Opened {
        Opened { root: mount.path.clone(), mounted: false, _drive: Some(mount), scratch: false }
    }

    /// Share `share` on `host` (at `port`, if not 445), mounted read-only at `at`
    /// as `user` with `password`.
    pub fn share(share: &Share, password: &str, at: PathBuf) -> Result<Opened, String> {
        std::fs::create_dir_all(&at).map_err(|e| format!("{}: {e}", at.display()))?;
        if let Err(e) = sys::mount_cifs(share, password, &at) {
            let _ = std::fs::remove_dir(&at);
            return Err(e);
        }
        Ok(Opened { root: at, mounted: true, _drive: None, scratch: false })
    }

    /// The real path of `path` inside the source.
    pub fn resolve(&self, path: &str) -> Result<PathBuf, String> {
        Ok(self.root.join(relative(path)?))
    }

    /// Open file `path` in the source to read. Nothing on the way may be a
    /// symbolic link or lead out of the source, checked by the kernel as it opens
    /// (so a server can't swap a file for a link between listing and opening),
    /// and it must be an ordinary file.
    pub fn open(&self, path: &str) -> Result<std::fs::File, String> {
        open_in(&self.root, path)
    }
}

/// [`Opened::open`] for a source open at `root`.
pub fn open_in(root: &Path, path: &str) -> Result<std::fs::File, String> {
    let file = sys::open_beneath(root, &relative(path)?).map_err(|e| match e.raw_os_error() {
        Some(libc::ELOOP) | Some(libc::EXDEV) => "it's a link, or leads out of the source".to_owned(),
        _ => e.to_string(),
    })?;
    match file.metadata() {
        Ok(m) if m.is_file() => Ok(file),
        Ok(_) => Err("it isn't an ordinary file".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Make file `name` at the top of the drive mounted at `root`, all of it or nothing.
/// One of that name there already is left alone.
pub fn save_new(root: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let rel = relative(name)?;
    if rel.as_os_str() != name || rel.components().count() != 1 || hidden(name) {
        return Err(format!("{name:?} isn't a file name"));
    }
    let path = root.join(rel);
    let mut file =
        std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!("{name} is on the drive already"),
            _ => format!("{name}: {e}"),
        })?;
    // On the drive before anyone is told so and pulls it out.
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|e| {
        let _ = std::fs::remove_file(&path);
        format!("{name}: {e}")
    })
}

/// Delete the `.csv` or `.json` file at `path` on the drive mounted at `root`.
pub fn delete_export(root: &Path, path: &str) -> Result<(), String> {
    let rel = relative(path)?;
    let ext = rel.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if !["csv", "json"].contains(&ext.as_str()) {
        return Err(format!("{path} isn't a .csv or .json file"));
    }
    // Opened as reading does, so nothing on the way is a link.
    let file = open_in(root, path)?;
    drop(file);
    std::fs::remove_file(root.join(&rel)).map_err(|e| format!("{path}: {e}"))?;
    // The folder's change is on the drive before it's unmounted.
    let folder = root.join(rel.parent().unwrap_or(Path::new("")));
    std::fs::File::open(folder).and_then(|d| d.sync_all()).map_err(|e| format!("{path}: {e}"))
}

/// What mounting a share needs.
#[derive(Debug, Clone)]
pub struct Share {
    pub host: String,
    pub share: String,
    pub user: String,
    pub port: u16,
}

/// `path` as a relative path that stays inside the source.
pub fn relative(path: &str) -> Result<PathBuf, String> {
    let mut out = PathBuf::new();
    for c in Path::new(path.trim_matches('/')).components() {
        match c {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return Err(format!("{path:?} isn't a path inside the source")),
        }
    }
    Ok(out)
}

fn hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// The entries of folder `dir`: folders first, then files, each by name.
pub fn list(dir: &Path) -> std::io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        if hidden(&name) || meta.file_type().is_symlink() {
            continue;
        }
        let (kind, size) = if meta.is_dir() { (Kind::Folder, 0) } else { (kind_of(&name), meta.len()) };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        if meta.is_dir() || meta.is_file() {
            entries.push(Entry { name, kind, size, modified, imported: false });
        }
    }
    entries.sort_by(|a, b| (a.kind != Kind::Folder, &a.name).cmp(&(b.kind != Kind::Folder, &b.name)));
    Ok(entries)
}

/// A file to import: its path in the source, its size and kind. (It's opened
/// by its path, with [`Opened::open`].)
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub path: String,
    pub size: u64,
    pub kind: Kind,
}

/// Every file in `paths` of the source, folders gone through to the bottom, in
/// order and each once.
pub fn walk(opened: &Opened, paths: &[String]) -> Result<Vec<File>, String> {
    walk_in(&opened.root, paths)
}

/// [`walk`] for a source open at `root`.
pub fn walk_in(root: &Path, paths: &[String]) -> Result<Vec<File>, String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in paths {
        let rel = relative(p)?;
        let real = root.join(&rel);
        let meta = std::fs::symlink_metadata(&real).map_err(|e| format!("{p}: {e}"))?;
        add(&rel, &real, &meta, &mut out, &mut seen);
    }
    Ok(out)
}

fn add(
    rel: &Path,
    real: &Path,
    meta: &std::fs::Metadata,
    out: &mut Vec<File>,
    seen: &mut std::collections::HashSet<PathBuf>,
) {
    if meta.file_type().is_symlink() || !seen.insert(rel.to_owned()) {
        return;
    }
    if meta.is_file() {
        let name = rel.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        out.push(File {
            path: rel.to_string_lossy().replace('\\', "/"),
            size: meta.len(),
            kind: kind_of(&name),
        });
    } else if meta.is_dir() {
        let Ok(entries) = std::fs::read_dir(real) else { return };
        let mut children: Vec<_> = entries.flatten().collect();
        children.sort_by_key(|e| e.file_name());
        for e in children {
            let name = e.file_name().to_string_lossy().into_owned();
            if hidden(&name) {
                continue;
            }
            if let Ok(m) = std::fs::symlink_metadata(e.path()) {
                add(&rel.join(&name), &e.path(), &m, out, seen);
            }
        }
    }
}

/// Unmount shares a previous run left mounted under `mounts` (it stopped mid-import).
pub fn release_stale(mounts: &Path) {
    for target in sys::mount_points() {
        if target.starts_with(mounts) {
            sys::unmount(&target);
        }
    }
}

/// The options for the kernel's CIFS client: read-only, as `user`, the password
/// with its commas doubled (how the kernel reads a literal comma). `nohandlecache`
/// turns off caching directory handles: on Linux 6.12 freeing that cache could hang
/// the unmount forever (seen against macOS File Sharing).
pub fn cifs_options(share: &Share, password: &str, ip: &str) -> String {
    let escape = |s: &str| s.replace(',', ",,");
    format!(
        "username={},password={},ip={ip},port={},vers=3.0,iocharset=utf8,ro,noperm,nohandlecache",
        escape(&share.user),
        escape(password),
        share.port
    )
}

#[cfg(target_os = "linux")]
mod sys {
    use std::net::ToSocketAddrs;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use super::{Share, cifs_options};

    pub fn mount_cifs(share: &Share, password: &str, at: &Path) -> Result<(), String> {
        // The kernel wants the address; mount.cifs would look the name up first.
        let ip = (share.host.as_str(), share.port)
            .to_socket_addrs()
            .map_err(|e| format!("{}: {e}", share.host))?
            .next()
            .ok_or_else(|| format!("{}: no address", share.host))?
            .ip()
            .to_string();
        let source =
            std::ffi::CString::new(format!("//{}/{}", share.host, share.share)).map_err(|e| e.to_string())?;
        let target = std::ffi::CString::new(at.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let data = std::ffi::CString::new(cifs_options(share, password, &ip)).map_err(|e| e.to_string())?;
        let flags = libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
        // SAFETY: valid C strings for the source, target, type and options.
        let r = unsafe {
            libc::mount(source.as_ptr(), target.as_ptr(), c"cifs".as_ptr(), flags, data.as_ptr().cast())
        };
        if r != 0 {
            let e = std::io::Error::last_os_error();
            let why = match e.raw_os_error() {
                Some(libc::EACCES) | Some(libc::EPERM) => "the user name or password was refused".to_owned(),
                Some(libc::ENOENT) => "no such share".to_owned(),
                Some(libc::EHOSTDOWN) | Some(libc::EHOSTUNREACH) | Some(libc::ECONNREFUSED) => {
                    format!("{} isn't answering (is File Sharing on?)", share.host)
                }
                Some(libc::ENODEV) => "this system can't mount shares (no CIFS in the kernel)".to_owned(),
                _ => e.to_string(),
            };
            return Err(format!("mounting //{}/{}: {why}", share.host, share.share));
        }
        Ok(())
    }

    /// Open `rel` under `root` with openat2(2): beneath it, no links at all.
    pub fn open_beneath(root: &Path, rel: &Path) -> std::io::Result<std::fs::File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let dir = std::fs::File::open(root)?;
        let path = std::ffi::CString::new(rel.as_os_str().as_bytes())?;
        // SAFETY: open_how is plain data; every field is set below.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = (libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOCTTY | libc::O_NONBLOCK) as u64;
        how.resolve = libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
        // SAFETY: openat2(2) with a directory we hold, a C string and an open_how of its size.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                dir.as_raw_fd(),
                path.as_ptr(),
                &how as *const libc::open_how,
                size_of::<libc::open_how>(),
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a descriptor the kernel just returned, owned by nothing else.
        Ok(unsafe { std::fs::File::from_raw_fd(fd as i32) })
    }

    /// Where everything is mounted, from /proc/mounts.
    pub fn mount_points() -> Vec<std::path::PathBuf> {
        let table = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
        table.lines().filter_map(|l| l.split(' ').nth(1)).map(Into::into).collect()
    }

    pub fn unmount(at: &Path) {
        let Ok(target) = std::ffi::CString::new(at.as_os_str().as_bytes()) else { return };
        // Detached: it goes from view at once and the kernel finishes when it can,
        // so a server that stops answering can't hold importd up.
        // SAFETY: a valid C string.
        if unsafe { libc::umount2(target.as_ptr(), libc::MNT_DETACH) } != 0 {
            log::warn!("importd: unmounting {}: {}", at.display(), std::io::Error::last_os_error());
        }
    }
}

#[cfg(target_os = "macos")]
mod sys {
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use super::Share;

    pub use super::portable::open_beneath;

    /// Mount with NetFS, the framework Finder's Connect to Server uses, as the
    /// user running importd (no root needed on a Mac): read-only, exactly at
    /// `at`, never asking anything on screen. The password goes to NetFS as a
    /// string, never on a command line where `ps` would show it.
    pub fn mount_cifs(share: &Share, password: &str, at: &Path) -> Result<(), String> {
        let host = if share.host.contains(':') { format!("[{}]", share.host) } else { share.host.clone() };
        let url = format!("smb://{host}:{}/{}", share.port, percent_encode(&share.share));
        let r = netfs::mount(&url, at, &share.user, password)?;
        if r != 0 {
            let why = match r {
                libc::EACCES | libc::EPERM | libc::EAUTH => {
                    "the user name or password was refused".to_owned()
                }
                // What macOS says when the server refuses the share itself
                // too (seen with Samba refusing a guest), not only when it's missing.
                libc::ENOENT => "no such share, or that account may not open it".to_owned(),
                libc::EHOSTDOWN | libc::EHOSTUNREACH | libc::ECONNREFUSED | libc::ETIMEDOUT => {
                    format!("{} isn't answering (is File Sharing on?)", share.host)
                }
                libc::EEXIST => format!("{} is mounted already", at.display()),
                _ => std::io::Error::from_raw_os_error(r).to_string(),
            };
            return Err(format!("mounting //{}/{}: {why}", share.host, share.share));
        }
        Ok(())
    }

    /// `s` safe in a URL's path: everything but unreserved characters escaped.
    pub fn percent_encode(s: &str) -> String {
        let mut out = String::new();
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }

    /// Where everything is mounted, from getmntinfo(3).
    pub fn mount_points() -> Vec<PathBuf> {
        let mut table: *mut libc::statfs = std::ptr::null_mut();
        // SAFETY: getmntinfo fills `table` with `n` entries it owns.
        let n = unsafe { libc::getmntinfo(&mut table, libc::MNT_NOWAIT) };
        if n <= 0 || table.is_null() {
            return Vec::new();
        }
        // SAFETY: `n` entries at `table`, valid until the next getmntinfo call.
        let entries = unsafe { std::slice::from_raw_parts(table, n as usize) };
        entries
            .iter()
            .map(|e| {
                // SAFETY: f_mntonname is a NUL-terminated C string.
                let name = unsafe { std::ffi::CStr::from_ptr(e.f_mntonname.as_ptr()) };
                PathBuf::from(std::ffi::OsStr::from_bytes(name.to_bytes()))
            })
            .collect()
    }

    pub fn unmount(at: &Path) {
        let Ok(target) = std::ffi::CString::new(at.as_os_str().as_bytes()) else { return };
        // Forced, so a server that stopped answering can't hold importd up.
        // SAFETY: a valid C string.
        if unsafe { libc::unmount(target.as_ptr(), libc::MNT_FORCE) } != 0 {
            log::warn!("importd: unmounting {}: {}", at.display(), std::io::Error::last_os_error());
        }
        let _ = std::fs::remove_dir(at);
    }

    /// Just enough of NetFS and CoreFoundation for NetFSMountURLSync.
    mod netfs {
        use std::ffi::{CString, c_void};
        use std::path::Path;

        use core_foundation_sys::base::{CFRelease, CFTypeRef, kCFAllocatorDefault};
        use core_foundation_sys::dictionary::{
            CFDictionaryCreateMutable, CFDictionarySetValue, CFMutableDictionaryRef,
            kCFTypeDictionaryKeyCallBacks, kCFTypeDictionaryValueCallBacks,
        };
        use core_foundation_sys::number::{CFNumberCreate, kCFBooleanTrue, kCFNumberSInt32Type};
        use core_foundation_sys::string::{CFStringCreateWithCString, CFStringRef, kCFStringEncodingUTF8};
        use core_foundation_sys::url::{
            CFURLCreateFromFileSystemRepresentation, CFURLCreateWithString, CFURLRef,
        };
        use std::os::unix::ffi::OsStrExt;

        #[link(name = "NetFS", kind = "framework")]
        unsafe extern "C" {
            fn NetFSMountURLSync(
                url: CFURLRef,
                mountpath: CFURLRef,
                user: CFStringRef,
                passwd: CFStringRef,
                open_options: CFMutableDictionaryRef,
                mount_options: CFMutableDictionaryRef,
                mountpoints: *mut *const c_void,
            ) -> i32;
        }

        /// A CoreFoundation object released when dropped.
        struct Owned(CFTypeRef);
        impl Drop for Owned {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    // SAFETY: an object we created and still own.
                    unsafe { CFRelease(self.0) }
                }
            }
        }

        fn string(s: &str) -> Result<Owned, String> {
            let c = CString::new(s).map_err(|e| e.to_string())?;
            // SAFETY: a valid C string in UTF-8.
            let r =
                unsafe { CFStringCreateWithCString(kCFAllocatorDefault, c.as_ptr(), kCFStringEncodingUTF8) };
            if r.is_null() { Err("not a string CoreFoundation takes".into()) } else { Ok(Owned(r.cast())) }
        }

        fn dictionary() -> Owned {
            // SAFETY: an empty mutable dictionary holding CF types.
            Owned(
                unsafe {
                    CFDictionaryCreateMutable(
                        kCFAllocatorDefault,
                        0,
                        &kCFTypeDictionaryKeyCallBacks,
                        &kCFTypeDictionaryValueCallBacks,
                    )
                }
                .cast(),
            )
        }

        fn set(dict: &Owned, key: &str, value: CFTypeRef) -> Result<(), String> {
            let k = string(key)?;
            // SAFETY: a mutable dictionary we own; it retains the key and value.
            unsafe { CFDictionarySetValue(dict.0 as CFMutableDictionaryRef, k.0, value) };
            Ok(())
        }

        /// Mount `url` exactly at `at` as `user`, read-only: 0, or an errno.
        pub fn mount(url: &str, at: &Path, user: &str, password: &str) -> Result<i32, String> {
            let url_s = string(url)?;
            // SAFETY: a CFString we own.
            let url = Owned(
                unsafe { CFURLCreateWithString(kCFAllocatorDefault, url_s.0.cast(), std::ptr::null()) }
                    .cast(),
            );
            if url.0.is_null() {
                return Err(format!("{url_s:?} isn't a URL", url_s = url_s.0));
            }
            let path = at.as_os_str().as_bytes();
            // SAFETY: `path` is `path.len()` bytes; true: it's a directory.
            let mount_at = Owned(
                unsafe {
                    CFURLCreateFromFileSystemRepresentation(
                        kCFAllocatorDefault,
                        path.as_ptr(),
                        path.len() as _,
                        1,
                    )
                }
                .cast(),
            );
            // NetFS signs in as a guest only when asked to, not for a user
            // named guest (what Files offers a share that lets anyone in).
            let guest = user.eq_ignore_ascii_case("guest") && password.is_empty();
            let (user, password) = if guest {
                (Owned(std::ptr::null()), Owned(std::ptr::null()))
            } else {
                (string(user)?, string(password)?)
            };
            let open = dictionary();
            set(&open, "UIOption", string("NoUI")?.0)?;
            if guest {
                set(&open, "Guest", unsafe { kCFBooleanTrue }.cast())?;
            }
            // Not the user's Keychain or saved preferences: only what importd keeps.
            set(&open, "NoUserPreferences", unsafe { kCFBooleanTrue }.cast())?;
            // This Mac's own File Sharing too, for trying it out.
            set(&open, "AllowLoopback", unsafe { kCFBooleanTrue }.cast())?;
            let mount = dictionary();
            set(&mount, "UIOption", string("NoUI")?.0)?;
            set(&mount, "MountAtMountDir", unsafe { kCFBooleanTrue }.cast())?;
            set(&mount, "SoftMount", unsafe { kCFBooleanTrue }.cast())?;
            let flags: i32 = libc::MNT_RDONLY | libc::MNT_NOSUID | libc::MNT_NODEV | libc::MNT_NOEXEC;
            // SAFETY: a pointer to an i32, copied.
            let n = Owned(
                unsafe {
                    CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, (&flags as *const i32).cast())
                }
                .cast(),
            );
            set(&mount, "MountFlags", n.0)?;
            let mut points: *const c_void = std::ptr::null();
            // SAFETY: every argument a live CF object we own, or a place for the
            // array of mount points NetFS creates (released below).
            let r = unsafe {
                NetFSMountURLSync(
                    url.0.cast(),
                    mount_at.0.cast(),
                    user.0.cast(),
                    password.0.cast(),
                    open.0 as CFMutableDictionaryRef,
                    mount.0 as CFMutableDictionaryRef,
                    &mut points,
                )
            };
            drop(Owned(points));
            Ok(r)
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod sys {
    use std::path::{Path, PathBuf};

    use super::Share;

    pub use super::portable::open_beneath;

    pub fn mount_cifs(share: &Share, _password: &str, _at: &Path) -> Result<(), String> {
        Err(format!("mounting //{}/{}: shares are only mounted on Linux and macOS", share.host, share.share))
    }

    pub fn mount_points() -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn unmount(_at: &Path) {}
}

/// Opening a file inside a source away from Linux (development only).
#[cfg(not(target_os = "linux"))]
mod portable {
    use std::path::Path;

    /// No link as the file itself, and its real path inside `root`. Not
    /// race-free, unlike openat2 on Linux.
    pub fn open_beneath(root: &Path, rel: &Path) -> std::io::Result<std::fs::File> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = root.join(rel);
        if !std::fs::canonicalize(&path)?.starts_with(std::fs::canonicalize(root)?) {
            return Err(std::io::Error::from_raw_os_error(libc::EXDEV));
        }
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_source() {
        assert_eq!(relative("").unwrap(), PathBuf::new());
        assert_eq!(relative("/Music/./Albums/").unwrap(), PathBuf::from("Music/Albums"));
        for bad in ["../etc", "a/../../b", "a/.."] {
            assert!(relative(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn passwords_with_commas_survive_the_options() {
        let s = Share { host: "10.0.2.2".into(), share: "Music".into(), user: "josh".into(), port: 445 };
        let o = cifs_options(&s, "a,b", "10.0.2.2");
        assert!(o.starts_with("username=josh,password=a,,b,ip=10.0.2.2,port=445,"), "{o}");
        assert!(o.contains(",ro,") && o.ends_with(",nohandlecache"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn share_names_are_escaped_in_the_url() {
        assert_eq!(sys::percent_encode("Music"), "Music");
        assert_eq!(sys::percent_encode("My Files/ü?#"), "My%20Files%2F%C3%BC%3F%23");
    }

    #[test]
    fn folders_list_and_walk_without_hidden_files_or_links() {
        let dir = std::env::temp_dir().join(format!("importd-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Notes/Old")).unwrap();
        std::fs::write(dir.join("Notes/a.md"), "# A").unwrap();
        std::fs::write(dir.join("Notes/Old/b.txt"), "b").unwrap();
        std::fs::write(dir.join("Notes/.DS_Store"), "junk").unwrap();
        std::fs::write(dir.join("song.mp3"), "id3").unwrap();
        std::os::unix::fs::symlink("/etc", dir.join("Notes/etc")).unwrap();

        let opened = Opened::dir(dir.to_str().unwrap(), Some(&dir)).unwrap();
        let top = list(&opened.root).unwrap();
        let names: Vec<(&str, Kind)> = top.iter().map(|e| (e.name.as_str(), e.kind)).collect();
        assert_eq!(names, [("Notes", Kind::Folder), ("song.mp3", Kind::Audio)]);
        let files = walk(&opened, &["Notes".into(), "Notes/a.md".into(), "song.mp3".into()]).unwrap();
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            ["Notes/Old/b.txt", "Notes/a.md", "song.mp3"],
            "each once, no link, no hidden file"
        );
        assert!(walk(&opened, &["../x".into()]).is_err());

        // Opening: files inside, never a link, a folder or a way out.
        assert!(opened.open("Notes/a.md").is_ok());
        std::os::unix::fs::symlink(dir.join("Notes/a.md"), dir.join("Notes/swapped.md")).unwrap();
        let e = opened.open("Notes/swapped.md").unwrap_err();
        assert!(e.contains("link"), "{e}");
        assert!(opened.open("Notes/etc/passwd").is_err(), "through a linked folder");
        assert!(opened.open("Notes").is_err(), "a folder");
        assert!(opened.open("../x").is_err());
        assert!(Opened::dir("/", Some(&dir)).is_err(), "outside the allowed root");
        assert!(Opened::dir(dir.to_str().unwrap(), None).is_err(), "no root, no folders");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
