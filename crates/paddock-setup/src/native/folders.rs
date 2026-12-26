//! `$INSTDIR\updates\` and the run folders on disk (native glue; the decisions are `checkdir::plan_updates_dir` and
//! `aside_name`).

use super::facts::inspect_updates;
use super::handle::Descriptor;
use super::wide::to_wide;
use crate::checkdir::{UPDATES_SDDL, UpdatesAction, aside_name, plan_updates_dir};
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

/// Creates `path` (it must not exist) with the explicit descriptor `sddl`.
pub fn create_new(path: &str, sddl: &str) -> Result<(), String> {
    let sd = Descriptor::from_sddl(sddl)
        .map_err(|e| format!("the folder descriptor could not be built (error {e})"))?;
    let attrs = sd.attributes();
    let wide = to_wide(path);
    // SAFETY: NUL-terminated path; the attributes point at a live descriptor.
    if unsafe { CreateDirectoryW(wide.as_ptr(), &attrs) } == 0 {
        return Err(format!(
            "the folder could not be made (error {})",
            super::handle::last_error()
        ));
    }
    Ok(())
}

/// Makes or checks `$INSTDIR\updates`; a wrong owner, a reparse point or a non-folder is renamed aside (a link is renamed,
/// never followed) and a new one made. A folder that cannot be looked at is left alone (`Err`). Returns the action taken.
pub fn ensure_updates(path: &str) -> Result<UpdatesAction, String> {
    let action = plan_updates_dir(inspect_updates(path)?.as_ref());
    match action {
        UpdatesAction::Use => {}
        UpdatesAction::Create => create_new(path, UPDATES_SDDL)?,
        UpdatesAction::RenameAsideAndCreate => {
            let parent = Path::new(path).parent().ok_or("the folder has no parent")?;
            let taken = std::fs::read_dir(parent)
                .and_then(|d| {
                    d.map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
                        .collect::<std::io::Result<Vec<String>>>()
                })
                .map_err(|e| format!("the install folder could not be listed ({e})"))?;
            let aside = parent.join(aside_name(&taken));
            std::fs::rename(path, &aside)
                .map_err(|e| format!("the folder could not be renamed aside ({e})"))?;
            create_new(path, UPDATES_SDDL)?;
        }
    }
    Ok(action)
}
