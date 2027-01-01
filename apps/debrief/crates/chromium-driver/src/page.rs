//! One page (tab) of a running browser.

use crate::answer::Answering;
use crate::cdp::Connection;
use crate::{Error, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// How long a command on a page may take once the browser has started (the product; tests judge every answer instead,
/// [`crate::Answers::Judged`]).
const CALL: Duration = Duration::from_secs(10);
/// URL patterns blocked by [`Page::block_heavy`].
const HEAVY: &[&str] = &[
    "*.png", "*.jpg", "*.jpeg", "*.gif", "*.webp", "*.avif", "*.svg", "*.ico", "*.woff", "*.woff2", "*.ttf", "*.otf", "*.mp4", "*.webm",
    "*.mp3", "*.ogg",
];

/// What a page says about a load ([`Page::loading`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loading {
    /// Nothing began, or it has ended.
    Ended,
    GoesOn,
    NotKnown,
}

const ADDRESS: &str = "location.href";
const LOAD_BEGAN: &str = "Page.frameStartedLoading";
const LOAD_ENDED: &str = "Page.frameStoppedLoading";

pub struct Page {
    pub(crate) answering: Arc<Answering>,
    pub(crate) conn: Arc<Connection>,
    pub(crate) session: String,
    pub(crate) target: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    pub url: String,
    pub title: String,
}

impl Page {
    /// Opens a new page (a tab beside the others) and attaches to it. `phase` names the step in the log.
    pub(crate) fn attach(answering: Arc<Answering>, phase: &str) -> Result<Page> {
        let t = answering.ask(None, "Target.createTarget", json!({"url": "about:blank"}), phase, CALL)?;
        let target = str_of(&t, "targetId")?;
        Page::adopt(answering, target, phase)
    }

    /// Attaches to the existing page `target` (for example the one the browser opened with).
    pub(crate) fn adopt(answering: Arc<Answering>, target: String, phase: &str) -> Result<Page> {
        let s = answering.ask(
            None,
            "Target.attachToTarget",
            json!({"targetId": target, "flatten": true}),
            phase,
            CALL,
        )?;
        let session = str_of(&s, "sessionId")?;
        let conn = answering.conn.clone();
        conn.watch(&session);
        conn.watch(&target);
        let p = Page {
            answering,
            conn,
            session,
            target,
        };
        p.call_while("Page.enable", json!({}), phase)?;
        p.call_while("Network.enable", json!({}), phase)?;
        // Downloads are never wanted from a page that is only read.
        let _ = p
            .answering
            .ask(None, "Browser.setDownloadBehavior", json!({"behavior": "deny"}), phase, CALL);
        Ok(p)
    }

    /// The page is gone: its window or tab was closed (by the user), it crashed, or the browser connection ended.
    /// The browser reported this page's session or target gone (its window or tab was closed, it crashed); unlike
    /// [`Page::is_closed`] it does not look at the connection, so a caller that has just checked the connection reads one
    /// state, not two ([`crate::Chromium::gone`]).
    pub(crate) fn detached(&self) -> bool {
        self.conn.is_gone(&self.session) || self.conn.is_gone(&self.target)
    }

    pub fn is_closed(&self) -> bool {
        self.conn.is_closed() || self.conn.is_gone(&self.session) || self.conn.is_gone(&self.target)
    }

    /// Asks the browser whether this page still exists (for a close the browser did not report as an event).
    /// `Ok(false)`: it is gone; an error says nothing either way.
    pub fn exists(&self) -> Result<bool> {
        if self.is_closed() {
            return Ok(false);
        }
        let r = self
            .answering
            .ask(None, "Target.getTargets", json!({}), "asking whether the page exists", CALL)?;
        Ok(r.get("targetInfos")
            .and_then(Value::as_array)
            .is_some_and(|t| t.iter().any(|i| i.get("targetId").and_then(Value::as_str) == Some(&self.target))))
    }

