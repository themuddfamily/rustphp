//! ConPTY implements portable-pty's interfaces with suspended child creation.
//! The child cannot execute until ProcessTree assigns its kill-on-close job.
use portable_pty::{Child, ChildKiller, ExitStatus, MasterPty, PtySize};
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle},
    },
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        Console::{COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole},
        Pipes::CreatePipe,
        Threading::{
            CREATE_NEW_PROCESS_GROUP, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
            DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
            INFINITE, InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
            PROCESS_INFORMATION, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
            WaitForSingleObject,
        },
    },
};
pub(crate) struct Parts {
    pub child: Box<dyn Child + Send + Sync>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub master: Box<dyn MasterPty + Send>,
}
struct Console {
    handle: HPCON,
    closed: AtomicBool,
}
unsafe impl Send for Console {}
unsafe impl Sync for Console {}
impl Console {
    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            unsafe {
                ClosePseudoConsole(self.handle);
            }
        }
    }
}
impl Drop for Console {
    fn drop(&mut self) {
        self.close();
    }
}
#[derive(Debug)]
struct Process {
    handle: OwnedHandle,
    pid: u32,
}
struct NativeChild {
    process: Arc<Process>,
    console: Arc<Console>,
}
impl std::fmt::Debug for NativeChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnedConPtyChild")
            .field("pid", &self.process.pid)
            .finish()
    }
}
#[derive(Debug)]
struct Killer(Arc<Process>);
impl ChildKiller for Killer {
    fn kill(&mut self) -> io::Result<()> {
        terminate(&self.0)
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Self(self.0.clone()))
    }
}
fn terminate(process: &Process) -> io::Result<()> {
    if unsafe { TerminateProcess(process.handle.as_raw_handle(), 137) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
impl Drop for NativeChild {
    fn drop(&mut self) {
        if !matches!(self.try_wait(), Ok(Some(_))) {
            let _ = terminate(&self.process);
            let _ = self.wait();
        }
        self.console.close();
    }
}

impl ChildKiller for NativeChild {
    fn kill(&mut self) -> io::Result<()> {
        terminate(&self.process)
    }
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(Killer(self.process.clone()))
    }
}
impl Child for NativeChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let result = unsafe { WaitForSingleObject(self.process.handle.as_raw_handle(), 0) };
        if result == WAIT_TIMEOUT {
            return Ok(None);
        }
        if result != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0;
        if unsafe { GetExitCodeProcess(self.process.handle.as_raw_handle(), &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(ExitStatus::with_exit_code(code)))
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        if unsafe { WaitForSingleObject(self.process.handle.as_raw_handle(), INFINITE) }
            != WAIT_OBJECT_0
        {
            return Err(io::Error::last_os_error());
        }
        let status = self
            .try_wait()?
            .ok_or_else(|| io::Error::other("ConPTY child did not exit"))?;
        self.console.close();
        Ok(status)
    }
    fn process_id(&self) -> Option<u32> {
        Some(self.process.pid)
    }
    fn as_raw_handle(&self) -> Option<RawHandle> {
        Some(self.process.handle.as_raw_handle())
    }
}
struct NativeMaster {
    console: Arc<Console>,
    reader: File,
    writer: Mutex<Option<File>>,
    size: Mutex<PtySize>,
}
impl MasterPty for NativeMaster {
    fn resize(&self, size: PtySize) -> anyhow::Result<()> {
        let result = unsafe {
            ResizePseudoConsole(
                self.console.handle,
                COORD {
                    X: size.cols.min(i16::MAX as u16) as i16,
                    Y: size.rows.min(i16::MAX as u16) as i16,
                },
            )
        };
        anyhow::ensure!(result >= 0, "Cannot resize ConPTY ({result:#x})");
        *self
            .size
            .lock()
            .map_err(|_| anyhow::anyhow!("ConPTY size lock"))? = size;
        Ok(())
    }
    fn get_size(&self) -> anyhow::Result<PtySize> {
        Ok(*self
            .size
            .lock()
            .map_err(|_| anyhow::anyhow!("ConPTY size lock"))?)
    }
    fn try_clone_reader(&self) -> anyhow::Result<Box<dyn Read + Send>> {
        Ok(Box::new(self.reader.try_clone()?))
    }
    fn take_writer(&self) -> anyhow::Result<Box<dyn Write + Send>> {
        Ok(Box::new(
            self.writer
                .lock()
                .map_err(|_| anyhow::anyhow!("ConPTY writer lock"))?
                .take()
                .ok_or_else(|| anyhow::anyhow!("ConPTY writer already taken"))?,
        ))
    }
}
struct Attributes {
    storage: Vec<usize>,
    initialized: bool,
}
impl Attributes {
    fn pointer(&mut self) -> windows_sys::Win32::System::Threading::LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr().cast()
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        if self.initialized {
            unsafe {
                DeleteProcThreadAttributeList(self.pointer());
            }
        }
    }
}
fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}
/// Quote each argument using the same backslash/quote rules as Command on Windows.
fn quote(value: &OsStr) -> Vec<u16> {
    let source = value.encode_wide().collect::<Vec<_>>();
    let mut out = vec![b'"' as u16];
    let mut slashes = 0;
    for value in source {
        if value == b'\\' as u16 {
            slashes += 1;
        } else {
            if value == b'"' as u16 {
                out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2 + 1));
            } else {
                out.extend(std::iter::repeat_n(b'\\' as u16, slashes));
            }
            slashes = 0;
            out.push(value);
        }
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    out.push(b'"' as u16);
    out
}
fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    })
}
pub(crate) fn spawn(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    inherit: bool,
) -> anyhow::Result<Parts> {
    let valid = |value: &OsStr| !value.encode_wide().any(|unit| unit == 0);
    anyhow::ensure!(
        valid(program.as_os_str())
            && valid(cwd.as_os_str())
            && args.iter().all(|arg| valid(OsStr::new(arg))),
        "Process arguments contain NUL"
    );
    anyhow::ensure!(
        env.iter().all(|(key, value)| !key.is_empty()
            && !key.contains('=')
            && valid(OsStr::new(key))
            && valid(OsStr::new(value))),
        "Invalid process environment entry"
    );
    let (input_read, input_write) = pipe()?;
    let (output_read, output_write) = pipe()?;
    let mut console = 0;
    let result = unsafe {
        CreatePseudoConsole(
            COORD { X: 120, Y: 24 },
            input_read.as_raw_handle(),
            output_write.as_raw_handle(),
            0,
            &mut console,
        )
    };
    anyhow::ensure!(result >= 0, "Cannot create ConPTY ({result:#x})");
    let console = Arc::new(Console {
        handle: console,
        closed: AtomicBool::new(false),
    });
    drop(input_read);
    drop(output_write);
    let mut size = 0;
    unsafe {
        InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
    }
    let mut attributes = Attributes {
        storage: vec![0; (size + std::mem::size_of::<usize>() - 1) / std::mem::size_of::<usize>()],
        initialized: false,
    };
    if unsafe { InitializeProcThreadAttributeList(attributes.pointer(), 1, 0, &mut size) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    attributes.initialized = true;
    if unsafe {
        UpdateProcThreadAttribute(
            attributes.pointer(),
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            console.handle as *const _,
            std::mem::size_of::<HPCON>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = std::mem::size_of_val(&startup) as u32;
    startup.lpAttributeList = attributes.pointer();
    let program = crate::process::resolve_program(program);
    let application = wide(program.as_os_str());
    let cwd = wide(cwd.as_os_str());
    let mut command_line = quote(program.as_os_str());
    for arg in args {
        command_line.push(b' ' as u16);
        command_line.extend(quote(OsStr::new(arg)));
    }
    command_line.push(0);
    anyhow::ensure!(
        command_line.len() <= 32767,
        "Windows command line exceeds 32767 UTF-16 units"
    );
    let mut environment = BTreeMap::<String, (OsString, OsString)>::new();
    if inherit {
        for (key, value) in std::env::vars_os() {
            environment.insert(key.to_string_lossy().to_uppercase(), (key, value));
        }
    }
    for (key, value) in env {
        environment.insert(key.to_uppercase(), (key.into(), value.into()));
    }
    environment.insert("TERM".into(), ("TERM".into(), "xterm-256color".into()));
    environment.insert("COLORTERM".into(), ("COLORTERM".into(), "truecolor".into()));
    let mut block = Vec::new();
    for (_, (key, value)) in environment {
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    if block.len() == 1 {
        block.push(0);
    }
    let mut information: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe {
        CreateProcessW(
            application.as_ptr(),
            command_line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_UNICODE_ENVIRONMENT
                | CREATE_SUSPENDED
                | CREATE_NEW_PROCESS_GROUP,
            block.as_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut information,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let process = Arc::new(Process {
        handle: unsafe { OwnedHandle::from_raw_handle(information.hProcess) },
        pid: information.dwProcessId,
    });
    let _thread = unsafe { OwnedHandle::from_raw_handle(information.hThread) };
    let child = Box::new(NativeChild {
        process,
        console: console.clone(),
    });
    let reader = File::from(output_read);
    let writer = File::from(input_write);
    let master = Box::new(NativeMaster {
        console,
        reader,
        writer: Mutex::new(Some(writer)),
        size: Mutex::new(PtySize {
            cols: 120,
            rows: 24,
            pixel_width: 0,
            pixel_height: 0,
        }),
    });
    Ok(Parts {
        child,
        reader: master.try_clone_reader()?,
        writer: master.take_writer()?,
        master,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_argument_quoting_retains_spaces_quotes_and_trailing_slashes() {
        assert_eq!(quote(OsStr::new("a\"b")), vec![34, 97, 92, 34, 98, 34]);
        assert_eq!(quote(OsStr::new("a\\")), vec![34, 97, 92, 92, 34]);
        assert_eq!(
            String::from_utf16(&quote(OsStr::new("a b"))).unwrap(),
            "\"a b\""
        );
    }
}
