//! The libraries that a program needs. The text is in the form of `otool -l` (macOS 27.3, 30 December 2026), shortened.

use paddock_bundle::linked::{Linked, problems, read};
use paddock_bundle::manifest::SystemVersion;
use paddock_testkit::{corpus, never_panics};
use std::collections::BTreeSet;

const PRINTED: &str = "/tmp/app:
Load command 9
      cmd LC_BUILD_VERSION
  cmdsize 32
 platform 1
    minos 11.0
      sdk 27.3
   ntools 1
     tool 3
Load command 14
          cmd LC_LOAD_DYLIB
      cmdsize 56
         name /usr/lib/libobjc.A.dylib (offset 24)
   time stamp 2 Thu Jan  1 07:30:02 1970
Load command 15
          cmd LC_LOAD_WEAK_DYLIB
      cmdsize 88
         name @rpath/may-be-missing.dylib (offset 24)
Load command 16
          cmd LC_LOAD_DYLIB
      cmdsize 88
         name @rpath/libown.dylib (offset 24)
Load command 18
          cmd LC_ID_DYLIB
      cmdsize 88
         name @rpath/its-own-name.dylib (offset 24)
Load command 17
          cmd LC_RPATH
      cmdsize 48
         path @executable_path/../Resources/lib (offset 12)
";
const OWN: &str = "@executable_path/../Resources/lib";

#[test]
fn the_libraries_the_run_paths_and_the_system_are_read() {
    let linked = Linked {
        libraries: [
            "/usr/lib/libobjc.A.dylib",
            "@rpath/may-be-missing.dylib",
            "@rpath/libown.dylib",
        ]
        .map(String::from)
        .to_vec(),
        run_paths: vec![OWN.into()],
        least_system: Some(SystemVersion(11, 0)),
    };
    assert_eq!(read(PRINTED).unwrap(), linked);
    assert!(read("/tmp/notes.txt: is not an object file\n").is_err());
    let parse = |bytes: &[u8]| drop(read(&String::from_utf8_lossy(bytes)));
    assert!(never_panics(&corpus(PRINTED.as_bytes()), parse).is_empty());
}

#[test]
fn a_command_that_says_nothing_is_not_known_to_be_good() {
    let last = PRINTED.find("Load command 17").unwrap();
    for (printed, line) in [
        (PRINTED, "minos 11.0"),
        (PRINTED, "name /usr/lib/libobjc.A.dylib"),
        (PRINTED, "path @executable_path"),
        (&PRINTED[..last], "name @rpath/libown.dylib"),
    ] {
        let (word, _) = line.split_once(' ').unwrap();
        let other = printed.replace(line, &line.replace(word, "called"));
        assert_ne!(other, printed);
        assert!(read(&other).unwrap_err().contains("doesn't say"), "{line}");
    }
    let two = "/tmp/app (architecture x86_64):\n".to_string() + PRINTED;
    assert!(read(&two).unwrap_err().contains("processors"));
}

fn found(library: Option<&str>, run_path: &str, system: Option<SystemVersion>) -> Vec<String> {
    let linked = Linked {
        libraries: library.map(String::from).into_iter().collect(),
        run_paths: vec![run_path.into()],
        least_system: system,
    };
    let files = BTreeSet::from(["Contents/Resources/lib/libown.dylib"]);
    let folder = "Contents/MacOS";
    problems(&linked, folder, folder, &files, SystemVersion(13, 0))
}

#[test]
fn a_library_not_in_the_package_is_red() {
    let system = Some(SystemVersion(13, 0));
    for (library, run_path) in [
        ("/usr/lib/libobjc.A.dylib", "/usr/lib/swift"),
        (
            "/System/Library/Frameworks/IOKit.framework/Versions/A/IOKit",
            OWN,
        ),
        ("@rpath/libown.dylib", OWN),
        ("@loader_path/../Resources/./lib/libown.dylib", OWN),
        ("@rpath/libswiftCore.dylib", "/usr/lib/swift"),
    ] {
        assert!(
            found(Some(library), run_path, system).is_empty(),
            "{library}"
        );
    }
    // The system's folder for Swift holds only Swift's own libraries.
    for (library, folder) in [
        ("@rpath/libown.dylib", "/usr/lib/swift"),
        ("@rpath/libswiftCore.dylib", "/usr/lib"),
    ] {
        assert_eq!(found(Some(library), folder, system).len(), 1, "{library}");
    }
    for library in [
        "/opt/homebrew/lib/libpng.dylib",
        "/usr/local/lib/libpng.dylib",
        "@rpath/libother.dylib",
        "@executable_path/libown.dylib",
        "libown.dylib",
    ] {
        let found = found(Some(library), OWN, system);
        assert!(found.len() == 1 && found[0].contains(library), "{found:?}");
    }
}

#[test]
fn a_folder_of_the_machine_that_built_it_is_red() {
    for run_path in [
        "/Users/somebody/target/release",
        "/usr/library",
        "@executable_path/../../../../../lib",
    ] {
        let found = found(None, run_path, Some(SystemVersion(13, 0)));
        assert!(found.len() == 1 && found[0].contains(run_path), "{found:?}");
    }
}

#[test]
fn a_program_for_a_newer_system_than_promised_is_red() {
    assert!(found(None, OWN, Some(SystemVersion(11, 0))).is_empty());
    assert_eq!(found(None, OWN, Some(SystemVersion(13, 1))).len(), 1);
    assert_eq!(found(None, OWN, None).len(), 1, "not known is no yes");
}
