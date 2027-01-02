//! Opens a web address in the person's browser, or a folder in the file manager, and says when that did not work: the one place of the
//! family that does it.
//!
//! macOS' `open` and Linux' `xdg-open` get the address as one argument, never through a shell; on Windows it is the system's own call,
//! because `explorer` ends with an error also when it worked. No test calls [`open`]: it would open the browser of whoever works here.

#[cfg(unix)]
use crate::open::{Invocation, Os, opener_program};
use crate::path::Result;
use paddock_commands::CommandError;
#[cfg(unix)]
use std::ffi::OsStr;
use std::path::Path;
#[cfg(unix)]
use std::time::Duration;

/// The longest address that is opened, in bytes.
pub const MAX_LEN: usize = 2048;

/// So long the opener may take to say how it went. On some Linux desktops `xdg-open` runs as long as the browser, so there one that still
/// runs has started something.
#[cfg(unix)]
const ANSWER: Duration = Duration::from_secs(5);

/// The address as it is, when it may be opened: http or https with a host, at most [`MAX_LEN`] bytes, no spaces or control characters.
///
/// # Errors
/// It may not, and why. The address itself is not in the message.
pub fn check(address: &str) -> Result<&str> {
    let bad = |why: &str| {
        Err(
            CommandError::invalid(format!("this web address cannot be opened ({why})"))
                .field("url"),
        )
    };
    if address.is_empty() || address.len() > MAX_LEN {
        return bad("empty or too long");
    }
    if address.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return bad("it has spaces or control characters");
    }
    let Some((scheme, rest)) = address.split_once("://") else {
        return bad("it is no web address");
    };
    if !["http", "https"]
        .iter()
        .any(|s| scheme.eq_ignore_ascii_case(s))
    {
        return bad("only http and https addresses are opened");
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.rsplit('@').next().is_none_or(str::is_empty) {
        return bad("it names no host");
    }
    Ok(address)
}

/// Opens `address` ([`check`]) in the browser. It waits up to 5 seconds for the system's answer, so nobody calls it on the thread of a
/// window.
///
/// # Errors
/// The address may not be opened, or the system did not open it, and why. The address itself is not in the message.
pub fn open(address: &str) -> Result<()> {
    let address = check(address)?;
    #[cfg(unix)]
    let opened = run(command(Os::CURRENT, address), ANSWER, Os::CURRENT);
    #[cfg(windows)]
    let opened = native::open(address);
    opened.map_err(CommandError::io)
}

/// Opens a page of the Windows settings, such as `ms-settings:taskbar`.
///
/// # Errors
/// It is no such page, Windows did not open it, and why, or this is another system.
pub fn open_settings(page: &str) -> Result<()> {
    if !page.starts_with("ms-settings:") {
        return Err(CommandError::invalid("this is no page of the settings"));
    }
    #[cfg(windows)]
    let opened = native::open(page).map_err(CommandError::io);
    #[cfg(unix)]
    let opened = Err(CommandError::unavailable("only Windows has such pages"));
    opened
}

/// Opens `folder` in the file manager. It waits like [`open`].
///
/// # Errors
/// It is no folder that is there, or the system did not open it, and why.
pub fn open_folder(folder: &Path) -> Result<()> {
    let bad = |why: &str| Err(CommandError::invalid(why.to_string()).field("folder"));
    // A path from nowhere could be read as an option of the opener.
    if !folder.is_absolute() {
        return bad("only the whole path of a folder is opened");
    }
    match paddock_env::there(folder.metadata()) {
        // A file would be run or shown by its program, and so would a folder that macOS takes for a program.
        paddock_env::There::Yes(meta) if meta.is_dir() && !is_program(folder) => {}
        paddock_env::There::Yes(_) => return bad("this is no folder"),
        paddock_env::There::No => return bad("this folder is not there"),
        paddock_env::There::NotKnown(e) => return Err(CommandError::io(e.to_string())),
    }
    #[cfg(unix)]
    let opened = run(command(Os::CURRENT, folder), ANSWER, Os::CURRENT);
    #[cfg(windows)]
    let opened = crate::open::tool_path(crate::open::Os::CURRENT, folder)
        .map_err(|e| e.to_string())
        .and_then(|folder| native::open(as_a_folder(folder)));
    opened.map_err(CommandError::io)
}

