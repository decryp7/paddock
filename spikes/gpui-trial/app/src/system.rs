//! The few facts and calls each system has its own way for: memory, the graphics adapter, a message without a window of ours.

use gpui::Window;

/// What draws a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub name: String,
    pub driver: String,
    /// The processor draws in place of a graphics card.
    pub software: Option<bool>,
}

pub fn adapter(window: &Window) -> Adapter {
    match window.gpu_specs() {
        Some(g) => Adapter {
            driver: format!("{} {}", g.driver_name, g.driver_info).trim().to_string(),
            // Windows' own stand-in for a graphics card does not call itself software.
            software: Some(g.is_software_emulated || g.device_name == "Microsoft Basic Render Driver"),
            name: g.device_name,
        },
        // GPUI's macOS part answers nothing here.
        None => Adapter {
            name: "not reported by this system".into(),
            driver: "not reported by this system".into(),
            software: None,
        },
    }
}

/// The memory this process holds, in bytes.
#[cfg(windows)]
pub fn memory() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // SAFETY: the structure is ours and has the size told beside it.
    (unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, size) } != 0).then_some(c.WorkingSetSize as u64)
}

/// The memory this process holds, in bytes: `VmRSS` of `/proc/self/status`, where the container may have no `ps`.
#[cfg(target_os = "linux")]
pub fn memory() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?;
    Some(kb * 1024)
}

/// The memory this process holds, in bytes.
#[cfg(not(any(windows, target_os = "linux")))]
pub fn memory() -> Option<u64> {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().parse::<u64>().ok()? * 1024)
}

/// Tells the user something when we have no window to say it in.
#[cfg(windows)]
pub fn message(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both texts end with a zero and live until the box is closed.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
}

/// Tells the user something when we have no window to say it in: here on the terminal and in the log.
#[cfg(not(windows))]
pub fn message(title: &str, text: &str) {
    eprintln!("{title}: {text}");
}
