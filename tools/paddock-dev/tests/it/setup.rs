//! `./dev setup` (ER-62): a new or moved development PC is made ready by configuration alone. Tests use the testkit's fake Gitea
//! (`paddock_testkit::ci_server::serve`), a temporary HOME and a temporary folder for the worktree root (ER-14, ER-45: never the real
//! HOME, repository or server). The machine's other effects (hooks, probes) are counted fakes.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::http::Http;
use paddock_dev::setup::{Keys, Machine, Options, fetch_variables, run};
use paddock_dev::wait::CurlHttp;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const TOKEN: &str = "tok-fake-1";
const SECRET: &str = "SECRETVALUE-abc123-never-printed";
const KEY_ID: &str = "KEYIDVALUE-xyz789";
const LIST: &str = "/api/v1/repos/o/r/actions/variables";
const VARS: &str = r#"[
 {"name":"PADDOCK_SCCACHE_S3_ENDPOINT","data":"http://s3.invalid:9000"},
 {"name":"PADDOCK_SCCACHE_S3_BUCKET","data":"bucket-x"},
 {"name":"PADDOCK_SCCACHE_REDIS_ENDPOINT","data":"redis://:pw@redis.invalid:1"},
 {"name":"UNRELATED","data":"1"}]"#;

struct Fake {
    server: String,
    token: String,
    keys: Option<(String, String)>,
    worktree_root: Option<PathBuf>,
    /// Why git can't say which worktree root is set.
    unread: Option<&'static str>,
    hooks: bool,
    probe_err: Option<String>,
    calls: HashMap<&'static str, u32>,
}

impl Fake {
    fn new(server: &str) -> Fake {
        Fake {
            server: server.to_string(),
            token: TOKEN.to_string(),
            keys: Some((KEY_ID.to_string(), SECRET.to_string())),
            worktree_root: None,
            unread: None,
            hooks: false,
            probe_err: None,
            calls: HashMap::new(),
        }
    }
    fn n(&self, k: &'static str) -> u32 {
        self.calls.get(k).copied().unwrap_or(0)
    }
    fn bump(&mut self, k: &'static str) {
        *self.calls.entry(k).or_insert(0) += 1;
    }
}

