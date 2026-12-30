//! An app to pack: "Try App", with one side program.

use paddock_bundle::Source;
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

    pub fn programs(&self) -> PathBuf {
        self.dir.path().join("programs")
    }

    pub fn out(&self) -> PathBuf {
        self.dir.path().join("out/Try App.app")
    }

    pub fn source(&self) -> Source {
        let bundle = self.dir.path().join("bundle.toml");
        Source::open(&bundle, Version::new(1, 2, 3)).unwrap()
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
