//! Clock-skew correction commands (per window): set a source's time offset (manually or by aligning two
//! events) and suggest offsets from shared correlation ids. The store keeps the offsets with its events (and in the
//! project) and moves a file's events when its offset changes; event ids stay.

use crate::activity::OpId;
use crate::app::App;
use crate::windows::CurrentWindow;
use crate::CmdResult;
use debrief_core::ports::Bounded;
use debrief_core::skew::{OffsetChange, SetOffsetRequest, SuggestRequest, SuggestResult};

/// Sets a source's clock offset and moves its events.
pub async fn set_source_offset(app: App, state: CurrentWindow, _op: OpId, request: SetOffsetRequest) -> CmdResult<OffsetChange> {
    let win = state.arc().clone();
    let changed = crate::engine::with_store(&state, move |s| {
        let change = s.set_source_offset(&request)?;
        crate::engine::annotate::run(&win, s, &|_| {});
        Ok(change)
    })
    .await;
    // A correction whose ordering failed is applied with its events out of time order: the ordering job repairs it.
    if changed.is_err() {
        crate::store_pane::order_events_if_incomplete(&app, &state);
    }
    let change = changed?;
    log::info!(Source = u64::from(change.source), OffsetMs = change.offset_ms; "Clock offset set");
    Ok(change)
}

/// Offsets that would align each source with a reference, from events sharing a correlation id.
pub async fn suggest_offsets(state: CurrentWindow, request: Option<SuggestRequest>) -> CmdResult<Bounded<SuggestResult>> {
    let request = request.unwrap_or_default();
    crate::engine::with_store(&state, move |s| s.suggest_offsets(&request)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{block, main_window, test_app, TempDir};
    use crate::ErrorCode;

    #[test]
    fn offsets_are_set_suggested_and_refused_through_the_store() {
        let dir = TempDir::new("skew-cmd");
        for host in ["web01", "web02"] {
            std::fs::create_dir_all(dir.0.join(host)).unwrap();
            let skew: i64 = if host == "web02" { -2_500 } else { 0 };
            let text: String = (0..6i64)
                .map(|n| {
                    let ms = 1_791_972_000_000 + n * 7_000 + skew;
                    let t = debrief_core::time::rfc3339_utc_ms(ms, debrief_core::time::Fraction::Millis).unwrap();
                    format!("{{\"@t\":\"{t}\",\"@m\":\"{host} {n}\",\"CorrelationId\":\"c{n}\"}}\n")
                })
                .collect();
            std::fs::write(dir.0.join(host).join("app.clef"), text).unwrap();
        }
        let app = test_app(None);
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        crate::test_support::finished(
            &app,
            block(crate::workspace_commands::open_paths(
                app.handle().clone(),
                main_window(&app),
                vec![dir.0.to_string_lossy().into_owned()],
            )),
        )
        .unwrap();
        let st = || main_window(&app);
        let suggested = block(suggest_offsets(st(), None))
            .unwrap()
            .into_parts()
            .0
            .suggestions
            .into_parts()
            .0;
        assert_eq!(suggested.len(), 1);
        assert_eq!(suggested[0].suggested_ms.abs(), 2_500);
        let target = suggested[0].source;
        let req: SetOffsetRequest =
            serde_json::from_value(serde_json::json!({"kind": "manual", "source": target, "offsetMs": suggested[0].suggested_ms})).unwrap();
        let change = block(set_source_offset(app.handle().clone(), st(), OpId::default(), req)).unwrap();
        assert_eq!((change.source, change.ids_changed_from), (target, None));
        // The corrected source now agrees with the reference: nothing left to suggest for it.
        let after = block(suggest_offsets(st(), None)).unwrap();
        assert_eq!(after.parts().0.suggestions.parts().0[0].current_ms, suggested[0].suggested_ms);
        // Refused: too large.
        let big: SetOffsetRequest =
            serde_json::from_value(serde_json::json!({"kind": "manual", "source": target, "offsetMs": 9_999_999_999i64})).unwrap();
        let e = block(set_source_offset(app.handle().clone(), st(), OpId::default(), big)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Invalid);
        assert!(e.message.contains("too large"), "{}", e.message);
    }
}
