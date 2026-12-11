//! `dev throttle-install`: puts the `throttle` binary of a release (tools/throttle, `.gitea/workflows/throttle-release.yml`) into
//! `<dev-targets>/throttle/bin/throttle`, the one place engineering-playbook's `heavy.sh` wrapper looks after `HEAVY_BIN` (its own name for it) and PATH.
//!
//! It downloads the asset for this OS and CPU and the release's `SHA256SUMS` from the user's own Gitea
//! (`PADDOCK_THROTTLE_RELEASES`, default `https://dev.decryptology.net/decryp7/paddock/releases/download`, then `throttle-v<version>/<file>`),
//! refuses a checksum that does not match (an `::error::` line, nothing installed), publishes the binary with an atomic rename and
//! records the version beside it (`<dev-targets>/throttle/VERSION`). A rerun of the same version that finds the binary unchanged
//! downloads nothing. The token (`PADDOCK_DEV_TOKEN`, else `GITHUB_TOKEN`, as `./dev` itself reads) reaches curl through a
//! private config file and is never printed. Nothing here touches `~/.cargo` or `~/.rustup`: the download is not a `cargo install`.

use crate::ci_setup_rust::sha256_file;
use crate::ci_tool::{NETWORK_ENV, ToolCall, tail};
use clap::Args;
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where the releases are (a test points it at a fake server).
pub const RELEASES_ENV: &str = "PADDOCK_THROTTLE_RELEASES";
/// The user's own Gitea.
pub const DEFAULT_RELEASES: &str = "https://dev.decryptology.net/decryp7/paddock/releases/download";

/// The releases URL: [`RELEASES_ENV`], else [`DEFAULT_RELEASES`]; the real default is refused under a test run (ER-14).
///
/// A small local guard: it should later move onto the shared `ci_server` seam of `fix/tests-never-reach-ci` (`under_test`, `check_with`),
/// which refuses the real Gitea host the same way; until that lands this file keeps its own marker list.
pub fn releases_base(env: &dyn Fn(&str) -> Option<String>) -> Result<String, String> {
    if let Some(v) = env(RELEASES_ENV).filter(|v| !v.is_empty()) {
        return Ok(v);
    }
    let under_test = cfg!(test)
        || ["PADDOCK_TEST_RUN", "NEXTEST_RUN_ID", "RUST_TEST_THREADS"]
            .iter()
            .any(|k| env(k).is_some());
    if under_test {
        return Err(format!(
            "a test reached the real releases server ({DEFAULT_RELEASES}): set {RELEASES_ENV} to a fake server; tests never reach a real service (ER-14)"
        ));
    }
    Ok(DEFAULT_RELEASES.to_string())
}

/// Arguments of `dev throttle-install`.
#[derive(Args, Debug)]
pub struct InstallArgs {
    /// The version to install (default: the version of this checkout's tools/throttle/Cargo.toml).
    #[arg(long)]
    pub version: Option<String>,
}

/// The Rust target the release has a binary for, from `std::env::consts` names; `Err` for any other machine.
pub fn target_of(os: &str, arch: &str) -> Result<&'static str, String> {
    match (os, arch) {
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        ("windows", "x86_64") => Ok("x86_64-pc-windows-msvc"),
        _ => Err(format!(
            "there is no throttle release for {os} on {arch} (macOS arm64, Linux x86_64 and arm64, Windows x86_64 have one)"
        )),
    }
}

/// The release asset of a version for a machine: `throttle-<version>-<target>` (`.exe` on Windows), as the release workflow names it.
pub fn asset_name(version: &str, os: &str, arch: &str) -> Result<String, String> {
    let exe = if os == "windows" { ".exe" } else { "" };
    Ok(format!("throttle-{version}-{}{exe}", target_of(os, arch)?))
}

/// The checksum `SHA256SUMS` (`<hex>  <file>` per line, `sha256sum`'s output) lists for `asset`.
pub fn find_sum(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hex, name) = l.trim_end_matches('\r').split_once(char::is_whitespace)?;
        (name.trim_start().trim_start_matches('*') == asset).then(|| hex.to_ascii_lowercase())
    })
}

