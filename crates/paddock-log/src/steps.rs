//! The steps that led to an error, as sentences for a report. Made when the report is written, from [`Breadcrumb`]s and from what the app says
//! of them. Each sentence passes the rules of the log, so it holds no secret that a log line wouldn't hold.

use crate::breadcrumbs::Breadcrumb;
use crate::secrets::for_log;

/// Most steps listed; the older ones are counted.
pub const MAX_STEPS: usize = 30;

/// `crumbs` (oldest first) as numbered steps. The same step several times in a row stands once, with its number.
///
/// - `says` is the app's own sentence for an action it knows, such as `Opened "/srv/app.log"`. A file stands there with its whole
///   path in quotes, because a report finds its name only so and leaves it out. `None`: the title of what was clicked, else the name of the
///   operation.
/// - `failure` stands last: what went wrong.
///
/// ```text
/// 1. Opened "/srv/app.log" and 2 more by drag and drop
/// 2. Selected event 42 (×2)
/// 3. Clicked 'Export CSV' from the menu → error E_IO
/// 4. Error E_IO: disk full
/// ```
pub fn steps(
    crumbs: &[Breadcrumb],
    says: impl Fn(&Breadcrumb) -> Option<String>,
    failure: Option<&str>,
) -> Vec<String> {
    let mut lines: Vec<(String, usize)> = Vec::new();
    for crumb in crumbs {
        let what = says(crumb).unwrap_or_else(|| plain(crumb));
        let line = format!("{what}{}{}", by(crumb), outcome(crumb));
        match lines.last_mut() {
            Some((last, n)) if *last == line => *n += 1,
            _ => lines.push((line, 1)),
        }
    }
    let earlier = lines.len().saturating_sub(MAX_STEPS);
    let skipped = (earlier > 0).then(|| format!("… ({earlier} earlier steps)"));
    let shown = lines.into_iter().skip(earlier).map(|(line, n)| match n {
        1 => line,
        n => format!("{line} (×{n})"),
    });
    skipped
        .into_iter()
        .chain(shown)
        .chain(failure.map(str::to_string))
        .enumerate()
        .map(|(i, step)| format!("{}. {}", i + 1, for_log(&step)))
        .collect()
}

fn plain(crumb: &Breadcrumb) -> String {
    match crumb.param("Title") {
        Some(title) => format!("Clicked '{title}'"),
        None => format!("Ran {}", crumb.operation),
    }
}

/// How the person did it. Of a panel it says itself that a button did it.
fn by(crumb: &Breadcrumb) -> &'static str {
    match crumb.param("Trigger").unwrap_or_default() {
        "button" if crumb.operation.starts_with("dock.") => "",
        "button" => " with a button",
        "menu" => " from the menu",
        "native-menu" => " from the app menu",
        "palette" => " from the command palette",
        "shortcut" => " with a keyboard shortcut",
        "context-menu" => " from a context menu",
        "drag-drop" => " by drag and drop",
        "dialog" => " in a dialog",
        _ => "",
    }
}

fn outcome(crumb: &Breadcrumb) -> String {
    match crumb.param("Outcome") {
        Some("error" | "failed") => {
            let code = crumb.param("ErrorCode").or(crumb.param("Code"));
            format!(" → error {}", code.unwrap_or("E_UNKNOWN"))
        }
        Some("cancelled") => " (cancelled)".into(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crumb(operation: &str, params: &[(&str, &str)]) -> Breadcrumb {
        Breadcrumb {
            time: "2026-10-17T08:00:00Z".into(),
            operation: operation.into(),
            window: "main".into(),
            operation_id: None,
            params: params
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    /// Not only the crumbs, which the log has checked: an app's sentence and the failure are texts of their own.
    #[test]
    fn a_secret_in_a_sentence_or_in_the_failure_stays_out() {
        let says = |_: &Breadcrumb| Some("Signed in with --token hunter2".to_string());
        let steps = steps(
            &[crumb("login", &[])],
            says,
            Some("Error 401: password=hunter2"),
        );
        assert_eq!(
            steps,
            [
                "1. Signed in with --token [redacted]",
                "2. Error 401: password=[redacted]"
            ]
        );
    }

    /// The journey of Debrief's own steps, with the sentences an app gives.
    #[test]
    fn a_journey_reads_as_numbered_steps() {
        let crumbs = [
            crumb("file.open", &[("Trigger", "drag-drop"), ("Files", "3")]),
            crumb("selection.change", &[("Trigger", "unknown")]),
            crumb("selection.change", &[("Trigger", "unknown")]),
            crumb("dock.popout", &[("Trigger", "button")]),
            crumb("dock.close", &[("Trigger", "shortcut")]),
            crumb("live.on", &[("Trigger", "button")]),
            crumb(
                "export.csv",
                &[
                    ("Trigger", "menu"),
                    ("Title", "Export CSV"),
                    ("Outcome", "error"),
                    ("ErrorCode", "E_IO"),
                ],
            ),
            crumb(
                "startJob",
                &[("Outcome", "failed"), ("Code", "AccessDenied")],
            ),
            crumb("x", &[("Outcome", "error")]),
            crumb(
                "file.export",
                &[("Trigger", "dialog"), ("Outcome", "cancelled")],
            ),
        ];
        let says = |b: &Breadcrumb| {
            (b.operation == "file.open")
                .then(|| format!("Opened {} files", b.param("Files").unwrap()))
        };
        assert_eq!(
            steps(&crumbs, says, Some("Error E_IO: disk full")),
            [
                "1. Opened 3 files by drag and drop",
                "2. Ran selection.change (×2)",
                "3. Ran dock.popout",
                "4. Ran dock.close with a keyboard shortcut",
                "5. Ran live.on with a button",
                "6. Clicked 'Export CSV' from the menu → error E_IO",
                "7. Ran startJob → error AccessDenied",
                "8. Ran x → error E_UNKNOWN",
                "9. Ran file.export in a dialog (cancelled)",
                "10. Error E_IO: disk full",
            ]
        );
        assert!(steps(&[], |_| None, None).is_empty());
    }

    #[test]
    fn every_way_to_start_an_action_has_its_words() {
        for (trigger, words) in [
            ("native-menu", "from the app menu"),
            ("palette", "from the command palette"),
            ("context-menu", "from a context menu"),
        ] {
            let got = steps(&[crumb("x", &[("Trigger", trigger)])], |_| None, None);
            assert_eq!(got, [format!("1. Ran x {words}")]);
        }
    }

    #[test]
    fn long_histories_are_cut() {
        let crumbs: Vec<_> = (0..40).map(|i| crumb(&format!("op{i}"), &[])).collect();
        let got = steps(&crumbs, |_| None, None);
        assert_eq!(got.len(), MAX_STEPS + 1);
        assert_eq!(got[0], "1. … (10 earlier steps)");
        assert_eq!(got[MAX_STEPS], "31. Ran op39");
    }
}