/// The folder with a separator at its end, so that it can only mean a folder. Windows takes the name of a file here too, and its page
/// doesn't say what becomes of `C:\logs` beside a `C:\logs.exe`:
/// <https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shellexecutew> (read on 2 January 2027).
#[cfg(any(windows, test))]
fn as_a_folder(folder: std::path::PathBuf) -> std::ffi::OsString {
    let mut text = folder.into_os_string();
    if !text.as_encoded_bytes().ends_with(b"\\") {
        text.push("\\");
    }
    text
}

fn is_program(folder: &Path) -> bool {
    folder
        .extension()
        .is_some_and(|ending| ending.eq_ignore_ascii_case("app"))
}

#[cfg(unix)]
fn command(os: Os, what: impl AsRef<OsStr>) -> std::process::Command {
    Invocation::new(opener_program(os), [what.as_ref().to_os_string()]).command()
}

/// Runs the opener and hears whether it worked. What it started stays when this program ends.
#[cfg(unix)]
fn run(
    mut cmd: std::process::Command,
    patience: Duration,
    os: Os,
) -> std::result::Result<(), String> {
    use paddock_proc::{DetachError, DetachedEnv, spawn_detached};
    use std::process::Stdio;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let program = cmd.get_program().to_string_lossy().into_owned();
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let env = DetachedEnv::Session("the browser belongs to the person's session");
    let mut child = spawn_detached(&mut cmd, env).map_err(|e| match e {
        DetachError::Spawn { source, .. } if source.kind() == std::io::ErrorKind::NotFound => {
            format!("{program} is not installed")
        }
        e => e.to_string(),
    })?;
    let not_known =
        |why: &dyn std::fmt::Display| format!("it is not known whether {program} worked: {why}");
    let (tell, told) = channel();
    std::thread::Builder::new()
        .name("paddock-browser".into())
        .spawn(move || {
            // Nobody listens any more once it took longer than the patience.
            let Err(late) = tell.send(child.wait()) else {
                return;
            };
            match late.0 {
                Ok(status) if status.success() => log::info!("the opener has ended"),
                Ok(status) => log::warn!("the opener ended late with {status}; whether the address was opened is not known"),
                Err(e) => log::warn!("how the opener ended is not known: {e}"),
            }
        })
        .map_err(|e| not_known(&e))?;
    // clock: matter — an opener that still runs has started something, and the caller goes on
    match told.recv_timeout(patience) {
        Ok(Ok(status)) if status.success() => Ok(()),
        // xdg-open's number for "a tool that is needed was not found".
        Ok(Ok(status)) if status.code() == Some(3) && program == "xdg-open" => {
            Err("no program that opens it was found".into())
        }
        Ok(Ok(status)) => Err(format!("{program} ended with {status}")),
        Ok(Err(e)) => Err(not_known(&e)),
        Err(RecvTimeoutError::Timeout) => {
            if os == Os::Linux {
                log::info!("{program} still runs, so it has started something");
                return Ok(());
            }
            Err(not_known(&"it gave no answer"))
        }
        Err(e) => Err(not_known(&e)),
    }
}

