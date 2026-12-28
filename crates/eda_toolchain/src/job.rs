//! A group of processes that ends as one.

use std::io;

#[cfg(windows)]
pub(crate) use windows::Job;

#[cfg(unix)]
pub(crate) use unix::Job;

#[cfg(windows)]
mod windows {
    use super::io;
    use std::ffi::c_void;
    use std::os::windows::io::RawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
    };

    pub(crate) struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}
    // SAFETY: as above; the kernel serialises operations on the job.
    unsafe impl Sync for Job {}

    impl Job {
        pub(crate) fn new() -> io::Result<Self> {
            // SAFETY: both arguments may be null.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Self(handle);
            // SAFETY: the structure is plain data and zero is valid for every field.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            // The second flag makes a crashing simulation exit at once instead of waiting behind
            // the Windows error reporting dialog.
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
            // SAFETY: `limits` matches the information class and outlives the call.
            let set = unsafe {
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast::<c_void>(),
                    size_of_val(&limits) as u32,
                )
            };
            if set == 0 { Err(io::Error::last_os_error()) } else { Ok(job) }
        }

        /// The process starts suspended. Otherwise `make` could launch a compiler before it is
        /// assigned to the job, and that compiler would survive a cancellation.
        pub(crate) fn prepare(command: &mut tokio::process::Command) {
            command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        }

        pub(crate) fn adopt(&self, child: &tokio::process::Child) -> io::Result<()> {
            let (Some(handle), Some(id)) = (child.raw_handle(), child.id()) else {
                return Err(io::Error::other("the process has already ended"));
            };
            let handle: RawHandle = handle;
            // SAFETY: `child` keeps its process handle open for the duration of the call.
            if unsafe { AssignProcessToJobObject(self.0, handle) } == 0 {
                return Err(io::Error::last_os_error());
            }
            resume(id)
        }

        pub(crate) fn terminate(&self) {
            // SAFETY: the handle is open until drop. Failure means there is nothing left to end.
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: closed exactly once. As the last handle this ends every member process.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// `std` does not expose the main thread's handle, so it is looked up by process id.
    fn resume(process: u32) -> io::Result<()> {
        // SAFETY: takes no pointers.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: plain data; `dwSize` is set as the API requires.
        let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut resumed = false;
        // SAFETY: `snapshot` is open and `entry` is writable and correctly sized.
        let mut more = unsafe { Thread32First(snapshot, &raw mut entry) } != 0;
        while more {
            if entry.th32OwnerProcessID == process {
                // SAFETY: a null result is handled; the handle is closed below.
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
                if !thread.is_null() {
                    // SAFETY: `thread` is open with the right it needs.
                    unsafe {
                        resumed |= ResumeThread(thread) != u32::MAX;
                        CloseHandle(thread);
                    }
                }
            }
            // SAFETY: as for `Thread32First`.
            more = unsafe { Thread32Next(snapshot, &raw mut entry) } != 0;
        }
        // SAFETY: closed exactly once.
        unsafe { CloseHandle(snapshot) };
        if resumed { Ok(()) } else { Err(io::Error::other("could not resume the new process")) }
    }
}

#[cfg(unix)]
mod unix {
    use super::io;
    use std::sync::atomic::{AtomicI32, Ordering};

    /// A process group. Weaker than a Windows job: a member can leave with `setsid`.
    pub(crate) struct Job(AtomicI32);

    impl Job {
        pub(crate) fn new() -> io::Result<Self> {
            Ok(Self(AtomicI32::new(0)))
        }

        pub(crate) fn prepare(command: &mut tokio::process::Command) {
            command.process_group(0);
        }

        pub(crate) fn adopt(&self, child: &tokio::process::Child) -> io::Result<()> {
            let id = child.id().ok_or_else(|| io::Error::other("the process has already ended"))?;
            self.0.store(id as i32, Ordering::Release);
            Ok(())
        }

        pub(crate) fn terminate(&self) {
            let group = self.0.swap(0, Ordering::AcqRel);
            if group > 0 {
                // SAFETY: takes no pointers. A group that is already gone gives an error to ignore.
                unsafe { libc::killpg(group, libc::SIGKILL) };
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            self.terminate();
        }
    }
}
