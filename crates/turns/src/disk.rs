use std::path::Path;

/// Available space in GiB on the disk of a folder, when known.
pub fn free(folder: &Path) -> Option<f64> {
    Some(bytes(folder)? as f64 / 1_073_741_824.)
}

#[cfg(not(windows))]
fn bytes(folder: &Path) -> Option<u64> {
    let table = std::process::Command::new("df").arg("-Pk").arg(folder).output().ok()?;
    table.status.success().then_some(())?;
    available(&String::from_utf8_lossy(&table.stdout))
}

#[cfg(not(windows))]
fn available(table: &str) -> Option<u64> {
    // A device name or mount point may contain spaces. The number before the capacity percentage
    // is the space available to this user.
    let mut fields = table.lines().nth(1)?.split_whitespace();
    let mut previous: Option<u64> = None;
    for field in &mut fields {
        if field.strip_suffix('%').is_some_and(|n| n.parse::<i64>().is_ok()) {
            return previous?.checked_mul(1024);
        }
        previous = field.parse::<u64>().ok();
    }
    None
}

#[cfg(windows)]
fn bytes(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let folder: Vec<_> = folder.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0;
    // SAFETY: the path is terminated, available lives through the call and the other outputs are optional.
    #[allow(unsafe_code)]
    let success = unsafe { GetDiskFreeSpaceExW(folder.as_ptr(), &mut available, null_mut(), null_mut()) };
    (success != 0).then_some(available)
}

#[cfg(all(test, not(windows)))]
#[test]
fn disk_names_can_contain_spaces() {
    assert_eq!(available("header\n/dev/a b 300 200 100 67% /a b\n"), Some(102400));
    assert_eq!(available("header\n/dev/a 30 20 NaN 67% /\n"), None);
    assert_eq!(available("header\n/dev/a 30 20 18446744073709551615 67% /\n"), None);
}
