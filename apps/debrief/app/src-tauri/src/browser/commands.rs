//! The browser commands. Thin: they validate every argument, resolve the caller's window (the owner of its
//! browser), run page work off the main thread and turn errors into messages.

use super::approvals::{Approvals, DecisionDto};
use super::hub::BrowserHub;
use super::{emit, BrowserEvent, BrowserState, ChatStatusDto, SourceInfo};
use crate::app::App;
use crate::windows::CurrentWindow;
use crate::{err, CmdResult};
use debrief_ai::browser::{leak::check_store, query::search_for_event, Exit, PageReader, QuerySource, SearchEngine, WebUrl};
use debrief_ai::web::SafeQuery;
use debrief_core::batch::EventId;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const MAX_INPUT_CHARS: usize = 2048;
const MAX_ID_CHARS: usize = 64;

fn hub(app: &App) -> CmdResult<Arc<BrowserHub>> {
    Ok(app.state::<BrowserState>().0.clone())
}

fn approvals(app: &App) -> CmdResult<Arc<Approvals>> {
    Ok(app.state::<Arc<Approvals>>().clone())
}

/// A chat of the calling window (its id as the UI sent it, checked).
fn chat_of(win: &CurrentWindow, session_id: &str) -> CmdResult<String> {
    if session_id.is_empty() || session_id.len() > MAX_ID_CHARS || win.ai.chats.get(session_id).is_none() {
        return Err("this chat no longer exists".into());
    }
    Ok(session_id.to_string())
}

fn bounded(what: &str, s: &str) -> CmdResult<String> {
    let t = s.trim();
    if t.is_empty() {
        return Err(crate::CmdError::from(format!("{what} is empty")));
    }
    if t.chars().count() > MAX_INPUT_CHARS {
        return Err(crate::CmdError::from(format!("{what} is longer than {MAX_INPUT_CHARS} characters")));
    }
    Ok(t.to_string())
}

/// Runs page work on the blocking pool (script replies arrive on the main thread).
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    crate::sync::blocking("the browser task", f).await
}

/// What to open: the address box's text (a page or a search) or a search.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OpenTarget {
    Address { text: String, engine: Option<SearchEngine> },
    Search { query: String, engine: Option<SearchEngine> },
}

/// Opens the address or the search in the user's default browser (ADR 0043): links never load inside Debrief.
pub async fn browser_open(app: App, _win: CurrentWindow, target: OpenTarget) -> CmdResult<String> {
    let hub = hub(&app)?;
    let search = hub.settings().search;
    let url = match target {
        OpenTarget::Address { text, engine } => search.resolve_address(&bounded("the address", &text)?, engine.unwrap_or(search.engine)),
        OpenTarget::Search { query, engine } => search.search_url(engine.unwrap_or(search.engine), &bounded("the search", &query)?),
    }
    .map_err(err)?;
    crate::activity::domain_event("browser.open", None, &[("Site", url.site().as_str())]);
    crate::opener::open_url(url.as_str())?;
    Ok(url.as_str().to_string())
}

/// The search text for an event: drafted by the model (what the leak guard flags in it is taken out), or built by the
/// engine with the privacy guard. The user may edit it before it opens.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventQueryDto {
    pub query: String,
    /// What was taken out for the user's privacy ("2 file paths", "1 names from your logs", "not known: ..."), to type in again.
    pub removed: Vec<String>,
    /// The text with the sentences that stand in the logs, for one click; `query` may be empty then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub with_sentences: Option<String>,
    /// Why the text couldn't be checked against the loaded logs: values from them may still stand in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_checked: Option<String>,
    /// Who wrote the text.
    pub source: QuerySource,
}

/// What the model is asked when it drafts the search for "Search the web for this error".
const SEARCH_QUESTION: &str = "Find web pages that explain this error and how to fix it.";

