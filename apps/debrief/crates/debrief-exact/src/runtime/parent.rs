//! Who started this process.

/// The number of the process that started this one. `None`: the system doesn't say.
#[cfg(unix)]
pub fn parent() -> Option<u32> {
    Some(std::os::unix::process::parent_id())
}

/// The number of the process that started this one. `None`: the system doesn't say.
#[cfg(windows)]
pub fn parent() -> Option<u32> {
    #[link(name = "ntdll")]
    extern "system" {
        fn NtQueryInformationProcess(process: isize, class: u32, to: *mut usize, bytes: u32, written: *mut u32) -> i32;
    }
    // `PROCESS_BASIC_INFORMATION`: six fields of a word each, the parent's number last.
    let (mut fields, mut written) = ([0usize; 6], 0);
    let bytes = size_of_val(&fields) as u32;
    // SAFETY: -1 is this process, 0 the basic information, and the buffer has the size that is named.
    let status = unsafe { NtQueryInformationProcess(-1, 0, fields.as_mut_ptr(), bytes, &mut written) };
    (status >= 0 && written == bytes).then(|| u32::try_from(fields[5]).ok()).flatten()
}

#[cfg(test)]
mod tests {
    /// The test runner starts this process: the number is not our own, and it names one.
    #[test]
    fn somebody_started_us() {
        let parent = super::parent().expect("every system here says it");
        assert!(parent != 0 && parent != std::process::id(), "{parent}");
    }
}
