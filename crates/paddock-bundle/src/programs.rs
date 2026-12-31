//! Builds the programs of an app, so that they can be packed: the app's own, and `paddock-setup` with the app's names in it.

use crate::macos;
use crate::manifest::{HELPER_NUMBER, Manifest, SETUP};
use crate::packages::signer;
use crate::stage::{BundleError, Purpose, Source, unwritten};
use paddock_proc::command;
use paddock_updater::signature::UpdateKey;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Stdio};

/// Where it is built. Each path is a whole one, because Cargo runs in another folder.
#[derive(Debug, Clone, Copy)]
pub struct Places<'a> {
    /// The folder of the app's `bundle.toml`. Its programs belong to the Cargo workspace around it.
    pub app: &'a Path,
    /// The folder of the crate `paddock-setup`.
    pub setup: &'a Path,
    /// Cargo's own folder, kept from one run to the next.
    pub build: &'a Path,
}

/// Builds the programs, puts them into `to`, a new folder, and gives the app with the version of its main program.
///
/// # Errors
/// A program isn't there, a workspace lacks the profile for shipped programs, or something doesn't compile.
/// Cargo's own words are on the screen then.
pub fn build(places: Places<'_>, purpose: Purpose, to: &Path) -> Result<Source, BundleError> {
    let given = |name: &str| match std::env::var(name) {
        Ok(text) => Ok(Some(text)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(why) => Err(BundleError::Refused(format!("{name}: {why}"))),
    };
    knows_its_commit(purpose, given(COMMIT)?.as_deref())?;
    let given = given(KEY)?;
    let key = key_for(purpose, given.as_deref())?;
    let mut source = Source::open(
        &places.app.join("bundle.toml"),
        semver::Version::new(0, 0, 0),
        purpose,
    )?;
    let asked = metadata(&source.folder);
    let known = output(asked).and_then(|text| Workspace::parse(&text))?;
    let wanted = known.wanted(&source.manifest)?;
    source.version = wanted.version;

    let folder = places.build.join("app");
    std::fs::create_dir(to).map_err(unwritten(to))?;
    let helper = source.manifest.macos.helper.as_deref();
    let mut number = None;
    // The helper first, because the others are built with its number.
    if let Some(helper) = helper.filter(|_| cfg!(target_os = "macos")) {
        let package = known.of(helper)?.name.as_str();
        let mut asked = cargo_build(&source.folder, &folder, key);
        run(asked
            .args(["-p", package, "--bin", helper])
            .env_remove(HELPER_NUMBER))?;
        take(&folder, helper, to)?;
        let signer = signer(purpose, &|name| std::env::var_os(name))?;
        number = Some(macos::seal_helper(to, helper, &source, &signer)?);
    }
    let rest = |name: &&str| number.is_none() || Some(*name) != helper;
    let mut asked = cargo_build(&source.folder, &folder, key);
    match &number {
        Some(number) => asked.env(HELPER_NUMBER, number),
        None => asked.env_remove(HELPER_NUMBER),
    };
    for package in &wanted.packages {
        asked.args(["-p", package]);
    }
    for program in source.manifest.programs().filter(rest) {
        asked.args(["--bin", program]);
    }
    run(&mut asked)?;
    for program in source.manifest.programs().filter(rest) {
        take(&folder, program, to)?;
    }

    // An app for macOS replaces itself and has no such program.
    if !cfg!(target_os = "macos") {
        let folder = places.build.join("setup");
        let mut asked = cargo_build(places.setup, &folder, key);
        asked.args(["-p", SETUP, "--bin", SETUP]);
        asked.envs(names(&source.manifest));
        run(&mut asked)?;
        take(&folder, SETUP, to)?;
    }
    Ok(source)
}

/// The variable with the commit that the programs are built from. They read it while they are built, and name it in a problem report.
const COMMIT: &str = "PADDOCK_BUILD_COMMIT";

/// Refuses a release when `given`, what the variable [`COMMIT`] holds, is no whole commit: people send reports about a release.
fn knows_its_commit(purpose: Purpose, given: Option<&str>) -> Result<(), BundleError> {
    let whole = |text: &str| text.len() == 40 && text.bytes().all(|b| b.is_ascii_hexdigit());
    if purpose == Purpose::Try || given.is_some_and(whole) {
        return Ok(());
    }
    Err(BundleError::Refused(format!(
        "A release needs the commit that it is built from in {COMMIT}, with all its 40 digits. Next: `git rev-parse HEAD` prints it."
    )))
}

/// The variable with the public key that updates are checked with. The app and `paddock-setup` read it while they are built.
pub const KEY: &str = "PADDOCK_UPDATE_PUBKEY";

/// The key that the programs are built with, out of what the variable [`KEY`] holds. A package to try gets none, also when there is one.
fn key_for(purpose: Purpose, given: Option<&str>) -> Result<Option<&str>, BundleError> {
    if purpose == Purpose::Try {
        return Ok(None);
    }
    let refused = |why: String| {
        BundleError::Refused(format!(
            "A release needs the public key for updates in {KEY}, and {why}."
        ))
    };
    match UpdateKey::resolve([given]) {
        Ok(Some(_)) => Ok(given),
        Ok(None) => Err(refused("it holds nothing".into())),
        Err(why) => Err(refused(format!("what it holds is no key: {why}"))),
    }
}

/// The names that `paddock-setup` has to be built with.
fn names(manifest: &Manifest) -> [(&'static str, String); 3] {
    let main = format!("{}{}", manifest.program, std::env::consts::EXE_SUFFIX);
    [
        ("PADDOCK_SETUP_IDENTIFIER", manifest.id.clone()),
        ("PADDOCK_SETUP_PRODUCT", manifest.name.clone()),
        ("PADDOCK_SETUP_MAIN", main),
    ]
}

/// The profile for what people get; its lines stand in `templates/repo/Cargo.profiles.toml`. Cargo refuses a workspace without it before
/// it compiles anything, and names a folder after it.
const PROFILE: &str = "dist";

fn take(built: &Path, program: &str, to: &Path) -> Result<(), BundleError> {
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    let to = to.join(&name);
    let from = built.join(PROFILE).join(&name);
    std::fs::copy(&from, &to).map_err(|error| BundleError::File {
        path: from,
        doing: "copied",
        error,
    })?;
    Ok(())
}

fn cargo(folder: &Path, word: &str) -> Command {
    let mut asked = command("cargo");
    asked.current_dir(folder).args([word, "--locked"]);
    asked
}

fn cargo_build(folder: &Path, build: &Path, key: Option<&str>) -> Command {
    let mut asked = cargo(folder, "build");
    asked
        .args(["--profile", PROFILE, "--target-dir"])
        .arg(build);
    // CI turns incremental builds on where it keeps the folder. A release is never built that way, so a package to try isn't either.
    asked.env("CARGO_INCREMENTAL", "0");
    match key {
        Some(key) => asked.env(KEY, key),
        None => asked.env_remove(KEY),
    };
    asked
}

fn metadata(folder: &Path) -> Command {
    let mut asked = cargo(folder, "metadata");
    asked.args(["--no-deps", "--format-version", "1"]);
    asked
}

/// Runs Cargo and shows what it says. Who starts this program ends both when nothing moves any more.
fn run(asked: &mut Command) -> Result<(), BundleError> {
    let status = asked.stdin(Stdio::null()).status().map_err(not_started)?;
    if status.success() {
        return Ok(());
    }
    let why = format!("Cargo could not build it ({status}). Its own words are above.");
    Err(BundleError::Refused(why))
}

fn output(mut asked: Command) -> Result<String, BundleError> {
    let asked = asked.stdin(Stdio::null()).stderr(Stdio::inherit());
    let out = asked.output().map_err(not_started)?;
    if !out.status.success() {
        let why = format!(
            "Cargo doesn't say which programs there are ({}). Its own words are above.",
            out.status
        );
        return Err(BundleError::Refused(why));
    }
    String::from_utf8(out.stdout).map_err(|e| no_answer(&e))
}

fn not_started(error: std::io::Error) -> BundleError {
    BundleError::Refused(format!("Cargo could not be started: {error}"))
}

fn no_answer(why: &dyn std::fmt::Display) -> BundleError {
    BundleError::Refused(format!("What `cargo metadata` says can't be read: {why}"))
}

/// What `cargo metadata` says about a workspace.
#[derive(Debug, Deserialize)]
struct Workspace {
    packages: Vec<Package>,
}

#[derive(Debug, Deserialize)]
struct Package {
    name: String,
    version: semver::Version,
    targets: Vec<Target>,
}

#[derive(Debug, Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

/// What Cargo is asked for.
#[derive(Debug, PartialEq, Eq)]
struct Wanted {
    packages: BTreeSet<String>,
    /// That of the main program.
    version: semver::Version,
}

impl Workspace {
    fn parse(text: &str) -> Result<Workspace, BundleError> {
        serde_json::from_str(text).map_err(|e| no_answer(&e))
    }

    fn wanted(&self, manifest: &Manifest) -> Result<Wanted, BundleError> {
        let main = self.of(&manifest.program)?;
        let packages = manifest
            .programs()
            .map(|program| Ok(self.of(program)?.name.clone()))
            .collect::<Result<_, BundleError>>()?;
        Ok(Wanted {
            packages,
            version: main.version.clone(),
        })
    }

    /// The package that `program` belongs to.
    fn of(&self, program: &str) -> Result<&Package, BundleError> {
        let makes = |target: &Target| {
            target.name == program && target.kind.iter().any(|kind| kind == "bin")
        };
        let all: Vec<_> = self
            .packages
            .iter()
            .filter(|package| package.targets.iter().any(makes))
            .collect();
        let why = match all.as_slice() {
            [one] => return Ok(one),
            [] => "no package of its workspace has a program of that name".to_string(),
            several => {
                let names: Vec<_> = several.iter().map(|p| p.name.as_str()).collect();
                format!("several packages have one: {}", names.join(", "))
            }
        };
        let why = format!("bundle.toml names the program {program}, and {why}.");
        Err(BundleError::Refused(why))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(side: &str) -> Manifest {
        let text = format!(
            "name = \"Try App\"\nid = \"net.example.try\"\nprogram = \"try\"\npublisher = \"e\"\nsummary = \"s\"\n\
             category = \"utilities\"\nside_programs = [{side}]\n[macos]\nicon = \"i\"\nleast_system = \"13.0\"\n"
        );
        Manifest::parse(&text).unwrap()
    }

    /// Made from the real answer about a workspace, cut to what is read here and the field beside it.
    const SAYS: &str = r#"{"packages":[
        {"name":"try-app","version":"1.2.3-rc.1","id":"x","targets":[
            {"name":"try","kind":["bin"]},{"name":"agent","kind":["test"]},{"name":"twice","kind":["bin"]}]},
        {"name":"try-agent","version":"0.4.0","targets":[
            {"name":"agent","kind":["bin"]},{"name":"twice","kind":["bin"]},{"name":"try","kind":["lib"]}]}
        ],"target_directory":"/t"}"#;

    #[test]
    fn each_program_is_found_in_its_package_and_the_main_one_gives_the_version() {
        let known = Workspace::parse(SAYS).unwrap();
        let wanted = known.wanted(&manifest("\"agent\"")).unwrap();
        assert_eq!(
            wanted,
            Wanted {
                packages: ["try-agent", "try-app"].map(String::from).into(),
                version: "1.2.3-rc.1".parse().unwrap(),
            }
        );
        // Only what the app needs is built.
        let alone = known.wanted(&manifest("")).unwrap();
        assert_eq!(alone.packages, ["try-app".to_string()].into());
    }

    #[test]
    fn a_program_that_nobody_or_everybody_builds_is_refused_by_its_name() {
        let known = Workspace::parse(SAYS).unwrap();
        for (side, says) in [
            ("\"gone\"", "the program gone, and no package"),
            (
                "\"twice\"",
                "the program twice, and several packages have one: try-app, try-agent",
            ),
        ] {
            let why = known.wanted(&manifest(side)).unwrap_err().to_string();
            assert!(why.contains(says), "{why}");
        }
        assert!(Workspace::parse("{}").is_err());
    }

    /// A public key. Nobody has the other half.
    const PUBLIC: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IFgKUldRQkFnTUVCUVlIQ0FjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0gK";

    #[test]
    fn a_release_is_built_with_the_key_and_a_package_to_try_never() {
        let given = |purpose, key| key_for(purpose, key).unwrap().map(str::to_string);
        assert_eq!(
            given(Purpose::Release, Some(PUBLIC)).as_deref(),
            Some(PUBLIC)
        );
        assert_eq!(given(Purpose::Try, Some(PUBLIC)), None);
        for (none, says) in [
            (None, "holds nothing"),
            (Some(" "), "holds nothing"),
            (Some("x"), "is no key"),
        ] {
            let why = key_for(Purpose::Release, none).unwrap_err().to_string();
            assert!(why.contains(says) && why.contains(KEY), "{why}");
        }
    }

    /// The build asks before it opens or makes anything, so it can be asked here with folders that aren't there.
    #[test]
    fn a_release_that_does_not_know_its_commit_is_not_built() {
        let commit = "0123456789abcdef0123456789abcdef01234567";
        assert!(knows_its_commit(Purpose::Release, Some(commit)).is_ok());
        assert!(knows_its_commit(Purpose::Try, None).is_ok());
        for wrong in [None, Some(""), Some("main"), Some(&commit[..12])] {
            assert!(
                knows_its_commit(Purpose::Release, wrong).is_err(),
                "{wrong:?}"
            );
        }
        let away = Path::new("not there");
        let places = Places {
            app: away,
            setup: away,
            build: away,
        };
        let why = build(places, Purpose::Release, away).err().unwrap();
        assert!(why.to_string().contains(COMMIT), "{why}");
    }

    #[test]
    fn a_key_in_the_environment_of_the_job_reaches_no_package_to_try() {
        let told = |key| {
            let asked = cargo_build(Path::new("a"), Path::new("b"), key);
            let mut told = asked.get_envs().filter(|(name, _)| *name == KEY);
            told.next().map(|(_, value)| value.map(ToOwned::to_owned))
        };
        assert_eq!(told(Some(PUBLIC)), Some(Some(PUBLIC.into())));
        assert_eq!(told(None), Some(None), "one of the job stays outside");
    }

    #[test]
    fn what_people_get_is_built_with_the_profile_for_it_and_never_incrementally() {
        let asked = cargo_build(Path::new("a"), Path::new("b"), None);
        let args: Vec<_> = asked.get_args().map(|arg| arg.to_str().unwrap()).collect();
        assert_eq!(
            args,
            [
                "build",
                "--locked",
                "--profile",
                "dist",
                "--target-dir",
                "b"
            ]
        );
        let mut told = asked.get_envs();
        let incremental = told.find(|(name, _)| *name == "CARGO_INCREMENTAL");
        assert_eq!(incremental.and_then(|(_, value)| value), Some("0".as_ref()));
    }

    /// `check` compares the same three with what the finished program says.
    #[test]
    fn paddock_setup_is_built_with_the_names_that_the_check_asks_for() {
        let source = Source {
            manifest: manifest(""),
            version: semver::Version::new(1, 2, 3),
            folder: "/nowhere".into(),
            purpose: Purpose::Release,
        };
        let [id, product, main] = names(&source.manifest).map(|(_, value)| value);
        let says = format!(
            "identifier={id}\nproduct={product}\nmain={main}\nstop_all=present\nseams=absent\n"
        );
        assert_eq!(
            crate::updates::of_setup(&source, None, &says),
            Vec::<String>::new()
        );
        let wrong = says.replace("Try App", "Other");
        assert_eq!(crate::updates::of_setup(&source, None, &wrong).len(), 1);
    }
}