/// Native glue: one call that only a real desktop runs, reviewed by hand.
#[cfg(windows)]
#[allow(unsafe_code)]
mod native {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    /// Has Windows open `target` with the program that is registered for it.
    pub(super) fn open(target: impl AsRef<std::ffi::OsStr>) -> Result<(), String> {
        let target = HSTRING::from(target.as_ref());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            // The call is over when it returns, and an error comes back instead of a window of its own.
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: w!("open"),
            lpFile: PCWSTR(target.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: the pointers in `info` outlive the call, and COM is given back only when this call got it.
        unsafe {
            // Some of what opens an address needs COM. A thread that has it in another way keeps that.
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let opened = ShellExecuteExW(&mut info).map_err(|e| e.to_string());
            if com.is_ok() {
                CoUninitialize();
            }
            opened
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_are_opened() {
        for ok in [
            "https://example.org",
            "HTTP://localhost:8080/x?y=1#z",
            "https://user@example.org/",
        ] {
            assert_eq!(check(ok).unwrap(), ok);
        }
        let long = format!("https://example.org/{}", "a".repeat(MAX_LEN));
        for bad in [
            "",
            "example.org",
            "--help",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:someone@example.org",
            "ms-settings:taskbar",
            "https://",
            "https:///x",
            "https://user@/x",
            "https:example.org",
            "https://example.org/a b",
            "https://example.org/\n",
            &long,
        ] {
            let e = check(bad).unwrap_err();
            assert_eq!(e.code, paddock_commands::ErrorCode::Invalid, "{bad:?}");
            assert!(bad.is_empty() || !e.message.contains(bad), "{}", e.message);
        }
    }

    /// Only what is refused before anything opens.
    #[test]
    fn only_pages_of_the_settings_are_opened_as_such() {
        for bad in ["https://example.org", "calc.exe", ""] {
            let e = open_settings(bad).unwrap_err();
            assert_eq!(e.code, paddock_commands::ErrorCode::Invalid, "{bad:?}");
        }
    }

    /// Only what is refused before anything opens.
    #[test]
    fn only_a_folder_that_is_there_is_opened_as_such() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let (file, program) = (dir.path().join("a.txt"), dir.path().join("X.App"));
        std::fs::write(&file, "x").unwrap();
        std::fs::create_dir(&program).unwrap();
        for (bad, why) in [
            (&*file, "this is no folder"),
            (&*program, "this is no folder"),
            (&*dir.path().join("gone"), "this folder is not there"),
            (Path::new("-R"), "only the whole path of a folder is opened"),
        ] {
            assert_eq!(open_folder(bad).unwrap_err().message, why, "{bad:?}");
        }
    }

    #[test]
    fn what_windows_opens_says_that_it_is_a_folder() {
        for (folder, handed) in [
            (r"C:\App\logs", r"C:\App\logs\"),
            (r"C:\App\logs\", r"C:\App\logs\"),
            (r"C:\", r"C:\"),
            (r"\\server\share", r"\\server\share\"),
        ] {
            assert_eq!(as_a_folder(folder.into()), handed);
        }
    }

    #[cfg(unix)]
    mod opener {
        use super::super::*;
        use paddock_testkit::HANG_GUARD;
        use paddock_testkit::wait::wait_until;

        fn script(text: &str) -> std::process::Command {
            let mut cmd = paddock_proc::command("/bin/sh");
            cmd.args(["-c", text]);
            cmd
        }

        #[test]
        fn the_address_is_one_argument_of_the_systems_opener() {
            let address = "https://example.org/?q=a&b=$(x);y";
            for (os, program) in [(Os::Mac, "open"), (Os::Linux, "xdg-open")] {
                let cmd = command(os, address);
                assert_eq!(cmd.get_program(), program);
                assert_eq!(cmd.get_args().collect::<Vec<_>>(), [address]);
            }
        }

        #[test]
        fn an_opener_that_fails_is_an_error() {
            assert_eq!(run(script("exit 0"), HANG_GUARD, Os::Linux), Ok(()));
            let e = run(script("exit 4"), HANG_GUARD, Os::Linux).unwrap_err();
            assert_eq!(e, "/bin/sh ended with exit status: 4");
            let none = paddock_proc::command("paddock-no-such-opener");
            assert_eq!(
                run(none, HANG_GUARD, Os::Linux),
                Err("paddock-no-such-opener is not installed".into())
            );
        }

        /// xdg-open tries the browsers that it knows and ends with 3 when there is none.
        #[test]
        fn a_linux_without_a_browser_is_said() {
            let dir = paddock_testkit::private_tempdir().unwrap();
            paddock_testkit::exe::write_program(
                dir.path().join("xdg-open"),
                b"#!/bin/sh\nexit 3\n",
            )
            .unwrap();
            let mut cmd = command(Os::Linux, "https://example.org");
            cmd.env("PATH", dir.path());
            assert_eq!(
                run(cmd, HANG_GUARD, Os::Linux),
                Err("no program that opens it was found".into())
            );
        }

        /// On some Linux desktops xdg-open is the browser's parent. It goes on, and nobody waits for it. macOS' open never is, so there no
        /// answer is no success.
        #[test]
        fn an_opener_that_goes_on_has_opened_something_on_linux_only() {
            for os in [Os::Linux, Os::Mac] {
                let dir = paddock_testkit::private_tempdir().unwrap();
                let at = |name: &str| dir.path().join(name);
                let mut cmd = script("until [ -e \"$GO\" ]; do sleep 0.05; done; : > \"$ENDED\"");
                cmd.env("GO", at("go")).env("ENDED", at("ended"));
                let opened = run(cmd, Duration::from_millis(50), os);
                assert!(!at("ended").try_exists().unwrap());
                std::fs::write(at("go"), "").unwrap();
                wait_until("it was left alone", || at("ended").try_exists().unwrap());
                match os {
                    Os::Linux => assert_eq!(opened, Ok(())),
                    _ => assert!(opened.unwrap_err().ends_with("it gave no answer")),
                }
            }
        }
    }
}