/// The file name of the binary on a machine: `throttle.exe` on Windows.
pub fn bin_name(os: &str) -> &'static str {
    if os == "windows" { "throttle.exe" } else { "throttle" }
}

/// Whether `v` is a semantic version (`1.2.3`, `1.2.3-rc.1`): the only thing a release tag and a folder name are built from.
pub fn is_semver(v: &str) -> bool {
    let (core, pre) = v.split_once('-').map_or((v, None), |(c, p)| (c, Some(p)));
    let nums: Vec<&str> = core.split('.').collect();
    nums.len() == 3
        && nums.iter().all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        && pre.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'))
}

/// A releases base URL is `https`, or plain http on this machine's own loopback (a test's fake server): a token is never sent in the
/// clear to another host.
pub fn check_base(base: &str) -> Result<(), String> {
    if base.starts_with("https://") {
        return Ok(());
    }
    let host = base.strip_prefix("http://").map(|r| r.split(['/', ':']).next().unwrap_or(""));
    match host {
        Some("127.0.0.1" | "localhost") => Ok(()),
        Some(h) if h.starts_with("[") && base.starts_with("http://[::1]") => {
            let _ = h;
            Ok(())
        }
        _ => Err(format!(
            "{RELEASES_ENV}={base:?} is not an https URL (only a loopback address may be plain http)"
        )),
    }
}

/// Puts `new` at `bin` by rename. When the rename is refused and `bin` exists (Windows: a binary that runs cannot be replaced, but it can
/// be renamed), the old one is moved aside to `<bin>.old.<pid>` first and the new one renamed into place; the old one is removed
/// when it can be (a later run sweeps what is left). `rename` is the system's; a test's fake refuses the first call.
pub fn replace_binary(new: &Path, bin: &Path, rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>) -> std::io::Result<()> {
    match rename(new, bin) {
        Ok(()) => Ok(()),
        Err(first) if bin.exists() => {
            let old = bin.with_extension(format!("old.{}", std::process::id()));
            rename(bin, &old).map_err(|_| first)?;
            if let Err(e) = rename(new, bin) {
                let _ = rename(&old, bin);
                return Err(e);
            }
            let _ = std::fs::remove_file(&old);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// What `VERSION` records: the version, the binary's checksum and the asset it came from.
#[derive(Debug, PartialEq, Eq)]
pub struct Record {
    /// The installed version.
    pub version: String,
    /// The checksum of the installed binary.
    pub sha256: String,
    /// The release asset it came from.
    pub asset: String,
}

impl Record {
    fn format(&self) -> String {
        format!("{}\n{}\n{}\n", self.version, self.sha256, self.asset)
    }
    fn parse(text: &str) -> Option<Record> {
        let mut l = text.lines();
        Some(Record {
            version: l.next()?.to_string(),
            sha256: l.next()?.to_string(),
            asset: l.next()?.to_string(),
        })
    }
}

/// What a run did.
#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    /// The same version was there and unchanged: nothing was downloaded.
    AlreadyInstalled(PathBuf),
    /// Installed (downloaded, checked, renamed into place).
    Installed(PathBuf),
}

/// What one install needs; the machine's parts are arguments so a test can name them.
pub struct Install<'a> {
    /// `<dev-targets>/throttle`.
    pub dir: &'a Path,
    /// The version to install.
    pub version: &'a str,
    /// The releases' base URL.
    pub base: &'a str,
    /// `std::env::consts::OS`.
    pub os: &'a str,
    /// `std::env::consts::ARCH`.
    pub arch: &'a str,
    /// The read token, when there is one.
    pub token: Option<&'a str>,
    /// The caller's environment (curl gets the network variables).
    pub env: &'a HashMap<String, String>,
}

fn error(cause: &str, next: &str) -> String {
    format!("::error::throttle-install: {cause} Next step: {next}")
}

/// Writes `text` to a new file only its owner can read, with that mode from the start (never a moment with a wider one).
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)?.write_all(text.as_bytes())
}

/// Creates the work folder, readable by its owner only.
fn private_dir(path: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(path)
}

