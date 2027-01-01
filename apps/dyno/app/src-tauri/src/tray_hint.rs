//! Windows puts each new icon behind the arrow ^ of the taskbar, where nobody looks for it. Dyno says once for each of its icons how it gets
//! out of there.

use crate::data;
use gpui::App;
use paddock_desktop::notices::{self, NewNotice, NoticeAction, NoticeScope, NoticeSeverity};
use serde_json::{Map, Value};

pub(crate) const CAUSE: &str = "dy.tray.hidden";
/// The kind of the button that opens the settings of the taskbar.
const OPEN_SETTINGS: &str = "dy.tray.taskbar-settings";
/// Where the names of the icons stand of which was told.
const TOLD: &str = "tray-hint";
/// So many of them are kept, the newest ones. More icons than fit into a taskbar.
const KEPT: usize = 64;

/// Of which icons was told after this, when one of `now` is new.
fn adds(told: &[String], now: &[String]) -> Option<Vec<String>> {
    let new: Vec<_> = now.iter().filter(|id| !told.contains(id)).cloned().collect();
    (!new.is_empty()).then(|| {
        let all: Vec<_> = told.iter().cloned().chain(new).collect();
        all[all.len().saturating_sub(KEPT)..].to_vec()
    })
}

/// Tells the person about the icons in `now` of which nothing was said yet.
pub fn tell(now: &[String], cx: &mut App) {
    let Some(all) = adds(&told_of(cx), now) else { return };
    let ids = all.into_iter().map(Value::String).collect();
    paddock_desktop::layout::remember(TOLD, Map::from_iter([("icons".to_owned(), Value::Array(ids))]), cx);
    let title = "Drag Dyno's icons from ^ to the taskbar to keep them visible";
    let notice = NewNotice::new(CAUSE, crate::pages::messages::DYNO, NoticeSeverity::Info, title, NoticeScope::App);
    notices::post(notice.primary(NoticeAction::new(OPEN_SETTINGS)), cx);
}

/// The icons of which was told.
pub(crate) fn told_of(cx: &App) -> Vec<String> {
    let kept = paddock_desktop::layout::remembered(TOLD, cx);
    let icons = kept.as_ref().and_then(|v| v.get("icons")?.as_array());
    icons.into_iter().flatten().filter_map(|id| Some(id.as_str()?.to_owned())).collect()
}

/// The button of the hint.
pub fn opens_settings() -> notices::Action {
    notices::Action::new(OPEN_SETTINGS, "Open taskbar settings", |_, cx| {
        let opened = data::command(cx, |commands| commands.open_taskbar_settings());
        cx.spawn(async move |cx| {
            if let Some(e) = opened.await.problem() {
                cx.update(|cx| {
                    let title = "Could not open the taskbar settings";
                    let notice = NewNotice::new(
                        "dy.tray.taskbar-settings",
                        crate::pages::messages::DYNO,
                        NoticeSeverity::Warning,
                        title,
                        NoticeScope::App,
                    );
                    notices::post(notice.body(e.message.clone()), cx);
                });
            }
        })
        .detach();
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn only_new_icons_are_told_about() {
        assert_eq!(adds(&[], &ids(&["cpu"])), Some(ids(&["cpu"])));
        assert_eq!(adds(&ids(&["cpu"]), &ids(&["cpu"])), None);
        // One that went and comes again is no new one: Windows knows where it was.
        assert_eq!(adds(&ids(&["cpu", "memory"]), &ids(&["cpu"])), None);
        assert_eq!(
            adds(&ids(&["cpu", "memory"]), &ids(&["cpu", "disk"])),
            Some(ids(&["cpu", "memory", "disk"]))
        );
        assert_eq!(adds(&ids(&["cpu"]), &[]), None);
        let many: Vec<_> = (0..KEPT).map(|n| n.to_string()).collect();
        let kept = adds(&many, &ids(&["new"])).unwrap();
        assert_eq!((kept.len(), kept.last().unwrap().as_str()), (KEPT, "new"));
    }
}
