use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

#[link(name = "kernel32")]
extern "system" {
    fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> RawHandle;
    fn AssignProcessToJobObject(job: RawHandle, process: RawHandle) -> i32;
    fn TerminateJobObject(job: RawHandle, exit_code: u32) -> i32;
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

    pub(crate) fn terminate(&self, exit_code: u32) -> bool {
        unsafe { TerminateJobObject(self.0.as_raw_handle(), exit_code) != 0 }
    }
}
