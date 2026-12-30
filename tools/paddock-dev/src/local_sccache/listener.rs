//! Who listens on a port of this machine: the process, its command line, and whether a process of its own runs below it. A server is stopped
//! by this answer, so whatever can't be told is `None` (nothing is then ours), or "busy" for the children (ER-33).
//!
//! Linux reads `/proc`, because an image need not have `lsof` or `ps`; macOS has no `/proc` and has both. Windows is not asked.

use std::path::Path;

/// The process that listens on `port`; `None` when nobody does or it cannot be told.
pub(super) fn listener_pid(port: u16) -> Option<String> {
    if cfg!(target_os = "linux") {
        return known(holder(Path::new("/proc"), port))?.map(|pid| pid.to_string());
    }
    let out = tool_output("lsof", &["-nP".into(), format!("-iTCP:{port}"), "-sTCP:LISTEN".into(), "-t".into()])?;
    out.lines().next().map(|l| l.trim().to_string()).filter(|p| !p.is_empty())
}

/// The command line of the process that listens on `port`, its words joined by spaces.
pub(super) fn listener_command(port: u16) -> Option<String> {
    let pid = listener_pid(port)?;
    if cfg!(target_os = "linux") {
        return known(command_line(Path::new("/proc"), &pid)).filter(|c| !c.is_empty());
    }
    tool_output("ps", &["-o".into(), "command=".into(), "-p".into(), pid]).map(|c| c.trim().to_string())
}

/// Whether a process runs below the listener: a compiler the server started for a build that goes through it. A server is never stopped on
/// a guess: when it cannot be told, it is taken as busy.
pub(super) fn listener_has_children(port: u16) -> bool {
    super::probe::listener_id(port)
        .and_then(paddock_proc::descendants_of)
        .is_none_or(|below| !below.is_empty())
}

/// An answer, or a line in the log that says why there is none.
fn known<T, E: std::fmt::Display>(look: Result<T, E>) -> Option<T> {
    crate::log_text::or_warn(look, "local-sccache: which program listens is not known")
}

/// The process below `proc` that holds a listening socket on `port`, the one with the lowest number when several share it. `Ok(None)`: nobody
/// listens there. A holder that no readable process shows is an error, never "nobody".
fn holder(proc: &Path, port: u16) -> Result<Option<u32>, String> {
    let mut inodes = Vec::new();
    for (table, must) in [("net/tcp", true), ("net/tcp6", false)] {
        let file = proc.join(table);
        match std::fs::read_to_string(&file) {
            Ok(text) => inodes.extend(listening(&text, port).map_err(|line| format!("{} has an unknown line: {line}", file.display()))?),
            // A machine without IPv6 has no such table.
            Err(e) if !must && e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", file.display())),
        }
    }
    if inodes.is_empty() {
        return Ok(None);
    }
    let sockets: Vec<String> = inodes.iter().map(|inode| format!("socket:[{inode}]")).collect();
    let mut pids = Vec::new();
    for entry in std::fs::read_dir(proc).map_err(|e| format!("{}: {e}", proc.display()))? {
        let name = entry.map_err(|e| format!("{}: {e}", proc.display()))?.file_name();
        pids.extend(name.to_str().and_then(|n| n.parse::<u32>().ok()));
    }
    pids.sort_unstable();
    let (mut closed, mut first) = (0, None);
    for pid in pids {
        match holds(&proc.join(pid.to_string()).join("fd"), &sockets) {
            Ok(true) => return Ok(Some(pid)),
            Ok(false) => {}
            // Gone since the listing: it holds nothing any more.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                closed += 1;
                first.get_or_insert_with(|| format!(", the first is {pid}: {e}"));
            }
        }
    }
    let first = first.unwrap_or_default();
    Err(format!(
        "no process shows the socket that listens on port {port}; the open files of {closed} processes cannot be read{first}"
    ))
}

/// The sockets that listen on `port`, from the text of `/proc/net/tcp` or `tcp6` (proc_pid_net(5)): the local address ends in `:<port in hex>`,
/// the state `0A` is LISTEN, the tenth column is the inode. A line that has not this form is the error.
fn listening(table: &str, port: u16) -> Result<Vec<u64>, &str> {
    let mut found = Vec::new();
    for line in table.lines().skip(1).filter(|l| !l.trim().is_empty()) {
        let columns: Vec<&str> = line.split_whitespace().collect();
        let read = || {
            let local = u16::from_str_radix(columns.get(1)?.rsplit_once(':')?.1, 16).ok()?;
            Some((local, *columns.get(3)?, columns.get(9)?.parse::<u64>().ok()?))
        };
        let (local, state, inode) = read().ok_or(line)?;
        if local == port && state == "0A" {
            found.push(inode);
        }
    }
    Ok(found)
}

