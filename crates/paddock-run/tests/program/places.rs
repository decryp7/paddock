//! The real binary decides its own state folder (user decision 2026-11-26): the environment, then `config.toml`, then the per-user state
//! folder; found through the user database when the process has no `HOME`.
#![cfg(unix)]

use crate::procutil::*;
use paddock_env::Os;
use paddock_run::config::Config;
use paddock_run::testing::Host;
use std::fs;
use std::path::{Path, PathBuf};

/// The settings and state folder of the platform under `home` (macOS convention; XDG elsewhere, none of its variables set in a test).
fn state_under(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/devkit-run")
    } else {
        home.join(".local/state/devkit-run")
    }
}

fn config_under(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/devkit-run/config.toml")
    } else {
        home.join(".config/devkit-run/config.toml")
    }
}

fn dir_out(w: &World, env: &[(&str, &str)]) -> String {
    let (code, out, err) = run_out(w, &["dir"], env);
    assert_eq!(code, 0, "{err}");
    out.trim().to_string()
}

#[test]
fn the_precedence_is_the_environment_then_the_config_file_then_the_default() {
    let w = World::new();
    let home = w.path("home");
    // The default, with no folder in the environment.
    assert_eq!(
        dir_out(&w, &[("DEVKIT_RUN_DIR", UNSET)]),
        state_under(&home).display().to_string()
    );
    // The config file beats the default.
    let cfg = config_under(&home);
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let chosen = w.path("chosen");
    fs::write(&cfg, format!("dir = '{}'\n", chosen.display())).unwrap();
    assert_eq!(
        dir_out(&w, &[("DEVKIT_RUN_DIR", UNSET)]),
        chosen.display().to_string()
    );
    // The environment beats the file.
    let env_dir = w.path("env-dir");
    assert_eq!(
        dir_out(&w, &[("DEVKIT_RUN_DIR", env_dir.to_str().unwrap())]),
        env_dir.display().to_string()
    );
}

/// What a launchd daemon with `UserName` set sees: no `HOME`, no XDG folder, no folder variable. The home then comes from the user
/// database, which the test injects through [`Host::user_home`] (the world's own folder stands in for the passwd entry): a test that ran
/// the binary read the real user's home and its `config.toml`, so it failed on any machine with one (ER-14; the coordinator's `run`
/// config of 2026-11-26). The resolver is the binary's own (`Config::from_env` with the host it builds), only the user database is fake.
#[test]
fn a_process_with_no_home_finds_it_through_the_user_database() {
    let w = World::new();
    let passwd_home = w.path("passwd-home");
    fs::create_dir_all(&passwd_home).unwrap();
    let user_home = || Some(passwd_home.clone());
    let host = Host {
        os: Os::current(),
        user_home: &user_home,
        read_file: &|p| fs::read_to_string(p).map(Some).map_err(|e| e.to_string()),
        ..Host::none()
    };
    let no_env = |_: &str| None;
    let (cfg, warnings) = Config::from_env(&no_env, &host);
    assert_eq!(
        cfg.root,
        state_under(&passwd_home),
        "the default under the user database's home"
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    // The settings file is read from that home too, and wins over the default.
    let cfg_file = config_under(&passwd_home);
    fs::create_dir_all(cfg_file.parent().unwrap()).unwrap();
    let chosen = w.path("chosen");
    fs::write(&cfg_file, format!("dir = '{}'\n", chosen.display())).unwrap();
    assert_eq!(
        Config::from_env(&no_env, &host).0.root,
        chosen,
        "the config file under the user database's home"
    );
}

#[test]
fn a_bad_config_file_is_said_and_the_default_used() {
    let w = World::new();
    let home = w.path("home");
    let cfg = config_under(&home);
    fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    fs::write(&cfg, "dir = \"relative\"\n").unwrap();
    let (code, out, err) = run_out(&w, &["dir"], &[("DEVKIT_RUN_DIR", UNSET)]);
    assert_eq!(
        (code, out.trim()),
        (0, state_under(&home).display().to_string().as_str()),
        "{err}"
    );
    assert!(
        err.contains("config.toml") && err.contains("absolute"),
        "{err}"
    );
}