pub async fn browser_event_query(app: App, win: CurrentWindow, record_id: EventId) -> CmdResult<EventQueryDto> {
    let w = win.arc().clone();
    blocking(move || {
        let engine = || {
            let store = w.engine.store()?;
            search_for_event(store.as_ref(), record_id)
                .map(|q| EventQueryDto {
                    query: q.query,
                    removed: q.removed,
                    with_sentences: q.with_sentences,
                    not_checked: q.not_checked,
                    source: QuerySource::Engine,
                })
                .map_err(|e| crate::CmdError::from(format!("there is no text to search for: {e}")))
        };
        let (_, drafted) = super::research::draft_search(&app, &w, Some(SEARCH_QUESTION), Some(record_id))
            .map_err(|e| crate::CmdError::from(format!("there is no text to search for: {}", e.message)))?;
        if drafted.source == QuerySource::Engine {
            return engine();
        }
        let access = crate::ai::commands::WindowStore(w.clone());
        let report = check_store((&access as &dyn debrief_ai::StoreAccess).into(), &drafted.query, Exit::Text);
        match SafeQuery::of(&report) {
            // The engine's text may hold more.
            Ok(q) if q.query.is_empty() => engine(),
            Err(_) => engine(),
            Ok(q) => Ok(EventQueryDto {
                query: q.query,
                removed: q.removed,
                with_sentences: q.with_sentences,
                not_checked: q.not_checked,
                source: QuerySource::Model,
            }),
        }
    })
    .await
}

fn sources_event(app: &App, owner: &str, chat: &str, hub: &BrowserHub) -> Vec<SourceInfo> {
    let sources: Vec<SourceInfo> = hub.attachments(owner, chat).iter().map(SourceInfo::from).collect();
    emit(
        app,
        owner,
        BrowserEvent::Sources {
            session_id: chat.to_string(),
            sources: sources.clone(),
        },
    );
    sources
}

/// "Add page to AI context": captures the visible page (redacted, capped) for the chat's next question.
pub async fn browser_capture(app: App, win: CurrentWindow, session_id: String) -> CmdResult<Vec<SourceInfo>> {
    let chat = chat_of(&win, &session_id)?;
    let hub = hub(&app)?;
    let owner = win.label().to_string();
    let page = super::reader_page(&app, &owner).ok_or("no web page is open: ask the AI to research or browse first")?;
    let captured = blocking(move || crate::error::lift(page.capture().map_err(err))).await?;
    if captured.text.trim().is_empty() {
        return Err("the page has no readable text yet; wait for it to load and try again".into());
    }
    hub.attach(&owner, &chat, captured);
    crate::activity::domain_event("browser.capture", None, &[("Chat", chat.as_str())]);
    Ok(sources_event(&app, &owner, &chat, &hub))
}

pub async fn browser_sources(app: App, win: CurrentWindow, session_id: String) -> CmdResult<Vec<SourceInfo>> {
    let chat = chat_of(&win, &session_id)?;
    Ok(hub(&app)?.attachments(win.label(), &chat).iter().map(SourceInfo::from).collect())
}

pub async fn browser_discard_sources(app: App, win: CurrentWindow, session_id: String) -> CmdResult<Vec<SourceInfo>> {
    let chat = chat_of(&win, &session_id)?;
    let hub = hub(&app)?;
    hub.discard_attachments(win.label(), &chat);
    Ok(sources_event(&app, win.label(), &chat, &hub))
}

pub fn chat_status(owner: &str, chat: &str, hub: &BrowserHub) -> ChatStatusDto {
    ChatStatusDto {
        session_id: chat.to_string(),
        status: hub.chat(owner, chat).status(),
        research_auto: hub.settings().research.auto,
    }
}

fn status_changed(app: &App, owner: &str, chat: &str, hub: &BrowserHub) -> ChatStatusDto {
    let s = chat_status(owner, chat, hub);
    emit(app, owner, BrowserEvent::ChatStatus(s.clone()));
    s
}

pub async fn browser_chat_status(app: App, win: CurrentWindow, session_id: String) -> CmdResult<ChatStatusDto> {
    let chat = chat_of(&win, &session_id)?;
    let hub = hub(&app)?;
    Ok(chat_status(win.label(), &chat, &hub))
}

