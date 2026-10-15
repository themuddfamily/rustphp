//! A live command owns its process group/job until descendants are killed and the
//! leader is reaped. Numeric Unix identities are never signalled after reaping.
use std::{
    io,
    process::{Child, Command, ExitStatus},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(1);
/// Cross-platform ownership of a prepared command and its descendants.
///
/// Call [`Self::prepare`] before spawning, then [`Self::new`] immediately after
/// spawn. Attach failure requires killing and waiting for the child. Use
/// [`Self::poll`] rather than `Child::try_wait`: Unix PID/PGID identity stays
/// reserved until descendant cleanup, while Windows uses a kill-on-close Job.
pub struct ProcessTree {
    owner: u64,
    pid: u32,
    pty: bool,
    reaped: AtomicBool,
    stopping: AtomicBool,
    interrupted: AtomicBool,
    #[cfg(unix)]
    retirement: std::sync::Mutex<unix::Retirement>,
    #[cfg(windows)]
    job: windows::Job,
}
impl ProcessTree {
    /// Reserve a Unix group or create a suspended Windows process/group.
    /// A suspended Windows child must be attached via [`Self::new`] to resume.
    pub fn prepare(command: &mut Command) {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::{
                CREATE_NEW_PROCESS_GROUP, CREATE_SUSPENDED,
            };
            command.creation_flags(CREATE_SUSPENDED | CREATE_NEW_PROCESS_GROUP);
        }
    }
    /// Attach the owned group/job, resuming a Windows child only after attach.
    pub fn new(child: &mut Child) -> io::Result<Self> {
        #[cfg(unix)]
        unix::verify_group(child.id())?;
        #[cfg(windows)]
        let job = {
            use std::os::windows::io::AsRawHandle;
            windows::Job::attach_suspended(child.id(), child.as_raw_handle())?
        };
        Ok(Self {
            owner: NEXT.fetch_add(1, Ordering::Relaxed),
            pid: child.id(),
            pty: false,
            reaped: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            interrupted: AtomicBool::new(false),
            #[cfg(unix)]
            retirement: std::sync::Mutex::new(unix::Retirement::default()),
            #[cfg(windows)]
            job,
        })
    }
    pub fn for_pty(child: &mut (dyn portable_pty::Child + Send + Sync)) -> io::Result<Self> {
        let pid = child
            .process_id()
            .ok_or_else(|| io::Error::other("PTY did not expose its process identity"))?;
        #[cfg(unix)]
        unix::verify_group(pid)?;
        #[cfg(windows)]
        let job = windows::Job::attach_suspended(
            pid,
            child
                .as_raw_handle()
                .ok_or_else(|| io::Error::other("PTY did not expose its owned process handle"))?,
        )?;
        Ok(Self {
            owner: NEXT.fetch_add(1, Ordering::Relaxed),
            pid,
            pty: true,
            reaped: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            interrupted: AtomicBool::new(false),
            #[cfg(unix)]
            retirement: std::sync::Mutex::new(unix::Retirement::default()),
            #[cfg(windows)]
            job,
        })
    }
    pub fn stamp(&self) -> String {
        format!(
            "owned-process:{}:pid={}:group={}:pty={}:job={}:interrupt={}:stop={}:reaped={}",
            self.owner,
            self.pid,
            self.pid,
            self.pty,
            self.job_identity(),
            self.interrupted.load(Ordering::Acquire),
            self.stopping.load(Ordering::Acquire),
            self.reaped.load(Ordering::Acquire)
        )
    }
    fn job_identity(&self) -> usize {
        #[cfg(windows)]
        {
            self.job.identity()
        }
        #[cfg(not(windows))]
        {
            0
        }
    }
    pub fn pid(&self) -> u32 {
        self.pid
    }
    fn terminate_tree(&self) {
        if self.reaped.load(Ordering::Acquire) {
            return;
        }
        #[cfg(unix)]
        unix::signal(self.pid, libc::SIGKILL);
        #[cfg(windows)]
        self.job.terminate();
    }
    /// Poll without releasing Unix identity before descendant cleanup.
    pub fn poll(&self, child: &mut Child) -> io::Result<Option<ExitStatus>> {
        if self.reaped.load(Ordering::Acquire) {
            return child.try_wait();
        }
        #[cfg(unix)]
        match unix::exited_without_reap(self.pid) {
            Ok(false) => return Ok(None),
            Ok(true) => {}
            Err(error) => {
                if error.raw_os_error() == Some(libc::ECHILD) {
                    self.reaped.store(true, Ordering::Release);
                }
                return Err(error);
            }
        }
        #[cfg(windows)]
        {
            if child.try_wait()?.is_none() {
                return Ok(None);
            }
        }
        // The Unix leader is still waitable here. Its reserved PID pins PGID
        // until group cleanup, including helpers whose parent has just exited.
        self.terminate_tree();
        if !self.members_retired()? {
            return Ok(None);
        }
        let status = child.try_wait()?;
        if status.is_some() {
            self.reaped.store(true, Ordering::Release);
        }
        Ok(status)
    }
    pub fn poll_pty(
        &self,
        child: &mut (dyn portable_pty::Child + Send + Sync),
    ) -> io::Result<Option<portable_pty::ExitStatus>> {
        if self.reaped.load(Ordering::Acquire) {
            return child.try_wait();
        }
        #[cfg(unix)]
        match unix::exited_without_reap(self.pid) {
            Ok(false) => return Ok(None),
            Ok(true) => {}
            Err(error) => {
                if error.raw_os_error() == Some(libc::ECHILD) {
                    self.reaped.store(true, Ordering::Release);
                }
                return Err(error);
            }
        }
        #[cfg(windows)]
        {
            if child.try_wait()?.is_none() {
                return Ok(None);
            }
        }
        self.terminate_tree();
        if !self.members_retired()? {
            return Ok(None);
        }
        let status = child.try_wait()?;
        if status.is_some() {
            self.reaped.store(true, Ordering::Release);
        }
        Ok(status)
    }
    /// Request SIGINT / console Ctrl-Break while the child is still owned.
    pub fn interrupt(&self, child: &mut Child) -> io::Result<()> {
        if self.poll(child)?.is_some() {
            return Ok(());
        }
        self.mark_interrupt();
        #[cfg(unix)]
        unix::signal(self.pid, libc::SIGINT);
        #[cfg(windows)]
        unsafe {
            if windows_sys::Win32::System::Console::GenerateConsoleCtrlEvent(1, self.pid) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
    pub fn mark_interrupt(&self) {
        self.interrupted.store(true, Ordering::Release);
    }
    /// Signal the owned group/job without waiting for kernel retirement.
    /// A caller must retain this owner and child, and keep polling to completion.
    pub fn request_force(&self) {
        if self.reaped.load(Ordering::Acquire) {
            return;
        }
        self.stopping.store(true, Ordering::Release);
        self.terminate_tree();
    }
    fn members_retired(&self) -> io::Result<bool> {
        #[cfg(unix)]
        {
            self.retirement
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .poll(self.pid)
        }
        #[cfg(windows)]
        {
            self.job.retired()
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(true)
        }
    }
    /// Blocking background cleanup. UI owners use request_force plus poll.
    pub fn force(&self, child: &mut Child) {
        self.request_force();
        while !self.reaped.load(Ordering::Acquire) {
            if matches!(self.poll(child), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    /// Blocking background PTY cleanup; retains the group/job through retirement.
    pub fn force_pty(&self, child: &mut (dyn portable_pty::Child + Send + Sync)) {
        self.request_force();
        while !self.reaped.load(Ordering::Acquire) {
            if matches!(self.poll_pty(child), Ok(Some(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
impl Drop for ProcessTree {
    fn drop(&mut self) {
        self.terminate_tree();
    }
}
#[cfg(all(test, windows))]
mod ownership_tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;

    #[test]
    fn suspended_windows_child_joins_job_before_execution_and_is_reaped() {
        let mut command = Command::new("cmd.exe");
        command.args(["/D", "/C", "ping -n 30 127.0.0.1 >NUL"]);
        ProcessTree::prepare(&mut command);
        let mut child = command.spawn().unwrap();
        let owner = ProcessTree::new(&mut child).unwrap();
        let mut assigned = 0;
        let result = unsafe {
            windows_sys::Win32::System::JobObjects::IsProcessInJob(
                child.as_raw_handle(),
                std::ptr::null_mut(),
                &mut assigned,
            )
        };
        assert_ne!(result, 0);
        assert_ne!(assigned, 0);
        owner.force(&mut child);
        assert!(child.try_wait().unwrap().is_some());
        assert!(owner.stamp().contains("stop=true:reaped=true"));
    }
}
#[cfg(unix)]
mod unix {
    use super::*;
    #[derive(Default)]
    pub(super) struct Retirement {
        #[cfg(target_os = "linux")]
        entries: Option<std::fs::ReadDir>,
        #[cfg(target_os = "macos")]
        members: Option<std::vec::IntoIter<u32>>,
    }
    #[cfg(target_os = "linux")]
    pub(super) fn running_member(stat: &str, group: u32) -> io::Result<bool> {
        // comm may contain spaces and parentheses. After its final ')':
        // state(field3), ppid(4), process-group(5).
        let fields = stat
            .get(
                stat.rfind(')')
                    .ok_or_else(|| io::Error::other("Invalid process stat"))?
                    + 1..,
            )
            .ok_or_else(|| io::Error::other("Invalid process stat"))?;
        let mut fields = fields.split_whitespace();
        let state = fields
            .next()
            .ok_or_else(|| io::Error::other("Missing process state"))?;
        let _parent = fields.next();
        let actual = fields
            .next()
            .and_then(|value| value.parse::<u32>().ok())
            .ok_or_else(|| io::Error::other("Missing process group"))?;
        Ok(actual == group && !matches!(state, "Z" | "X" | "x"))
    }
    impl Retirement {
        #[cfg(target_os = "linux")]
        pub(super) fn poll(&mut self, group: u32) -> io::Result<bool> {
            use std::io::Read;
            if self.entries.is_none() {
                self.entries = Some(std::fs::read_dir("/proc")?);
            }
            // Bound each caller/UI pass. The waitable leader pins group identity
            // across the scan; no recycled numeric process IDs are signalled.
            for _ in 0..128 {
                let Some(entry) = self.entries.as_mut().unwrap().next() else {
                    self.entries = None;
                    return Ok(true);
                };
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        self.entries = None;
                        return Err(error);
                    }
                };
                let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                    continue;
                };
                let actual_group = unsafe { libc::getpgid(pid as i32) };
                if actual_group < 0 {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() == Some(libc::ESRCH) {
                        continue;
                    }
                    self.entries = None;
                    return Err(error);
                }
                if actual_group as u32 != group {
                    continue;
                }
                let result = (|| {
                    let mut stat = String::new();
                    std::fs::File::open(entry.path().join("stat"))?
                        .take(16385)
                        .read_to_string(&mut stat)?;
                    if stat.len() > 16384 {
                        return Err(io::Error::other("Process stat exceeds limit"));
                    }
                    running_member(&stat, group)
                })();
                match result {
                    Ok(false) => {}
                    Ok(true) => {
                        self.entries = None;
                        return Ok(false);
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => {
                        self.entries = None;
                        return Err(error);
                    }
                }
            }
            Ok(false)
        }
        #[cfg(target_os = "macos")]
        pub(super) fn poll(&mut self, group: u32) -> io::Result<bool> {
            if self.members.is_none() {
                // PROC_PGRP_ONLY asks libproc for this pinned group alone.
                const PROC_PGRP_ONLY: u32 = 2;
                let mut members = vec![0u32; 65536];
                let bytes = unsafe {
                    libc::proc_listpids(
                        PROC_PGRP_ONLY,
                        group,
                        members.as_mut_ptr().cast(),
                        (members.len() * 4) as i32,
                    )
                };
                if bytes < 0 {
                    return Err(io::Error::last_os_error());
                }
                if bytes as usize >= members.len() * 4 {
                    return Err(io::Error::other(
                        "Owned process group exceeds observation limit",
                    ));
                }
                members.truncate(bytes as usize / 4);
                self.members = Some(members.into_iter());
            }
            for _ in 0..128 {
                let Some(pid) = self.members.as_mut().unwrap().next() else {
                    self.members = None;
                    return Ok(true);
                };
                let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
                let bytes = unsafe {
                    libc::proc_pidinfo(
                        pid as i32,
                        libc::PROC_PIDTBSDINFO,
                        0,
                        (&mut info as *mut libc::proc_bsdinfo).cast(),
                        std::mem::size_of_val(&info) as i32,
                    )
                };
                if bytes == 0 {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() == Some(libc::ESRCH) {
                        continue;
                    }
                    self.members = None;
                    return Err(error);
                }
                if bytes as usize != std::mem::size_of_val(&info) {
                    self.members = None;
                    return Err(io::Error::other("Incomplete owned process observation"));
                }
                if info.pbi_pgid == group && info.pbi_status != libc::SZOMB {
                    self.members = None;
                    return Ok(false);
                }
            }
            Ok(false)
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        pub(super) fn poll(&mut self, _group: u32) -> io::Result<bool> {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Owned group retirement observation unavailable on this Unix target",
            ))
        }
    }
    pub(super) fn verify_group(pid: u32) -> io::Result<()> {
        let group = unsafe { libc::getpgid(pid as i32) };
        if group == pid as i32 {
            Ok(())
        } else {
            Err(io::Error::other(
                "Child is not the leader of its owned process group",
            ))
        }
    }
    pub(super) fn exited_without_reap(pid: u32) -> io::Result<bool> {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                return Ok(false);
            }
            return Err(error);
        }
        Ok(unsafe { info.si_pid() } != 0)
    }
    pub(super) fn signal(pid: u32, signal: i32) {
        unsafe {
            libc::kill(-(pid as i32), signal);
        }
    }
}
#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD,
                THREADENTRY32,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            },
            Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
        },
    };
    pub(super) struct Job {
        handle: OwnedHandle,
    }
    impl Job {
        pub(super) fn attach_suspended(pid: u32, process: RawHandle) -> io::Result<Self> {
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = Self {
                    handle: OwnedHandle::from_raw_handle(handle),
                };
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of_val(&limits) as u32,
                ) == 0
                    || AssignProcessToJobObject(handle, process) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
                if snapshot == INVALID_HANDLE_VALUE {
                    return Err(io::Error::last_os_error());
                }
                let snapshot = OwnedHandle::from_raw_handle(snapshot);
                let mut thread: THREADENTRY32 = std::mem::zeroed();
                thread.dwSize = std::mem::size_of_val(&thread) as u32;
                let mut present = Thread32First(snapshot.as_raw_handle(), &mut thread);
                while present != 0 {
                    if thread.th32OwnerProcessID == pid {
                        let handle = OpenThread(THREAD_SUSPEND_RESUME, 0, thread.th32ThreadID);
                        if handle.is_null() {
                            return Err(io::Error::last_os_error());
                        }
                        let handle = OwnedHandle::from_raw_handle(handle);
                        if ResumeThread(handle.as_raw_handle()) == u32::MAX {
                            return Err(io::Error::last_os_error());
                        }
                        return Ok(job);
                    }
                    present = Thread32Next(snapshot.as_raw_handle(), &mut thread);
                }
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "Suspended child thread was not found",
                ))
            }
        }
        pub(super) fn retired(&self) -> io::Result<bool> {
            use windows_sys::Win32::System::JobObjects::{
                JobObjectBasicAccountingInformation, QueryInformationJobObject,
                JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
            };
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
            let result = unsafe {
                QueryInformationJobObject(
                    self.handle.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    std::mem::size_of_val(&info) as u32,
                    std::ptr::null_mut(),
                )
            };
            if result == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(info.ActiveProcesses == 0)
        }
        pub(super) fn terminate(&self) {
            unsafe {
                TerminateJobObject(self.handle.as_raw_handle(), 137);
            }
        }
        pub(super) fn identity(&self) -> usize {
            self.handle.as_raw_handle() as usize
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod retirement_tests {
    use super::*;
    use std::{
        path::Path,
        process::Stdio,
        time::{Duration, Instant},
    };
    const FIXTURE: &str = "process_tree::retirement_tests::closed_pipe_fixture";
    #[test]
    fn closed_pipe_fixture() {
        let Ok(mode) = std::env::var("RUSTPY_TREE_RETIRE_FIXTURE") else {
            return;
        };
        let marker = std::env::var_os("RUSTPY_TREE_RETIRE_PID").unwrap();
        if mode == "child" {
            std::fs::write(marker, std::process::id().to_string()).unwrap();
            std::thread::sleep(Duration::from_secs(30));
        } else {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", FIXTURE, "--nocapture"])
                .env("RUSTPY_TREE_RETIRE_FIXTURE", "child")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let expires = Instant::now() + Duration::from_secs(5);
            while !Path::new(&marker).exists() {
                assert!(Instant::now() < expires);
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = child.try_wait();
        }
    }
    fn live(group: u32) -> bool {
        std::fs::read_dir("/proc")
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                let stat = std::fs::read_to_string(entry.path().join("stat"));
                stat.is_ok_and(|stat| super::unix::running_member(&stat, group).unwrap_or(false))
            })
    }
    #[test]
    fn closed_pipe_descendants_retire_before_leader_reap_and_request_force_does_not_wait() {
        let marker = std::env::temp_dir().join(format!(
            "rustpy-retirement-{}-{}.pid",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let unrelated_marker = marker.with_extension("unrelated.pid");
        let mut unrelated_command = Command::new(std::env::current_exe().unwrap());
        unrelated_command
            .args(["--exact", FIXTURE, "--nocapture"])
            .env("RUSTPY_TREE_RETIRE_FIXTURE", "child")
            .env("RUSTPY_TREE_RETIRE_PID", &unrelated_marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        ProcessTree::prepare(&mut unrelated_command);
        let mut unrelated = unrelated_command.spawn().unwrap();
        let unrelated_owner = ProcessTree::new(&mut unrelated).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", FIXTURE, "--nocapture"])
            .env("RUSTPY_TREE_RETIRE_FIXTURE", "parent")
            .env("RUSTPY_TREE_RETIRE_PID", &marker)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        ProcessTree::prepare(&mut command);
        let mut child = command.spawn().unwrap();
        let owner = ProcessTree::new(&mut child).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !marker.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        while !super::unix::exited_without_reap(owner.pid()).unwrap() {
            assert!(Instant::now() < deadline, "fixture leader did not exit");
            std::thread::sleep(Duration::from_millis(10));
        }
        let before = Instant::now();
        owner.request_force();
        assert!(before.elapsed() < Duration::from_secs(1));
        loop {
            if owner.poll(&mut child).unwrap().is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "retirement still pending");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !live(owner.pid()),
            "completion requires physical group retirement even with closed pipes"
        );
        assert!(owner.stamp().contains("reaped=true"));
        // A retired owner must never signal its numeric group again.
        owner.request_force();
        assert!(owner.poll(&mut child).unwrap().is_some());
        let unrelated_alive = !super::unix::exited_without_reap(unrelated_owner.pid()).unwrap();
        unrelated_owner.force(&mut unrelated);
        let _ = std::fs::remove_file(marker);
        let _ = std::fs::remove_file(unrelated_marker);
        assert!(
            unrelated_alive,
            "retirement must not signal another owned group"
        );
    }
    #[test]
    fn killed_but_running_and_uninterruptible_members_are_not_retired() {
        for state in ["R", "S", "D", "T"] {
            assert!(
                super::unix::running_member(&format!("7 (worker (name)) {state} 1 7 0"), 7)
                    .unwrap()
            );
        }
        for state in ["Z", "X", "x"] {
            assert!(!super::unix::running_member(&format!("7 (worker) {state} 1 7 0"), 7).unwrap());
        }
        assert!(!super::unix::running_member("8 (other) R 1 8 0", 7).unwrap());
        assert!(super::unix::running_member("malformed", 7).is_err());
    }
}