/// Removes the `.download.<pid>` folders of runs that are gone (killed before they cleaned up) and the binaries a Windows replace moved
/// aside; a folder of a running process stays. Best effort.
fn sweep(dir: &Path) {
    sweep_with(
        dir,
        &paddock_proc::ProcessId::recorded_presence,
        // conformance: pid-liveness — the process table alone is the point: the recorded start is what a clock step breaks; a reused pid only keeps a record up to a week
        &|pid| paddock_proc::presence(pid),
        cfg!(target_os = "linux"),
        // conformance: clock — edge read of the wall clock: the logic takes the time as an argument, a test passes its own
        std::time::SystemTime::now(),
    );
}

fn sweep_with(
    dir: &Path,
    recorded: &dyn Fn(u32, i64) -> paddock_proc::Presence,
    alive: &dyn Fn(u32) -> paddock_proc::Presence,
    linux: bool,
    now: std::time::SystemTime,
) {
    let now_ms = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    let Ok(read) = std::fs::read_dir(dir) else { return };
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix(".download.").and_then(|p| p.parse::<u32>().ok()) else {
            continue;
        };
        let written_ms = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        // NEW-owned-records P10: on Linux a recorded start that says gone while the pid runs may be a clock step: kept for a week.
        let clock_step_suspect = linux
            && alive(pid) != paddock_proc::Presence::Gone
            && now_ms.saturating_sub(written_ms) <= crate::tool_cache::FOREIGN_HOLD_MAX_AGE_MS;
        if pid != std::process::id() && recorded(pid, written_ms) == paddock_proc::Presence::Gone && !clock_step_suspect {
            let _ = crate::safe_remove::remove_under(dir, &e.path(), None);
        }
    }
    let bin = dir.join("bin");
    if let Ok(read) = std::fs::read_dir(&bin) {
        for e in read.flatten() {
            if e.file_name().to_string_lossy().contains(".old.") {
                let _ = crate::safe_remove::remove_under(&bin, &e.path(), None);
            }
        }
    }
}

/// The curl config that carries the download token, through the shared writer (`curl_config`).
fn token_config(token: &str) -> String {
    crate::curl_config::line("header", &format!("Authorization: token {token}"))
}

fn download(i: &Install, work: &Path, file: &str) -> Result<PathBuf, String> {
    let url = format!("{}/throttle-v{}/{file}", i.base.trim_end_matches('/'), i.version);
    let dest = work.join(file);
    let mut call = ToolCall::new("curl")
        .args(["-fsS", "--retry", "2", "--connect-timeout", "10", "--max-time", "300", "-o"])
        .args([dest.to_string_lossy().into_owned(), url.clone()])
        .pass(NETWORK_ENV.iter().copied())
        .timeout(Duration::from_secs(330));
    if let Some(t) = i.token {
        // The token goes in through a config file only this user reads (so no process list shows it) and is masked if curl echoes it.
        let cfg = work.join("curl.cfg");
        write_private(&cfg, &token_config(t)).map_err(|e| {
            error(
                &format!("cannot write {}: {e}.", cfg.display()),
                "make the dev-targets folder writable.",
            )
        })?;
        call = call.args(["-K".to_string(), cfg.to_string_lossy().into_owned()]).secret(t);
    }
    if i.base.starts_with("https://") {
        call = call.args(["--proto", "=https"]);
    }
    let ran = call.run(i.env, &mut std::io::sink());
    // The config, and with it the token, is gone as soon as curl has ended, whatever the outcome.
    let _ = std::fs::remove_file(work.join("curl.cfg"));
    let ran = ran.map_err(|e| error(&format!("cannot start curl ({e})."), "install curl."))?;
    if !ran.success {
        return Err(error(
            &format!("cannot download {url} ({}): {}", ran.how, tail(&ran.stderr, 3).trim()),
            "check that the tag exists and has this asset (throttle-release.yml), that PADDOCK_DEV_TOKEN can read the repository, and run it again.",
        ));
    }
    Ok(dest)
}

