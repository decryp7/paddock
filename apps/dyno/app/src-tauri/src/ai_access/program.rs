//! What another program starts to ask Dyno: `dyno mcp`, by its full path, ready to be copied.

use dyno_core::names;
use serde_json::json;
use std::ffi::OsString;
use std::path::Path;

/// Stands in the copied settings where the key belongs.
pub const NO_KEY: &str = "PUT THE KEY HERE";

/// The program `dyno` beside the window's own, by a path that another program can keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program(String);

impl Program {
    /// Looks beside this program. It asks the disk.
    ///
    /// # Errors
    /// Why there is no such path, and what to do.
    pub fn find() -> Result<Self, String> {
        let own = std::env::current_exe().map_err(|e| format!("Dyno can't find its own place: {e}"))?;
        Self::beside(&own, &|name| std::env::var_os(name), &|file| {
            file.try_exists().map_err(|e| e.to_string())
        })
    }

    /// One with this path, for a test and a picture.
    pub fn at(path: &str) -> Self {
        Self(path.into())
    }

    fn beside(
        own: &Path,
        env: &dyn Fn(&str) -> Option<OsString>,
        is_there: &dyn Fn(&Path) -> Result<bool, String>,
    ) -> Result<Self, String> {
        if let Some(image) = paddock_env::appimage::runs_from(own, env) {
            return Err(format!(
                "Dyno runs from an AppImage, and the place of its programs is another one at every start. Unpack it once with \u{201c}{} \
                 --appimage-extract\u{201d}, and start Dyno from the folder that comes of it.",
                quoted(&image.to_string_lossy(), false)
            ));
        }
        if own.to_string_lossy().contains("/AppTranslocation/") {
            return Err(
                "macOS runs Dyno from another place at every start, because it wasn't moved since it was downloaded. Move it into the folder \
                 Applications and open it there."
                    .into(),
            );
        }
        let file = own.with_file_name(format!("{}{}", names::COMMAND, std::env::consts::EXE_SUFFIX));
        let shown = file.display();
        match is_there(&file) {
            Ok(true) => {}
            Ok(false) => return Err(format!("The program {shown} is missing. Install Dyno again.")),
            Err(why) => return Err(format!("It is not known whether the program {shown} is there: {why}")),
        }
        let unusual = || format!("The place of the program {shown} has characters that no text holds. Install Dyno in another folder.");
        file.to_str().map(Self::at).ok_or_else(unusual)
    }

    /// The line for a terminal, or for a program that asks for one.
    pub fn line(&self) -> String {
        format!("{} mcp", quoted(&self.0, cfg!(windows)))
    }

    /// The entry for a file with settings that has `mcpServers`, as many programs keep it. Without a key it says where to put it.
    pub fn entry(&self, key: Option<&str>) -> String {
        let entry = json!({
            "command": self.0,
            "args": ["mcp"],
            "env": { names::MCP_KEY_VARIABLE: key.unwrap_or(NO_KEY) },
        });
        format!("{:#}", json!({ "mcpServers": { names::COMMAND: entry } }))
    }
}

/// A path as one word of a command line. Windows allows no quotation mark in a path; elsewhere nothing between two apostrophes means anything.
fn quoted(path: &str, for_windows: bool) -> String {
    if for_windows {
        format!("\"{path}\"")
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn beside(own: &Path, image: bool, is_there: Result<bool, &str>) -> Result<Program, String> {
        let env = |name: &str| match name {
            "APPDIR" if image => own.parent().map(Into::into),
            "APPIMAGE" if image => Some("/home/sam/My Dyno.AppImage".into()),
            _ => None,
        };
        Program::beside(own, &env, &|_| is_there.map_err(str::to_owned))
    }

    fn here(folder: &str) -> PathBuf {
        PathBuf::from(crate::app::tests::path(folder)).join("paddock-dyno")
    }

    #[test]
    fn a_path_with_a_space_works_where_it_is_pasted() {
        let program = beside(&here("Program Files/Paddock Dyno"), false, Ok(true)).unwrap();
        let entry: serde_json::Value = serde_json::from_str(&program.entry(Some("pmk_1"))).unwrap();
        let entry = &entry["mcpServers"]["dyno"];
        assert_eq!(
            (&entry["args"], &entry["env"]),
            (&json!(["mcp"]), &json!({"DYNO_MCP_KEY": "pmk_1"}))
        );
        // As one word, without quotation marks: the program that reads it starts exactly this file.
        if cfg!(windows) {
            assert_eq!(entry["command"], r"C:\Program Files\Paddock Dyno\dyno.exe");
            assert_eq!(program.line(), r#""C:\Program Files\Paddock Dyno\dyno.exe" mcp"#);
        } else {
            assert_eq!(entry["command"], "/Program Files/Paddock Dyno/dyno");
            assert_eq!(program.line(), "'/Program Files/Paddock Dyno/dyno' mcp");
        }
        assert!(program.entry(None).contains(NO_KEY));
        assert_eq!(quoted("/a/Sam's $HOME/dyno", false), r"'/a/Sam'\''s $HOME/dyno'");
    }

    /// A path that is another one tomorrow, or that nobody could find, is never handed out.
    #[test]
    fn without_a_lasting_path_the_page_says_what_to_do() {
        let no = |own: PathBuf, image, is_there| beside(&own, image, is_there).unwrap_err();
        let image = no(here("tmp/.mount_x"), true, Ok(true));
        assert!(image.contains("'/home/sam/My Dyno.AppImage' --appimage-extract"), "{image}");
        let moved = no(
            "/private/var/folders/x/AppTranslocation/1/d/Dyno.app/Contents/MacOS/paddock-dyno".into(),
            false,
            Ok(true),
        );
        assert!(moved.contains("Move it into the folder Applications"), "{moved}");
        let missing = no(here("a"), false, Ok(false));
        assert!(missing.contains("is missing. Install Dyno again."), "{missing}");
        let unknown = no(here("a"), false, Err("no right"));
        assert!(
            unknown.starts_with("It is not known whether") && unknown.ends_with("no right"),
            "{unknown}"
        );
    }
}
