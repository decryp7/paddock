use crate::cmd::roadmap::repo;
use crate::cmd::{Flow, Io};
use crate::roadmap as own;
use paddock_cli::Report;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Make an empty roadmap in the folder of the setting, else in `roadmap/` of the main checkout. The defaults do the rest; a file
/// `settings.toml` beside it changes them.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report((|| {
        let (folder, set) = own::place(&repo()?)?;
        if !set {
            std::fs::create_dir_all(&folder)
                .map_err(|e| paddock_cli::CliError::failure(format!("{} cannot be made: {e}.", folder.display())))?;
        }
        let store = own::store(&folder)?;
        store.init().map_err(own::told)?;
        let text = format!("The roadmap is in {}; {}", folder.display(), store.push().text(&folder));
        Ok(Report::new(serde_json::json!({"folder": folder.display().to_string()}), text))
    })())
}