/// Installs, or finds the same version already installed. `Err` is the whole `::error::` line.
pub fn install(i: &Install) -> Result<Done, String> {
    let asset = asset_name(i.version, i.os, i.arch).map_err(|e| {
        error(
            &format!("{e}."),
            "build it from tools/throttle (`cargo install --path tools/throttle --locked --root <dir>`).",
        )
    })?;
    check_base(i.base).map_err(|e| error(&format!("{e}."), "use the repository's https release URL."))?;
    if !is_semver(i.version) {
        return Err(error(
            &format!("{:?} is not a version like 1.2.3.", i.version),
            "pass --version X.Y.Z.",
        ));
    }
    let bin = i.dir.join("bin").join(bin_name(i.os));
    let record_path = i.dir.join("VERSION");
    if let (Ok(text), true) = (std::fs::read_to_string(&record_path), bin.is_file())
        && let Some(r) = Record::parse(&text)
        && r.version == i.version
        && r.asset == asset
        && sha256_file(&bin).is_ok_and(|s| s == r.sha256)
    {
        return Ok(Done::AlreadyInstalled(bin));
    }
    sweep(i.dir);
    std::fs::create_dir_all(i.dir.join("bin")).map_err(|e| {
        error(
            &format!("cannot create {}: {e}.", i.dir.join("bin").display()),
            "make the dev-targets folder writable (PADDOCK_DEV_TARGETS).",
        )
    })?;
    let work = i.dir.join(format!(".download.{}", std::process::id()));
    private_dir(&work).map_err(|e| {
        error(
            &format!("cannot create {}: {e}.", work.display()),
            "make the dev-targets folder writable.",
        )
    })?;
    let result = (|| {
        let sums = download(i, &work, "SHA256SUMS")?;
        let sums = std::fs::read_to_string(&sums).map_err(|e| error(&format!("cannot read SHA256SUMS: {e}."), "run it again."))?;
        let want = find_sum(&sums, &asset).ok_or_else(|| {
            error(
                &format!("SHA256SUMS of throttle-v{} does not list {asset}.", i.version),
                "the release was built without this OS; check throttle-release.yml's matrix.",
            )
        })?;
        let file = download(i, &work, &asset)?;
        let got = sha256_file(&file).map_err(|e| error(&format!("cannot read the download: {e}."), "run it again."))?;
        if got != want {
            return Err(error(
                &format!("the downloaded {asset} has checksum {got}, SHA256SUMS says {want}: it is not installed."),
                "run it again; if it repeats, the release asset is damaged: request the tag again.",
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| error(&format!("cannot make it executable: {e}."), "run it again."))?;
        }
        // The verified file itself is renamed into place (same disk, a folder only this user reaches): what was hashed is what runs.
        replace_binary(&file, &bin, &|a, b| std::fs::rename(a, b)).map_err(|e| {
            error(
                &format!("cannot put throttle into {}: {e}.", bin.display()),
                "stop the throttle runs that use it (Windows) and run it again.",
            )
        })?;
        let rec = Record {
            version: i.version.to_string(),
            sha256: got,
            asset: asset.clone(),
        };
        paddock_env::write_atomic(&record_path, rec.format().as_bytes(), false)
            .map_err(|e| error(&format!("cannot record the version: {e}."), "run it again."))?;
        Ok(Done::Installed(bin.clone()))
    })();
    let _ = crate::safe_remove::remove_under(i.dir, &work, None);
    result
}

/// `dev throttle-install`, against the real machine.
pub fn command(a: &InstallArgs) -> Result<Report, CliError> {
    crate::heavy_cmd::deprecated_name("heavy-install", "throttle-install");
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("current folder: {e}")))?;
    let targets = crate::places::dev_targets(&cwd, &|k| env.get(k).cloned())?;
    let version = match &a.version {
        Some(v) => v.clone(),
        None => checkout_version(&cwd)?,
    };
    if !is_semver(&version) {
        return Err(CliError::failure(format!(
            "throttle-install: {version:?} is not a version like 1.2.3; pass --version X.Y.Z"
        )));
    }
    let base = releases_base(&|k| env.get(k).cloned()).map_err(CliError::failure)?;
    let token = env
        .get("PADDOCK_DEV_TOKEN")
        .or_else(|| env.get("GITHUB_TOKEN"))
        .filter(|t| !t.is_empty());
    let dir = targets.join("throttle");
    let done = install(&Install {
        dir: &dir,
        version: &version,
        base: &base,
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        token: token.map(String::as_str),
        env: &env,
    })
    .map_err(|line| {
        eprintln!("{line}");
        CliError::failure("throttle-install failed")
    })?;
    let (bin, what) = match done {
        Done::AlreadyInstalled(b) => (b, "already installed"),
        Done::Installed(b) => (b, "installed"),
    };
    Ok(Report::new(
        json!({ "ok": true, "version": version, "path": bin.display().to_string(), "result": what }),
        format!("throttle {version} {what}: {}\n", bin.display()),
    ))
}

