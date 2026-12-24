//! Trial only, never lands: starts nextest on a console of its own without a window, waits until the files named exist, then ends it.
//! Usage: drive <ctrl-c|kill|none> <ready file>... -- <program> <arguments>...
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::time::{Duration, Instant};
#[link(name = "kernel32")]
unsafe extern "system" {
    fn FreeConsole() -> i32;
    fn AttachConsole(pid: u32) -> i32;
    fn SetConsoleCtrlHandler(h: *const u8, add: i32) -> i32;
    fn GenerateConsoleCtrlEvent(event: u32, group: u32) -> i32;
}
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cut = args.iter().position(|a| a == "--").unwrap();
    let (how, ready, cmd) = (args[0].as_str(), &args[1..cut], &args[cut + 1..]);
    // A parent can hand on "ignore Ctrl-C"; a person's console does not.
    unsafe { SetConsoleCtrlHandler(std::ptr::null(), 0) };
    let mut c = std::process::Command::new(&cmd[0]).args(&cmd[1..]).creation_flags(0x0800_0000).spawn().unwrap();
    let from = Instant::now();
    while !ready.iter().all(|f| Path::new(f).exists()) {
        assert!(from.elapsed() < Duration::from_secs(60), "not ready");
        assert!(c.try_wait().unwrap().is_none(), "nextest ended before the test was up");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let at = Instant::now();
    match how {
        "ctrl-c" => unsafe {
            FreeConsole();
            let a = AttachConsole(c.id());
            SetConsoleCtrlHandler(std::ptr::null(), 1);
            let g = GenerateConsoleCtrlEvent(0, 0);
            FreeConsole();
            if a == 0 || g == 0 { std::process::exit(90) }
        },
        "kill" => c.kill().unwrap(),
        _ => {}
    }
    let s = loop {
        if let Some(s) = c.try_wait().unwrap() { break s; }
        if at.elapsed() > Duration::from_secs(60) { std::process::exit(91) }
        std::thread::sleep(Duration::from_millis(20));
    };
    // The exit code of this program is nextest's; the time goes into a file, since the console is gone.
    std::fs::write(std::env::var_os("DRIVE_OUT").unwrap(), format!("nextest ended after {} ms, exit {:?}", at.elapsed().as_millis(), s.code())).unwrap();
}
