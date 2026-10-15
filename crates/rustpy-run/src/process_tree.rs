//! A live run owns its process group/job until descendants are killed and the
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
            #[cfg(windows)]
            job,
        })
    }
    pub(crate) fn for_pty(child: &mut (dyn portable_pty::Child + Send + Sync)) -> io::Result<Self> {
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
            #[cfg(windows)]
            job,
        })
    }
    pub(crate) fn stamp(&self) -> String {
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
    pub(crate) fn pid(&self) -> u32 {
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
        let status = child.wait()?;
        self.reaped.store(true, Ordering::Release);
        Ok(Some(status))
    }
    pub(crate) fn poll_pty(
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
        let status = child.wait()?;
        self.reaped.store(true, Ordering::Release);
        Ok(Some(status))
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
    pub(crate) fn mark_interrupt(&self) {
        self.interrupted.store(true, Ordering::Release);
    }
    /// Force-stop descendants and reap the leader; safe to call repeatedly.
    pub fn force(&self, child: &mut Child) {
        self.stopping.store(true, Ordering::Release);
        if matches!(self.poll(child), Ok(Some(_))) {
            return;
        }
        if self.reaped.load(Ordering::Acquire) {
            return;
        }
        self.terminate_tree();
        let _ = child.kill();
        let _ = child.wait();
        self.reaped.store(true, Ordering::Release);
    }
    pub(crate) fn force_pty(&self, child: &mut (dyn portable_pty::Child + Send + Sync)) {
        self.stopping.store(true, Ordering::Release);
        if matches!(self.poll_pty(child), Ok(Some(_))) {
            return;
        }
        if self.reaped.load(Ordering::Acquire) {
            return;
        }
        self.terminate_tree();
        let _ = child.kill();
        let _ = child.wait();
        self.reaped.store(true, Ordering::Release);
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
                CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First,
                Thread32Next,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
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
