//! What a program for Linux needs when it starts, as `readelf` prints it: its libraries, and where it looks for them.
//!
//! What a program loads by itself later (the graphics driver, for example) doesn't stand in it, so nothing here can see it.

use crate::stage::{BundleError, unread};
use paddock_proc::{Limits, Outcome, command, run_bounded};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Read;
use std::path::Path;

/// The folder of the program, in a run path.
const BESIDE: [&str; 2] = ["$ORIGIN", "${ORIGIN}"];

/// What one program asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Needs {
    /// The libraries it can't start without, such as `libc.so.6`.
    pub libraries: Vec<String>,
    /// Where it looks for them first.
    pub run_paths: Vec<String>,
    /// Whether these places also count for the libraries that it loads, and for theirs (`RPATH`, the older form).
    pub for_all: bool,
}

/// Whether the file at `path` is a program or a library for Linux.
///
/// # Errors
/// It could not be read.
pub fn is_one(path: &Path) -> Result<bool, BundleError> {
    let mut start = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(4).read_to_end(&mut start))
        .map_err(unread(path))?;
    Ok(start == b"\x7fELF")
}

/// Reads the program at `path`.
///
/// # Errors
/// It is no program for Linux, or it could not be read.
pub fn read(path: &Path) -> Result<Needs, BundleError> {
    let mut asked = command("readelf");
    asked.args(["--dynamic", "--wide"]).arg(path);
    parse(&ask(asked, "readelf")?)
        .map_err(|why| BundleError::Refused(format!("{}: {why}", path.display())))
}

/// Reads what `readelf --dynamic --wide` printed.
///
/// # Errors
/// It holds nothing about a program.
pub fn parse(printed: &str) -> Result<Needs, String> {
    let mut needs = Needs::default();
    let mut section = false;
    let (mut new, mut old) = (Vec::new(), Vec::new());
    for line in printed.lines() {
        section |= line.contains("Dynamic section at offset");
        // ` 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]`
        let value = || {
            let (_, rest) = line.split_once('[')?;
            rest.trim_end().strip_suffix(']').map(str::to_string)
        };
        if line.contains(" (NEEDED) ") {
            needs
                .libraries
                .push(value().ok_or("a library without a name")?);
        } else if line.contains(" (RUNPATH) ") || line.contains(" (RPATH) ") {
            let paths = value().ok_or("a run path without a name")?;
            let paths = paths.split(':').map(str::to_string);
            match line.contains(" (RUNPATH) ") {
                true => new.extend(paths),
                false => old.extend(paths),
            }
        }
    }
    // The system looks at the older form only when the newer one isn't there.
    needs.for_all = new.is_empty() && !old.is_empty();
    needs.run_paths = if new.is_empty() { old } else { new };
    // A program that needs no library at all says so in words.
    if !section && !printed.contains("There is no dynamic section in this file") {
        return Err("readelf names nothing in it".into());
    }
    Ok(needs)
}

/// The run paths that hold only on the machine that built the program.
pub fn path_problems(needs: &Needs) -> Vec<String> {
    needs
        .run_paths
        .iter()
        .filter(|path| beside(path).is_none())
        .map(|path| {
            format!("it looks for its libraries in `{path}`, which has to begin with $ORIGIN")
        })
        .collect()
}

/// What stands behind `$ORIGIN` in a run path.
fn beside(path: &str) -> Option<&str> {
    let rest = BESIDE.iter().find_map(|origin| path.strip_prefix(origin))?;
    (rest.is_empty() || rest.starts_with('/')).then(|| rest.trim_matches('/'))
}