    /// A call on the page: [`Error::Closed`] once the page is gone, whatever the browser answers.
    fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_while(method, params, "driving the page")
    }

    /// [`Page::call`] with the step it belongs to, for the log.
    fn call_while(&self, method: &str, params: Value, phase: &str) -> Result<Value> {
        self.call_within(method, params, phase, CALL)
    }

    /// [`Page::call_while`], its answer waited for at most `wait` (the caller's own remaining time).
    fn call_within(&self, method: &str, params: Value, phase: &str, wait: Duration) -> Result<Value> {
        if self.is_closed() {
            return Err(Error::Closed);
        }
        self.closed_wins(self.answering.ask(Some(&self.session), method, params, phase, wait))
    }

    fn closed_wins<T>(&self, r: Result<T>) -> Result<T> {
        if self.is_closed() {
            return Err(Error::Closed);
        }
        r
    }

    /// Waits for the page's load event; a page closed meanwhile ends the wait at once. Within `timeout`, except in the test
    /// form ([`crate::Answers::Judged`]), where the load is waited for while the browser is there.
    fn wait_load(&self, since: u64, timeout: Duration) -> Result<()> {
        let (s, t) = (self.session.clone(), self.target.clone());
        let pred = |e: &crate::cdp::Event| (e.method == "Page.loadEventFired" && e.session.as_deref() == Some(&s)) || ends(e, &s, &t);
        if self.answering.judges_loads() {
            let loaded = self
                .answering
                .await_event(since, "the page load", "loading a page", pred)
                .map(|_| ());
            return self.closed_wins(loaded);
        }
        let ev = self.conn.wait_event(since, timeout, pred);
        if self.is_closed() {
            return Err(Error::Closed);
        }
        ev.map(|_| ()).ok_or_else(|| {
            log::warn!("The page did not finish loading within {timeout:?}");
            Error::Timeout(format!("the page load, not finished within {timeout:?}"))
        })
    }

    /// Loads `url` and waits for the load event (or `timeout`).
    pub fn navigate(&self, url: &str, timeout: Duration) -> Result<()> {
        let since = self.conn.mark();
        let r = self.call("Page.navigate", json!({"url": url}))?;
        if let Some(e) = r.get("errorText").and_then(Value::as_str) {
            return Err(Error::Protocol(format!("the page did not load: {e}")));
        }
        self.wait_load(since, timeout)
    }

    pub fn back(&self, timeout: Duration) -> Result<()> {
        let h = self.call("Page.getNavigationHistory", json!({}))?;
        let cur = h.get("currentIndex").and_then(Value::as_i64).unwrap_or(0);
        let id = h
            .get("entries")
            .and_then(|e| e.get((cur - 1).max(0) as usize))
            .and_then(|e| e.get("id"))
            .and_then(Value::as_i64)
            .ok_or_else(|| Error::Protocol("there is no earlier page".into()))?;
        let since = self.conn.mark();
        self.call("Page.navigateToHistoryEntry", json!({"entryId": id}))?;
        match self.wait_load(since, timeout) {
            Err(Error::Closed) => Err(Error::Closed),
            _ => Ok(()),
        }
    }

    /// Evaluates a JavaScript expression in the page and returns its value.
    pub fn evaluate(&self, expression: &str) -> Result<Value> {
        self.evaluate_within(expression, CALL)
    }

    /// [`Page::evaluate`], its answer waited for at most `wait`: a caller that polls inside its own time passes what is
    /// left of it, so one look the browser answers late cannot outlast the caller's time (the fixed [`CALL`] ended a 15 s
    /// wait at 10 s in the canonical driver, CI run 8060). A timeout names the command and `wait`.
    pub fn evaluate_within(&self, expression: &str, wait: Duration) -> Result<Value> {
        let r = self.call_within(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "awaitPromise": true, "timeout": 8000}),
            "driving the page",
            wait,
        )?;
        if let Some(d) = r.get("exceptionDetails") {
            let m = d
                .pointer("/exception/description")
                .or_else(|| d.get("text"))
                .and_then(Value::as_str)
                .unwrap_or("script error");
            return Err(Error::Protocol(m.to_string()));
        }
        Ok(r.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    pub fn info(&self) -> Result<Info> {
        let r = self.closed_wins(self.answering.ask(
            None,
            "Target.getTargetInfo",
            json!({"targetId": self.target}),
            "reading the page's address and title",
            CALL,
        ))?;
        let g = |k: &str| {
            r.pointer(&format!("/targetInfo/{k}"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        Ok(Info {
            url: g("url"),
            title: g("title"),
        })
    }

    /// A bounded excerpt of the visible text, for challenge detection.
    pub fn text_excerpt(&self) -> Result<String> {
        self.text_excerpt_within(CALL)
    }

    fn text_excerpt_within(&self, wait: Duration) -> Result<String> {
        let v = self.evaluate_within("document.body ? document.body.innerText.slice(0, 4000) : ''", wait)?;
        Ok(v.as_str().unwrap_or("").to_string())
    }

    pub fn load_finished(&self) -> Result<bool> {
        self.load_finished_within(CALL)
    }

    /// [`Page::load_finished`], its answer waited for at most `wait` ([`Page::evaluate_within`]).
    pub fn load_finished_within(&self, wait: Duration) -> Result<bool> {
        Ok(self.evaluate_within("document.readyState", wait)?.as_str() == Some("complete"))
    }

    /// The moment from which [`Page::loading`] looks.
    pub fn mark(&self) -> u64 {
        self.conn.mark()
    }

    /// Whether the page began to load something after `since` and has ended it. The browser says so before the server answers, while the old
    /// page is still open and complete. The frame of a page has the id of its target.
    pub fn loading(&self, since: u64) -> Loading {
        let ours = |e: &crate::cdp::Event| {
            matches!(e.method.as_str(), LOAD_BEGAN | LOAD_ENDED)
                && e.session.as_deref() == Some(&self.session)
                && e.params.get("frameId").and_then(Value::as_str) == Some(&self.target)
        };
        match self.conn.last_event(since, ours) {
            Ok(Some(e)) if e.method == LOAD_BEGAN => Loading::GoesOn,
            Ok(_) => Loading::Ended,
            Err(crate::cdp::Dropped) => Loading::NotKnown,
        }
    }

    /// The address as the page itself writes it (`location.href`), its answer waited for at most `wait`.
    pub fn address_within(&self, wait: Duration) -> Result<String> {
        match self.evaluate_within(ADDRESS, wait)? {
            Value::String(at) => Ok(at),
            _ => Err(Error::Protocol("the page gave no address".into())),
        }
    }

    /// Ends what the page is loading; it stays where it is then.
    pub fn stop_loading(&self) -> Result<()> {
        self.call("Page.stopLoading", json!({})).map(|_| ())
    }

    /// The challenge this page shows, if any.
    pub fn challenge(&self) -> Result<Option<crate::Challenge>> {
        self.challenge_within(CALL)
    }

    /// [`Page::challenge`], each of its looks waited for at most `wait` ([`Page::evaluate_within`]).
    pub fn challenge_within(&self, wait: Duration) -> Result<Option<crate::Challenge>> {
        let i = self.info()?;
        Ok(crate::detect_challenge(&i.url, &i.title, &self.text_excerpt_within(wait)?))
    }

    /// A PNG of the page, base64-encoded (diagnostics of the live test).
    pub fn screenshot_png(&self) -> Result<String> {
        let r = self.call("Page.captureScreenshot", json!({"format": "png"}))?;
        str_of(&r, "data")
    }

    /// Blocks images, fonts and media (not needed when nobody looks at the page).
    pub fn block_heavy(&self, on: bool) -> Result<()> {
        let urls: &[&str] = if on { HEAVY } else { &[] };
        self.call("Network.setBlockedURLs", json!({"urls": urls})).map(|_| ())
    }
}

/// An event that ends the page with this session and target.
fn ends(e: &crate::cdp::Event, session: &str, target: &str) -> bool {
    let id = |k: &str| e.params.get(k).and_then(Value::as_str);
    matches!(
        e.method.as_str(),
        "Target.detachedFromTarget" | "Target.targetDestroyed" | "Target.targetCrashed"
    ) && (id("sessionId") == Some(session) || id("targetId") == Some(target))
}

fn str_of(v: &Value, k: &str) -> Result<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| Error::Protocol(format!("no {k} in the reply")))
}
