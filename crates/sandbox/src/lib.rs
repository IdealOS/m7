//! Sandboxes, applied between fork and exec: by session for each app's
//! `app-host`, and by importd for the `import-reader` that reads untrusted files.
//!
//! An app gets three layers, all set up before any of its code runs:
//!
//! - **A network namespace** of its own, with only loopback, unless it holds the
//!   `network` grant. (Grants are read when the app starts, so a new network
//!   grant takes effect when it next starts.)
//! - **Landlock**: it may read and execute only the system's program and library
//!   directories (and the program's own), and read and write only its runtime
//!   directory. Without the network grant it may not bind or connect TCP either
//!   (Landlock ABI 4+), and from ABI 6 it can't signal or reach the abstract Unix
//!   sockets of processes outside its sandbox.
//! - **seccomp**: no new sockets at all (app-host talks to the bus over the
//!   connection session hands it; a new Unix socket could reach the broker's
//!   socket as a system client), or only IPv4 and IPv6 ones with the network
//!   grant; no io_uring, which makes sockets without the call seccomp checks;
//!   and none of the calls that change mounts, namespaces, modules or other
//!   processes (`ptrace`, `mount`, `unshare`, `bpf`, `keyctl`, ...).
//!
//! Then three more, when session runs as root (on the device):
//!
//! - **Its own Unix user** ([`app_user`]), so it isn't root: the broker takes
//!   only root and its own user as system connections, and a file or process
//!   another user owns is out of reach even past the other layers.
//! - **A root of its own** (a mount namespace): an empty, read-only file system
//!   with only the paths Landlock allows bound into it, read-only but for its
//!   runtime directory. The rest of the system, `/data`, `/proc` and the bus's
//!   socket among it, isn't there to reach, whatever got past Landlock.
//! - **No capabilities**: the bounding set is emptied and every capability set
//!   cleared, so nothing it runs can get one back. This holds without root too,
//!   for an app made the owner of a user namespace (see `isolate_network`).
//!
//! Each layer works alone: seccomp keeps an app off the network even on a kernel
//! that can't make the namespace (an unprivileged session in a VM with user
//! namespaces turned off), and the namespace keeps it off even if a socket got
//! through. If the kernel has no Landlock, [`Sandbox::limits_files`] says so, and
//! session doesn't start apps at all.
//!
//! A helper like `import-reader` can be held tighter still: no directory it may
//! write at all, another Unix user (when started by root), and resource limits.
//!
//! Everything that can allocate or fail in interesting ways happens in
//! [`Sandbox::prepare`], in the parent; [`Sandbox::enter`] runs in the child after
//! fork and only makes system calls.

use std::path::{Path, PathBuf};

/// What a sandbox allows.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// Whether it may use the network (an app's `network` grant).
    pub network: bool,
    /// Its own directory: its working directory, and the one place it may write.
    /// None: it may write nowhere.
    pub runtime_dir: Option<PathBuf>,
    /// Directories and files it may read (and execute, for programs).
    pub read_exec: Vec<PathBuf>,
    /// The Unix user (and group) it runs as, when the parent is root. Ignored
    /// otherwise: only root can become someone else.
    pub user: Option<u32>,
    /// Resource limits, each set as both the soft and the hard limit.
    pub limits: Vec<(Limit, u64)>,
    /// With the network, the only TCP ports it may connect to, and it may
    /// bind none (Landlock ABI 4+; older kernels leave the ports open). Empty:
    /// any port.
    pub connect_ports: Vec<u16>,
}

/// A resource a sandbox can limit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Limit {
    /// Address space, in bytes (`RLIMIT_AS`).
    Memory,
    /// The largest file it may write, in bytes (`RLIMIT_FSIZE`).
    FileSize,
    /// Open descriptors (`RLIMIT_NOFILE`): one more than the highest it may have.
    OpenFiles,
    /// Core dumps, in bytes (`RLIMIT_CORE`).
    CoreSize,
}

/// The system paths every app may read and execute from, besides its program's
/// own directory: programs, libraries, the dynamic loader's cache and the time zone.
pub const SYSTEM_PATHS: &[&str] =
    &["/usr", "/lib", "/lib64", "/bin", "/sbin", "/opt/idealos", "/etc/ld.so.cache", "/etc/localtime"];

impl Spec {
    /// The usual sandbox for an app whose program is `program`.
    pub fn for_app(program: &Path, runtime_dir: PathBuf, network: bool) -> Spec {
        let mut read_exec: Vec<PathBuf> = SYSTEM_PATHS.iter().map(PathBuf::from).collect();
        if let Some(dir) = program_dir(program) {
            read_exec.push(dir);
        }
        Spec {
            network,
            runtime_dir: Some(runtime_dir),
            read_exec,
            user: None,
            limits: Vec::new(),
            connect_ports: Vec::new(),
        }
    }

    /// Run as Unix user `user` (and its group) when the parent is root.
    pub fn as_user(mut self, user: u32) -> Spec {
        self.user = Some(user);
        self
    }

    /// The tightest sandbox, for a helper whose program is `program` that works
    /// only on descriptors it's handed: no network, nowhere to write, running as
    /// `user` with `limits`.
    pub fn for_helper(program: &Path, user: u32, limits: Vec<(Limit, u64)>) -> Spec {
        let mut spec = Spec::for_app(program, PathBuf::new(), false);
        spec.runtime_dir = None;
        spec.user = Some(user);
        spec.limits = limits;
        spec
    }
}

