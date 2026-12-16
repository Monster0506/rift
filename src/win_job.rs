use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> RawHandle;
    fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
    fn TerminateJobObject(job: RawHandle, exit_code: u32) -> i32;
    #[cfg(feature = "terminal_emulation")]
    fn SetInformationJobObject(job: RawHandle, class: i32, info: *const c_void, len: u32) -> i32;
}

#[derive(Debug)]
pub(crate) struct ProcessJob(OwnedHandle);

impl ProcessJob {
    pub(crate) fn contain(process: RawHandle) -> Option<Self> {
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return None;
        }
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let assigned = unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) };
        (assigned != 0).then_some(Self(job))
    }

    #[cfg(feature = "terminal_emulation")]
    pub(crate) fn kill_on_close(&self) -> bool {
        const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;
        let info = ExtendedLimitInformation {
            basic: BasicLimitInformation {
                limit_flags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                ..BasicLimitInformation::default()
            },
            ..ExtendedLimitInformation::default()
        };
        let len = u32::try_from(std::mem::size_of::<ExtendedLimitInformation>()).unwrap_or(0);
        unsafe {
            SetInformationJobObject(
                self.0.as_raw_handle(),
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                std::ptr::from_ref(&info).cast(),
                len,
            ) != 0
        }
    }

    pub(crate) fn terminate(&self, exit_code: u32) -> bool {
        unsafe { TerminateJobObject(self.0.as_raw_handle(), exit_code) != 0 }
    }
}

#[cfg(feature = "terminal_emulation")]
#[repr(C)]
#[derive(Default)]
struct BasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[cfg(feature = "terminal_emulation")]
#[repr(C)]
#[derive(Default)]
struct ExtendedLimitInformation {
    basic: BasicLimitInformation,
    io_info: [u64; 6],
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}
