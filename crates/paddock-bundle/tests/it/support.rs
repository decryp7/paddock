//! An app to pack: "Try App", with one side program.

use paddock_bundle::check::{Fault, Finding};
use paddock_bundle::{Purpose, Source};
use semver::Version;
use std::path::{Path, PathBuf};

pub const MANIFEST: &str = r#"
name = "Try App"
id = "net.example.try"
program = "try"
publisher = "example.net"
summary = "Tries the bundler"
category = "utilities"
side_programs = ["try-agent"]
links = ["try-app"]

[[files]]
from = "NOTICES.md"
to = "legal/NOTICES.md"

[[file_types]]
name = "Try report"
extensions = ["try"]
role = "editor"

[macos]
icon = "icon.icns"
least_system = "13.0"
info = "Info.plist"
launch_agents = ["agent.plist"]
"#;

pub const AGENT: &str = r#"<plist version="1.0"><dict>
<key>Label</key><string>net.example.try.agent</string>
<key>BundleProgram</key><string>Contents/MacOS/try-agent</string>
<key>AssociatedBundleIdentifiers</key><array><string>net.example.try</string></array>
</dict></plist>"#;

const INFO: &str = r#"<plist version="1.0"><dict>
<key>NSMicrophoneUsageDescription</key><string>To take a note.</string>
</dict></plist>"#;

/// The files of the app and its built programs, in a folder of the test.
pub struct Try {
    dir: tempfile::TempDir,
}

impl Try {
    /// With a third program: a helper that installs itself with administrator rights on macOS.
    #[cfg(unix)]
    pub fn with_helper() -> Try {
        let made = Try::new();
        let text = MANIFEST
            .replace("[\"try-agent\"]", "[\"try-agent\", \"try-helper\"]")
            .replace("[macos]\n", "[macos]\nhelper = \"try-helper\"\n");
        made.put("bundle.toml", text);
        made.program("try-helper");
        made
    }

    pub fn new() -> Try {
        let made = Try {
            dir: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir(made.programs()).unwrap();
        made.put("bundle.toml", MANIFEST);
        made.put("NOTICES.md", "All licences\n");
        made.put("Info.plist", INFO);
        made.put("agent.plist", AGENT);
        made.put("icon.icns", icns(&drawing(0..32)));
        for name in ["try", "try-agent"] {
            made.program(name);
        }
        made
    }

    pub fn put(&self, name: &str, holds: impl AsRef<[u8]>) {
        std::fs::write(self.dir.path().join(name), holds).unwrap();
    }

    /// Where the built program `name` is.
    pub fn built(&self, name: &str) -> PathBuf {
        self.programs()
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    }

    /// Builds the program `name`.
    pub fn program(&self, name: &str) {
        let from = Path::new(env!("CARGO_BIN_EXE_paddock-bundle-test-program"));
        std::fs::copy(from, self.built(name)).unwrap();
    }

    /// Makes it an app that was built to try.
    pub fn to_try(&self) -> Source {
        without_key(&self.built("try"));
        self.source_for(Purpose::Try)
    }

    pub fn programs(&self) -> PathBuf {
        self.dir.path().join("programs")
    }

    pub fn out(&self) -> PathBuf {
        self.dir.path().join("out/Try App.app")
    }

    /// It is made for everybody.
    pub fn source(&self) -> Source {
        self.source_for(Purpose::Release)
    }

    pub fn source_for(&self, purpose: Purpose) -> Source {
        let bundle = self.dir.path().join("bundle.toml");
        Source::open(&bundle, Version::new(1, 2, 3), purpose).unwrap()
    }
}

/// A PNG file of 32 by 32 points: a blue square over `filled` in both directions, on white.
pub fn drawing(filled: std::ops::Range<usize>) -> Vec<u8> {
    let point = |at: usize| match filled.contains(&(at % 32)) && filled.contains(&(at / 32)) {
        true => [20, 40, 200, 255],
        false => [255, 255, 255, 255],
    };
    let points: Vec<u8> = (0..32 * 32).flat_map(point).collect();
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, 32, 32);
    encoder.set_color(png::ColorType::Rgba);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&points).unwrap();
    writer.finish().unwrap();
    file
}