impl Machine for Fake {
    fn variables(&mut self) -> Result<Vec<(String, String)>, String> {
        self.bump("variables");
        let mut http = CurlHttp;
        fetch_variables(&mut http as &mut dyn Http, &self.server, "o/r", &self.token)
    }
    fn keys(&mut self) -> Result<Option<Keys>, String> {
        self.bump("keys");
        Ok(self.keys.clone().map(|(id, secret)| Keys { id, secret }))
    }
    fn worktree_root(&self) -> Result<Option<PathBuf>, String> {
        match self.unread {
            Some(why) => Err(why.into()),
            None => Ok(self.worktree_root.clone()),
        }
    }
    fn set_worktree_root(&mut self, root: &Path) -> Result<(), String> {
        self.bump("set_worktree_root");
        self.worktree_root = Some(root.to_path_buf());
        Ok(())
    }
    fn ask_dev_targets(&mut self) -> Option<PathBuf> {
        None
    }
    fn hooks_installed(&self) -> bool {
        self.hooks
    }
    fn install_hooks(&mut self) -> Result<(), String> {
        self.bump("install_hooks");
        self.hooks = true;
        Ok(())
    }
    fn probe_s3(&mut self, _env: &HashMap<String, String>) -> Result<String, String> {
        self.probe_err.clone().map_or(Ok("the store answers".into()), Err)
    }
    fn disk_check(&mut self, dir: &Path) -> Result<String, String> {
        Ok(format!("disk ok on {}", dir.display()))
    }
    fn load(&mut self) -> Result<String, String> {
        Ok("load ok".into())
    }
}

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Home {
        Home {
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn env(&self) -> HashMap<String, String> {
        HashMap::from([("HOME".to_string(), self.dir.path().join("home").display().to_string())])
    }
    fn file(&self) -> PathBuf {
        self.dir.path().join("home/.config/paddock/sccache-s3.env")
    }
    fn targets(&self) -> PathBuf {
        let d = self.dir.path().join("dev-targets");
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn opts(&self, check: bool) -> Options {
        Options {
            check,
            dev_targets: Some(self.targets()),
        }
    }
}

fn gitea() -> paddock_testkit::ci_server::Fake {
    paddock_testkit::ci_server::serve(TOKEN, &[(LIST, VARS)])
}

#[test]
fn the_site_variables_and_the_keys_are_written_with_mode_600() {
    let g = gitea();
    let home = Home::new();
    let mut m = Fake::new(g.url());
    let out = run(&home.opts(false), &home.env(), &mut m).unwrap();
    assert!(out.ok, "{}", out.text);
    let text = std::fs::read_to_string(home.file()).unwrap();
    assert!(text.contains("PADDOCK_SCCACHE_S3_ENDPOINT=http://s3.invalid:9000"), "{text}");
    assert!(text.contains("PADDOCK_SCCACHE_S3_BUCKET=bucket-x"), "{text}");
    assert!(text.contains(&format!("AWS_ACCESS_KEY_ID={KEY_ID}")) && text.contains(&format!("AWS_SECRET_ACCESS_KEY={SECRET}")));
    // Only the settings the local tools read from the file; a variable that may hold a password and an unrelated one stay out.
    assert!(!text.contains("REDIS") && !text.contains("UNRELATED"), "{text}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(home.file()).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // The settings were asked for with the token, from the repository the caller named.
    assert!(
        g.requests()
            .iter()
            .all(|l| l.starts_with("GET /api/v1/repos/o/r/actions/variables")),
        "{:?}",
        g.requests()
    );
    assert_eq!((m.n("set_worktree_root"), m.n("install_hooks")), (1, 1));
    assert_eq!(m.worktree_root, Some(home.targets().join("wt")));
}

/// The key file is written whole, so one that cannot be read as text stops the command: nothing of the person's is lost.
#[test]
fn a_key_file_that_cannot_be_read_is_left_as_it_is() {
    let g = gitea();
    let home = Home::new();
    let theirs = b"export THEIRS=\xff\n";
    std::fs::create_dir_all(home.file().parent().unwrap()).unwrap();
    std::fs::write(home.file(), theirs).unwrap();
    let mut m = Fake::new(g.url());
    let Err(refused) = run(&home.opts(false), &home.env(), &mut m) else {
        panic!("the file was taken for an empty one")
    };
    assert!(
        refused.message.contains("cannot be read") && refused.message.contains("nothing is written"),
        "{}",
        refused.message
    );
    assert_eq!(std::fs::read(home.file()).unwrap(), theirs);
}

#[test]
fn what_the_file_already_holds_is_kept() {
    let g = gitea();
    let home = Home::new();
    std::fs::create_dir_all(home.file().parent().unwrap()).unwrap();
    std::fs::write(
        home.file(),
        "# mine\nexport AWS_ACCESS_KEY_ID=OLDID\nAWS_SECRET_ACCESS_KEY=OLDSECRET\nPADDOCK_SCCACHE_S3_ENDPOINT=http://old.invalid:1\nEXTRA=kept value\n",
    )
    .unwrap();
    let mut m = Fake::new(g.url());
    let out = run(&home.opts(false), &home.env(), &mut m).unwrap();
    assert!(out.ok, "{}", out.text);
    let text = std::fs::read_to_string(home.file()).unwrap();
    for kept in [
        "# mine",
        "export AWS_ACCESS_KEY_ID=OLDID",
        "AWS_SECRET_ACCESS_KEY=OLDSECRET",
        "EXTRA=kept value",
    ] {
        assert!(text.lines().any(|l| l == kept), "{kept} lost: {text}");
    }
    assert!(
        text.contains("PADDOCK_SCCACHE_S3_ENDPOINT=http://s3.invalid:9000") && !text.contains("old.invalid"),
        "{text}"
    );
    // Keys that are there are not asked for again.
    assert_eq!(m.n("keys"), 0);
}

#[test]
fn a_key_never_reaches_the_output_or_a_debug_print() {
    let g = gitea();
    let home = Home::new();
    let mut m = Fake::new(g.url());
    let out = run(&home.opts(false), &home.env(), &mut m).unwrap();
    for shown in [
        out.text.clone(),
        format!(
            "{:?}",
            Keys {
                id: KEY_ID.into(),
                secret: SECRET.into()
            }
        ),
    ] {
        assert!(!shown.contains(SECRET) && !shown.contains(KEY_ID), "a key was shown: {shown}");
    }
}

#[test]
fn a_second_run_changes_nothing_and_says_already_set() {
    let g = gitea();
    let home = Home::new();
    let mut m = Fake::new(g.url());
    run(&home.opts(false), &home.env(), &mut m).unwrap();
    let first = std::fs::read(home.file()).unwrap();
    let out = run(&home.opts(false), &home.env(), &mut m).unwrap();
    assert!(out.ok, "{}", out.text);
    assert_eq!(std::fs::read(home.file()).unwrap(), first);
    assert_eq!(
        (m.n("keys"), m.n("set_worktree_root"), m.n("install_hooks")),
        (1, 1, 1),
        "a second run acted"
    );
    for item in ["site settings", "S3 keys", "key file mode", "worktree root", "git hooks"] {
        assert!(
            out.text.lines().any(|l| l.starts_with("already set") && l.contains(item)),
            "`{item}` is not `already set`:\n{}",
            out.text
        );
    }
    assert!(
        !out.text.lines().any(|l| l.starts_with("set ") || l.starts_with("MISSING")),
        "{}",
        out.text
    );
}

#[test]
fn a_worktree_root_that_git_cannot_read_is_not_written_over() {
    let g = gitea();
    let home = Home::new();
    let mut m = Fake::new(g.url());
    m.unread = Some("bad config line 8");
    let out = run(&home.opts(false), &home.env(), &mut m).unwrap();
    assert!(!out.ok && out.text.contains("bad config line 8"), "{}", out.text);
    assert_eq!(m.n("set_worktree_root"), 0);
}

#[test]
fn check_writes_nothing_and_names_the_next_step_of_each_missing_item() {
    let g = gitea();
    let home = Home::new();
    let mut m = Fake::new(g.url());
    let out = run(&home.opts(true), &home.env(), &mut m).unwrap();
    assert!(!out.ok);
    assert!(!home.file().try_exists().unwrap(), "--check wrote the key file");
    assert_eq!((m.n("keys"), m.n("set_worktree_root"), m.n("install_hooks")), (0, 0, 0));
    assert!(m.worktree_root.is_none() && !m.hooks);
    assert!(!home.dir.path().join("home").try_exists().unwrap(), "--check made a folder");
    for item in ["site settings", "S3 keys", "worktree root", "git hooks"] {
        assert!(
            out.text.lines().any(|l| l.starts_with("MISSING") && l.contains(item)),
            "{item}:\n{}",
            out.text
        );
    }
    assert!(out.text.contains("next step: ./dev setup"), "{}", out.text);
}

#[test]
fn check_on_a_ready_machine_passes() {
    let g = gitea();
    let home = Home::new();
    let mut m = Fake::new(g.url());
    run(&home.opts(false), &home.env(), &mut m).unwrap();
    let out = run(&home.opts(true), &home.env(), &mut m).unwrap();
    assert!(out.ok, "{}", out.text);
}

#[cfg(unix)]
#[test]
fn a_key_file_others_can_read_is_made_private() {
    use std::os::unix::fs::PermissionsExt;
    let g = gitea();
    let home = Home::new();
    run(&home.opts(false), &home.env(), &mut Fake::new(g.url())).unwrap();
    std::fs::set_permissions(home.file(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = run(&home.opts(true), &home.env(), &mut Fake::new(g.url())).unwrap();
    assert!(
        !out.ok && out.text.lines().any(|l| l.starts_with("MISSING") && l.contains("key file mode")),
        "{}",
        out.text
    );
    let out = run(&home.opts(false), &home.env(), &mut Fake::new(g.url())).unwrap();
    assert!(out.ok, "{}", out.text);
    assert_eq!(std::fs::metadata(home.file()).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn an_unreadable_api_is_a_clear_error_and_nothing_is_written() {
    let g = gitea();
    let home = Home::new();
    // A token the server refuses.
    let mut m = Fake::new(g.url());
    m.token = "wrong".into();
    let e = run(&home.opts(false), &home.env(), &mut m).expect_err("a refused token is an error");
    let shown = format!("{} {}", e.message, e.hint);
    assert!(shown.contains("variables") && shown.contains("GITEA_TOKEN"), "{shown}");
    assert!(!shown.contains("wrong") && !shown.contains(TOKEN), "the token was shown: {shown}");
    // A repository the token cannot see (the server answers 404). A server that is down is not tried: the transport retries it for
    // minutes, which is its own tested behaviour (wait.rs), not this command's.
    let none = paddock_testkit::ci_server::serve(TOKEN, &[]);
    let e = run(&home.opts(false), &home.env(), &mut Fake::new(none.url())).expect_err("a 404 is an error");
    assert!(e.hint.contains("Next step"), "{} / {}", e.message, e.hint);
    assert!(!home.file().try_exists().unwrap() && !home.dir.path().join("home").try_exists().unwrap());
}

#[test]
fn a_site_without_the_endpoint_is_missing_with_the_next_step() {
    let g = paddock_testkit::ci_server::serve(TOKEN, &[(LIST, r#"[{"name":"UNRELATED","data":"1"}]"#)]);
    let home = Home::new();
    let out = run(&home.opts(false), &home.env(), &mut Fake::new(g.url())).unwrap();
    assert!(!out.ok);
    let line = out
        .text
        .lines()
        .find(|l| l.starts_with("MISSING") && l.contains("site settings"))
        .unwrap_or_else(|| panic!("{}", out.text));
    assert!(
        out.text.contains("PADDOCK_SCCACHE_S3_ENDPOINT") && out.text.contains("Gitea"),
        "{line}\n{}",
        out.text
    );
}

#[test]
fn a_failing_probe_is_missing_never_a_pass() {
    // Positive control (ER-33): the verification can see a failure.
    let g = gitea();
    let home = Home::new();
    let mut m = Fake::new(g.url());
    m.probe_err = Some("the store does not answer".into());
    let out = run(&home.opts(false), &home.env(), &mut m).unwrap();
    assert!(!out.ok);
    assert!(
        out.text.lines().any(|l| l.starts_with("MISSING") && l.contains("S3 probe")),
        "{}",
        out.text
    );
    assert!(out.text.contains("the store does not answer"), "{}", out.text);
}

#[test]
fn a_dev_targets_folder_that_is_missing_is_refused_with_the_next_step() {
    let g = gitea();
    let home = Home::new();
    let mut o = home.opts(false);
    o.dev_targets = Some(home.dir.path().join("no-such-folder"));
    let mut m = Fake::new(g.url());
    let out = run(&o, &home.env(), &mut m).unwrap();
    assert!(!out.ok && m.worktree_root.is_none());
    assert!(
        out.text
            .lines()
            .any(|l| (l.starts_with("MISSING") || l.starts_with("FAILED")) && l.contains("worktree root")),
        "{}",
        out.text
    );
}

#[test]
fn the_file_settings_are_declared_repository_variables_and_no_secret() {
    use paddock_ci_config::settings::declared::{Scope, declaration};
    for name in paddock_dev::local_sccache::FILE_SETTINGS {
        let d = declaration(name).unwrap();
        assert!(d.scope == Scope::Repository && !d.kind.is_secret(), "{name}");
    }
}