/// Every library that a program of the package finds only on the system, with the place of what asks for it.
///
/// `there` are the package's programs and libraries by their place. It goes the way of the system's loader (ld.so(8)): from each program to
/// its libraries and on to theirs, and a library that is loaded already is not looked for again. What no program asks for is loaded later
/// by one, so it is looked at for itself.
pub fn from_outside(
    programs: &[String],
    there: &BTreeMap<String, Needs>,
) -> BTreeSet<(String, String)> {
    let mut outside = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let known = programs.iter().filter(|place| there.contains_key(*place));
    for start in known.chain(there.keys().filter(|place| !programs.contains(place))) {
        if !programs.contains(start) && seen.contains(start) {
            continue;
        }
        let mut loaded: BTreeSet<&str> = BTreeSet::new();
        let mut next = VecDeque::from([(start.clone(), Vec::new())]);
        while let Some((place, inherited)) = next.pop_front() {
            seen.insert(place.clone());
            let Some(needs) = there.get(&place) else {
                continue;
            };
            let home = place.rsplit_once('/').map_or("", |(home, _)| home);
            let mut folders: Vec<String> = needs
                .run_paths
                .iter()
                .filter_map(|path| {
                    Some(
                        format!("{home}/{}", beside(path)?)
                            .trim_end_matches('/')
                            .to_string(),
                    )
                })
                .collect();
            if needs.for_all || needs.run_paths.is_empty() {
                folders.extend(inherited);
            }
            for library in &needs.libraries {
                if !loaded.insert(library) {
                    continue;
                }
                let found = folders
                    .iter()
                    .map(|folder| format!("{folder}/{library}"))
                    .find(|place| there.contains_key(place));
                match found {
                    Some(inside) => {
                        // A newer run path counts only for the one that has it.
                        let on = needs.run_paths.is_empty() || needs.for_all;
                        next.push_back((inside, if on { folders.clone() } else { Vec::new() }));
                    }
                    None => {
                        outside.insert((place.clone(), library.clone()));
                    }
                }
            }
        }
    }
    outside
}

/// What the library holds on this system, `None` when it isn't here.
///
/// # Errors
/// The system could not be asked.
pub fn on_this_system(library: &str) -> Result<Option<Vec<u8>>, BundleError> {
    let mut asked = command("/sbin/ldconfig");
    asked.arg("-p");
    let places = places(&ask(asked, "ldconfig")?, &BTreeSet::from([library]));
    for path in places.into_values().flatten() {
        match std::fs::read(&path) {
            Ok(bytes) => return Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(unread(Path::new(&path))(e)),
        }
    }
    Ok(None)
}

/// The Debian package that each library belongs to on this machine. A library that isn't here is not in the answer.
///
/// # Errors
/// The system could not be asked.
pub fn owners<'a>(
    libraries: impl Iterator<Item = &'a str>,
) -> Result<BTreeMap<String, String>, BundleError> {
    let wanted: BTreeSet<&str> = libraries.collect();
    if wanted.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut asked = command("/sbin/ldconfig");
    asked.arg("-p");
    let places = places(&ask(asked, "ldconfig")?, &wanted);
    let mut asked = command("dpkg-query");
    asked.arg("--search").args(places.values().flatten());
    // It ends with 1 when one of the paths belongs to nobody, and we ask for two ways of writing each.
    let refused = |why: String| {
        BundleError::Refused(format!(
            "dpkg-query can't say who owns the libraries: {why}"
        ))
    };
    let out = run_bounded(asked, Limits::hang_guarded()).map_err(|e| refused(e.to_string()))?;
    match out.outcome {
        Outcome::Exited(status) if matches!(status.code(), Some(0 | 1)) => {}
        ended => return Err(refused(format!("{ended:?}"))),
    }
    let printed = out.stdout().text().map_err(|cut| refused(cut.into()))?;
    Ok(owned(&printed, &places))
}

/// Where each wanted library lies, as `ldconfig -p` prints it. A folder such as `/lib` is a link to `/usr/lib` today, and the package may name
/// either, so both stand here.
fn places(printed: &str, wanted: &BTreeSet<&str>) -> BTreeMap<String, [String; 2]> {
    let mut places = BTreeMap::new();
    for line in printed.lines() {
        // `	libc.so.6 (libc6,x86-64) => /lib/x86_64-linux-gnu/libc.so.6`
        let Some((name, path)) = line.trim().split_once(" => ") else {
            continue;
        };
        let name = name.split(' ').next().unwrap_or(name);
        if wanted.contains(name) {
            let short = path.strip_prefix("/usr").unwrap_or(path);
            // The first one is the one that is loaded.
            places
                .entry(name.to_string())
                .or_insert_with(|| [short.to_string(), format!("/usr{short}")]);
        }
    }
    places
}