/// An `.icns` file with this one picture.
pub fn icns(picture: &[u8]) -> Vec<u8> {
    icns_of(&[(b"icp5", picture)])
}

/// An `.icns` file.
pub fn icns_of(entries: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let size = |of: usize| u32::try_from(of + 8).unwrap().to_be_bytes();
    let mut body = Vec::new();
    for (kind, data) in entries {
        body.extend([&kind[..], &size(data.len()), data].concat());
    }
    [b"icns", &size(body.len())[..], &body].concat()
}

/// An `.ico` file with these pictures.
pub fn ico(pictures: &[&[u8]]) -> Vec<u8> {
    let count = u8::try_from(pictures.len()).unwrap();
    let (mut file, mut data) = (vec![0, 0, 1, 0, count, 0], Vec::new());
    for picture in pictures {
        let start = 6 + 16 * pictures.len() + data.len();
        file.extend([32, 32, 0, 0, 1, 0, 32, 0]);
        for number in [picture.len(), start] {
            file.extend(u32::try_from(number).unwrap().to_le_bytes());
        }
        data.extend_from_slice(picture);
    }
    file.extend(data);
    file
}

/// Ways to break a finished package, the same on every system: what was done, the fault that has to be found, and how it is done to a
/// program in the package.
type Break = (&'static str, Fault, fn(&Path));
const BREAKS: &[Break] = &[
    ("taken out", Fault::Missing, |program| {
        std::fs::remove_file(program).unwrap()
    }),
    ("a file beside it", Fault::Extra, |program| {
        std::fs::write(program.with_file_name("notes.txt"), "mine").unwrap()
    }),
    #[cfg(unix)]
    (
        "the right to start it taken away",
        Fault::Start,
        |program| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o644)).unwrap();
        },
    ),
];

/// Where a program lies in a package.
pub type Place = Box<dyn Fn(&str) -> PathBuf>;

/// Breaks the package that `finished` makes, at the main program and at the side program, and holds `check` to finding each fault.
pub fn broken_in_every_way<P>(
    finished: impl Fn() -> (P, Place),
    check: impl Fn(&P) -> Vec<Finding>,
) {
    let (whole, _) = finished();
    assert_eq!(check(&whole), []);
    for (what, fault, breaks) in BREAKS {
        for name in ["try", "try-agent"] {
            let (package, place) = finished();
            breaks(&place(name));
            let found = check(&package);
            assert!(
                found.iter().any(|f| f.fault == *fault),
                "{name}, {what}: {found:?}"
            );
        }
    }
}

/// Makes the built `program` one that knows no self-test, as one is that nobody gave it to. It stays a program of this system.
pub fn without_self_test(program: &Path) {
    write_over(program, b"self-test", b'S', 1);
}

/// Makes the built `program` one without the key for updates, as one is that is built to try.
pub fn without_key(program: &Path) {
    // The first letters of every such key. Spaces are no key.
    write_over(program, b"dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWdu", b' ', 160);
}

/// Puts `number` into the built `program`, as if it had been built with it. The place for it has as many letters.
#[cfg(target_os = "macos")]
pub fn with_number(program: &Path, number: &str) {
    let mut bytes = std::fs::read(program).unwrap();
    let empty = b"no-number-of-a-helper-was-given";
    let at = bytes.windows(empty.len()).position(|part| part == empty);
    let at = at.unwrap();
    bytes[at..at + 64].copy_from_slice(number.as_bytes());
    std::fs::write(program, bytes).unwrap();
}

/// Writes `with` over the first `most` letters wherever `program` holds a text that begins with `word`. It ends at the text's last letter.
fn write_over(program: &Path, word: &[u8], with: u8, most: usize) {
    let mut bytes = std::fs::read(program).unwrap();
    let places: Vec<usize> = (0..bytes.len() - word.len())
        .filter(|at| bytes[*at..].starts_with(word))
        .collect();
    assert!(!places.is_empty());
    for at in places {
        let text = bytes[at..].iter_mut().take(most);
        for letter in text.take_while(|b| b.is_ascii_alphanumeric() || **b == b'-') {
            *letter = with;
        }
    }
    std::fs::write(program, bytes).unwrap();
}