/// The directory a program runs from: its own if it names one, else the first
/// directory on `PATH` that has it.
fn program_dir(program: &Path) -> Option<PathBuf> {
    if program.components().count() > 1 {
        return std::fs::canonicalize(program).ok()?.parent().map(Path::to_owned);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .find(|d| d.join(program).is_file())
        .and_then(|d| std::fs::canonicalize(d).ok())
}

/// The runtime directory for app `app`: under `/run/idealos-apps` when session
/// may write there (on the device), else under `$XDG_RUNTIME_DIR` or the temp
/// directory. It isn't under `/run/idealos`, where the bus's socket is: that
/// directory stays root's alone.
pub fn runtime_dir(app: &str) -> PathBuf {
    let base = if is_writable(Path::new("/run")) {
        PathBuf::from("/run/idealos-apps")
    } else {
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("idealos/apps")
    };
    base.join(app)
}

/// The first Unix user an app may be given; see [`app_user`].
pub const APP_USERS: u32 = 1_000_000_000;

/// The Unix user app `app` runs as: the same one every time, worked out from
/// its id, among a billion users above [`APP_USERS`] that nothing else on the
/// system uses (helpers have their own, below 65,536). Two apps could share
/// one, but with tens of apps that's about as likely as one in a million, and
/// even then Landlock keeps them out of each other's directories.
pub fn app_user(app: &str) -> u32 {
    // FNV-1a: small, and the same on every build.
    let hash = app.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    APP_USERS + hash % APP_USERS
}

fn is_writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
    // SAFETY: access(2) on a NUL-terminated path.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(target_os = "linux")]
pub use linux::Sandbox;

#[cfg(not(target_os = "linux"))]
pub use other::Sandbox;

#[cfg(not(target_os = "linux"))]
mod other {
    use super::Spec;
    use std::io;

    /// No sandboxes away from Linux (session only runs there; this keeps it building).
    pub struct Sandbox;

    impl Sandbox {
        pub fn prepare(spec: &Spec) -> io::Result<Sandbox> {
            if let Some(dir) = &spec.runtime_dir {
                std::fs::create_dir_all(dir)?;
            }
            Ok(Sandbox)
        }

        /// Whether file limits are on (never, here).
        pub fn limits_files(&self) -> bool {
            false
        }

        /// Whether it will run as another user (never, here).
        pub fn changes_user(&self) -> bool {
            false
        }

        /// # Safety
        /// Only between fork and exec.
        pub unsafe fn enter(&self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Spec;
    use std::ffi::CString;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::DirBuilderExt;

    // Landlock (include/uapi/linux/landlock.h).
    const CREATE_RULESET_VERSION: u32 = 1;
    const RULE_PATH_BENEATH: u32 = 1;
    const RULE_NET_PORT: u32 = 2;
    const FS_EXECUTE: u64 = 1 << 0;
    const FS_WRITE_FILE: u64 = 1 << 1;
    const FS_READ_FILE: u64 = 1 << 2;
    const FS_READ_DIR: u64 = 1 << 3;
    const NET_BIND_TCP: u64 = 1 << 0;
    const NET_CONNECT_TCP: u64 = 1 << 1;
    const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
    const SCOPE_SIGNAL: u64 = 1 << 1;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C)]
    struct NetPort {
        allowed_access: u64,
        port: u64,
    }

    #[repr(C, packed)]
    struct PathBeneath {
        allowed_access: u64,
        parent_fd: i32,
    }

    /// Every filesystem right Landlock ABI `abi` knows.
    fn fs_rights(abi: i64) -> u64 {
        match abi {
            1 => (1 << 13) - 1,
            2 => (1 << 14) - 1,
            3 | 4 => (1 << 15) - 1,
            _ => (1 << 16) - 1,
        }
    }

    // seccomp-bpf (linux/filter.h, linux/seccomp.h).
    const LD_W_ABS: u16 = 0x20;
    const JEQ_K: u16 = 0x15;
    const JGE_K: u16 = 0x35;
    const JSET_K: u16 = 0x45;
    const RET_K: u16 = 0x06;
    const RET_ALLOW: u32 = 0x7fff_0000;
    const RET_ERRNO: u32 = 0x0005_0000;
    const RET_KILL_PROCESS: u32 = 0x8000_0000;
    /// Offsets into `struct seccomp_data`: the call number, the architecture, the
    /// first argument (its low 32 bits, little-endian).
    const NR: u32 = 0;
    const ARCH: u32 = 4;
    const ARG0: u32 = 16;
    #[cfg(target_arch = "aarch64")]
    const AUDIT_ARCH: u32 = 0xC000_00B7;
    #[cfg(target_arch = "x86_64")]
    const AUDIT_ARCH: u32 = 0xC000_003E;
    /// The flags of `clone` that make namespaces.
    const CLONE_NAMESPACES: u32 = 0x7E02_0000;

    /// Calls no app needs, which change the system or other processes.
    const DENIED: &[libc::c_long] = &[
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_kexec_load,
        libc::SYS_init_module,
        libc::SYS_finit_module,
        libc::SYS_delete_module,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_userfaultfd,
        libc::SYS_open_by_handle_at,
        libc::SYS_reboot,
        libc::SYS_swapon,
        libc::SYS_swapoff,
        libc::SYS_acct,
        libc::SYS_quotactl,
        // io_uring does its work without system calls seccomp can see: its
        // IORING_OP_SOCKET makes the Unix sockets the filter below refuses.
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
    ];

    fn stmt(code: u16, k: u32) -> libc::sock_filter {
        libc::sock_filter { code, jt: 0, jf: 0, k }
    }

    fn jump(code: u16, k: u32, jt: u8, jf: u8) -> libc::sock_filter {
        libc::sock_filter { code, jt, jf, k }
    }

    /// The seccomp program: see the module docs.
    pub(super) fn filter(network: bool) -> Vec<libc::sock_filter> {
        let mut f = vec![
            stmt(LD_W_ABS, ARCH),
            jump(JEQ_K, AUDIT_ARCH, 1, 0),
            stmt(RET_K, RET_KILL_PROCESS),
            stmt(LD_W_ABS, NR),
        ];
        #[cfg(target_arch = "x86_64")]
        {
            // x32 calls, which would bypass the numbers below.
            f.push(jump(JGE_K, 0x4000_0000, 0, 1));
            f.push(stmt(RET_K, RET_KILL_PROCESS));
        }
        #[cfg(not(target_arch = "x86_64"))]
        let _ = JGE_K;
        for &nr in DENIED {
            f.push(jump(JEQ_K, nr as u32, 0, 1));
            f.push(stmt(RET_K, RET_ERRNO | libc::EPERM as u32));
        }
        // clone3 can't be inspected (its flags are behind a pointer): ENOSYS makes
        // the C library fall back to clone, whose flags can be.
        f.push(jump(JEQ_K, libc::SYS_clone3 as u32, 0, 1));
        f.push(stmt(RET_K, RET_ERRNO | libc::ENOSYS as u32));
        let socket: Vec<libc::sock_filter> = if network {
            vec![
                stmt(LD_W_ABS, ARG0),
                jump(JEQ_K, libc::AF_INET as u32, 2, 0),
                jump(JEQ_K, libc::AF_INET6 as u32, 1, 0),
                stmt(RET_K, RET_ERRNO | libc::EACCES as u32),
                stmt(RET_K, RET_ALLOW),
            ]
        } else {
            vec![stmt(RET_K, RET_ERRNO | libc::EACCES as u32)]
        };
        f.push(jump(JEQ_K, libc::SYS_socket as u32, 0, socket.len() as u8));
        f.extend(socket);
        f.extend([
            jump(JEQ_K, libc::SYS_clone as u32, 0, 3),
            stmt(LD_W_ABS, ARG0),
            jump(JSET_K, CLONE_NAMESPACES, 0, 1),
            stmt(RET_K, RET_ERRNO | libc::EPERM as u32),
            stmt(RET_K, RET_ALLOW),
        ]);
        f
    }

    pub struct Sandbox {
        network: bool,
        runtime_dir: Option<OwnedFd>,
        /// The user to become: only when the parent is root.
        user: Option<libc::uid_t>,
        /// The highest capability this kernel knows.
        last_cap: libc::c_int,
        /// How to build its root, when the parent is root.
        root: Option<Root>,
        limits: Vec<(i32, libc::rlimit)>,
        /// The Landlock ruleset, ready to apply, if the kernel has Landlock.
        ruleset: Option<OwnedFd>,
        filter: Vec<libc::sock_filter>,
    }

    fn resource(limit: super::Limit) -> i32 {
        use super::Limit;
        (match limit {
            Limit::Memory => libc::RLIMIT_AS,
            Limit::FileSize => libc::RLIMIT_FSIZE,
            Limit::OpenFiles => libc::RLIMIT_NOFILE,
            Limit::CoreSize => libc::RLIMIT_CORE,
        }) as i32
    }

    fn cstr(path: &std::path::Path) -> io::Result<CString> {
        CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::other("a path with a NUL"))
    }

    /// Give `dir` and everything in it to `uid` (and the group of the same
    /// number), without following symbolic links.
    fn chown_all(dir: &std::path::Path, uid: u32) -> io::Result<()> {
        std::os::unix::fs::lchown(dir, Some(uid), Some(uid))?;
        if std::fs::symlink_metadata(dir)?.is_dir() {
            for entry in std::fs::read_dir(dir)? {
                chown_all(&entry?.path(), uid)?;
            }
        }
        Ok(())
    }

    /// The highest capability number this kernel knows, from /proc, or a
    /// generous guess (dropping one it doesn't know just fails, and is skipped).
    fn last_cap() -> libc::c_int {
        std::fs::read_to_string("/proc/sys/kernel/cap_last_cap")
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(63)
    }

    #[repr(C)]
    struct CapHeader {
        version: u32,
        pid: libc::c_int,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CapData {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }

    /// `_LINUX_CAPABILITY_VERSION_3`: two `CapData`, for 64 capabilities.
    const CAP_V3: u32 = 0x2008_0522;

    /// Empty the bounding set (while it still may: that needs CAP_SETPCAP).
    ///
    /// # Safety
    /// Only between fork and exec.
    unsafe fn drop_bounding(last_cap: libc::c_int) {
        for cap in 0..=last_cap {
            // SAFETY: prctl with integer arguments. Failing (no CAP_SETPCAP, as an
            // ordinary user, whose bounding set gives it nothing anyway) is fine.
            unsafe { libc::prctl(libc::PR_CAPBSET_DROP, cap as libc::c_ulong, 0, 0, 0) };
        }
    }

    /// Clear every capability set: ambient, effective, permitted, inheritable.
    /// Anyone may give capabilities up, so this fails only on a broken kernel.
    ///
    /// # Safety
    /// Only between fork and exec.
    unsafe fn clear_caps() -> io::Result<()> {
        // SAFETY: prctl and capset with structs of the sizes version 3 takes.
        unsafe {
            libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_CLEAR_ALL as libc::c_ulong, 0, 0, 0);
            let header = CapHeader { version: CAP_V3, pid: 0 };
            let data = [CapData { effective: 0, permitted: 0, inheritable: 0 }; 2];
            if libc::syscall(libc::SYS_capset, &header as *const CapHeader, data.as_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn open_path(path: &std::path::Path) -> io::Result<OwnedFd> {
        let c = cstr(path)?;
        // SAFETY: open(2) on a NUL-terminated path; the descriptor is owned below.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a descriptor open(2) just returned, owned by nothing else.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    impl Sandbox {
        /// Make the runtime directory and build the Landlock ruleset and the
        /// seccomp program, in session, before forking.
        pub fn prepare(spec: &Spec) -> io::Result<Sandbox> {
            // SAFETY: geteuid(2) takes nothing and can't fail.
            let root = unsafe { libc::geteuid() } == 0;
            let user = spec.user.filter(|_| root);
            let dir = match &spec.runtime_dir {
                Some(dir) => {
                    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
                    if let Some(uid) = user {
                        // Its user may pass through the directory above to reach
                        // its own (but not list it, if it couldn't before).
                        if let Some(parent) = dir.parent() {
                            use std::os::unix::fs::PermissionsExt;
                            let mode = std::fs::metadata(parent)?.permissions().mode();
                            if mode & 0o011 != 0o011 {
                                let mode = (mode & 0o7777) | 0o011;
                                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(mode))?;
                            }
                        }
                        // Everything in it is its own, even what it left there as
                        // another user (root, before apps had users of their own).
                        chown_all(dir, uid)?;
                    }
                    Some(open_path(dir)?)
                }
                None => None,
            };
            Ok(Sandbox {
                network: spec.network,
                root: if root { Some(Root::plan(spec)?) } else { None },
                runtime_dir: dir,
                last_cap: last_cap(),
                user,
                limits: spec
                    .limits
                    .iter()
                    .map(|&(l, n)| (resource(l), libc::rlimit { rlim_cur: n as _, rlim_max: n as _ }))
                    .collect(),
                ruleset: ruleset(spec)?,
                filter: filter(spec.network),
            })
        }

        /// Whether file limits are on (the kernel has Landlock).
        pub fn limits_files(&self) -> bool {
            self.ruleset.is_some()
        }

        /// Whether it will run as another user (the spec named one and the
        /// parent is root).
        pub fn changes_user(&self) -> bool {
            self.user.is_some()
        }

        /// Enter the sandbox: the network namespace, its own root and runtime
        /// directory, resource limits, another user, no capabilities, Landlock,
        /// then seccomp.
        ///
        /// # Safety
        /// Only between fork and exec (a `pre_exec` hook): it makes system calls
        /// and nothing else.
        pub unsafe fn enter(&self) -> io::Result<()> {
            let fail = || Err(io::Error::last_os_error());
            // SAFETY (the block): plain system calls on descriptors and structs
            // this sandbox owns.
            unsafe {
                // The namespace first: as root it needs no user namespace.
                if !self.network {
                    isolate_network();
                }
                match &self.root {
                    // Its own root, then its directory in it: never the working
                    // directory it had, which is outside that root.
                    Some(r) => r.enter()?,
                    None => {
                        if let Some(dir) = &self.runtime_dir
                            && libc::fchdir(dir.as_raw_fd()) != 0
                        {
                            return fail();
                        }
                    }
                }
                // Limits after the root is built, which opens files: a limit on
                // open files may be below what it already holds.
                for (resource, limit) in &self.limits {
                    if libc::setrlimit(*resource as _, limit) != 0 {
                        return fail();
                    }
                }
                // While it may still: emptying the bounding set needs CAP_SETPCAP.
                drop_bounding(self.last_cap);
                if let Some(uid) = self.user {
                    // Groups first: once it isn't root it can't change them.
                    if libc::setgroups(0, std::ptr::null()) != 0
                        || libc::setgid(uid) != 0
                        || libc::setuid(uid) != 0
                    {
                        return fail();
                    }
                }
                // Leaving root clears them already; this covers staying root (no
                // user given) and owning a user namespace.
                clear_caps()?;
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                    return fail();
                }
                if let Some(rs) = &self.ruleset
                    && libc::syscall(libc::SYS_landlock_restrict_self, rs.as_raw_fd(), 0) != 0
                {
                    return fail();
                }
                let prog = libc::sock_fprog {
                    len: self.filter.len() as u16,
                    filter: self.filter.as_ptr() as *mut _,
                };
                if libc::prctl(
                    libc::PR_SET_SECCOMP,
                    libc::SECCOMP_MODE_FILTER,
                    &prog as *const _ as usize,
                    0,
                    0,
                ) != 0
                {
                    return fail();
                }
            }
            Ok(())
        }
    }

    /// Where a sandbox's root is built, in its own mount namespace (so it's
    /// never seen outside it): an empty directory of session's.
    const ROOT_DIR: &str = "/run/idealos-sandbox";

    fn c(path: impl AsRef<std::path::Path>) -> io::Result<CString> {
        cstr(path.as_ref())
    }

    /// One step of building a sandbox's root.
    enum Step {
        /// Make a directory (if it isn't there).
        Mkdir(CString),
        /// Make an empty file to bind a file over.
        Touch(CString),
        /// Make a symbolic link `.1` pointing at `.0`.
        Symlink(CString, CString),
        /// Bind `from` over `to`, then remount it with `flags`.
        Bind { from: CString, to: CString, flags: libc::c_ulong },
    }

    /// How to build a sandbox's root: see the module docs.
    struct Root {
        steps: Vec<Step>,
        /// Where to work once inside: the runtime directory, or `/`.
        cwd: CString,
    }

    impl Root {
        fn plan(spec: &Spec) -> io::Result<Root> {
            use std::path::{Path, PathBuf};
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(ROOT_DIR)?;
            let inside = |p: &Path| PathBuf::from(ROOT_DIR).join(p.strip_prefix("/").unwrap_or(p));
            let mut steps = Vec::new();
            let mut made: Vec<PathBuf> = Vec::new();
            // Every directory above `p` inside the root, outermost first.
            let mut parents = |p: &Path, steps: &mut Vec<Step>| -> io::Result<()> {
                let mut dirs: Vec<&Path> = p.ancestors().skip(1).filter(|a| *a != Path::new("/")).collect();
                dirs.reverse();
                for d in dirs {
                    if !made.iter().any(|m| m == d) {
                        steps.push(Step::Mkdir(c(inside(d))?));
                        made.push(d.to_owned());
                    }
                }
                Ok(())
            };
            const RO: libc::c_ulong = libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV;
            // Paths to bind, with how; one inside another already bound is left out.
            let mut binds: Vec<(PathBuf, libc::c_ulong)> =
                spec.read_exec.iter().map(|p| (p.clone(), RO)).collect();
            binds.sort();
            let mut bound: Vec<PathBuf> = Vec::new();
            for (path, flags) in binds {
                if !path.is_absolute() || bound.iter().any(|b| path.starts_with(b)) {
                    continue;
                }
                let Ok(meta) = std::fs::symlink_metadata(&path) else { continue }; // absent here
                parents(&path, &mut steps)?;
                if meta.file_type().is_symlink() {
                    // As it is (`/bin` -> `usr/bin`): what it leads to is bound too,
                    // or it leads nowhere.
                    steps.push(Step::Symlink(c(std::fs::read_link(&path)?)?, c(inside(&path))?));
                    continue;
                }
                steps.push(if meta.is_dir() {
                    Step::Mkdir(c(inside(&path))?)
                } else {
                    Step::Touch(c(inside(&path))?)
                });
                steps.push(Step::Bind { from: c(&path)?, to: c(inside(&path))?, flags });
                bound.push(path);
            }
            // Devices it may use: these keep their device nodes, unlike the rest.
            // Only real ones: a /dev/null that's become a regular file would be one
            // writable file every sandbox shares.
            for dev in ["/dev/null", "/dev/urandom"] {
                use std::os::unix::fs::FileTypeExt;
                if !std::fs::metadata(dev).is_ok_and(|m| m.file_type().is_char_device()) {
                    continue;
                }
                parents(Path::new(dev), &mut steps)?;
                steps.push(Step::Touch(c(inside(Path::new(dev)))?));
                steps.push(Step::Bind {
                    from: c(dev)?,
                    to: c(inside(Path::new(dev)))?,
                    flags: libc::MS_NOSUID | libc::MS_NOEXEC,
                });
            }
            let cwd = match &spec.runtime_dir {
                Some(dir) => {
                    let dir = std::fs::canonicalize(dir)?;
                    parents(&dir, &mut steps)?;
                    steps.push(Step::Mkdir(c(inside(&dir))?));
                    steps.push(Step::Bind {
                        from: c(&dir)?,
                        to: c(inside(&dir))?,
                        flags: libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC,
                    });
                    c(&dir)?
                }
                None => c("/")?,
            };
            steps.push(Step::Mkdir(c(inside(Path::new("/.old")))?));
            Ok(Root { steps, cwd })
        }

        /// Make a mount namespace, build the root in it, and move into it.
        ///
        /// # Safety
        /// Only between fork and exec, as root.
        unsafe fn enter(&self) -> io::Result<()> {
            let fail = || Err(io::Error::last_os_error());
            let none = std::ptr::null::<libc::c_char>();
            // SAFETY (the block): system calls on NUL-terminated strings this
            // plan owns.
            unsafe {
                let root = CString::new(ROOT_DIR).expect("no NUL");
                // The modes below are what they say, whatever umask it was
                // started with (a root shell's 077 would leave /opt unreadable to
                // the user it becomes, failing its exec with EACCES).
                let umask = libc::umask(0);
                if libc::unshare(libc::CLONE_NEWNS) != 0
                    // Nothing done here may reach the system's mounts.
                    || libc::mount(none, c"/".as_ptr(), none, libc::MS_REC | libc::MS_PRIVATE, std::ptr::null()) != 0
                    || libc::mount(
                        c"tmpfs".as_ptr(),
                        root.as_ptr(),
                        c"tmpfs".as_ptr(),
                        libc::MS_NOSUID | libc::MS_NODEV,
                        c"mode=0755,size=64k".as_ptr().cast(),
                    ) != 0
                {
                    return fail();
                }
                for step in &self.steps {
                    let ok = match step {
                        Step::Mkdir(p) => {
                            libc::mkdir(p.as_ptr(), 0o755) == 0
                                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EEXIST)
                        }
                        Step::Touch(p) => {
                            let fd = libc::open(
                                p.as_ptr(),
                                libc::O_CREAT | libc::O_WRONLY | libc::O_CLOEXEC,
                                0o644,
                            );
                            fd >= 0 && libc::close(fd) == 0
                        }
                        Step::Symlink(target, p) => libc::symlink(target.as_ptr(), p.as_ptr()) == 0,
                        Step::Bind { from, to, flags } => {
                            libc::mount(
                                from.as_ptr(),
                                to.as_ptr(),
                                none,
                                libc::MS_BIND | libc::MS_REC,
                                std::ptr::null(),
                            ) == 0
                                && libc::mount(
                                    none,
                                    to.as_ptr(),
                                    none,
                                    libc::MS_REMOUNT | libc::MS_BIND | flags,
                                    std::ptr::null(),
                                ) == 0
                        }
                    };
                    if !ok {
                        return fail();
                    }
                }
                let old = CString::new(format!("{ROOT_DIR}/.old")).expect("no NUL");
                if libc::syscall(libc::SYS_pivot_root, root.as_ptr(), old.as_ptr()) != 0
                    || libc::chdir(c"/".as_ptr()) != 0
                    || libc::umount2(c"/.old".as_ptr(), libc::MNT_DETACH) != 0
                    || libc::rmdir(c"/.old".as_ptr()) != 0
                    // The root itself can't be written: only the runtime directory.
                    || libc::mount(
                        none,
                        c"/".as_ptr(),
                        none,
                        libc::MS_REMOUNT | libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV,
                        std::ptr::null(),
                    ) != 0
                    || libc::chdir(self.cwd.as_ptr()) != 0
                {
                    return fail();
                }
                // What it makes itself is as private as its parent meant.
                libc::umask(umask);
            }
            Ok(())
        }
    }

    /// Move into a new network namespace with only loopback, up: as root (on the
    /// device), or in a user namespace (a developer's session). Neither working
    /// leaves seccomp keeping the app off the network. Returns whether it moved.
    ///
    /// # Safety
    /// Only in a single-threaded process (between fork and exec).
    pub(super) unsafe fn isolate_network() -> bool {
        // SAFETY: unshare(2) with namespace flags.
        let moved = unsafe {
            libc::unshare(libc::CLONE_NEWNET) == 0
                || libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) == 0
        };
        if moved {
            // SAFETY: as above.
            unsafe { loopback_up() };
        }
        moved
    }

    /// Bring up `lo` in a new network namespace (it starts down).
    unsafe fn loopback_up() {
        #[repr(C)]
        struct IfReq {
            name: [u8; 16],
            flags: libc::c_short,
            _pad: [u8; 22],
        }
        // SAFETY: a socket and two ioctls on a struct the size the kernel expects.
        unsafe {
            let s = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
            if s < 0 {
                return;
            }
            let mut req = IfReq { name: [0; 16], flags: 0, _pad: [0; 22] };
            req.name[..2].copy_from_slice(b"lo");
            if libc::ioctl(s, libc::SIOCGIFFLAGS as _, &mut req) == 0 {
                req.flags |= libc::IFF_UP as libc::c_short;
                libc::ioctl(s, libc::SIOCSIFFLAGS as _, &mut req);
            }
            libc::close(s);
        }
    }

    /// The Landlock ruleset for `spec`, or `None` if the kernel has no Landlock.
    fn ruleset(spec: &Spec) -> io::Result<Option<OwnedFd>> {
        // SAFETY: asking for the ABI version takes no struct.
        let abi = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<u8>(),
                0usize,
                CREATE_RULESET_VERSION,
            )
        };
        if abi < 1 {
            return Ok(None);
        }
        let fs = fs_rights(abi);
        let attr = RulesetAttr {
            handled_access_fs: fs,
            handled_access_net: if abi >= 4 && (!spec.network || !spec.connect_ports.is_empty()) {
                NET_BIND_TCP | NET_CONNECT_TCP
            } else {
                0
            },
            scoped: if abi >= 6 { SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL } else { 0 },
        };
        let size = match abi {
            1..=3 => 8,
            4 | 5 => 16,
            _ => 24,
        };
        // SAFETY: a ruleset attr struct of at least `size` bytes.
        let fd = unsafe {
            libc::syscall(libc::SYS_landlock_create_ruleset, &attr as *const RulesetAttr, size, 0u32)
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a descriptor the kernel just returned, owned by nothing else.
        let rs = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        let add = |path: &std::path::Path, dir_rights: u64, file_rights: u64| -> io::Result<()> {
            let Ok(meta) = std::fs::metadata(path) else { return Ok(()) }; // absent here
            let target = open_path(path)?;
            let rule = PathBeneath {
                allowed_access: (if meta.is_dir() { dir_rights } else { file_rights }) & fs,
                parent_fd: target.as_raw_fd(),
            };
            // SAFETY: a path-beneath rule struct and descriptors we own.
            let r = unsafe {
                libc::syscall(
                    libc::SYS_landlock_add_rule,
                    rs.as_raw_fd(),
                    RULE_PATH_BENEATH,
                    &rule as *const PathBeneath,
                    0u32,
                )
            };
            if r != 0 {
                Err(io::Error::other(format!("{}: {}", path.display(), io::Error::last_os_error())))
            } else {
                Ok(())
            }
        };
        for path in &spec.read_exec {
            add(path, FS_EXECUTE | FS_READ_FILE | FS_READ_DIR, FS_EXECUTE | FS_READ_FILE)?;
        }
        if abi >= 4 && spec.network {
            for &port in &spec.connect_ports {
                let rule = NetPort { allowed_access: NET_CONNECT_TCP, port: u64::from(port) };
                // SAFETY: a net-port rule struct and a descriptor we own.
                let r = unsafe {
                    libc::syscall(
                        libc::SYS_landlock_add_rule,
                        rs.as_raw_fd(),
                        RULE_NET_PORT,
                        &rule as *const NetPort,
                        0u32,
                    )
                };
                if r != 0 {
                    return Err(io::Error::other(format!("port {port}: {}", io::Error::last_os_error())));
                }
            }
        }
        add(std::path::Path::new("/dev/null"), 0, FS_READ_FILE | FS_WRITE_FILE)?;
        add(std::path::Path::new("/dev/urandom"), 0, FS_READ_FILE)?;
        if let Some(dir) = &spec.runtime_dir {
            add(dir, fs, fs)?;
        }
        Ok(Some(rs))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The interfaces a process can see.
        fn interfaces() -> Vec<String> {
            // SAFETY: if_nameindex's list is read and then freed.
            unsafe {
                let list = libc::if_nameindex();
                assert!(!list.is_null());
                let mut names = Vec::new();
                let mut p = list;
                while (*p).if_index != 0 {
                    names.push(std::ffi::CStr::from_ptr((*p).if_name).to_string_lossy().into_owned());
                    p = p.add(1);
                }
                libc::if_freenameindex(list);
                names
            }
        }

        /// Needs root, or user namespaces: `sudo` it where those are off.
        #[test]
        fn without_the_network_grant_only_loopback_is_left() {
            // SAFETY: fork, then only system calls and _exit in the child.
            let pid = unsafe { libc::fork() };
            if pid == 0 {
                // SAFETY: the child is single-threaded.
                let code = if !unsafe { isolate_network() } {
                    3
                } else if interfaces() == ["lo"] {
                    0
                } else {
                    1
                };
                // SAFETY: ends the child without running the parent's destructors.
                unsafe { libc::_exit(code) };
            }
            let mut status = 0;
            // SAFETY: waiting for the child we forked.
            unsafe { libc::waitpid(pid, &mut status, 0) };
            match libc::WEXITSTATUS(status) {
                0 => {}
                3 => eprintln!("skipped: no network namespace without root or user namespaces"),
                other => panic!("the child saw more than loopback ({other}); outside: {:?}", interfaces()),
            }
        }

        #[test]
        fn the_filter_has_every_jump_inside_it() {
            for network in [false, true] {
                let f = filter(network);
                for (i, s) in f.iter().enumerate() {
                    if s.code & 0x07 == 0x05 {
                        assert!(i + 1 + s.jt as usize <= f.len() && i + 1 + s.jf as usize <= f.len(), "{i}");
                    }
                }
                assert_eq!(f.last().unwrap().k, RET_ALLOW);
            }
        }
    }
}

