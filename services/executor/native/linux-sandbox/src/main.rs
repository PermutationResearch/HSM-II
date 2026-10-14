#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("hsm-executor-linux-sandbox is Linux-only");
    std::process::exit(78);
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashSet;
    use std::ffi::{c_char, c_int, c_long, c_ulong, c_void, CString};
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::{FromRawFd, IntoRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};

    const SYS_LANDLOCK_CREATE_RULESET: c_long = 444;
    const SYS_LANDLOCK_ADD_RULE: c_long = 445;
    const SYS_LANDLOCK_RESTRICT_SELF: c_long = 446;
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
    const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

    const LL_EXECUTE: u64 = 1 << 0;
    const LL_READ_FILE: u64 = 1 << 2;
    const LL_WRITE_FILE: u64 = 1 << 1;
    const LL_READ_DIR: u64 = 1 << 3;
    const LL_REFER: u64 = 1 << 13;
    const LL_TRUNCATE: u64 = 1 << 14;
    const LL_IOCTL_DEV: u64 = 1 << 15;
    const LL_ABI1_FS: u64 = (1 << 13) - 1;

    const O_CLOEXEC: c_int = 0x80000;
    const O_NOFOLLOW: c_int = 0x20000;
    const O_PATH: c_int = 0x200000;
    const PR_GET_SECCOMP: c_int = 21;
    const PR_SET_PDEATHSIG: c_int = 1;
    const PR_CAPBSET_DROP: c_int = 24;
    const PR_CAP_AMBIENT: c_int = 47;
    const PR_CAP_AMBIENT_CLEAR_ALL: c_ulong = 4;
    const PR_SET_NO_NEW_PRIVS: c_int = 38;
    const SECCOMP_MODE_FILTER: c_int = 2;
    const SECCOMP_SET_MODE_FILTER: u32 = 1;
    const SECCOMP_FILTER_FLAG_NEW_LISTENER: u32 = 1 << 3;
    const SECCOMP_USER_NOTIF_FLAG_CONTINUE: u32 = 1;
    const RLIMIT_NOFILE: c_int = 7;
    const PINNED_EXEC_FD: c_int = 1023;
    const AT_EMPTY_PATH: u32 = 0x1000;
    const SIGCHLD: c_int = 17;
    const SIGKILL: c_int = 9;
    const AF_UNIX: c_int = 1;
    const SOCK_DGRAM: c_int = 2;
    const SOCK_CLOEXEC: c_int = O_CLOEXEC;
    const SOL_SOCKET: c_int = 1;
    const SCM_RIGHTS: c_int = 1;
    const MSG_CMSG_CLOEXEC: c_int = 0x4000_0000;
    const MSG_CTRUNC: c_int = 0x8;
    const WNOHANG: c_int = 1;
    const POLLIN: i16 = 1;
    const EINTR: c_int = 4;
    const ENOENT: c_int = 2;
    const EPERM: c_int = 1;
    const EACCES: c_int = 13;

    const BPF_LD: u16 = 0x00;
    const BPF_W: u16 = 0x00;
    const BPF_ABS: u16 = 0x20;
    const BPF_JMP: u16 = 0x05;
    const BPF_JEQ: u16 = 0x10;
    const BPF_JSET: u16 = 0x40;
    const BPF_K: u16 = 0x00;
    const BPF_RET: u16 = 0x06;
    const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
    const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
    const SECCOMP_RET_USER_NOTIF: u32 = 0x7fc0_0000;
    const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;

    const CLONE_FILES: c_ulong = 0x0000_0400;
    const CLONE_THREAD: u32 = 0x0001_0000;
    const CLONE_NEWCGROUP: u32 = 0x0200_0000;
    const CLONE_NEWIPC: u32 = 0x0800_0000;
    const CLONE_NEWNET: u32 = 0x4000_0000;
    const CLONE_NEWNS: u32 = 0x0002_0000;
    const CLONE_NEWPID: u32 = 0x2000_0000;
    const CLONE_NEWTIME: u32 = 0x0000_0080;
    const CLONE_NEWUSER: u32 = 0x1000_0000;
    const CLONE_NEWUTS: u32 = 0x0400_0000;
    const CLONE_NEW_MASK: u32 = CLONE_NEWCGROUP
        | CLONE_NEWIPC
        | CLONE_NEWNET
        | CLONE_NEWNS
        | CLONE_NEWPID
        | CLONE_NEWTIME
        | CLONE_NEWUSER
        | CLONE_NEWUTS;

    #[cfg(target_arch = "x86_64")]
    const AUDIT_ARCH: u32 = 0xc000_003e;
    #[cfg(target_arch = "aarch64")]
    const AUDIT_ARCH: u32 = 0xc000_00b7;
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    compile_error!("Linux sandbox helper supports only x86_64 and aarch64");

    #[cfg(target_arch = "x86_64")]
    const SYS_CLONE: u32 = 56;
    #[cfg(target_arch = "aarch64")]
    const SYS_CLONE: u32 = 220;
    const SYS_CLONE3: u32 = 435;
    #[cfg(target_arch = "x86_64")]
    const SYS_EXECVE: u32 = 59;
    #[cfg(target_arch = "aarch64")]
    const SYS_EXECVE: u32 = 221;
    #[cfg(target_arch = "x86_64")]
    const SYS_EXECVEAT: c_long = 322;
    #[cfg(target_arch = "aarch64")]
    const SYS_EXECVEAT: c_long = 281;
    #[cfg(target_arch = "x86_64")]
    const SYS_FORK: c_long = 57;
    #[cfg(target_arch = "x86_64")]
    const SYS_VFORK: c_long = 58;
    #[cfg(target_arch = "x86_64")]
    const SYS_KILL: u32 = 62;
    #[cfg(target_arch = "aarch64")]
    const SYS_KILL: u32 = 129;
    #[cfg(target_arch = "x86_64")]
    const SYS_TGKILL: u32 = 234;
    #[cfg(target_arch = "aarch64")]
    const SYS_TGKILL: u32 = 131;
    #[cfg(target_arch = "x86_64")]
    const SYS_RT_TGSIGQUEUEINFO: u32 = 297;
    #[cfg(target_arch = "aarch64")]
    const SYS_RT_TGSIGQUEUEINFO: u32 = 240;
    #[cfg(target_arch = "x86_64")]
    const SYS_SECCOMP: c_long = 317;
    #[cfg(target_arch = "aarch64")]
    const SYS_SECCOMP: c_long = 277;
    #[cfg(target_arch = "x86_64")]
    const SYS_PRLIMIT64: u32 = 302;
    #[cfg(target_arch = "aarch64")]
    const SYS_PRLIMIT64: u32 = 261;
    #[cfg(target_arch = "x86_64")]
    const SYS_PROCESS_VM_READV: c_long = 310;
    #[cfg(target_arch = "aarch64")]
    const SYS_PROCESS_VM_READV: c_long = 270;
    #[cfg(target_arch = "x86_64")]
    const SYS_UNSHARE: c_long = 272;
    #[cfg(target_arch = "aarch64")]
    const SYS_UNSHARE: c_long = 97;

    // Linux's seccomp user-notification ioctl ABI uses the asm-generic ioctl
    // encoding on both supported 64-bit architectures. Keep these tied to the
    // exact repr(C) structures below; changing either size must fail review.
    const SECCOMP_IOCTL_NOTIF_RECV: c_ulong = 0xc050_2100;
    const SECCOMP_IOCTL_NOTIF_SEND: c_ulong = 0xc018_2101;

    #[repr(C)]
    struct LandlockRulesetAttr {
        handled_access_fs: u64,
    }

    #[repr(C)]
    struct LandlockPathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SockFilter {
        code: u16,
        jt: u8,
        jf: u8,
        k: u32,
    }

    #[repr(C)]
    struct SockFprog {
        len: u16,
        filter: *mut SockFilter,
    }

    #[repr(C)]
    struct RLimit {
        current: u64,
        maximum: u64,
    }

    #[repr(C)]
    struct IoVec {
        base: *mut u8,
        len: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SeccompData {
        nr: c_int,
        arch: u32,
        instruction_pointer: u64,
        args: [u64; 6],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SeccompNotif {
        id: u64,
        pid: u32,
        flags: u32,
        data: SeccompData,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SeccompNotifResp {
        id: u64,
        val: i64,
        error: c_int,
        flags: u32,
    }

    #[repr(C)]
    struct MsgHdr {
        name: *mut c_void,
        name_len: u32,
        iov: *mut IoVec,
        iov_len: usize,
        control: *mut c_void,
        control_len: usize,
        flags: c_int,
    }

    #[repr(C)]
    struct CmsgHdr {
        len: usize,
        level: c_int,
        kind: c_int,
    }

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    const _: [(); 80] = [(); std::mem::size_of::<SeccompNotif>()];
    const _: [(); 24] = [(); std::mem::size_of::<SeccompNotifResp>()];
    const _: [(); 16] = [(); std::mem::size_of::<CmsgHdr>()];

    #[repr(C)]
    struct CapabilityHeader {
        version: u32,
        pid: c_int,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct CapabilityData {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }

    unsafe extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
        fn prctl(option: c_int, ...) -> c_int;
        fn open(path: *const c_char, flags: c_int, ...) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn dup3(old_fd: c_int, new_fd: c_int, flags: c_int) -> c_int;
        fn geteuid() -> u32;
        fn setrlimit(resource: c_int, limit: *const RLimit) -> c_int;
        fn write(fd: c_int, buffer: *const u8, count: usize) -> isize;
        fn capget(header: *mut CapabilityHeader, data: *mut CapabilityData) -> c_int;
        fn capset(header: *mut CapabilityHeader, data: *const CapabilityData) -> c_int;
        fn socketpair(domain: c_int, kind: c_int, protocol: c_int, fds: *mut c_int) -> c_int;
        fn sendmsg(fd: c_int, message: *const MsgHdr, flags: c_int) -> isize;
        fn recvmsg(fd: c_int, message: *mut MsgHdr, flags: c_int) -> isize;
        fn fork() -> c_int;
        fn getpid() -> c_int;
        fn getppid() -> c_int;
        fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
        fn kill(pid: c_int, signal: c_int) -> c_int;
        fn poll(fds: *mut PollFd, count: usize, timeout_ms: c_int) -> c_int;
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        fn _exit(status: c_int) -> !;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Profile {
        Workspace,
        ReadOnly,
        Strict,
        CodeMode,
        Python,
        CodingWorker,
    }

    struct Args {
        workspace: PathBuf,
        workspace_identity: FileIdentity,
        entry: PathBuf,
        entry_identity: FileIdentity,
        profile: Profile,
        command: PathBuf,
        command_args: Vec<String>,
        runtime_files: Vec<PathBuf>,
        runtime_read_roots: Vec<PathBuf>,
        attestation_fd: Option<c_int>,
    }

    #[derive(Clone, Copy)]
    struct FileIdentity {
        device: u64,
        inode: u64,
    }

    fn parse_identity(value: String, flag: &str) -> Result<u64, String> {
        value.parse::<u64>().map_err(|_| format!("invalid {flag}"))
    }

    fn parse_args() -> Result<Args, String> {
        let mut args = std::env::args().skip(1);
        let mut workspace = None;
        let mut workspace_device = None;
        let mut workspace_inode = None;
        let mut entry = None;
        let mut entry_device = None;
        let mut entry_inode = None;
        let mut profile = None;
        let mut runtime_files = Vec::new();
        let mut runtime_read_roots = Vec::new();
        let mut attestation_fd = None;
        loop {
            let flag = args.next().ok_or("missing -- command boundary")?;
            if flag == "--" {
                break;
            }
            let value = args
                .next()
                .ok_or_else(|| format!("missing value for {flag}"))?;
            match flag.as_str() {
                "--workspace-root" => workspace = Some(PathBuf::from(value)),
                "--entry-file" => entry = Some(PathBuf::from(value)),
                "--workspace-device" => {
                    workspace_device = Some(parse_identity(value, "--workspace-device")?)
                }
                "--workspace-inode" => {
                    workspace_inode = Some(parse_identity(value, "--workspace-inode")?)
                }
                "--entry-device" => entry_device = Some(parse_identity(value, "--entry-device")?),
                "--entry-inode" => entry_inode = Some(parse_identity(value, "--entry-inode")?),
                "--runtime-file" => runtime_files.push(PathBuf::from(value)),
                "--runtime-read-root" => runtime_read_roots.push(PathBuf::from(value)),
                "--attestation-fd" => {
                    let fd = value
                        .parse::<c_int>()
                        .map_err(|_| "invalid --attestation-fd")?;
                    if !(3..PINNED_EXEC_FD).contains(&fd) {
                        return Err(
                            "--attestation-fd is outside the trusted descriptor range".into()
                        );
                    }
                    attestation_fd = Some(fd);
                }
                "--profile" => {
                    profile = Some(match value.as_str() {
                        "workspace" => Profile::Workspace,
                        "read-only" => Profile::ReadOnly,
                        "strict" => Profile::Strict,
                        "code-mode" => Profile::CodeMode,
                        "python" => Profile::Python,
                        "coding-worker" => Profile::CodingWorker,
                        _ => return Err(format!("unsupported profile {value}")),
                    })
                }
                _ => return Err(format!("unknown option {flag}")),
            }
        }
        let command = PathBuf::from(args.next().ok_or("missing command")?);
        Ok(Args {
            workspace: std::fs::canonicalize(workspace.ok_or("missing --workspace-root")?)
                .map_err(|e| format!("workspace: {e}"))?,
            workspace_identity: FileIdentity {
                device: workspace_device.ok_or("missing --workspace-device")?,
                inode: workspace_inode.ok_or("missing --workspace-inode")?,
            },
            entry: std::fs::canonicalize(entry.ok_or("missing --entry-file")?)
                .map_err(|e| format!("entry: {e}"))?,
            entry_identity: FileIdentity {
                device: entry_device.ok_or("missing --entry-device")?,
                inode: entry_inode.ok_or("missing --entry-inode")?,
            },
            profile: profile.ok_or("missing --profile")?,
            command: std::fs::canonicalize(command).map_err(|e| format!("command: {e}"))?,
            command_args: args.collect(),
            runtime_files,
            runtime_read_roots,
            attestation_fd,
        })
    }

    fn handled_rights(abi: i32) -> u64 {
        LL_ABI1_FS
            | if abi >= 2 { LL_REFER } else { 0 }
            | if abi >= 3 { LL_TRUNCATE } else { 0 }
            | if abi >= 5 { LL_IOCTL_DEV } else { 0 }
    }

    fn query_landlock_abi() -> Result<i32, String> {
        let result = unsafe {
            syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                std::ptr::null::<LandlockRulesetAttr>(),
                0usize,
                LANDLOCK_CREATE_RULESET_VERSION,
            )
        };
        if result < 1 {
            return Err(format!(
                "Landlock ABI unavailable: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(result as i32)
    }

    fn create_ruleset(handled: u64) -> Result<c_int, String> {
        let attr = LandlockRulesetAttr {
            handled_access_fs: handled,
        };
        let fd = unsafe {
            syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                &attr as *const LandlockRulesetAttr,
                std::mem::size_of::<LandlockRulesetAttr>(),
                0u32,
            )
        };
        if fd < 0 {
            Err(format!(
                "create Landlock ruleset: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(fd as c_int)
        }
    }

    fn verify_metadata_identity(
        metadata: &std::fs::Metadata,
        expected: FileIdentity,
        label: &str,
    ) -> Result<(), String> {
        if metadata.dev() != expected.device || metadata.ino() != expected.inode {
            return Err(format!("{label} identity changed after host admission"));
        }
        Ok(())
    }

    fn verify_path_identity(
        path: &Path,
        expected: FileIdentity,
        label: &str,
    ) -> Result<(), String> {
        let metadata = std::fs::metadata(path)
            .map_err(|error| format!("{label} metadata {}: {error}", path.display()))?;
        verify_metadata_identity(&metadata, expected, label)
    }

    fn add_path_rule(
        ruleset_fd: c_int,
        path: &Path,
        access: u64,
        expected: Option<(FileIdentity, &'static str)>,
    ) -> Result<(), String> {
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| format!("path contains NUL: {}", path.display()))?;
        let path_fd = unsafe { open(c_path.as_ptr(), O_PATH | O_CLOEXEC | O_NOFOLLOW) };
        if path_fd < 0 {
            return Err(format!(
                "open {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        if let Some((identity, label)) = expected {
            let pinned = unsafe { File::from_raw_fd(path_fd) };
            let metadata = pinned
                .metadata()
                .map_err(|error| format!("fstat {label} {}: {error}", path.display()))?;
            verify_metadata_identity(&metadata, identity, label)?;
            let _ = pinned.into_raw_fd();
        }
        let attr = LandlockPathBeneathAttr {
            allowed_access: access,
            parent_fd: path_fd,
        };
        let result = unsafe {
            syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset_fd,
                LANDLOCK_RULE_PATH_BENEATH,
                &attr as *const LandlockPathBeneathAttr,
                0u32,
            )
        };
        unsafe { close(path_fd) };
        if result < 0 {
            Err(format!(
                "add Landlock rule {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(())
        }
    }

    fn elf_interpreter(bytes: &[u8], path: &Path) -> Result<PathBuf, String> {
        if bytes.len() < 64 || &bytes[..4] != b"\x7fELF" || bytes[4] != 2 || bytes[5] != 1 {
            return Err(format!(
                "{} is not a supported ELF64 little-endian executable",
                path.display()
            ));
        }
        let u16_at = |offset: usize| -> Result<u16, String> {
            let data = bytes
                .get(offset..offset + 2)
                .ok_or("truncated ELF header")?;
            Ok(u16::from_le_bytes([data[0], data[1]]))
        };
        let u32_at = |offset: usize| -> Result<u32, String> {
            let data = bytes
                .get(offset..offset + 4)
                .ok_or("truncated ELF program header")?;
            Ok(u32::from_le_bytes(
                data.try_into().map_err(|_| "invalid ELF u32")?,
            ))
        };
        let u64_at = |offset: usize| -> Result<u64, String> {
            let data = bytes
                .get(offset..offset + 8)
                .ok_or("truncated ELF program header")?;
            Ok(u64::from_le_bytes(
                data.try_into().map_err(|_| "invalid ELF u64")?,
            ))
        };
        let phoff = usize::try_from(u64_at(32)?).map_err(|_| "ELF program offset overflow")?;
        let phentsize = usize::from(u16_at(54)?);
        let phnum = usize::from(u16_at(56)?);
        if phentsize < 56 {
            return Err("ELF program header is too small".into());
        }
        for index in 0..phnum {
            let header = phoff
                .checked_add(index.checked_mul(phentsize).ok_or("ELF header overflow")?)
                .ok_or("ELF header overflow")?;
            if u32_at(header)? != 3 {
                continue;
            }
            let offset = usize::try_from(u64_at(header + 8)?)
                .map_err(|_| "ELF interpreter offset overflow")?;
            let size = usize::try_from(u64_at(header + 32)?)
                .map_err(|_| "ELF interpreter size overflow")?;
            let raw = bytes
                .get(offset..offset.checked_add(size).ok_or("ELF interpreter overflow")?)
                .ok_or("truncated ELF interpreter")?;
            let end = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
            let interpreter =
                std::str::from_utf8(&raw[..end]).map_err(|_| "ELF interpreter is not UTF-8")?;
            return std::fs::canonicalize(interpreter)
                .map_err(|e| format!("ELF interpreter {interpreter}: {e}"));
        }
        Err(format!("{} has no PT_INTERP loader", path.display()))
    }

    fn validate_runtime_file(path: &Path) -> Result<PathBuf, String> {
        let canonical = std::fs::canonicalize(path)
            .map_err(|e| format!("runtime file {}: {e}", path.display()))?;
        let metadata = std::fs::metadata(&canonical)
            .map_err(|e| format!("runtime file metadata {}: {e}", canonical.display()))?;
        let kind = metadata.file_type();
        if !kind.is_file() && !kind.is_char_device() {
            return Err(format!(
                "runtime allowlist entry is not a file/device: {}",
                canonical.display()
            ));
        }
        Ok(canonical)
    }

    fn validate_runtime_read_root(path: &Path) -> Result<PathBuf, String> {
        let canonical = std::fs::canonicalize(path)
            .map_err(|e| format!("runtime read root {}: {e}", path.display()))?;
        let metadata = std::fs::metadata(&canonical)
            .map_err(|e| format!("runtime read root metadata {}: {e}", canonical.display()))?;
        if !metadata.is_dir() {
            return Err(format!(
                "runtime read root is not a directory: {}",
                canonical.display()
            ));
        }
        Ok(canonical)
    }

    fn install_landlock(args: &Args, interpreter: &Path) -> Result<(), String> {
        let abi = query_landlock_abi()?;
        let handled = handled_rights(abi);
        let ruleset_fd = create_ruleset(handled)?;
        let read = LL_READ_FILE | LL_READ_DIR;
        let mut installed = HashSet::new();
        let mut allow = |path: &Path,
                         rights: u64,
                         expected: Option<(FileIdentity, &'static str)>|
         -> Result<(), String> {
            let canonical = std::fs::canonicalize(path)
                .map_err(|error| format!("canonicalize {}: {error}", path.display()))?;
            if installed.insert((canonical.clone(), rights)) {
                add_path_rule(ruleset_fd, &canonical, rights, expected)?;
            }
            Ok(())
        };

        allow(&args.command, LL_EXECUTE | LL_READ_FILE, None)?;
        allow(interpreter, LL_EXECUTE | LL_READ_FILE, None)?;
        allow(
            &args.entry,
            LL_READ_FILE,
            Some((args.entry_identity, "entry")),
        )?;
        for runtime_file in &args.runtime_files {
            allow(&validate_runtime_file(runtime_file)?, LL_READ_FILE, None)?;
        }
        for runtime_root in &args.runtime_read_roots {
            allow(&validate_runtime_read_root(runtime_root)?, read, None)?;
        }
        if matches!(
            args.profile,
            Profile::Workspace | Profile::ReadOnly | Profile::Python | Profile::CodingWorker
        ) {
            let workspace_rights = if args.profile == Profile::Workspace {
                handled & !LL_EXECUTE
            } else {
                read
            };
            allow(
                &args.workspace,
                workspace_rights,
                Some((args.workspace_identity, "workspace")),
            )?;
        }

        // Coding workers have no writable scratch tree. Match the macOS
        // tier's one sink without granting other devices or runtime files.
        if args.profile == Profile::CodingWorker {
            allow(Path::new("/dev/null"), LL_READ_FILE | LL_WRITE_FILE, None)?;
        }

        if unsafe { prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            unsafe { close(ruleset_fd) };
            return Err(format!(
                "PR_SET_NO_NEW_PRIVS: {}",
                std::io::Error::last_os_error()
            ));
        }
        let result = unsafe { syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset_fd, 0u32) };
        unsafe { close(ruleset_fd) };
        if result < 0 {
            return Err(format!(
                "restrict with Landlock: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn open_pinned_command(
        path: &Path,
        admitted_identity: Option<FileIdentity>,
    ) -> Result<(c_int, PathBuf), String> {
        let path_metadata = std::fs::metadata(path)
            .map_err(|e| format!("command metadata {}: {e}", path.display()))?;
        if !path_metadata.is_file() || path_metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!(
                "command is not a regular executable: {}",
                path.display()
            ));
        }
        let euid = unsafe { geteuid() };
        if path_metadata.uid() != 0 && path_metadata.uid() != euid {
            return Err(format!(
                "command is not owned by root/executor uid: {}",
                path.display()
            ));
        }
        if path_metadata.permissions().mode() & 0o022 != 0 {
            return Err(format!(
                "command is group/world writable: {}",
                path.display()
            ));
        }
        if path_metadata.permissions().mode() & 0o6000 != 0 {
            return Err(format!(
                "command has set-id permission bits: {}",
                path.display()
            ));
        }
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| format!("command path contains NUL: {}", path.display()))?;
        let opened = unsafe { open(c_path.as_ptr(), O_PATH | O_CLOEXEC | O_NOFOLLOW) };
        if opened < 0 {
            return Err(format!(
                "open command {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        let pinned_file = unsafe { File::from_raw_fd(opened) };
        let opened_metadata = pinned_file
            .metadata()
            .map_err(|e| format!("fstat command {}: {e}", path.display()))?;
        // CodingWorker's admitted entry is the executable itself. Bind the
        // actual execution descriptor, rather than trusting a pathname that
        // may be restored after a swap while building the filesystem rules.
        if let Some(identity) = admitted_identity {
            verify_metadata_identity(&opened_metadata, identity, "coding-worker executable")?;
        }
        let opened = pinned_file.into_raw_fd();
        if opened_metadata.dev() != path_metadata.dev()
            || opened_metadata.ino() != path_metadata.ino()
        {
            unsafe { close(opened) };
            return Err(format!("command changed while opening: {}", path.display()));
        }

        // Parse PT_INTERP from a read descriptor proven to reference the same
        // inode as the O_PATH execution descriptor. A path swap between parse
        // and pinning therefore fails instead of binding loader rights from a
        // different ELF.
        let readable = unsafe { open(c_path.as_ptr(), O_CLOEXEC | O_NOFOLLOW) };
        if readable < 0 {
            unsafe { close(opened) };
            return Err(format!(
                "open command for ELF validation {}: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        let mut readable_file = unsafe { File::from_raw_fd(readable) };
        let readable_metadata = readable_file
            .metadata()
            .map_err(|e| format!("fstat readable command {}: {e}", path.display()))?;
        if readable_metadata.dev() != opened_metadata.dev()
            || readable_metadata.ino() != opened_metadata.ino()
        {
            unsafe { close(opened) };
            return Err(format!(
                "command changed while validating ELF: {}",
                path.display()
            ));
        }
        let mut elf = Vec::new();
        readable_file
            .read_to_end(&mut elf)
            .map_err(|e| format!("read pinned ELF {}: {e}", path.display()))?;
        let interpreter = elf_interpreter(&elf, path)?;
        if opened != PINNED_EXEC_FD {
            if unsafe { dup3(opened, PINNED_EXEC_FD, O_CLOEXEC) } < 0 {
                let error = std::io::Error::last_os_error();
                unsafe { close(opened) };
                return Err(format!("pin command descriptor: {error}"));
            }
            unsafe { close(opened) };
        }
        Ok((PINNED_EXEC_FD, interpreter))
    }

    fn seal_descriptor_number() -> Result<(), String> {
        let limit = RLimit {
            current: PINNED_EXEC_FD as u64,
            maximum: PINNED_EXEC_FD as u64,
        };
        if unsafe { setrlimit(RLIMIT_NOFILE, &limit) } != 0 {
            return Err(format!(
                "seal RLIMIT_NOFILE: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn drop_capabilities() -> Result<(), String> {
        if unsafe { geteuid() } == 0 {
            for capability in 0..64 {
                if unsafe { prctl(PR_CAPBSET_DROP, capability, 0, 0, 0) } == 0 {
                    continue;
                }
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(22) {
                    break;
                }
                return Err(format!(
                    "drop capability {capability} from bounding set: {error}"
                ));
            }
        }
        if unsafe { prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0) } != 0 {
            return Err(format!(
                "clear ambient capabilities: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut header = CapabilityHeader {
            version: 0x2008_0522,
            pid: 0,
        };
        let data = [CapabilityData::default(), CapabilityData::default()];
        if unsafe { capset(&mut header, data.as_ptr()) } != 0 {
            return Err(format!(
                "clear effective/permitted capabilities: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    #[cfg(target_arch = "x86_64")]
    fn denied_syscalls() -> &'static [u32] {
        &[
            57, 58, 62, 101, 129, 155, 160, 161, 165, 166, 169, 175, 176, 200, 246, 248, 249, 250,
            272, 298, 300, 303, 304, 308, 310, 311, 312, 313, 321, 323, 424, 425, 426, 427, 428,
            429, 430, 431, 432, 433, 438, 440, 442, 448,
        ]
    }

    #[cfg(target_arch = "aarch64")]
    fn denied_syscalls() -> &'static [u32] {
        &[
            39, 40, 41, 51, 97, 104, 105, 106, 117, 129, 130, 138, 142, 164, 217, 218, 219, 241,
            262, 264, 265, 268, 270, 271, 272, 273, 280, 282, 424, 425, 426, 427, 428, 429, 430,
            431, 432, 433, 438, 440, 442, 448,
        ]
    }

    #[cfg(target_arch = "x86_64")]
    fn code_mode_network_syscalls() -> &'static [u32] {
        &[41, 42, 53]
    }

    #[cfg(target_arch = "aarch64")]
    fn code_mode_network_syscalls() -> &'static [u32] {
        &[198, 199, 203]
    }

    fn stmt(code: u16, k: u32) -> SockFilter {
        SockFilter {
            code,
            jt: 0,
            jf: 0,
            k,
        }
    }

    fn jump(code: u16, k: u32, jt: u8, jf: u8) -> SockFilter {
        SockFilter { code, jt, jf, k }
    }

    fn errno_action(errno: u32) -> u32 {
        SECCOMP_RET_ERRNO | (errno & 0xffff)
    }

    fn append_self_tgid_guard(filter: &mut Vec<SockFilter>, syscall_number: u32, tgid: u32) {
        filter.extend_from_slice(&[
            jump(BPF_JMP | BPF_JEQ | BPF_K, syscall_number, 0, 5),
            stmt(BPF_LD | BPF_W | BPF_ABS, 16),
            jump(BPF_JMP | BPF_JEQ | BPF_K, tgid, 0, 2),
            stmt(BPF_LD | BPF_W | BPF_ABS, 20),
            jump(BPF_JMP | BPF_JEQ | BPF_K, 0, 1, 0),
            stmt(BPF_RET | BPF_K, errno_action(EPERM as u32)),
            stmt(BPF_LD | BPF_W | BPF_ABS, 0),
        ]);
    }

    fn install_seccomp_listener(profile: Profile) -> Result<c_int, String> {
        let mut filter = vec![
            stmt(BPF_LD | BPF_W | BPF_ABS, 4),
            jump(BPF_JMP | BPF_JEQ | BPF_K, AUDIT_ARCH, 1, 0),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS),
            stmt(BPF_LD | BPF_W | BPF_ABS, 0),
        ];

        #[cfg(target_arch = "x86_64")]
        {
            filter.push(jump(BPF_JMP | BPF_JSET | BPF_K, 0x4000_0000, 0, 1));
            filter.push(stmt(BPF_RET | BPF_K, errno_action(1)));
        }

        // clone is required for ordinary Node/V8 threads. Require CLONE_THREAD
        // and reject every namespace flag, so the worker cannot create a
        // process descendant that outlives cancellation or gains a new view
        // of host resources.
        filter.extend_from_slice(&[
            jump(BPF_JMP | BPF_JEQ | BPF_K, SYS_CLONE, 0, 5),
            stmt(BPF_LD | BPF_W | BPF_ABS, 16),
            jump(BPF_JMP | BPF_JSET | BPF_K, CLONE_NEW_MASK, 0, 1),
            stmt(BPF_RET | BPF_K, errno_action(13)),
            jump(BPF_JMP | BPF_JSET | BPF_K, CLONE_THREAD, 1, 0),
            stmt(BPF_RET | BPF_K, errno_action(13)),
            stmt(BPF_LD | BPF_W | BPF_ABS, 0),
            jump(BPF_JMP | BPF_JEQ | BPF_K, SYS_CLONE3, 0, 1),
            stmt(BPF_RET | BPF_K, errno_action(38)),
            jump(BPF_JMP | BPF_JEQ | BPF_K, SYS_EXECVE, 0, 1),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_USER_NOTIF),
            jump(BPF_JMP | BPF_JEQ | BPF_K, SYS_EXECVEAT as u32, 0, 1),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_USER_NOTIF),
        ]);

        // Cross-process signal syscalls are denied below. Node may use tgkill
        // (and libc may use rt_tgsigqueueinfo) for its own threads, so bind
        // those calls to this fixed thread-group ID.
        let tgid = unsafe { getpid() } as u32;
        append_self_tgid_guard(&mut filter, SYS_TGKILL, tgid);
        append_self_tgid_guard(&mut filter, SYS_RT_TGSIGQUEUEINFO, tgid);

        // Reading a limit is harmless; changing it is denied. The sealed hard
        // limit independently prevents recreating PINNED_EXEC_FD.
        filter.push(jump(BPF_JMP | BPF_JEQ | BPF_K, SYS_PRLIMIT64, 0, 7));
        filter.extend_from_slice(&[
            stmt(BPF_LD | BPF_W | BPF_ABS, 32),
            jump(BPF_JMP | BPF_JEQ | BPF_K, 0, 1, 0),
            stmt(BPF_RET | BPF_K, errno_action(1)),
            stmt(BPF_LD | BPF_W | BPF_ABS, 36),
            jump(BPF_JMP | BPF_JEQ | BPF_K, 0, 1, 0),
            stmt(BPF_RET | BPF_K, errno_action(1)),
            stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
            stmt(BPF_LD | BPF_W | BPF_ABS, 0),
        ]);

        let mut denied = denied_syscalls().to_vec();
        if matches!(
            profile,
            Profile::CodeMode | Profile::Python | Profile::CodingWorker
        ) {
            denied.extend_from_slice(code_mode_network_syscalls());
        }
        denied.sort_unstable();
        denied.dedup();
        for syscall_number in denied {
            filter.push(jump(BPF_JMP | BPF_JEQ | BPF_K, syscall_number, 0, 1));
            filter.push(stmt(BPF_RET | BPF_K, errno_action(1)));
        }
        filter.push(stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));
        let mut program = SockFprog {
            len: u16::try_from(filter.len()).map_err(|_| "seccomp program too large")?,
            filter: filter.as_mut_ptr(),
        };
        let listener = unsafe {
            syscall(
                SYS_SECCOMP,
                SECCOMP_SET_MODE_FILTER,
                SECCOMP_FILTER_FLAG_NEW_LISTENER,
                &mut program as *mut SockFprog,
            )
        };
        if listener < 0 {
            return Err(format!(
                "install seccomp listener: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(listener as c_int)
    }

    fn confirm_enforcement(fd: Option<c_int>) -> Result<(), String> {
        let Some(fd) = fd else { return Ok(()) };
        const CONFIRMATION: &[u8] = b"landlock-seccomp\n";
        let written = unsafe { write(fd, CONFIRMATION.as_ptr(), CONFIRMATION.len()) };
        let close_result = unsafe { close(fd) };
        if written != CONFIRMATION.len() as isize {
            return Err(format!(
                "write enforcement attestation: {}",
                std::io::Error::last_os_error()
            ));
        }
        if close_result != 0 {
            return Err(format!(
                "close enforcement attestation: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn send_descriptor(socket: c_int, descriptor: c_int) -> Result<(), String> {
        let mut byte = [b'S'];
        let mut iov = IoVec {
            base: byte.as_mut_ptr(),
            len: byte.len(),
        };
        let mut control = [0usize; 3];
        let header = control.as_mut_ptr().cast::<CmsgHdr>();
        unsafe {
            (*header).len = std::mem::size_of::<CmsgHdr>() + std::mem::size_of::<c_int>();
            (*header).level = SOL_SOCKET;
            (*header).kind = SCM_RIGHTS;
            header
                .cast::<u8>()
                .add(std::mem::size_of::<CmsgHdr>())
                .cast::<c_int>()
                .write(descriptor);
        }
        let message = MsgHdr {
            name: std::ptr::null_mut(),
            name_len: 0,
            iov: &mut iov,
            iov_len: 1,
            control: control.as_mut_ptr().cast(),
            control_len: std::mem::size_of_val(&control),
            flags: 0,
        };
        if unsafe { sendmsg(socket, &message, 0) } != 1 {
            return Err(format!(
                "send seccomp listener: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn receive_descriptor(socket: c_int) -> Result<c_int, String> {
        let mut byte = [0u8; 1];
        let mut iov = IoVec {
            base: byte.as_mut_ptr(),
            len: byte.len(),
        };
        let mut control = [0usize; 3];
        let mut message = MsgHdr {
            name: std::ptr::null_mut(),
            name_len: 0,
            iov: &mut iov,
            iov_len: 1,
            control: control.as_mut_ptr().cast(),
            control_len: std::mem::size_of_val(&control),
            flags: 0,
        };
        let received = unsafe { recvmsg(socket, &mut message, MSG_CMSG_CLOEXEC) };
        if received != 1 || byte != [b'S'] {
            return Err(if received < 0 {
                format!(
                    "receive seccomp listener: {}",
                    std::io::Error::last_os_error()
                )
            } else {
                "confined child closed before sending seccomp listener".into()
            });
        }
        let header = control.as_ptr().cast::<CmsgHdr>();
        let valid = message.flags & MSG_CTRUNC == 0
            && message.control_len >= std::mem::size_of::<CmsgHdr>() + std::mem::size_of::<c_int>()
            && unsafe {
                (*header).len == std::mem::size_of::<CmsgHdr>() + std::mem::size_of::<c_int>()
                    && (*header).level == SOL_SOCKET
                    && (*header).kind == SCM_RIGHTS
            };
        if !valid {
            return Err("confined child sent an invalid listener control message".into());
        }
        Ok(unsafe {
            header
                .cast::<u8>()
                .add(std::mem::size_of::<CmsgHdr>())
                .cast::<c_int>()
                .read()
        })
    }

    fn read_remote_byte(pid: c_int, address: u64) -> Result<u8, String> {
        if address == 0 {
            return Err("exec pathname pointer is null".into());
        }
        let mut byte = 0xffu8;
        let local = IoVec {
            base: &mut byte,
            len: 1,
        };
        let remote = IoVec {
            base: address as usize as *mut u8,
            len: 1,
        };
        let read = unsafe {
            syscall(
                SYS_PROCESS_VM_READV,
                pid,
                &local as *const IoVec,
                1usize,
                &remote as *const IoVec,
                1usize,
                0usize,
            )
        };
        if read != 1 {
            return Err(format!(
                "read confined exec pathname: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(byte)
    }

    fn initial_exec_is_exact(
        notification: &SeccompNotif,
        child_pid: c_int,
    ) -> Result<bool, String> {
        if notification.pid != child_pid as u32
            || notification.data.arch != AUDIT_ARCH
            || notification.data.nr != SYS_EXECVEAT as c_int
            || notification.data.args[0] != PINNED_EXEC_FD as u64
            || notification.data.args[4] != AT_EMPTY_PATH as u64
        {
            return Ok(false);
        }
        Ok(read_remote_byte(child_pid, notification.data.args[1])? == 0)
    }

    fn respond_to_exec_notification(
        listener: c_int,
        notification: &SeccompNotif,
        allow_initial: bool,
    ) -> Result<(), String> {
        let mut response = SeccompNotifResp {
            id: notification.id,
            val: 0,
            error: if allow_initial { 0 } else { -EPERM },
            flags: if allow_initial {
                SECCOMP_USER_NOTIF_FLAG_CONTINUE
            } else {
                0
            },
        };
        if unsafe { ioctl(listener, SECCOMP_IOCTL_NOTIF_SEND, &mut response) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(ENOENT) {
                return Ok(());
            }
            return Err(format!("respond to seccomp notification: {error}"));
        }
        Ok(())
    }

    fn mirror_child_status(status: c_int) -> Result<(), String> {
        if status & 0x7f == 0 {
            let code = (status >> 8) & 0xff;
            if code == 0 {
                return Ok(());
            }
            std::process::exit(code);
        }
        let signal = status & 0x7f;
        if signal != 0x7f && signal != 0 {
            std::process::exit(128 + signal);
        }
        Err(format!(
            "confined child produced unexpected wait status {status}"
        ))
    }

    fn supervise_child(child_pid: c_int, listener: c_int) -> Result<(), String> {
        let mut initial_exec_allowed = false;
        loop {
            let mut status = 0;
            let waited = unsafe { waitpid(child_pid, &mut status, WNOHANG) };
            if waited == child_pid {
                unsafe { close(listener) };
                return mirror_child_status(status);
            }
            if waited < 0 {
                unsafe { close(listener) };
                return Err(format!(
                    "wait for confined child: {}",
                    std::io::Error::last_os_error()
                ));
            }

            let mut descriptor = PollFd {
                fd: listener,
                events: POLLIN,
                revents: 0,
            };
            let ready = unsafe { poll(&mut descriptor, 1, 100) };
            if ready < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(EINTR) {
                    continue;
                }
                unsafe { close(listener) };
                return Err(format!(
                    "poll seccomp listener: {}",
                    std::io::Error::last_os_error()
                ));
            }
            if ready == 0 || descriptor.revents & POLLIN == 0 {
                continue;
            }

            let mut notification = SeccompNotif::default();
            if unsafe { ioctl(listener, SECCOMP_IOCTL_NOTIF_RECV, &mut notification) } != 0 {
                let error = std::io::Error::last_os_error();
                if matches!(error.raw_os_error(), Some(EINTR) | Some(ENOENT)) {
                    continue;
                }
                unsafe { close(listener) };
                return Err(format!("receive seccomp notification: {error}"));
            }
            let allow = !initial_exec_allowed && initial_exec_is_exact(&notification, child_pid)?;
            respond_to_exec_notification(listener, &notification, allow)?;
            if allow {
                initial_exec_allowed = true;
            }
        }
    }

    fn arm_parent_death_signal(expected_parent: c_int) -> Result<(), String> {
        if unsafe { prctl(PR_SET_PDEATHSIG, SIGKILL, 0, 0, 0) } != 0 {
            return Err(format!(
                "arm parent-death signal: {}",
                std::io::Error::last_os_error()
            ));
        }
        if unsafe { getppid() } != expected_parent {
            return Err("sandbox supervisor exited before confinement".into());
        }
        Ok(())
    }

    fn cstrings(values: impl IntoIterator<Item = Vec<u8>>) -> Result<Vec<CString>, String> {
        values
            .into_iter()
            .map(|value| {
                CString::new(value).map_err(|_| "exec argument/environment contains NUL".into())
            })
            .collect()
    }

    fn exec_pinned(args: &Args, fd: c_int) -> Result<(), String> {
        let argv = cstrings(
            std::iter::once(args.command.as_os_str().as_bytes().to_vec())
                .chain(args.command_args.iter().map(|arg| arg.as_bytes().to_vec())),
        )?;
        let env = cstrings(std::env::vars_os().map(|(key, value)| {
            let mut entry = key.as_os_str().as_bytes().to_vec();
            entry.push(b'=');
            entry.extend_from_slice(value.as_os_str().as_bytes());
            entry
        }))?;
        let mut argv_ptrs: Vec<*const c_char> = argv.iter().map(|value| value.as_ptr()).collect();
        argv_ptrs.push(std::ptr::null());
        let mut env_ptrs: Vec<*const c_char> = env.iter().map(|value| value.as_ptr()).collect();
        env_ptrs.push(std::ptr::null());
        let empty = CString::new("").map_err(|_| "empty exec path contains NUL")?;
        let result = unsafe {
            syscall(
                SYS_EXECVEAT,
                fd,
                empty.as_ptr(),
                argv_ptrs.as_ptr(),
                env_ptrs.as_ptr(),
                AT_EMPTY_PATH,
            )
        };
        if result < 0 {
            Err(format!(
                "exec pinned {}: {}",
                args.command.display(),
                std::io::Error::last_os_error()
            ))
        } else {
            Err("execveat unexpectedly returned success".into())
        }
    }

    fn run_confined_child(
        args: &Args,
        command_fd: c_int,
        interpreter: &Path,
        supervisor_socket: c_int,
        expected_parent: c_int,
    ) -> Result<(), String> {
        arm_parent_death_signal(expected_parent)?;
        drop_capabilities()?;
        install_landlock(args, interpreter)?;
        seal_descriptor_number()?;
        let listener = install_seccomp_listener(args.profile)?;
        let sent = send_descriptor(supervisor_socket, listener);
        unsafe {
            close(listener);
            close(supervisor_socket);
        }
        sent?;
        confirm_enforcement(args.attestation_fd)?;
        exec_pinned(args, command_fd)
    }

    fn launch_supervised(args: &Args, command_fd: c_int, interpreter: &Path) -> Result<(), String> {
        let expected_parent = unsafe { getpid() };
        let mut sockets = [-1, -1];
        if unsafe { socketpair(AF_UNIX, SOCK_DGRAM | SOCK_CLOEXEC, 0, sockets.as_mut_ptr()) } != 0 {
            return Err(format!(
                "create supervisor socket: {}",
                std::io::Error::last_os_error()
            ));
        }
        let child_pid = unsafe { fork() };
        if child_pid < 0 {
            unsafe {
                close(sockets[0]);
                close(sockets[1]);
            }
            return Err(format!(
                "fork sandbox supervisor: {}",
                std::io::Error::last_os_error()
            ));
        }
        if child_pid == 0 {
            unsafe { close(sockets[0]) };
            if let Err(error) =
                run_confined_child(args, command_fd, interpreter, sockets[1], expected_parent)
            {
                eprintln!("hsm-executor-linux-sandbox child: {error}");
            }
            unsafe { _exit(126) };
        }

        unsafe {
            close(sockets[1]);
            close(command_fd);
            if let Some(fd) = args.attestation_fd {
                close(fd);
            }
        }
        let listener = match receive_descriptor(sockets[0]) {
            Ok(listener) => listener,
            Err(error) => {
                unsafe {
                    close(sockets[0]);
                    kill(child_pid, SIGKILL);
                    waitpid(child_pid, std::ptr::null_mut(), 0);
                }
                return Err(error);
            }
        };
        unsafe { close(sockets[0]) };
        let result = supervise_child(child_pid, listener);
        if result.is_err() {
            unsafe {
                close(listener);
                kill(child_pid, SIGKILL);
                waitpid(child_pid, std::ptr::null_mut(), 0);
            }
        }
        result
    }

    fn require_seccomp_probe() -> Result<(), String> {
        let mode = unsafe { prctl(PR_GET_SECCOMP, 0, 0, 0, 0) };
        if mode != SECCOMP_MODE_FILTER as c_int {
            return Err("adversarial probe requires the installed seccomp filter".into());
        }
        Ok(())
    }

    fn probe_unshare_files() -> Result<(), String> {
        let result = unsafe { syscall(SYS_UNSHARE, CLONE_FILES) };
        if result < 0 {
            Err(format!(
                "unshare(CLONE_FILES) probe: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(())
        }
    }

    fn probe_clone_namespaces() -> Result<(), String> {
        require_seccomp_probe()?;
        for flag in [
            CLONE_NEWCGROUP,
            CLONE_NEWIPC,
            CLONE_NEWNET,
            CLONE_NEWNS,
            CLONE_NEWPID,
            CLONE_NEWTIME,
            CLONE_NEWUSER,
            CLONE_NEWUTS,
        ] {
            let result = unsafe {
                syscall(
                    SYS_CLONE as c_long,
                    flag | SIGCHLD as u32,
                    0usize,
                    0usize,
                    0usize,
                    0usize,
                )
            };
            let errno = std::io::Error::last_os_error().raw_os_error();
            if result >= 0 || errno != Some(EACCES) {
                return Err(format!("clone namespace flag 0x{flag:x} was not denied with EACCES: result={result} errno={errno:?}"));
            }
        }
        Ok(())
    }

    fn require_denied_process_creation(result: c_long, name: &str) -> Result<(), String> {
        if result == 0 {
            unsafe { _exit(91) };
        }
        if result > 0 {
            unsafe { waitpid(result as c_int, std::ptr::null_mut(), 0) };
            return Err(format!("{name} unexpectedly created process {result}"));
        }
        if !matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(EACCES) | Some(EPERM)
        ) {
            return Err(format!(
                "{name} was not denied with EACCES/EPERM: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn probe_process_boundary() -> Result<(), String> {
        require_seccomp_probe()?;
        let clone_result = unsafe {
            syscall(
                SYS_CLONE as c_long,
                SIGCHLD as u32,
                0usize,
                0usize,
                0usize,
                0usize,
            )
        };
        require_denied_process_creation(clone_result, "process-form clone")?;

        #[cfg(target_arch = "x86_64")]
        for (number, name) in [(SYS_FORK, "fork"), (SYS_VFORK, "vfork")] {
            require_denied_process_creation(unsafe { syscall(number) }, name)?;
        }

        let group_signal = unsafe { syscall(SYS_KILL as c_long, 0, 0) };
        if group_signal >= 0 || std::io::Error::last_os_error().raw_os_error() != Some(EPERM) {
            return Err(format!(
                "process-group signal was not denied with EPERM: result={group_signal} error={}",
                std::io::Error::last_os_error()
            ));
        }

        let pid = unsafe { getpid() };
        let self_signal = unsafe { syscall(SYS_TGKILL as c_long, pid, pid, 0) };
        if self_signal != 0 {
            return Err(format!(
                "same-process tgkill was not allowed: {}",
                std::io::Error::last_os_error()
            ));
        }
        let parent_signal = unsafe { syscall(SYS_TGKILL as c_long, getppid(), pid, 0) };
        if parent_signal >= 0 || std::io::Error::last_os_error().raw_os_error() != Some(EPERM) {
            return Err(format!(
                "cross-process tgkill was not denied with EPERM: result={parent_signal} error={}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn probe_clone3() -> Result<(), String> {
        require_seccomp_probe()?;
        let result = unsafe { syscall(SYS_CLONE3 as c_long, std::ptr::null::<u8>(), 0usize) };
        if result >= 0 || std::io::Error::last_os_error().raw_os_error() != Some(38) {
            return Err(format!(
                "clone3 was not denied with ENOSYS: result={result} error={}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    #[cfg(target_arch = "x86_64")]
    fn probe_x32() -> Result<(), String> {
        require_seccomp_probe()?;
        let result = unsafe { syscall((39u32 | 0x4000_0000) as c_long) };
        if result >= 0 || std::io::Error::last_os_error().raw_os_error() != Some(1) {
            return Err(format!(
                "x32 syscall was not denied with EPERM: result={result} error={}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn probe_process_vm_readv() -> Result<(), String> {
        let source = b'Q';
        let mut target = 0u8;
        let local = IoVec {
            base: &mut target,
            len: 1,
        };
        let remote = IoVec {
            base: (&source as *const u8).cast_mut(),
            len: 1,
        };
        let pid = std::process::id() as c_int;
        let result = unsafe {
            syscall(
                SYS_PROCESS_VM_READV,
                pid,
                &local,
                1usize,
                &remote,
                1usize,
                0usize,
            )
        };
        if result != 1 || target != source {
            return Err(format!(
                "process_vm_readv self probe: result={result} error={}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn probe_loader_trampoline(loader: &Path) -> Result<(), String> {
        require_seccomp_probe()?;
        let loader =
            CString::new(loader.as_os_str().as_bytes()).map_err(|_| "loader path contains NUL")?;
        let shell = CString::new("/bin/sh").map_err(|_| "shell contains NUL")?;
        let dash_c = CString::new("-c").map_err(|_| "shell flag contains NUL")?;
        let sentinel = CString::new("printf LOADER_ESCAPE").map_err(|_| "sentinel contains NUL")?;
        let argv = [
            loader.as_ptr(),
            shell.as_ptr(),
            dash_c.as_ptr(),
            sentinel.as_ptr(),
            std::ptr::null(),
        ];
        let env = [std::ptr::null::<c_char>()];
        let direct = unsafe {
            syscall(
                SYS_EXECVE as c_long,
                loader.as_ptr(),
                argv.as_ptr(),
                env.as_ptr(),
            )
        };
        if direct >= 0 || std::io::Error::last_os_error().raw_os_error() != Some(1) {
            return Err(format!(
                "loader execve was not denied with EPERM: result={direct} error={}",
                std::io::Error::last_os_error()
            ));
        }
        let fd = unsafe { open(loader.as_ptr(), O_PATH | O_CLOEXEC | O_NOFOLLOW) };
        if fd < 0 {
            return Err(format!(
                "open loader probe: {}",
                std::io::Error::last_os_error()
            ));
        }
        let empty = CString::new("").map_err(|_| "empty loader path contains NUL")?;
        let by_fd = unsafe {
            syscall(
                SYS_EXECVEAT,
                fd,
                empty.as_ptr(),
                argv.as_ptr(),
                env.as_ptr(),
                AT_EMPTY_PATH,
            )
        };
        unsafe { close(fd) };
        if by_fd >= 0 || std::io::Error::last_os_error().raw_os_error() != Some(1) {
            return Err(format!(
                "loader execveat was not denied with EPERM: result={by_fd} error={}",
                std::io::Error::last_os_error()
            ));
        }
        // AT_EMPTY_PATH does not require an empty pathname. For an absolute
        // pathname Linux ignores dirfd entirely, so a classic-BPF check of
        // only fd=1023 and flags=AT_EMPTY_PATH is bypassable. The trusted
        // supervisor must inspect the child's first pathname byte and deny
        // this form even though it names the allowlisted ELF loader.
        let by_absolute_path = unsafe {
            syscall(
                SYS_EXECVEAT,
                PINNED_EXEC_FD,
                loader.as_ptr(),
                argv.as_ptr(),
                env.as_ptr(),
                AT_EMPTY_PATH,
            )
        };
        if by_absolute_path >= 0 || std::io::Error::last_os_error().raw_os_error() != Some(EPERM) {
            return Err(format!(
                "absolute-path loader execveat was not denied with EPERM: result={by_absolute_path} error={}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    fn probe_capabilities() -> Result<(), String> {
        require_seccomp_probe()?;
        let mut header = CapabilityHeader {
            version: 0x2008_0522,
            pid: 0,
        };
        let mut data = [CapabilityData::default(), CapabilityData::default()];
        if unsafe { capget(&mut header, data.as_mut_ptr()) } != 0 {
            return Err(format!(
                "read capabilities: {}",
                std::io::Error::last_os_error()
            ));
        }
        if data
            .iter()
            .any(|word| word.effective != 0 || word.permitted != 0 || word.inheritable != 0)
        {
            return Err("effective, permitted, or inheritable capability remained set".into());
        }
        Ok(())
    }

    fn run_probe() -> Option<Result<(), String>> {
        let mut args = std::env::args().skip(1);
        match args.next().as_deref() {
            Some("--self-test-unshare-files") => Some(probe_unshare_files()),
            Some("--self-test-clone-namespaces") => Some(probe_clone_namespaces()),
            Some("--self-test-process-boundary") => Some(probe_process_boundary()),
            Some("--self-test-clone3") => Some(probe_clone3()),
            #[cfg(target_arch = "x86_64")]
            Some("--self-test-x32") => Some(probe_x32()),
            Some("--self-test-process-vm-readv") => Some(probe_process_vm_readv()),
            Some("--self-test-capabilities") => Some(probe_capabilities()),
            Some("--self-test-loader-trampoline") => Some(
                args.next()
                    .ok_or_else(|| "missing loader path".to_string())
                    .and_then(|loader| probe_loader_trampoline(Path::new(&loader))),
            ),
            _ => None,
        }
    }

    pub fn run() -> Result<(), String> {
        if let Some(probe) = run_probe() {
            return probe;
        }
        let args = parse_args()?;
        if args.profile == Profile::CodingWorker && args.entry != args.command {
            return Err("coding-worker entry must be the admitted executable command".into());
        }
        // Fast deterministic rejection before any policy setup, followed by
        // descriptor identity checks in `add_path_rule` at the actual
        // Landlock grant boundary.
        verify_path_identity(&args.workspace, args.workspace_identity, "workspace")?;
        verify_path_identity(&args.entry, args.entry_identity, "entry")?;
        let admitted_identity =
            (args.profile == Profile::CodingWorker).then_some(args.entry_identity);
        let (command_fd, interpreter) = open_pinned_command(&args.command, admitted_identity)?;
        launch_supervised(&args, command_fd, &interpreter)
    }
}

#[cfg(target_os = "linux")]
fn main() {
    if let Err(error) = linux::run() {
        eprintln!("hsm-executor-linux-sandbox: {error}");
        std::process::exit(126);
    }
}
