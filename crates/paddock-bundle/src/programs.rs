//! Builds the programs of an app, so that they can be packed: the app's own, and `paddock-setup` with the app's names in it.

use crate::manifest::{Manifest, SETUP};
use crate::stage::{BundleError, Source, unwritten};
use paddock_proc::command;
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
/// A program isn't there, or something in it doesn't compile. Cargo's own words are on the screen then.
pub fn build(places: Places<'_>, to: &Path) -> Result<Source, BundleError> {
    let mut source = Source::open(
        &places.app.join("bundle.toml"),
        semver::Version::new(0, 0, 0),
    )?;
    let asked = metadata(&source.folder);
    let known = output(asked).and_then(|text| Workspace::parse(&text))?;
    let wanted = known.wanted(&source.manifest)?;
    source.version = wanted.version;

    let folder = places.build.join("app");
    let mut asked = cargo_build(&source.folder, &folder);
    for package in &wanted.packages {
        asked.args(["-p", package]);
    }
    for program in source.manifest.programs() {
        asked.args(["--bin", program]);
    }
    run(asked)?;
    std::fs::create_dir(to).map_err(unwritten(to))?;
    for program in source.manifest.programs() {
        take(&folder, program, to)?;
    }

    // An app for macOS replaces itself and has no such program.
    if !cfg!(target_os = "macos") {
        let folder = places.build.join("setup");
        let mut asked = cargo_build(places.setup, &folder);
        asked.args(["-p", SETUP, "--bin", SETUP]);
        asked.envs(names(&source.manifest));
        run(asked)?;
        take(&folder, SETUP, to)?;
    }
    Ok(source)
}

/// The names that `paddock-setup` has to be built with. The key for updates comes from whoever builds, in `PADDOCK_SETUP_UPDATE_KEY`; the
/// check of the finished package says when it is missing or another one than the app's.
fn names(manifest: &Manifest) -> [(&'static str, String); 3] {
    let main = format!("{}{}", manifest.program, std::env::consts::EXE_SUFFIX);
    [
        ("PADDOCK_SETUP_IDENTIFIER", manifest.id.clone()),
        ("PADDOCK_SETUP_PRODUCT", manifest.name.clone()),
        ("PADDOCK_SETUP_MAIN", main),
    ]
}

fn take(built: &Path, program: &str, to: &Path) -> Result<(), BundleError> {
    let name = format!("{program}{}", std::env::consts::EXE_SUFFIX);
    let to = to.join(&name);
    let from = built.join("release").join(&name);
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

fn cargo_build(folder: &Path, build: &Path) -> Command {
    let mut asked = cargo(folder, "build");
    asked.arg("--release").arg("--target-dir").arg(build);
    asked
}

fn metadata(folder: &Path) -> Command {
    let mut asked = cargo(folder, "metadata");
    asked.args(["--no-deps", "--format-version", "1"]);
    asked
}

/// Runs Cargo and shows what it says. Who starts this program ends both when nothing moves any more.
fn run(mut asked: Command) -> Result<(), BundleError> {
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

    /// `check` compares the same three with what the finished program says.
    #[test]
    fn paddock_setup_is_built_with_the_names_that_the_check_asks_for() {
        let manifest = manifest("");
        let [id, product, main] = names(&manifest).map(|(_, value)| value);
        let says = format!(
            "identifier={id}\nproduct={product}\nmain={main}\nstop_all=present\nseams=absent\n"
        );
        assert_eq!(
            crate::updates::of_setup(&manifest, None, &says),
            Vec::<String>::new()
        );
        let wrong = says.replace("Try App", "Other");
        assert_eq!(crate::updates::of_setup(&manifest, None, &wrong).len(), 1);
    }
}
