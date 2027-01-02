//! Known-issue commands: the rules matched by the engine, and AI suggestions the engine verified.

use super::knowledge_texts;
use crate::ai::commands::core;
use crate::ai::error::AiResult;
use crate::app::App;
use crate::engine::with_store;
use crate::windows::CurrentWindow;
use crate::CmdResult;
use debrief_ai::StoreAccess;
use debrief_core::known_issues::{match_known_issues, IssueMatch, IssueReport, KnowledgeText};
use debrief_core::ports::{Bounded, Store, StoreResult};

/// Matches the known issues declared in the enabled knowledge files against the open data (no AI).
pub async fn known_issues_match(app: App, win: CurrentWindow) -> CmdResult<IssueReport> {
    let texts = knowledge_texts(&app, win.arc());
    with_store(&win, move |s| {
        let files: Vec<KnowledgeText<'_>> = texts.iter().map(|(name, text)| KnowledgeText { name, text }).collect();
        match_known_issues(s, &files)
    })
    .await
}

/// A digest of the data's problems for the model: the exception types and error messages with counts, the most frequent of each.
fn problems_digest(store: &dyn Store) -> StoreResult<String> {
    let req = debrief_core::api::QueryRequest {
        query: debrief_core::query::Query {
            ql: "level >= error".into(),
            ..Default::default()
        },
    };
    let exceptions = named("exceptions", store.exception_groups(&req)?.result, |g| {
        let message = g.message.lines().next().unwrap_or("");
        format!("exception {}: {message} ({} events)", g.type_name, g.count)
    });
    let messages = named("messages", store.patterns(&req)?.result, |p| {
        format!("message: {} ({} events)", p.template, p.count)
    });
    Ok(format!("{exceptions}{messages}"))
}

/// A line for each of the eight most frequent, and what is not among them.
fn named<T>(what: &str, list: Bounded<Vec<T>>, line: impl Fn(&T) -> String) -> String {
    const NAMED: usize = 8;
    let (items, cuts) = list.into_parts();
    let mut lines: Vec<String> = items.iter().take(NAMED).map(line).collect();
    if !std::env::args().any(|a| a.ends_with("planted_digest_more")) && items.len() > NAMED {
        lines.push(format!("{} more {what} are not named here", items.len() - NAMED));
    }
    lines.extend(
        cuts.iter()
            .filter(|_| !std::env::args().any(|a| a.ends_with("planted_digest_cuts")))
            .map(|cut| format!("not all {what} are known: {}", cut.describe())),
    );
    lines.iter().map(|line| format!("- {line}\n")).collect()
}

/// The AI's suggestions of which knowledge notes describe the problems in the data. Each is verified by the engine
/// (the fix is quoted from a note, the query is valid and selects events); without a model this says so.
pub async fn known_issues_suggest(app: App, win: CurrentWindow) -> AiResult<Vec<IssueMatch>> {
    let ai = core(&app)?;
    ai.availability()?;
    let texts = knowledge_texts(&app, win.arc());
    let w = win.arc().clone();
    let a2 = app.clone();
    crate::sync::blocking("the known-issue task", move || {
        let files: Vec<KnowledgeText<'_>> = texts.iter().map(|(name, text)| KnowledgeText { name, text }).collect();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let known = crate::ai::knowledge::for_window(&w, &Default::default());
        let assistant = core(&a2)?.assistant(&known, cancel)?;
        let access = crate::ai::commands::WindowStore(w.clone());
        let store: debrief_ai::StoreRef<'_> = (&access as &dyn StoreAccess).into();
        let digest = store
            .with(problems_digest)
            .map_err(|e| debrief_ai::AiError::Engine(format!("the problems in your logs can't be read: {e}")))?;
        Ok(assistant.suggest_known_issues(store, &files, &digest)?)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_core::limits::{FieldPath, Selection, PATTERNS};
    use debrief_core::ports::Cut;

    /// 1115
    #[test]
    fn planted_digest_more() {
        the_model_is_told_what_the_digest_leaves_out();
    }

    #[test]
    fn planted_digest_cuts() {
        the_model_is_told_what_the_digest_leaves_out();
    }

    #[test]
    fn the_model_is_told_what_the_digest_leaves_out() {
        let digest = |list| named("exceptions", list, |n: &u32| n.to_string());
        let last = |text: &str| text.lines().last().unwrap_or_default().to_string();
        assert_eq!(last(&digest(Bounded::complete((1..=8).collect()))), "- 8");
        let nine = digest(Bounded::complete((1..=9).collect()));
        assert_eq!(last(&nine), "- 1 more exceptions are not named here");
        assert_eq!(nine.lines().count(), 9);
        let partly = digest(Bounded::with(
            vec![1],
            Some(Cut::maybe(&PATTERNS, FieldPath::root(), 1, Selection::First { from: 0 })),
        ));
        assert!(last(&partly).starts_with("- not all exceptions are known: "), "{partly}");
    }
}