/// Probes run inside a sandbox by the tests below: the test binary runs itself
/// again with `SANDBOX_PROBE` set, sandboxed, and that run reports what worked.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    /// What a sandboxed process could do, one letter each: `f` read a file
    /// outside, `w` write in its runtime directory, `i` make an IPv4 socket, `u`
    /// a Unix socket, `p` ptrace, `n` make a namespace, `l` have at most 64
    /// descriptors (a limit was set), `U` make a Unix socket through io_uring,
    /// `C` connect it to a socket outside the sandbox (as an app could the bus's),
    /// `r` be root, `c` hold any capability, `b` have any left in its bounding set
    /// (only root can empty it; with no_new_privs it gives nothing), `v` see that
    /// socket's file or `/etc/passwd` at all (Landlock allows looking, just not
    /// opening; only the sandbox's own root hides them).
    fn probe() -> String {
        let mut could = String::new();
        if std::fs::read("/etc/hostname").is_ok() || std::fs::read("/etc/passwd").is_ok() {
            could.push('f');
        }
        if std::fs::write("written", b"x").is_ok() {
            could.push('w');
        }
        // SAFETY: plain system calls; any descriptor made is closed.
        unsafe {
            let s = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
            if s >= 0 {
                could.push('i');
                libc::close(s);
            }
            let s = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
            if s >= 0 {
                could.push('u');
                libc::close(s);
            }
            if libc::ptrace(libc::PTRACE_TRACEME, 0, 0, 0) == 0 {
                could.push('p');
            }
            if libc::unshare(libc::CLONE_NEWUSER) == 0 {
                could.push('n');
            }
            let mut files = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut files) == 0 && files.rlim_cur <= 64 {
                could.push('l');
            }
        }
        // SAFETY: geteuid, capget into a struct of the size version 3 takes, and
        // prctl reads.
        unsafe {
            if libc::geteuid() == 0 {
                could.push('r');
            }
            let header = [0x2008_0522_u32, 0];
            let mut data = [0u32; 6];
            libc::syscall(libc::SYS_capget, header.as_ptr(), data.as_mut_ptr());
            let bounding = (0..64).any(|c| libc::prctl(libc::PR_CAPBSET_READ, c, 0, 0, 0) == 1);
            if data.iter().any(|&d| d != 0) {
                could.push('c');
            }
            if bounding {
                could.push('b');
            }
        }
        let seen = |p: &std::ffi::OsStr| std::fs::symlink_metadata(p).is_ok();
        if std::env::var_os("SANDBOX_PROBE_SOCKET").is_some_and(|p| seen(&p)) || seen("/etc/passwd".as_ref())
        {
            could.push('v');
        }
        if let Some(fd) = uring_unix_socket() {
            could.push('U');
            if let Some(path) = std::env::var_os("SANDBOX_PROBE_SOCKET")
                && connect_unix(fd, std::path::Path::new(&path))
            {
                could.push('C');
            }
        }
        could
    }

    /// Whether io_uring can make a Unix socket (`IORING_OP_SOCKET`), which
    /// never passes through seccomp's check on `socket(2)`.
    fn uring_unix_socket() -> Option<i32> {
        const IORING_OP_SOCKET: u8 = 45;
        const OFF_SQ_RING: i64 = 0;
        const OFF_CQ_RING: i64 = 0x800_0000;
        const OFF_SQES: i64 = 0x1000_0000;
        let u32_at = |b: &[u8], o: usize| u32::from_ne_bytes(b[o..o + 4].try_into().unwrap());
        // SAFETY: io_uring's setup, three mmaps of the sizes it gives, and reads
        // and writes inside them; everything is unmapped or closed with the process.
        unsafe {
            let mut params = [0u8; 120];
            let fd = libc::syscall(libc::SYS_io_uring_setup, 1u32, params.as_mut_ptr()) as i32;
            if fd < 0 {
                return None;
            }
            let (sq_entries, cq_entries) = (u32_at(&params, 0) as usize, u32_at(&params, 4) as usize);
            let sq = |i: usize| u32_at(&params, 40 + 4 * i) as usize; // io_sqring_offsets
            let cq = |i: usize| u32_at(&params, 80 + 4 * i) as usize; // io_cqring_offsets
            let map = |len: usize, off: i64| {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED | libc::MAP_POPULATE,
                    fd,
                    off,
                ) as *mut u8
            };
            let sq_ring = map(sq(6) + sq_entries * 4, OFF_SQ_RING);
            let cq_ring = map(cq(5) + cq_entries * 16, OFF_CQ_RING);
            let sqes = map(sq_entries * 64, OFF_SQES);
            if [sq_ring, cq_ring, sqes].iter().any(|p| *p as isize == -1) {
                return None;
            }
            let sqe = std::slice::from_raw_parts_mut(sqes, 64);
            sqe.fill(0);
            sqe[0] = IORING_OP_SOCKET;
            sqe[4..8].copy_from_slice(&libc::AF_UNIX.to_ne_bytes()); // fd: the domain
            sqe[8..16].copy_from_slice(&(libc::SOCK_STREAM as u64).to_ne_bytes()); // off: the type
            let tail = sq_ring.add(sq(1)) as *mut u32;
            let mask = *(sq_ring.add(sq(2)) as *const u32);
            let t = std::ptr::read_volatile(tail);
            *(sq_ring.add(sq(6)) as *mut u32).add((t & mask) as usize) = 0;
            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
            std::ptr::write_volatile(tail, t + 1);
            if libc::syscall(libc::SYS_io_uring_enter, fd, 1u32, 1u32, 1u32, 0usize, 0usize) < 0 {
                return None;
            }
            let head = std::ptr::read_volatile(cq_ring.add(cq(0)) as *const u32);
            let cmask = *(cq_ring.add(cq(2)) as *const u32);
            let cqe = cq_ring.add(cq(5) + 16 * (head & cmask) as usize);
            let res = std::ptr::read_volatile(cqe.add(8) as *const i32);
            (res >= 0).then_some(res)
        }
    }

    /// Connect socket `fd` to the Unix socket at `path`.
    fn connect_unix(fd: i32, path: &std::path::Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: a sockaddr_un filled in within its bounds, and connect(2).
        unsafe {
            let mut addr: libc::sockaddr_un = std::mem::zeroed();
            addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
            let bytes = path.as_os_str().as_bytes();
            if bytes.len() >= addr.sun_path.len() {
                return false;
            }
            for (d, s) in addr.sun_path.iter_mut().zip(bytes) {
                *d = *s as libc::c_char;
            }
            let len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
            libc::connect(fd, &addr as *const _ as *const libc::sockaddr, len) == 0
        }
    }

    #[test]
    fn sandbox_probe() {
        if std::env::var_os("SANDBOX_PROBE").is_some() {
            print!("PROBE[{}]", probe());
        }
    }

    /// Run the probe in an app's sandbox, or with `helper` a helper's (working in
    /// the same directory, which it may not write); returns what it could do.
    fn run_probe(network: bool, helper: bool) -> String {
        run_probe_as(network, helper, None)
    }

    /// [`run_probe`], an app running as `user`.
    fn run_probe_as(network: bool, helper: bool, user: Option<u32>) -> String {
        let me = std::env::current_exe().unwrap();
        let dir = std::env::temp_dir()
            .join(format!("sandbox-test-{}-{network}-{helper}-{user:?}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let spec = if helper {
            std::fs::create_dir_all(&dir).unwrap();
            Spec::for_helper(&me, 61_000, vec![(Limit::OpenFiles, 64), (Limit::CoreSize, 0)])
        } else {
            let spec = Spec::for_app(&me, dir.clone(), network);
            match user {
                Some(u) => spec.as_user(u),
                None => spec,
            }
        };
        let sandbox = Sandbox::prepare(&spec).unwrap();
        assert!(sandbox.limits_files(), "this kernel has no Landlock");
        // A socket outside the sandbox, open to everyone, standing in for the bus's.
        let socket = std::env::temp_dir()
            .join(format!("sandbox-test-{}-{network}-{helper}-{user:?}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o777)).unwrap();
        let mut cmd = Command::new(&me);
        cmd.args(["--exact", "tests::sandbox_probe", "--nocapture", "--test-threads", "1"])
            .env("SANDBOX_PROBE", "1")
            .env("SANDBOX_PROBE_SOCKET", &socket)
            .current_dir(&dir);
        // SAFETY: umask and enter only make system calls. A root shell's umask,
        // so its root is built right whatever umask it starts with.
        unsafe {
            cmd.pre_exec(move || {
                libc::umask(0o077);
                sandbox.enter()
            })
        };
        let out = cmd.output().unwrap();
        drop(listener);
        let _ = std::fs::remove_file(&socket);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let _ = std::fs::remove_dir_all(&dir);
        let start = text
            .find("PROBE[")
            .unwrap_or_else(|| panic!("no probe output: {text} {}", String::from_utf8_lossy(&out.stderr)));
        text[start + 6..].split(']').next().unwrap().to_owned()
    }

    /// What a probe could do, but for `b`: without root, whether the bounding set
    /// gets emptied depends on whether the app ended up owning a user namespace
    /// (made only where unprivileged ones are allowed, and only without the
    /// network grant), so it's left out there.
    fn probe_unless_root(network: bool, helper: bool) -> String {
        let could = run_probe(network, helper);
        if root() { could } else { could.replace('b', "") }
    }

    /// Whether this test runs as root, which the user and capability tests need.
    fn root() -> bool {
        // SAFETY: geteuid(2) takes nothing and can't fail.
        let root = unsafe { libc::geteuid() } == 0;
        if !root {
            eprintln!("skipped: needs root");
        }
        root
    }

    #[test]
    fn apps_cannot_open_files_or_sockets_they_were_not_given() {
        // Without root there's no root of its own, so files outside can be seen.
        let r = if root() { "r" } else { "v" };
        assert_eq!(probe_unless_root(false, false), format!("w{r}"), "only writing its own directory");
    }

    #[test]
    fn the_network_grant_allows_internet_sockets_only() {
        let r = if root() { "r" } else { "v" };
        assert_eq!(probe_unless_root(true, false), format!("wi{r}"));
    }

    #[test]
    fn apps_run_as_their_own_user_and_keep_their_directory() {
        if root() {
            assert_eq!(
                run_probe_as(false, false, Some(app_user("org.x.probe"))),
                "w",
                "not root, no capabilities"
            );
            assert_eq!(run_probe_as(true, false, Some(app_user("org.x.probe"))), "wi");
        }
    }

    #[test]
    fn app_users_are_steady_and_out_of_the_way() {
        assert_eq!(app_user("org.idealos.mail"), app_user("org.idealos.mail"));
        assert_ne!(app_user("org.idealos.mail"), app_user("org.idealos.notes"));
        for id in ["a", "org.idealos.mail", "com.example.a-very-long-app-name"] {
            let u = app_user(id);
            assert!((APP_USERS..2 * APP_USERS).contains(&u), "{id}: {u}");
        }
    }

    #[test]
    fn helpers_cannot_write_anywhere_and_keep_their_limits() {
        let r = if root() { "" } else { "v" };
        assert_eq!(probe_unless_root(false, true), format!("l{r}"));
    }
}