/// The version in this checkout's `tools/throttle/Cargo.toml`.
fn checkout_version(from: &Path) -> Result<String, CliError> {
    let root = crate::worktree::git::git_at(from)
        .text(&["rev-parse", "--show-toplevel"])
        .map(|t| PathBuf::from(t.trim()))
        .map_err(|e| CliError::failure(format!("throttle-install: {e}; run it in a Paddock checkout or pass --version")))?;
    let text = std::fs::read_to_string(root.join("tools/throttle/Cargo.toml")).map_err(|e| {
        CliError::failure(format!(
            "throttle-install: cannot read tools/throttle/Cargo.toml ({e}); pass --version"
        ))
    })?;
    text.parse::<toml::Table>()
        .ok()
        .and_then(|t| t.get("package")?.get("version")?.as_str().map(str::to_string))
        .ok_or_else(|| CliError::failure("throttle-install: tools/throttle/Cargo.toml has no package version; pass --version"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_download_token_goes_through_the_shared_curl_writer() {
        assert_eq!(
            token_config("a\\b\"c"),
            crate::curl_config::line("header", "Authorization: token a\\b\"c")
        );
        assert_eq!(token_config("a\\b\"c"), "header = \"Authorization: token a\\\\b\\\"c\"\n");
    }

    use super::*;

    /// P10 (NEW-owned-records, E17): a `.download.<pid>` folder whose recorded start says gone while the pid runs is kept for a week
    /// and removed over it, on Linux only. Injected: recorded says gone, the plain look says running.
    #[test]
    fn a_download_folder_whose_recorded_start_says_gone_while_the_pid_runs_goes_only_over_a_week_on_linux() {
        let gone = |_: u32, _: i64| paddock_proc::Presence::Gone;
        let running = |_: u32| paddock_proc::Presence::Running;
        let day = Duration::from_secs(24 * 3600);
        let run = |age: Duration, linux: bool, alive: &dyn Fn(u32) -> paddock_proc::Presence| {
            let d = tempfile::tempdir().unwrap();
            let work = d.path().join(".download.4242");
            std::fs::create_dir(&work).unwrap();
            // The shared setter: a plain `File::open` of a folder is "Access is denied" on Windows (nightly 9727).
            paddock_testkit::file_time::set_folder_time(&work, std::time::SystemTime::now() - age);
            sweep_with(d.path(), &gone, alive, linux, std::time::SystemTime::now());
            work.exists()
        };
        assert!(run(6 * day, true, &running), "Linux, under a week: kept");
        assert!(!run(8 * day, true, &running), "Linux, over a week: removed");
        assert!(!run(6 * day, false, &running), "off Linux: the recorded start judges as before");
        assert!(
            !run(day, true, &|_| paddock_proc::Presence::Gone),
            "a pid really gone: removed at once"
        );
    }

    /// Positive control: the real server default is refused in a test run, the one a test names is used.
    #[test]
    fn the_real_releases_default_is_refused_under_a_test() {
        let err = releases_base(&|_| None).unwrap_err();
        assert!(err.contains(RELEASES_ENV) && err.contains("ER-14"), "{err}");
        let fake = |k: &str| (k == RELEASES_ENV).then(|| "http://127.0.0.1:9/r".to_string());
        assert_eq!(releases_base(&fake).unwrap(), "http://127.0.0.1:9/r");
        let empty = |k: &str| (k == RELEASES_ENV).then(String::new);
        assert!(
            releases_base(&empty).is_err(),
            "an empty variable falls back to the real default and is refused"
        );
    }

    #[test]
    fn versions_are_semver_and_only_loopback_may_be_plain_http() {
        for ok in ["0.2.0", "10.20.30", "1.0.0-rc.1"] {
            assert!(is_semver(ok), "{ok}");
        }
        for bad in [
            "",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "1.2.3+b",
            "../1.2.3",
            "1.2.x",
            "1.2.3-",
            "1.2.3/../x",
        ] {
            assert!(!is_semver(bad), "{bad}");
        }
        for ok in [
            "https://dev.decryptology.net/r",
            "http://127.0.0.1:9/r",
            "http://localhost:1",
            "http://[::1]:5/x",
        ] {
            assert!(check_base(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://dev.decryptology.net/r",
            "ftp://x",
            "http://127.0.0.1.evil.net/r",
            "dev.decryptology.net",
        ] {
            assert!(check_base(bad).is_err(), "{bad}");
        }
    }

    /// Windows: the name of the binary, and replacing one that is in use (its rename over is refused, but it can be renamed away).
    #[test]
    fn a_windows_binary_in_use_is_moved_aside_and_the_new_one_renamed_into_place() {
        assert_eq!(bin_name("windows"), "throttle.exe");
        assert_eq!(bin_name("linux"), "throttle");
        let d = tempfile::tempdir().unwrap();
        let (new, bin) = (d.path().join("new"), d.path().join("throttle.exe"));
        std::fs::write(&new, "new").unwrap();
        std::fs::write(&bin, "old").unwrap();
        // The first rename of anything onto `bin` is refused, as Windows does for a running program.
        let refused = std::cell::Cell::new(true);
        let rename = |a: &Path, b: &Path| {
            if b == bin && refused.replace(false) {
                return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
            }
            std::fs::rename(a, b)
        };
        replace_binary(&new, &bin, &rename).unwrap();
        assert_eq!(std::fs::read_to_string(&bin).unwrap(), "new");
        let left: Vec<String> = std::fs::read_dir(d.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["throttle.exe"], "the old one is removed when it can be: {left:?}");
        // When nothing can be renamed, the old binary is untouched and the error is the first one.
        std::fs::write(&new, "newer").unwrap();
        let never = |_: &Path, _: &Path| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(replace_binary(&new, &bin, &never).is_err());
        assert_eq!(std::fs::read_to_string(&bin).unwrap(), "new");
    }

    #[test]
    fn the_asset_of_each_supported_machine_and_the_checksum_line() {
        assert_eq!(
            asset_name("0.2.0", "macos", "aarch64").unwrap(),
            "throttle-0.2.0-aarch64-apple-darwin"
        );
        assert_eq!(
            asset_name("0.2.0", "linux", "x86_64").unwrap(),
            "throttle-0.2.0-x86_64-unknown-linux-gnu"
        );
        assert_eq!(
            asset_name("0.2.0", "linux", "aarch64").unwrap(),
            "throttle-0.2.0-aarch64-unknown-linux-gnu"
        );
        assert_eq!(
            asset_name("0.2.0", "windows", "x86_64").unwrap(),
            "throttle-0.2.0-x86_64-pc-windows-msvc.exe"
        );
        assert!(asset_name("0.2.0", "freebsd", "x86_64").is_err());
        let sums = "AB12  throttle-0.2.0-a\r\ncd34 *throttle-0.2.0-b\n";
        assert_eq!(find_sum(sums, "throttle-0.2.0-a").as_deref(), Some("ab12"));
        assert_eq!(find_sum(sums, "throttle-0.2.0-b").as_deref(), Some("cd34"));
        assert_eq!(find_sum(sums, "throttle-0.2.0-c"), None);
        assert_eq!(
            Record::parse(
                &Record {
                    version: "1".into(),
                    sha256: "x".into(),
                    asset: "a".into()
                }
                .format()
            )
            .unwrap()
            .version,
            "1"
        );
    }
}