/// Reads what `dpkg-query --search` printed.
fn owned(printed: &str, places: &BTreeMap<String, [String; 2]>) -> BTreeMap<String, String> {
    // `libc6:amd64: /usr/lib/x86_64-linux-gnu/libc.so.6`
    let owner: BTreeMap<&str, &str> = printed
        .lines()
        .filter_map(|line| line.split_once(": "))
        .map(|(package, path)| (path, package.split(':').next().unwrap_or(package)))
        .collect();
    places
        .iter()
        .filter_map(|(library, paths)| {
            let package = paths.iter().find_map(|path| owner.get(path.as_str()))?;
            Some((library.clone(), package.to_string()))
        })
        .collect()
}

/// What a program of the system printed, when it ended well.
fn ask(mut asked: std::process::Command, name: &str) -> Result<String, BundleError> {
    let refused = |why: String| BundleError::Refused(format!("{name} gave no answer: {why}"));
    // Without it the words that we look for come in the user's language.
    asked.env("LC_ALL", "C");
    let out = run_bounded(asked, Limits::hang_guarded()).map_err(|e| refused(e.to_string()))?;
    match out.outcome {
        Outcome::Exited(status) if status.success() => {
            out.stdout().text().map_err(|cut| refused(cut.into()))
        }
        _ => Err(refused(out.stderr().last_words())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRINTED: &str = "
Dynamic section at offset 0x2d90 contains 4 entries:
  Tag        Type                         Name/Value
 0x0000000000000001 (NEEDED)             Shared library: [libduckdb.so]
 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]
 0x000000000000001d (RUNPATH)            Library runpath: [$ORIGIN/lib:/home/builder/lib]
 0x000000000000000c (INIT)               0x1000
";

    #[test]
    fn the_libraries_and_run_paths_are_read_and_a_text_without_them_is_no_answer() {
        let needs = parse(PRINTED).unwrap();
        assert_eq!(needs.libraries, ["libduckdb.so", "libc.so.6"]);
        assert_eq!(needs.run_paths, ["$ORIGIN/lib", "/home/builder/lib"]);
        assert_eq!(
            parse("\nThere is no dynamic section in this file.\n"),
            Ok(Needs::default())
        );
        for strange in ["", "\nFile: notes.txt\n"] {
            assert!(parse(strange).is_err(), "{strange:?}");
        }
        assert!(
            parse("Dynamic section at offset 0x1\n 0x1 (NEEDED)  Shared library: [libc").is_err(),
            "cut short"
        );
    }

    #[test]
    fn a_run_path_of_the_building_machine_is_named() {
        let problems = path_problems(&parse(PRINTED).unwrap());
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("/home/builder/lib"));
        for (path, fits) in [
            ("$ORIGIN", true),
            ("${ORIGIN}/lib/", true),
            ("$ORIGINAL", false),
            ("", false),
            ("lib", false),
        ] {
            assert_eq!(beside(path).is_some(), fits, "{path}");
        }
    }

    /// What a program or library asks for: its libraries, its run path, and whether that is the older form.
    fn asks(libraries: &[&str], run_path: &str, for_all: bool) -> Needs {
        Needs {
            libraries: libraries.iter().map(ToString::to_string).collect(),
            run_paths: run_path.split_terminator(':').map(str::to_string).collect(),
            for_all,
        }
    }

    #[test]
    fn a_library_counts_as_brought_only_where_the_loader_looks() {
        let outside = |files: &[(&str, Needs)]| -> Vec<String> {
            let there = files
                .iter()
                .map(|(place, needs)| (format!("usr/lib/App/{place}"), needs.clone()))
                .collect();
            let found = from_outside(&["usr/lib/App/app".into()], &there);
            let short = |place: &str| place.trim_start_matches("usr/lib/App/").to_string();
            found
                .iter()
                .map(|(place, library)| format!("{} {library}", short(place)))
                .collect()
        };
        let none = || asks(&[], "", false);
        let app = |for_all| {
            (
                "app",
                asks(&["liba.so", "libc.so.6"], "$ORIGIN/lib", for_all),
            )
        };
        assert_eq!(outside(&[app(false)]), ["app liba.so", "app libc.so.6"]);
        assert_eq!(
            outside(&[app(false), ("lib/liba.so", none())]),
            ["app libc.so.6"]
        );
        assert_eq!(
            outside(&[app(false), ("liba.so", none())]),
            ["app liba.so", "app libc.so.6"],
            "in the wrong folder"
        );

        // liba needs libb, which lies beside it: only the older form of the program's run path counts for liba too.
        let more = |run_path| {
            [
                (
                    "lib/liba.so",
                    asks(&["libb.so", "libc.so.6"], run_path, false),
                ),
                ("lib/libb.so", none()),
            ]
        };
        let with =
            |for_all, run_path| outside(&[vec![app(for_all)], more(run_path).to_vec()].concat());
        assert_eq!(with(true, ""), ["app libc.so.6"]);
        assert_eq!(with(false, ""), ["app libc.so.6", "lib/liba.so libb.so"]);
        assert_eq!(with(false, "$ORIGIN"), ["app libc.so.6"]);
        // The program loads libb itself, so it is there when liba asks for it.
        let both = ("app", asks(&["liba.so", "libb.so"], "$ORIGIN/lib", false));
        assert_eq!(
            outside(&[vec![both], more("").to_vec()].concat()),
            ["lib/liba.so libc.so.6"]
        );
        // Nobody asks for this one: it is loaded later.
        let later = ("lib/plugin.so", asks(&["libnowhere.so"], "", false));
        assert_eq!(
            outside(&[("app", none()), later]),
            ["lib/plugin.so libnowhere.so"]
        );
    }

    #[test]
    fn the_older_run_path_counts_only_without_a_newer_one() {
        let line = |form: &str, path: &str| format!(" 0x1 ({form})  Library path: [{path}]\n");
        let read = |lines: &str| {
            parse(&format!(
                "Dynamic section at offset 0x1 contains 2 entries:\n{lines}"
            ))
            .unwrap()
        };
        let old = read(&line("RPATH", "$ORIGIN/old"));
        assert_eq!(
            (old.run_paths, old.for_all),
            (vec!["$ORIGIN/old".to_string()], true)
        );
        let both = read(&(line("RPATH", "$ORIGIN/old") + &line("RUNPATH", "$ORIGIN/new")));
        assert_eq!(
            (both.run_paths, both.for_all),
            (vec!["$ORIGIN/new".to_string()], false)
        );
    }

    #[test]
    fn the_owner_is_found_by_either_way_of_writing_the_folder() {
        let printed = "2 libs found in cache `/etc/ld.so.cache'
\tlibgone.so (libc6,x86-64) => /opt/libgone.so
\tlibgcc_s.so.1 (libc6,x86-64) => /usr/lib/x86_64-linux-gnu/libgcc_s.so.1
\tlibc.so.6 (libc6,x86-64, OS ABI: Linux 3.2.0) => /lib/x86_64-linux-gnu/libc.so.6
\tlibc.so.6 (libc6) => /lib32/libc.so.6\n";
        let places = places(
            printed,
            &["libc.so.6", "libgcc_s.so.1", "libgone.so", "libnowhere.so"].into(),
        );
        assert_eq!(
            places["libc.so.6"],
            [
                "/lib/x86_64-linux-gnu/libc.so.6",
                "/usr/lib/x86_64-linux-gnu/libc.so.6"
            ]
        );
        let printed = "libc6:amd64: /usr/lib/x86_64-linux-gnu/libc.so.6\nlibgcc-s1:amd64: /lib/x86_64-linux-gnu/libgcc_s.so.1\n";
        let owned = owned(printed, &places);
        let owned: Vec<_> = owned
            .iter()
            .map(|(library, package)| (library.as_str(), package.as_str()))
            .collect();
        assert_eq!(
            owned,
            [("libc.so.6", "libc6"), ("libgcc_s.so.1", "libgcc-s1")]
        );
    }
}