/// "Let AI read the browser" for one chat (off by default; ends with the chat).
pub async fn browser_set_read_along(app: App, win: CurrentWindow, session_id: String, on: bool) -> CmdResult<ChatStatusDto> {
    let chat = chat_of(&win, &session_id)?;
    let hub = hub(&app)?;
    hub.chat(win.label(), &chat).set_read_along(on);
    crate::activity::domain_event(
        "browser.readAlong",
        None,
        &[("Chat", chat.as_str()), ("On", if on { "true" } else { "false" })],
    );
    Ok(status_changed(&app, win.label(), &chat, &hub))
}

/// Agent mode for one chat (off by default; ends with the chat). Turning it on starts a new task.
pub async fn browser_set_agent(app: App, win: CurrentWindow, session_id: String, on: bool) -> CmdResult<ChatStatusDto> {
    let chat = chat_of(&win, &session_id)?;
    let hub = hub(&app)?;
    let c = hub.chat(win.label(), &chat);
    if on {
        c.set_agent(true, hub.settings().agent);
    } else {
        c.stop();
        approvals(&app)?.deny_chat(win.label(), &chat);
        super::driving::refresh(&app, win.label());
    }
    crate::activity::domain_event(
        "browser.agent.mode",
        None,
        &[("Chat", chat.as_str()), ("On", if on { "true" } else { "false" })],
    );
    Ok(status_changed(&app, win.label(), &chat, &hub))
}

/// Stop: agent mode ends at once, a waiting approval is denied and a page load is stopped. The user has
/// the browser to themselves again.
pub async fn browser_agent_stop(app: App, win: CurrentWindow, session_id: String) -> CmdResult<ChatStatusDto> {
    let chat = chat_of(&win, &session_id)?;
    let hub = hub(&app)?;
    hub.chat(win.label(), &chat).stop();
    approvals(&app)?.deny_chat(win.label(), &chat);
    if hub.is_driving(win.label(), &chat) {
        super::renderers(&app).map(|r| r.kill(win.label()));
    }
    super::driving::refresh(&app, win.label());
    crate::activity::domain_event("browser.agent.stop", None, &[("Chat", chat.as_str())]);
    Ok(status_changed(&app, win.label(), &chat, &hub))
}

/// "Continue" after the step cap: another batch of steps for the same task.
pub async fn browser_agent_continue(app: App, win: CurrentWindow, session_id: String) -> CmdResult<ChatStatusDto> {
    let chat = chat_of(&win, &session_id)?;
    let hub = hub(&app)?;
    let c = hub.chat(win.label(), &chat);
    if !c.agent() {
        return Err("agent mode is off in this chat".into());
    }
    c.continue_task();
    Ok(status_changed(&app, win.label(), &chat, &hub))
}

/// The user's answer on an approval card.
pub async fn browser_agent_respond(
    app: App,
    win: CurrentWindow,
    session_id: String,
    request_id: u64,
    decision: DecisionDto,
) -> CmdResult<bool> {
    let chat = chat_of(&win, &session_id)?;
    Ok(approvals(&app)?.respond(win.label(), &chat, request_id, decision.into()))
}

/// "Open and let AI read it" on a suggested link: opens it, waits for the page, adds it to the chat as an
/// untrusted source and lets the chat go on with it at once (a new turn). Returns that turn's job.
pub async fn browser_open_and_read(app: App, win: CurrentWindow, session_id: String, url: String) -> CmdResult<u64> {
    let chat = chat_of(&win, &session_id)?;
    let u = WebUrl::parse(&url).map_err(err)?;
    let h = hub(&app)?;
    if !h.was_suggested(win.label(), &chat, u.as_str()) {
        return Err("refused: this link was not suggested in this chat".into());
    }
    let (a, w) = (app.clone(), win.arc().clone());
    crate::error::lift(
        crate::runtime::spawn_blocking(move || {
            let owner = w.label().to_string();
            let page = super::reader_page(&a, &owner)
                .or_else(|| super::visible_page(&a, &owner))
                .ok_or_else(|| "the browser could not be started".to_string())?;
            debrief_ai::browser::PageDriver::navigate(&page, &u).map_err(err)?;
            let capture = page.capture().map_err(err)?;
            let title = capture.title.clone();
            h.attach(&owner, &chat, capture);
            crate::activity::domain_event("browser.openAndRead", None, &[("Site", u.site().as_str())]);
            let emit = crate::ai::commands::chat_emitter(&a, &owner);
            let text = format!(
                "I opened \"{}\" for you: read it and go on with my question.",
                title.chars().take(120).collect::<String>()
            );
            crate::ai::requests::start_turn(&a, &w, &chat, text, Default::default(), emit)
                .map(|id| id.0)
                .map_err(|e| e.message)
        })
        .await
        .map_err(err)?,
    )
}