/// Whether one of the open files in the folder `fd` is one of `sockets`.
fn holds(fd: &Path, sockets: &[String]) -> std::io::Result<bool> {
    for entry in std::fs::read_dir(fd)? {
        match std::fs::read_link(entry?.path()) {
            Ok(target) if target.to_str().is_some_and(|t| sockets.iter().any(|s| s == t)) => return Ok(true),
            Ok(_) => {}
            // Closed since the listing.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

/// The words of `<proc>/<pid>/cmdline`, which end in a zero byte each, joined by spaces as `ps` shows them.
fn command_line(proc: &Path, pid: &str) -> Result<String, String> {
    let file = proc.join(pid).join("cmdline");
    let said = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    let bytes = std::fs::read(&file).map_err(|e| said(&e))?;
    let text = String::from_utf8(bytes).map_err(|e| said(&e))?;
    Ok(text.replace('\0', " ").trim().to_string())
}

/// One read-only look at the machine: a program's standard output, `None` when it could not run, failed or came only in part (Windows too).
fn tool_output(program: &str, args: &[String]) -> Option<String> {
    if cfg!(windows) {
        return None;
    }
    let mut cmd = paddock_proc::command(program);
    cmd.args(args);
    let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::hang_guarded().max_output(64 * 1024));
    known(out.map_err(|e| format!("{program}: {e}"))).and_then(|o| answer_of(&o))
}

/// What a look printed when it ended well; a part of it is no answer, and the log says so.
fn answer_of(out: &paddock_proc::Output) -> Option<String> {
    if !out.success() {
        return None;
    }
    known(out.stdout().text())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines as Linux 6 writes them. Port 4226 is 0x1082: listening on IPv4, a connection of the same port, and another port.
    const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
        \x20  0: 0100007F:1082 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 5001 1 0000000000000000 100 0 0 10 0\n\
        \x20  1: 0100007F:1082 0100007F:C350 01 00000000:00000000 00:00000000 00000000     0        0 5002 1 0000000000000000 20 4 30 10 -1\n\
        \x20  2: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 5003 1 0000000000000000 100 0 0 10 0\n";

    #[test]
    fn only_a_listening_socket_of_the_port_counts_and_an_unknown_line_is_no_answer() {
        assert_eq!(listening(TCP, 4226), Ok(vec![5001]));
        assert_eq!(listening(TCP, 22), Ok(vec![5003]));
        assert_eq!(listening(TCP, 50_000), Ok(vec![]), "the other end of a connection");
        let six = "header\n 0: 00000000000000000000000001000000:1082 00000000000000000000000000000000:0000 0A 0:0 0:0 0 0 0 5004 1\n";
        assert_eq!(listening(six, 4226), Ok(vec![5004]));
        assert_eq!(
            listening("header\n 0: 0100007F:1082 00000000:0000 0A", 4226),
            Err(" 0: 0100007F:1082 00000000:0000 0A")
        );
    }

    /// A folder of the test's own that stands for `/proc`.
    #[cfg(unix)]
    #[test]
    fn the_holder_is_found_by_its_open_socket_and_what_cannot_be_told_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let proc = dir.path();
        assert!(holder(proc, 4226).unwrap_err().contains("net/tcp"), "no table at all");
        std::fs::create_dir(proc.join("net")).unwrap();
        std::fs::write(proc.join("net/tcp"), TCP).unwrap();
        assert_eq!(holder(proc, 4227), Ok(None), "nobody listens, and no IPv6 table is no fault");
        assert!(holder(proc, 4226).unwrap_err().contains("no process shows the socket"));
        // One whose open files cannot be listed may be the one: it is named with the reason.
        std::fs::create_dir(proc.join("8")).unwrap();
        std::fs::write(proc.join("8/fd"), "").unwrap();
        let why = holder(proc, 4226).unwrap_err();
        assert!(why.contains("of 1 processes cannot be read, the first is 8: "), "{why}");
        for (pid, socket) in [("9", 5003), ("30", 5001), ("7", 5002), ("200", 5001)] {
            let fd = proc.join(pid).join("fd");
            std::fs::create_dir_all(&fd).unwrap();
            std::os::unix::fs::symlink("/dev/null", fd.join("0")).unwrap();
            std::os::unix::fs::symlink(format!("socket:[{socket}]"), fd.join("3")).unwrap();
        }
        assert_eq!(holder(proc, 4226), Ok(Some(30)), "the lowest of the two that hold it");
        std::fs::write(proc.join("30/cmdline"), "/bin/sh\0-c\0sleep 30 & wait\0").unwrap();
        assert_eq!(command_line(proc, "30").as_deref(), Ok("/bin/sh -c sleep 30 & wait"));
        assert!(command_line(proc, "9").unwrap_err().contains("cmdline"));
    }

    /// Who listens, and with which program: a server is ended when that is ours, so a part is no answer.
    #[test]
    fn a_look_that_came_only_in_part_names_nobody() {
        use paddock_proc::{Outcome, Output};
        let look = |code, how: fn(Output) -> Output| answer_of(&how(Output::fake(Outcome::fake_exit(code), "123", "")));
        assert_eq!(look(0, |o| o).as_deref(), Some("123"));
        assert_eq!(look(0, Output::cut_stderr).as_deref(), Some("123"));
        for how in [Output::cut_stdout, Output::held] {
            assert_eq!(look(0, how), None);
        }
        for how in [|o| o, Output::cut_stdout, Output::cut_stderr, Output::held] {
            assert_eq!(look(1, how), None);
        }
    }
}
