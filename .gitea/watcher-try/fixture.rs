// Trial only, never lands: the tests nextest runs with and without the program around them.
#![cfg(test)]
use std::io::Write;
use std::time::Duration;
#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryInformationJobObject(job: *const u8, class: i32, out: *mut u8, len: u32, ret: *mut u32) -> i32;
    fn SetConsoleCtrlHandler(h: *const u8, add: i32) -> i32;
}
fn out(name: &str, text: String) {
    std::fs::write(std::path::Path::new(&std::env::var_os("TRY_DIR").unwrap()).join(name), text).unwrap();
}
#[test] fn code_pass() { println!("to stdout"); eprintln!("to stderr"); }
#[test] fn code_panic() { panic!("a failure"); }
#[test] fn code_exit_7() { std::process::exit(7) }
#[test] fn code_exit_minus_1() { std::process::exit(-1) }
#[test] fn code_abort() { std::process::abort() }
#[test] fn code_access_violation() { unsafe { std::ptr::null_mut::<u32>().write_volatile(1) } }
#[test] fn code_stack_overflow() { fn f(n: u64) -> u64 { let a = std::hint::black_box([n; 512]); f(n + 1) + a[3] } println!("{}", f(1)); }
#[test] fn seen_args_and_env() {
    println!("args {:?}", std::env::args().skip(1).collect::<Vec<_>>());
    println!("exe {:?}", std::env::args().next());
    println!("cwd {:?}", std::env::current_dir().unwrap());
    let mut v: Vec<_> = std::env::vars().filter(|(k, _)| !["NEXTEST_RUN_ID", "NEXTEST_ATTEMPT_ID"].contains(&k.as_str())).collect();
    v.sort();
    for (k, val) in v { let h = val.bytes().fold(5381u64, |h, b| h.wrapping_mul(33) ^ u64::from(b)); println!("env {k} {h:x}"); }
}
// 20 MB to stdout and 5 MB to stderr, with bytes that are no text among them.
#[test] fn seen_large_output() {
    let (mut o, mut e) = (std::io::stdout().lock(), std::io::stderr().lock());
    for n in 0..200_000u32 {
        writeln!(o, "{n:08} {}", "x".repeat(90)).unwrap();
        if n % 4 == 0 { writeln!(e, "{n:08} {}", "e".repeat(90)).unwrap(); }
    }
    o.write_all(b"\xff\xfe raw \x80\r\n no newline at the end").unwrap();
}
#[test] fn seen_leak() { helper("sleeper_3s", true); }
fn helper(which: &str, inherit: bool) -> u32 {
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args([which, "--ignored", "--nocapture"]);
    if !inherit { c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()); }
    c.spawn().unwrap().id()
}
#[test] #[ignore] fn sleeper_3s() { std::thread::sleep(Duration::from_secs(3)); }
#[test] #[ignore] fn sleeper_long() { out("child.pid", std::process::id().to_string()); std::thread::sleep(Duration::from_secs(400)); }
fn hang() { helper("sleeper_long", false); out("test.pid", std::process::id().to_string()); std::thread::sleep(Duration::from_secs(400)); }
#[test] fn hang_plain() { hang() }
#[test] fn hang_that_ignores_ctrl_c() { unsafe { SetConsoleCtrlHandler(std::ptr::null(), 1) }; hang() }
// Is this process in nextest's job (its one limit is BREAKAWAY_OK, 0x800), and how many processes are?
fn job(name: &str) {
    std::thread::sleep(Duration::from_millis(100));
    let (mut limits, mut list) = ([0u64; 8], [0u64; 260]);
    let a = unsafe { QueryInformationJobObject(std::ptr::null(), 2, limits.as_mut_ptr().cast(), 64, std::ptr::null_mut()) };
    let b = unsafe { QueryInformationJobObject(std::ptr::null(), 3, list.as_mut_ptr().cast(), 260 * 8, std::ptr::null_mut()) };
    out(name, format!("limits {a} {:#x} processes {b} {}\n", limits[2] as u32, list[0] as u32));
}
