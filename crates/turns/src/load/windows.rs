//! Count even a child that finishes between samples. A job with no limits accounts for the
//! measuring process and the commands it starts, including those that have already exited.
use super::Times;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JobObjectBasicAccountingInformation, QueryInformationJobObject,
};
use windows_sys::Win32::System::Threading::{GetActiveProcessorGroupCount, GetCurrentProcess, GetSystemTimes};

fn attach() -> Option<OwnedHandle> {
    // SAFETY: no name, attributes, limits or inherited handle. Take ownership of the new handle once.
    // GetSystemTimes covers only one processor group. Do not compare that with a whole job.
    #[allow(unsafe_code)]
    unsafe {
        if GetActiveProcessorGroupCount() != 1 {
            return None;
        }
        let handle = CreateJobObjectW(null(), null());
        if handle.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(handle);
        (AssignProcessToJobObject(handle, GetCurrentProcess()) != 0).then_some(job)
    }
}

pub(super) fn sample() -> Option<Times> {
    // A process stays in the job for its lifetime. Reuse it for a second measurement.
    static JOB: OnceLock<Option<OwnedHandle>> = OnceLock::new();
    let job = JOB.get_or_init(attach).as_ref()?;
    let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
    let mut own = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    // SAFETY: the job handle remains open, the output types and size match the requested records.
    #[allow(unsafe_code)]
    unsafe {
        if GetSystemTimes(&mut idle, &mut kernel, &mut user) == 0
            || QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut own).cast(),
                std::mem::size_of_val(&own) as u32,
                null_mut(),
            ) == 0
        {
            return None;
        }
    }
    let ticks = |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    Some(Times {
        idle: ticks(idle),
        kernel: ticks(kernel),
        user: ticks(user),
        own: u64::try_from(own.TotalUserTime.checked_add(own.TotalKernelTime)?).ok()?,
    })
}
