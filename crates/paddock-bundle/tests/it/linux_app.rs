//! An app to pack for Linux: "Try App" with scripts and a service.
#![cfg(target_os = "linux")]

use crate::support::{Try, drawing};
use paddock_bundle::{Item, Source, deb, stage};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const MANIFEST: &str = r#"
name = "Try App"
id = "net.example.try"
program = "try"
publisher = "example.net"
summary = "An app that only the tests pack"
category = "utilities"
side_programs = ["try-agent"]
links = ["try-app"]

[[files]]
from = "NOTICES.md"
to = "notices.md"

[[file_types]]
name = "Try report"
extensions = ["try"]
role = "viewer"

[macos]
icon = "icon.icns"
least_system = "13.0"

[linux]
package = "paddock-try"
folder = "TryApp"
section = "devel"
icons = ["icon.png"]
glibc = "2.35"
depends = ["libgcc-s1"]
postinst = "postinst"
prerm = "prerm"
postrm = "postrm"

[[linux.system_files]]
from = "try.service"
to = "usr/lib/systemd/system/paddock-try.service"
"#;

/// The app's folder, with everything that its `bundle.toml` names.
pub struct App {
    tried: Try,
    text: String,
}

impl App {
    pub fn new() -> App {
        let tried = Try::new();
        tried.put("bundle.toml", MANIFEST);
        tried.put("icon.png", drawing(0..32));
        tried.program("paddock-setup");
        tried.put(
            "try.service",
            "[Service]\nExecStart=/usr/lib/TryApp/try-agent\n",
        );
        for script in ["postinst", "prerm", "postrm"] {
            // Each writes down that it ran, and with what.
            let text = format!(
                "#!/bin/sh\nset -e\nif [ -n \"$TRY_LOG\" ]; then echo \"{script} $*\" >> \"$TRY_LOG\"; fi\n"
            );
            tried.put(script, text);
        }
        App {
            tried,
            text: MANIFEST.into(),
        }
    }

    /// The same app with another text in its `bundle.toml`.
    pub fn with(mut self, from: &str, to: &str) -> App {
        assert!(self.text.contains(from), "{from}");
        self.text = self.text.replace(from, to);
        self.tried.put("bundle.toml", &self.text);
        self
    }

    /// The same app with another file.
    pub fn put(self, name: &str, holds: impl AsRef<[u8]>) -> App {
        self.tried.put(name, holds);
        self
    }

    /// Where the built program `name` is.
    pub fn built(&self, name: &str) -> PathBuf {
        self.tried.built(name)
    }

    pub fn source(&self, version: &str) -> Source {
        let version = version.parse().unwrap();
        Source {
            version,
            ..self.tried.source()
        }
    }

    /// The folder of the test.
    pub fn root(&self) -> PathBuf {
        self.tried.programs().with_file_name("")
    }

    /// The files in a new folder, not packed yet.
    pub fn staged(&self, items: &[Item]) -> PathBuf {
        let folder = self.new_folder();
        stage::write(items, &self.tried.programs(), &folder).unwrap();
        folder
    }

    /// The files of the `.deb` in a new folder.
    pub fn staged_deb(&self, version: &str) -> PathBuf {
        self.staged(&deb::items(&self.source(version)).unwrap())
    }

    pub fn deb(&self, version: &str) -> PathBuf {
        deb::pack(
            &self.staged_deb(version),
            &self.source(version),
            &self.root(),
        )
        .unwrap()
    }

    /// The place of a folder that isn't there yet.
    pub fn new_folder(&self) -> PathBuf {
        let mut free = (0..).map(|n| self.root().join(format!("folder-{n}")));
        free.find(|path| !is_there(path)).unwrap()
    }
}

/// Whether something has this name, a link that leads nowhere too.
pub fn is_there(path: &Path) -> bool {
    match path.symlink_metadata() {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

/// Every place below `folder`, links included and not followed.
pub fn places(folder: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
            }
            found.insert(entry.path());
        }
    }
    found
}