/// Opens a link a chat suggested in the user's default browser. Only links that chat suggested are opened.
pub async fn browser_open_suggested(app: App, win: CurrentWindow, session_id: String, url: String) -> CmdResult<()> {
    let chat = chat_of(&win, &session_id)?;
    let u = WebUrl::parse(&url).map_err(err)?;
    if !hub(&app)?.was_suggested(win.label(), &chat, u.as_str()) {
        return Err("refused: this link was not suggested in this chat".into());
    }
    crate::opener::open_url(u.as_str())?;
    crate::activity::domain_event("browser.openSuggested", None, &[("Site", u.site().as_str())]);
    Ok(())
}

/// Stop (the status chip): every AI hold on the window's browser ends, waiting approvals are denied and the browser
/// process is ended at once. Returns whether a browser was running.
pub async fn browser_stop(app: App, win: CurrentWindow) -> CmdResult<bool> {
    let hub = hub(&app)?;
    hub.stop_all(win.label());
    for chat in win.ai.chats.list() {
        approvals(&app)?.deny_chat(win.label(), &chat.id);
    }
    let killed = super::renderers(&app).is_some_and(|r| r.kill(win.label()));
    super::driving::refresh(&app, win.label());
    crate::activity::domain_event("browser.stop", None, &[("Killed", if killed { "true" } else { "false" })]);
    Ok(killed)
}

/// Closes the window's research browser (the user's Close after research left it open): gracefully, then by force, and
/// its throwaway profile is removed. Returns whether a browser was open.
pub async fn research_browser_close(app: App, win: CurrentWindow) -> CmdResult<bool> {
    let owner = win.label().to_string();
    let renderers = super::renderers(&app);
    let closed = blocking(move || Ok(renderers.is_some_and(|r| r.close(&owner)))).await?;
    crate::activity::domain_event("browser.researchClose", None, &[("Closed", if closed { "true" } else { "false" })]);
    Ok(closed)
}

/// The kept research profile (Settings ▸ Web browser): on or off, its size and limit, whether a browser uses it, and
/// why it was not used last time. Counting its size runs off the IPC thread.
pub async fn browser_research_profile_status(app: App, _win: CurrentWindow) -> CmdResult<super::sessions::ProfileStatus> {
    let renderers = super::renderers(&app).ok_or("the browser is not available")?;
    blocking(move || Ok(renderers.kept_profile_status())).await
}

/// Clears the kept research profile (cookies, consent, the research pages' history). Refused while a research runs or
/// a browser uses the profile, with the reason and what to do.
pub async fn browser_research_profile_clear(app: App, _win: CurrentWindow) -> CmdResult<super::sessions::ProfileStatus> {
    clear_research_profile(&app).await
}

pub(super) async fn clear_research_profile(app: &App) -> CmdResult<super::sessions::ProfileStatus> {
    use crate::jobs::{JobKind, Jobs};
    let running = app.state::<Jobs>().find_active(|job| job.kind == JobKind::Research);
    if !running.is_empty() {
        return Err("A research is running or waiting. Clear the research profile once it has finished.".into());
    }
    let renderers = super::renderers(app).ok_or("the browser is not available")?;
    blocking(move || {
        renderers.clear_kept_profile()?;
        crate::activity::domain_event("browser.researchProfileClear", None, &[]);
        Ok(renderers.kept_profile_status())
    })
    .await
}
