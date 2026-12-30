//! The tray and menu-bar icons (Windows' notification area, macOS' menu bar, Linux' status notifier): one per item, with live pictures.
//!
//! What an icon draws is `tray_model`'s to say, what its menu holds is [`crate::tray_menu`]'s. This module decides what happens to the
//! icons: [`apply`] takes a [`TrayCommand`] and tells the system through [`IconOps`]. Whoever implements that brings the work to the
//! thread that the system asks for. Before the first reading, and while the agent is away, the pictures of [`static_icon_bytes`] and the
//! frames of `TrayItems::unavailable_frames` stand in.

use crate::background;
use crate::logging;
use crate::tray_look::Look;
use crate::tray_menu::{Entry, Menus};
use crate::tray_model::{plan_sync, Frame, ItemSpec};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// The tray id of an item.
pub fn tray_id(item: &str) -> String {
    format!("dyno-{item}")
}

/// The ids of the items that have a tray icon, and which of them currently show a drawn picture.
#[derive(Default)]
pub struct TrayState {
    /// The spec each existing icon was made from (what [`plan_sync`] compares the wanted items with).
    items: Mutex<HashMap<String, ItemSpec>>,
    /// The menu that every icon has now.
    menu: Mutex<Vec<Entry>>,
    painted: Mutex<HashMap<String, bool>>,
    /// Per item: what was last sent and how many frames were drawn (the tooltip changes rarely, a picture every second).
    drawn: Mutex<HashMap<String, Drawn>>,
    /// Per item: how many pictures in a row were refused (the log tells the first, then a count, then the recovery).
    refused: Mutex<HashMap<String, u32>>,
    /// Every icon the app wants (its spec and the frame it starts with), whether or not the OS took it yet: what [`verify`] adds
    /// again when an icon is missing or not shown (the login start, when the taskbar or menu bar is not ready for the first add).
    wanted: Mutex<BTreeMap<String, (ItemSpec, Option<Frame>)>>,
    /// Whether the follow-up checks of [`start_checks`] have been started.
    verify_started: AtomicBool,
}

/// What one item last showed: the tooltip and the picture sent, and how many frames were drawn.
#[derive(Default)]
struct Drawn {
    tooltip: String,
    look: Option<Look>,
    count: u64,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The static icon: the macOS template image, or the light/dark variant for the taskbar.
pub fn static_icon_bytes(dark_taskbar: bool) -> &'static [u8] {
    if cfg!(target_os = "macos") {
        include_bytes!("../icons/tray/dyno-tray-normal-18ptTemplate@2x.png")
    } else if dark_taskbar {
        include_bytes!("../icons/tray/dyno-tray-normal-dark-32.png")
    } else {
        include_bytes!("../icons/tray/dyno-tray-normal-light-32.png")
    }
}

/// Whether the taskbar or menu bar is dark (dark when unknown).
pub fn dark_taskbar() -> bool {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        winreg::RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|k| k.get_value::<u32, _>("SystemUsesLightTheme"))
            .map(|v| v == 0)
            .unwrap_or(true)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// The notification-area icon size now: the taskbar's DPI on Windows (queried from the taskbar window, cheap enough for every
/// update, so a DPI change shows within a second), 22 px on Linux, 18 on macOS (unused there).
pub fn native_icon_px() -> u32 {
    #[cfg(windows)]
    {
        windows_dpi::taskbar_dpi().map_or(16, crate::tray_look::taskbar_px)
    }
    #[cfg(target_os = "macos")]
    {
        18
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        22
    }
}

#[cfg(windows)]
mod windows_dpi {
    //! `GetDpiForWindow` on the taskbar window; the calls are plain queries.
    #![allow(unsafe_code)]
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;

    pub fn taskbar_dpi() -> Option<u32> {
        let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
        // Safety: a null-terminated class name that outlives the call; the result is only a handle value.
        let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
        if hwnd.is_null() {
            return None;
        }
        // Safety: `hwnd` came from FindWindowW a moment ago; 0 means it is gone.
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        (dpi != 0).then_some(dpi)
    }
}

/// What the agent link's thread asks of the tray. Owned data only: the main thread applies it.
#[derive(Debug, Clone)]
pub enum TrayCommand {
    /// Make the icons match `specs`; `initial` are the frames the new icons start with.
    Sync {
        /// The wanted items.
        specs: Vec<ItemSpec>,
        /// Unavailable frames by item id.
        initial: Vec<(String, Frame)>,
    },
    /// Draw a frame on an item.
    Paint {
        /// The item.
        item: String,
        /// What to draw.
        frame: Frame,
    },
    /// The agent is away: show these frames and send every tooltip again with the next live picture.
    Disconnected {
        /// The unavailable frame of every item.
        frames: Vec<(String, Frame)>,
    },
    /// Give every icon this menu, those that are made later too.
    Menu {
        /// The menu, from top to bottom.
        entries: Vec<Entry>,
    },
    /// Log, a few seconds after the icons were made, what the OS shows of each (the evidence a diagnostic bundle needs when icons are
    /// missing); changes nothing.
    Diagnose,
    /// Check that the OS shows every wanted icon, and add again each one that it does not (follow-up number `pass` after the start).
    Verify {
        /// Which follow-up check this is, from 0.
        pass: u32,
    },
}

/// Whether the OS shows an icon now (the add can be accepted by the call and still show nothing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// The OS holds the icon and shows it.
    Yes,
    /// It does not, and why (for the log).
    No(String),
}

/// The pauses before each follow-up check of the icons after the start: the first add can fail or be dropped while the login is
/// still building the taskbar (Windows), the menu bar (macOS) or waiting for a status-notifier host (Linux), and no event says
/// when it is ready. The checks cover about three minutes.
const VERIFY_DELAYS_SECS: [u64; 9] = [1, 2, 4, 8, 15, 30, 30, 45, 60];

/// The pause before follow-up check number `pass` (counted from 0), or none when the checks are over.
pub fn verify_delay(pass: u32) -> Option<std::time::Duration> {
    VERIFY_DELAYS_SECS.get(pass as usize).map(|s| std::time::Duration::from_secs(*s))
}

/// What [`apply`] asks of the system's icons.
///
/// **Make, change and drop an icon on the main thread only**, and keep its handle in a type that isn't `Send`. AppKit's status items and
/// the libraries around them count their users without atomics: a handle that is only cloned or dropped on another thread races the main
/// thread, and when the last one goes there, AppKit removes the item on that thread and ends the app with SIGTRAP. Dyno crashed so twice
/// in a macOS VM. So other threads send a [`TrayCommand`], never a handle.
///
/// An icon keeps its place only when the system meets it under the same name again (ADR 0028). Whoever makes the icons does this, or
/// uses a tray that does it by the item's id:
/// - Windows: the icon gets the GUID of [`crate::tray_identity::guid_for_tray_id`] when it is made, never later.
/// - macOS: `tray_position::restore` puts the saved place back **before** the icon is made, and the icon gets the name of
///   [`crate::tray_identity::autosave_name_for_tray_id`] before it shows. When Dyno quits, `save_positions` runs before the icons go.
pub trait IconOps {
    /// Makes the icon of `spec`, starting with `initial`; `tooltip` is the text the OS registers with the icon (never a generic
    /// app name, or the OS records it as the icon's initial tooltip). Log [`describe_made`] when it worked.
    fn make(&mut self, spec: &ItemSpec, initial: Option<&Frame>, tooltip: &str) -> Result<(), String>;
    /// Gives the icon of item `id` this menu.
    fn set_menu(&mut self, id: &str, menu: &[Entry]) -> Result<(), String>;
    /// Removes the icon of item `id`.
    fn remove(&mut self, id: &str);
    /// Sets the picture of item `id` when `picture`, and its tooltip when `tooltip` (never called with neither).
    fn draw(&mut self, id: &str, frame: &Frame, picture: bool, tooltip: bool) -> Result<(), String>;
    /// Copies the OS's saved position of item `id` aside (macOS).
    fn save_position(&mut self, id: &str);
    /// Whether the OS shows the icon of item `id` now (a made icon the OS dropped, or never took, is not shown).
    fn shown(&mut self, id: &str) -> Shown;
    /// Whether a check may remove and make again an icon that is not shown. Windows and Linux: yes (the shell or host dropped the
    /// add). macOS: never. The check reads the local window, which can be wrong while the menu bar or ControlCenter is not ready, and
    /// a re-make was followed by one crash of the app in a test run. [`remakes_unshown_here`] is the answer.
    fn remakes_unshown(&self) -> bool;
    /// Platform facts about item `id` for the log (macOS: the window server's view of the item; Windows: whether the shell holds it
    /// and the `TaskbarCreated` re-adds).
    fn detail(&mut self, id: &str) -> String;
    /// Platform facts for the log that do not belong to one item (macOS: ControlCenter's pid and start time, whether Dyno is
    /// active; Windows: Explorer's pid and start time).
    fn context(&mut self) -> String;
    /// What it usually means when none of the icons is shown a few seconds after they were made, if the platform has such a cause:
    /// [`off_screen_hint_here`].
    fn off_screen_hint(&self) -> Option<&'static str>;
}

/// What [`IconOps::remakes_unshown`] answers on this system.
pub fn remakes_unshown_here() -> bool {
    !cfg!(target_os = "macos")
}

/// What [`IconOps::off_screen_hint`] answers on this system.
pub fn off_screen_hint_here() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("none of Dyno's menu-bar items is on screen: the lines above say whether the session has a menu bar and whether ControlCenter is running")
    } else if cfg!(windows) {
        Some("Explorer shows none of Dyno's icons: they may sit in the overflow, or Explorer was not ready (see the GUID and TaskbarCreated lines)")
    } else {
        None
    }
}

/// The line for the log when an icon was made; `identity` says how the system knows it.
pub fn describe_made(spec: &ItemSpec, identity: &str) -> String {
    format!(
        "tray icon {} created (metric {}, {identity}; on Windows 11 a new icon may sit in the overflow until it is pinned in Settings > Personalization > Taskbar)",
        tray_id(&spec.id),
        crate::tray_model::metric_name(&spec.metric)
    )
}

/// Does what `cmd` says, on the thread that owns the icons, in the order in which commands arrive. After the first
/// [`TrayCommand::Sync`] the follow-up checks start ([`start_checks`]), whatever became of the icons; `send` brings a command to this
/// function again.
///
/// # Errors
/// The first icon that could not be made, and why. It is tried again by the checks.
pub fn handle<O: IconOps>(
    ops: &mut O,
    state: &TrayState,
    cmd: TrayCommand,
    send: impl Fn(TrayCommand) + Clone + Send + 'static,
) -> Result<(), String> {
    let icons_change = matches!(cmd, TrayCommand::Sync { .. });
    #[cfg(windows)]
    if icons_change {
        crate::tray_start::log_once();
    }
    let applied = apply(ops, state, cmd);
    if icons_change {
        start_checks(state, send);
    }
    applied
}

/// Applies one command to the icons and the bookkeeping, in the order commands arrive. This is the only place that decides what
/// the tray does. It runs on the thread that owns the icons, and in the tests on a thread standing in for it.
fn apply<O: IconOps>(ops: &mut O, state: &TrayState, cmd: TrayCommand) -> Result<(), String> {
    match cmd {
        TrayCommand::Sync { specs, initial } => {
            let plan = plan_sync(&lock(&state.items), &specs);
            logging::info(&format!(
                "tray sync: {} item(s) wanted, removing {:?}, making {:?}, keeping {:?} with a new style or metric",
                specs.len(),
                plan.remove,
                plan.create.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
                plan.update.iter().map(|s| s.id.as_str()).collect::<Vec<_>>()
            ));
            for id in &plan.remove {
                logging::info(&format!("tray icon {}: removing it (it is no longer in the layout)", tray_id(id)));
                // AppKit may forget the position of a removed status item: keep a copy.
                ops.save_position(id);
                ops.remove(id);
                forget(state, id);
                lock(&state.wanted).remove(id);
            }
            for spec in &plan.update {
                // The icon stays: its new spec is recorded and its first frame painted at once (with the tooltip sent again), so
                // the new style shows without waiting for the next reading.
                let first = initial.iter().find(|(id, _)| id == &spec.id).map(|(_, f)| f.clone());
                lock(&state.wanted).insert(spec.id.clone(), (spec.clone(), first.clone()));
                lock(&state.items).insert(spec.id.clone(), spec.clone());
                lock(&state.drawn).remove(&spec.id);
                if let Some(frame) = first {
                    paint_one(ops, state, &spec.id, &frame);
                }
            }
            let mut first_error = None;
            for spec in &plan.create {
                let first = initial.iter().find(|(id, _)| id == &spec.id).map(|(_, f)| f);
                lock(&state.wanted).insert(spec.id.clone(), (spec.clone(), first.cloned()));
                // One icon the OS refuses must not stop the others, and is tried again by `Verify`.
                if let Err(e) = make_one(ops, state, spec, first) {
                    logging::info(&format!(
                        "tray icon {}: could not be added: {e}; it is tried again in the follow-up checks",
                        tray_id(&spec.id)
                    ));
                    first_error.get_or_insert(e);
                }
            }
            if !plan.create.is_empty() {
                let context = ops.context();
                logging::info(&format!("tray sync: {} icon(s) made; {context}", plan.create.len()));
            }
            first_error.map_or(Ok(()), Err)
        }
        TrayCommand::Paint { item, frame } => {
            paint_one(ops, state, &item, &frame);
            Ok(())
        }
        TrayCommand::Disconnected { frames } => {
            for (id, frame) in &frames {
                // The next picture's tooltip is always sent again.
                lock(&state.drawn).remove(id);
                paint_one(ops, state, id, frame);
            }
            Ok(())
        }
        TrayCommand::Menu { entries } => {
            *lock(&state.menu) = entries;
            let ids: Vec<String> = lock(&state.items).keys().cloned().collect();
            for id in &ids {
                give_menu(ops, state, id);
            }
            Ok(())
        }
        TrayCommand::Verify { pass } => {
            verify(ops, state, pass);
            Ok(())
        }
        TrayCommand::Diagnose => {
            diagnose(ops, state);
            Ok(())
        }
    }
}

/// Makes the icon of `spec` and records it as existing.
fn make_one<O: IconOps>(ops: &mut O, state: &TrayState, spec: &ItemSpec, first: Option<&Frame>) -> Result<(), String> {
    let tooltip = first_tooltip(spec, first);
    ops.make(spec, first, &tooltip)?;
    lock(&state.items).insert(spec.id.clone(), spec.clone());
    give_menu(ops, state, &spec.id);
    Ok(())
}

/// Gives the icon of `id` the menu of now. A refusal is logged: the icon works without it, and the next menu is tried again.
fn give_menu<O: IconOps>(ops: &mut O, state: &TrayState, id: &str) {
    let menu = lock(&state.menu).clone();
    if let Err(e) = ops.set_menu(id, &menu) {
        logging::warn(&format!("tray icon {}: the menu could not be set: {e}", tray_id(id)));
    }
}

/// Forgets what was drawn on the icon of `id`, so the next frame draws it whole.
fn forget(state: &TrayState, id: &str) {
    lock(&state.items).remove(id);
    lock(&state.painted).remove(id);
    lock(&state.drawn).remove(id);
    lock(&state.refused).remove(id);
}

/// One follow-up check: every wanted icon that was never made, or that the OS does not show, is made again. Returns how many are
/// still missing. Logs each add outcome, and a summary line on the first and last check and whenever something was wrong.
fn verify<O: IconOps>(ops: &mut O, state: &TrayState, pass: u32) -> usize {
    let wanted: Vec<(String, (ItemSpec, Option<Frame>))> = lock(&state.wanted).iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let (mut shown, mut repaired, mut missing) = (0, 0, 0);
    for (id, (spec, first)) in &wanted {
        let present = lock(&state.items).contains_key(id);
        let why = if present {
            match ops.shown(id) {
                Shown::Yes => None,
                Shown::No(why) => Some(why),
            }
        } else {
            Some("it was never added".to_string())
        };
        let Some(why) = why else {
            shown += 1;
            continue;
        };
        if present && !ops.remakes_unshown() {
            // macOS: the check can be wrong while the menu bar or ControlCenter is not ready (it called a good login "not shown"), and a
            // re-make was followed by one crash of the app in a test run. The check reports and leaves the icon.
            missing += 1;
            logging::info(&format!(
                "tray check #{pass}: icon {} is not shown ({why}); not made again on this platform",
                tray_id(id)
            ));
            continue;
        }
        logging::info(&format!(
            "tray check #{pass}: icon {} is not shown ({why}); adding it again",
            tray_id(id)
        ));
        if present {
            logging::info(&format!("tray icon {}: removing it to add it again", tray_id(id)));
            ops.remove(id);
            forget(state, id);
        }
        match make_one(ops, state, spec, first.as_ref()) {
            Ok(()) => {
                repaired += 1;
                logging::info(&format!("tray check #{pass}: icon {} added again", tray_id(id)));
            }
            Err(e) => {
                missing += 1;
                logging::info(&format!("tray check #{pass}: icon {} could not be added again: {e}", tray_id(id)));
            }
        }
    }
    if pass == 0 || repaired + missing > 0 || verify_delay(pass + 1).is_none() {
        logging::info(&format!(
            "tray check #{pass}: {} wanted, {shown} shown, {repaired} added again, {missing} still missing",
            wanted.len()
        ));
    }
    missing
}

/// How long after the icons were made [`diagnose`] looks at what the OS shows.
const DIAGNOSE_AFTER_SECS: u64 = 5;

/// Logs what the OS shows of every wanted icon, with the platform's facts, and one summary line when none is shown (ER-27).
fn diagnose<O: IconOps>(ops: &mut O, state: &TrayState) {
    let wanted: Vec<String> = lock(&state.wanted).keys().cloned().collect();
    let context = ops.context();
    let mut shown = 0;
    for id in &wanted {
        let is_shown = ops.shown(id);
        let detail = ops.detail(id);
        let (word, why) = match &is_shown {
            Shown::Yes => ("shown", String::new()),
            Shown::No(why) => ("NOT shown", format!(" ({why})")),
        };
        shown += usize::from(is_shown == Shown::Yes);
        logging::info(&format!("tray diagnose: icon {} {word}{why}; {detail}", tray_id(id)));
    }
    logging::info(&format!(
        "tray diagnose: {shown} of {} icon(s) shown {DIAGNOSE_AFTER_SECS} s after they were made; {context}",
        wanted.len()
    ));
    if shown == 0 && !wanted.is_empty() {
        if let Some(hint) = ops.off_screen_hint() {
            logging::info(&format!("tray diagnose: {hint}"));
        }
    }
}

/// Starts the follow-up checks, once per `state`: a look after a few seconds that only goes to the log, and a check after each
/// [`verify_delay`] that adds a missing icon again. The first add at login can fail without a sign (Windows' taskbar, the menu bar or a
/// status-notifier host that is not up yet).
fn start_checks(state: &TrayState, send: impl Fn(TrayCommand) + Clone + Send + 'static) {
    start_checks_at(state, send, Duration::from_secs(DIAGNOSE_AFTER_SECS), verify_delay);
}

fn start_checks_at(
    state: &TrayState,
    send: impl Fn(TrayCommand) + Clone + Send + 'static,
    diagnose_after: Duration,
    delay_of: impl Fn(u32) -> Option<Duration> + Send + 'static,
) {
    if state.verify_started.swap(true, Ordering::SeqCst) {
        return;
    }
    let diagnose = send.clone();
    background::run("tray-diagnose", move || {
        std::thread::sleep(diagnose_after);
        diagnose(TrayCommand::Diagnose);
    });
    background::run("tray-checks", move || {
        let mut pass = 0;
        while let Some(wait) = delay_of(pass) {
            std::thread::sleep(wait);
            send(TrayCommand::Verify { pass });
            pass += 1;
        }
    });
}

/// The tooltip a new icon is registered with: the first frame's, or the metric's name when there is none yet.
fn first_tooltip(spec: &ItemSpec, initial: Option<&Frame>) -> String {
    initial.map_or_else(|| crate::tray_model::metric_name(&spec.metric), |f| f.tooltip.clone())
}

fn paint_one<O: IconOps>(ops: &mut O, state: &TrayState, item: &str, frame: &Frame) {
    if !lock(&state.items).contains_key(item) {
        return;
    }
    let (w, h) = (frame.look.width, frame.look.height);
    let (paint, count) = {
        let mut map = lock(&state.drawn);
        let entry = map.entry(item.to_string()).or_default();
        entry.count += 1;
        let picture_changed = entry.look.as_ref() != Some(&frame.look);
        let paint = crate::tray_model::paint_ops(&entry.tooltip, &frame.tooltip, picture_changed, entry.count);
        if paint.tooltip {
            entry.tooltip = frame.tooltip.clone();
        }
        if paint.image_sets > 0 {
            entry.look = Some(frame.look.clone());
        }
        (paint, entry.count)
    };
    // The saved position is refreshed on its own count, whether or not this frame draws anything.
    if paint.save_position {
        ops.save_position(item);
    }
    // Each picture set redraws the status item (in the window server on macOS): a tooltip-only change sets none, and a frame
    // with nothing new touches the icon not at all.
    if paint.image_sets == 0 && !paint.tooltip {
        return;
    }
    let set = ops.draw(item, frame, paint.image_sets > 0, paint.tooltip);
    if set.is_err() {
        // A refused picture is not on the icon: the next frame sets it again even if it is the same.
        if let Some(entry) = lock(&state.drawn).get_mut(item) {
            entry.look = None;
        }
    }
    // One line per frame, at debug: the flow of image sets per tick (a flicker shows as more than one set per tick).
    logging::debug(&format!(
        "tray icon {}: frame #{count}: {} picture set(s) ({} representation(s), {w}x{h}, template {}), tooltip {}",
        tray_id(item),
        paint.image_sets,
        frame.look.pictures.len(),
        frame.look.template,
        if paint.tooltip { "sent" } else { "unchanged" }
    ));
    let first = lock(&state.painted).insert(item.to_string(), true).is_none();
    // A line per second per item would flood the log: the first refusal in a row is told with its cause, then every 60th with the
    // count, and the recovery with how many were lost; the first picture of an item is told once.
    match &set {
        Err(e) => {
            let n = {
                let mut map = lock(&state.refused);
                let n = map.entry(item.to_string()).or_default();
                *n += 1;
                *n
            };
            if n == 1 {
                logging::info(&format!("tray icon {}: the drawn image ({w}x{h}) was refused: {e}", tray_id(item)));
            } else if n % 60 == 0 {
                logging::info(&format!(
                    "tray icon {}: {n} drawn images in a row were refused (last: {e})",
                    tray_id(item)
                ));
            }
        }
        Ok(()) => {
            if let Some(n) = lock(&state.refused).remove(item).filter(|n| *n > 1) {
                logging::info(&format!(
                    "tray icon {}: drawing works again after {n} refused images",
                    tray_id(item)
                ));
            }
            if first {
                logging::info(&format!("tray icon {}: first drawn image set, {w}x{h}", tray_id(item)));
            }
        }
    }
}

/// Brings a command to [`handle`] on the thread that owns the icons. For a [`TrayCommand::Sync`] it waits and gives back the answer; for
/// anything else it returns at once. Called on that very thread it does the work at once, because waiting there would never end:
/// [`crate::agent_start::start`] sends the first [`TrayCommand::Sync`] on the thread that called it.
pub type ToIcons = Box<dyn Fn(TrayCommand) -> Result<(), String> + Send + Sync>;

/// The tray as the shell sees it: every change becomes a [`TrayCommand`].
pub struct TrayLine {
    send: ToIcons,
    menus: Mutex<Menus>,
}

impl TrayLine {
    /// A tray whose commands go to `send`. It starts with the plain menu.
    pub fn new(send: ToIcons) -> TrayLine {
        let line = TrayLine {
            send,
            menus: Mutex::default(),
        };
        line.send_menu();
        line
    }

    fn command(&self, cmd: TrayCommand) {
        if let Err(e) = (self.send)(cmd) {
            logging::warn(&format!("the tray icons could not be reached: {e}"));
        }
    }

    fn send_menu(&self) {
        let entries = lock(&self.menus).entries();
        self.command(TrayCommand::Menu { entries });
    }

    fn change_menu(&self, change: impl FnOnce(&mut Menus) -> bool) {
        let changed = change(&mut lock(&self.menus));
        if changed {
            self.send_menu();
        }
    }
}

impl crate::shell::TrayPixels for TrayLine {
    fn sync_items(&self, specs: &[ItemSpec], initial: &[(String, Frame)]) -> Result<(), String> {
        (self.send)(TrayCommand::Sync {
            specs: specs.to_vec(),
            initial: initial.to_vec(),
        })
    }
    fn paint(&self, item: &str, frame: &Frame) {
        self.command(TrayCommand::Paint {
            item: item.to_string(),
            frame: frame.clone(),
        });
    }
    fn show_disconnected(&self, frames: &[(String, Frame)]) {
        self.command(TrayCommand::Disconnected { frames: frames.to_vec() });
    }
    fn set_power_menu(&self, menu: Option<&crate::power_menu::Menu>) {
        self.change_menu(|m| m.set_power(menu.cloned()));
    }
    fn set_wol_menu(&self, menu: Option<&crate::wol_menu::Menu>) {
        self.change_menu(|m| m.set_wol(menu.cloned()));
    }
    fn set_keeps_measuring(&self, keeps: bool) {
        self.change_menu(|m| m.set_keeps_measuring(keeps));
    }
}

/// The pass number of a check asked for by the tray host appearing (not one of the timed follow-ups, whose passes count from 0).
const HOST_CHECK_PASS: u32 = 1000;

/// The desktop's tray host appeared (Linux: an extension turned on, a panel that started late): check the icons now, so each one
/// the host was not there to show is added again by the same check that the login start uses.
pub fn host_appeared() -> TrayCommand {
    TrayCommand::Verify { pass: HOST_CHECK_PASS }
}

/// macOS: copies the position that AppKit holds for every icon to Dyno's own keys. Call it before the icons go when Dyno quits.
#[cfg(target_os = "macos")]
pub fn save_positions(state: &TrayState) {
    let ids: Vec<String> = lock(&state.items).keys().cloned().collect();
    let saved: usize = ids
        .iter()
        .map(|id| crate::tray_position::save(&crate::tray_identity::autosave_name(id)))
        .sum();
    logging::info(&format!(
        "tray positions: {saved} key(s) of {} item(s) saved before the icons go",
        ids.len()
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::tray_model::{Env, Platform, TrayItems};
    use dyno_core::widgets::Metric;
    use std::collections::BTreeSet;
    use std::sync::mpsc;
    use std::thread::ThreadId;

    /// Stands in for the native icons and refuses to be touched from any thread but its owner's, as AppKit does.
    struct FakeOps {
        owner: ThreadId,
        live: BTreeSet<String>,
        made: usize,
        removed: usize,
        drawn: usize,
        pictures: usize,
        saved: usize,
        /// The tooltip the platform call got, per icon, in order.
        tips: Vec<(String, String)>,
        /// How many of the next `make` calls the OS refuses (the taskbar or menu bar is not ready).
        refuse_makes: usize,
        /// Icons the OS took but does not show (a dropped add).
        not_shown: BTreeSet<String>,
        /// The menu that each icon has.
        menus: BTreeMap<String, Vec<Entry>>,
        /// Whether the platform lets a check re-make an icon that is not shown (false stands in for macOS).
        remake: bool,
    }

    impl FakeOps {
        fn new() -> FakeOps {
            FakeOps {
                owner: std::thread::current().id(),
                live: BTreeSet::new(),
                made: 0,
                removed: 0,
                drawn: 0,
                pictures: 0,
                saved: 0,
                tips: Vec::new(),
                refuse_makes: 0,
                not_shown: BTreeSet::new(),
                menus: BTreeMap::new(),
                remake: true,
            }
        }

        fn here(&self) {
            assert_eq!(std::thread::current().id(), self.owner, "a native tray call off the owner thread");
        }
    }

    impl IconOps for FakeOps {
        fn make(&mut self, spec: &ItemSpec, initial: Option<&Frame>, tooltip: &str) -> Result<(), String> {
            self.here();
            if self.refuse_makes > 0 {
                self.refuse_makes -= 1;
                return Err("the taskbar is not ready".to_string());
            }
            assert!(initial.is_some(), "every new icon starts with its unavailable frame");
            self.tips.push((spec.id.clone(), tooltip.to_string()));
            assert!(self.live.insert(spec.id.clone()), "{} made twice", spec.id);
            self.made += 1;
            Ok(())
        }
        fn set_menu(&mut self, id: &str, menu: &[Entry]) -> Result<(), String> {
            self.here();
            assert!(self.live.contains(id), "{id} has no icon for a menu");
            self.menus.insert(id.to_string(), menu.to_vec());
            Ok(())
        }
        fn remove(&mut self, id: &str) {
            self.here();
            self.menus.remove(id);
            assert!(self.live.remove(id), "{id} removed but not there");
            self.not_shown.remove(id);
            self.removed += 1;
        }
        fn draw(&mut self, id: &str, frame: &Frame, picture: bool, tooltip: bool) -> Result<(), String> {
            self.here();
            if tooltip {
                self.tips.push((id.to_string(), frame.tooltip.clone()));
            }
            assert!(self.live.contains(id), "{id} drawn but not there");
            assert!(picture || tooltip, "{id} drawn with nothing to draw");
            self.drawn += 1;
            self.pictures += usize::from(picture);
            Ok(())
        }
        fn save_position(&mut self, id: &str) {
            self.here();
            assert!(self.live.contains(id), "{id}: the place is read while the icon is there");
            self.saved += 1;
        }
        fn shown(&mut self, id: &str) -> Shown {
            self.here();
            if self.live.contains(id) && !self.not_shown.contains(id) {
                Shown::Yes
            } else {
                Shown::No("fake".to_string())
            }
        }
        fn remakes_unshown(&self) -> bool {
            self.remake
        }
        fn detail(&mut self, _: &str) -> String {
            "fake detail".to_string()
        }
        fn context(&mut self) -> String {
            "fake context".to_string()
        }
        fn off_screen_hint(&self) -> Option<&'static str> {
            Some("fake hint")
        }
    }

    fn items(n: usize) -> Vec<ItemSpec> {
        (0..n)
            .map(|i| ItemSpec::new(&format!("cpu-{i}"), Metric::CpuTotal, crate::tray_model::Glyph::Number))
            .collect()
    }

    fn frames(specs: &[ItemSpec]) -> Vec<(String, Frame)> {
        let env = Env {
            platform: Platform::Pixels,
            px: 16,
            text: std::sync::Arc::new(dyno_core::tray::text::BoxText),
        };
        TrayItems::new(specs.to_vec(), env).unavailable_frames(true)
    }

    #[test]
    fn an_icon_is_created_with_its_metric_tooltip_never_the_app_name() {
        let state = TrayState::default();
        let specs = items(2);
        let initial = frames(&specs);
        let mut ops = FakeOps::new();
        apply(
            &mut ops,
            &state,
            TrayCommand::Sync {
                specs,
                initial: initial.clone(),
            },
        )
        .unwrap();
        assert_eq!(ops.tips.len(), 2);
        for ((id, tip), (fid, frame)) in ops.tips.iter().zip(&initial) {
            assert_eq!(id, fid);
            assert_eq!(tip, &frame.tooltip, "{id}: registered with the first frame's tooltip");
            assert!(tip.starts_with("CPU") && tip != "Dyno", "{id}: {tip}");
        }
    }

    fn sync(ops: &mut FakeOps, state: &TrayState, n: usize) -> Result<(), String> {
        let specs = items(n);
        let initial = frames(&specs);
        apply(ops, state, TrayCommand::Sync { specs, initial })
    }

    #[test]
    fn a_new_style_on_the_same_id_keeps_the_os_icon_and_repaints_it() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        sync(&mut ops, &state, 2).unwrap();
        let first = frames(&items(2)).remove(0).1;
        apply(
            &mut ops,
            &state,
            TrayCommand::Paint {
                item: "cpu-0".into(),
                frame: first,
            },
        )
        .unwrap();
        let (made, removed, pictures, tips) = (ops.made, ops.removed, ops.pictures, ops.tips.len());
        // The first item becomes a graph: same id, another style.
        let mut specs = items(2);
        specs[0].glyph = crate::tray_model::Glyph::Graph;
        let initial = frames(&specs);
        apply(
            &mut ops,
            &state,
            TrayCommand::Sync {
                specs: specs.clone(),
                initial,
            },
        )
        .unwrap();
        assert_eq!((ops.made, ops.removed), (made, removed), "no icon removed or made");
        assert_eq!(ops.pictures, pictures + 1, "the changed item is repainted at once");
        assert_eq!(ops.tips.len(), tips + 1, "and its tooltip is sent again, the same words too");
        assert_eq!(lock(&state.items).get("cpu-0"), Some(&specs[0]), "its new spec is recorded");
        assert_eq!(ops.live.len(), 2);
    }

    /// AppKit may forget the place of a status item that is removed.
    #[test]
    fn the_place_of_an_icon_is_kept_before_it_is_removed() {
        let (state, mut ops) = (TrayState::default(), FakeOps::new());
        sync(&mut ops, &state, 2).unwrap();
        let saved = ops.saved;
        sync(&mut ops, &state, 1).unwrap();
        assert_eq!((ops.removed, ops.saved), (1, saved + 1));
    }

    /// The agent may have been away for days: each time it goes, every icon gets its tooltip again.
    #[test]
    fn a_disconnect_sends_every_tooltip_again() {
        let (state, mut ops) = (TrayState::default(), FakeOps::new());
        sync(&mut ops, &state, 2).unwrap();
        let away = || TrayCommand::Disconnected { frames: frames(&items(2)) };
        apply(&mut ops, &state, away()).unwrap();
        let tips = ops.tips.len();
        apply(&mut ops, &state, away()).unwrap();
        assert_eq!(ops.tips.len(), tips + 2);
    }

    /// On macOS a check that made icons again was followed by a crash.
    #[test]
    fn what_this_system_answers_about_its_icons() {
        assert_eq!(remakes_unshown_here(), !cfg!(target_os = "macos"));
        assert_eq!(off_screen_hint_here().is_some(), cfg!(any(target_os = "macos", windows)));
        let line = describe_made(&items(1)[0], "GUID 1-2");
        assert!(line.contains("dyno-cpu-0 created") && line.contains("GUID 1-2"), "{line}");
    }

    #[test]
    fn a_refused_add_at_login_does_not_stop_the_other_icons_and_is_added_again_by_the_next_check() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        ops.refuse_makes = 1;
        // The taskbar or menu bar is not ready: the first icon is refused, the second is taken.
        assert!(sync(&mut ops, &state, 2).is_err());
        assert_eq!(ops.live.len(), 1, "the refused icon must not stop the next one");
        apply(&mut ops, &state, TrayCommand::Verify { pass: 0 }).unwrap();
        assert_eq!(ops.live, BTreeSet::from(["cpu-0".to_string(), "cpu-1".to_string()]));
        // A later check finds nothing to do.
        let made = ops.made;
        apply(&mut ops, &state, TrayCommand::Verify { pass: 1 }).unwrap();
        assert_eq!(ops.made, made);
    }

    #[test]
    fn a_check_keeps_trying_while_the_os_keeps_refusing() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        ops.refuse_makes = 3;
        assert!(sync(&mut ops, &state, 1).is_err());
        for pass in 0..2 {
            apply(&mut ops, &state, TrayCommand::Verify { pass }).unwrap();
            assert!(ops.live.is_empty(), "pass {pass}: still refused");
        }
        apply(&mut ops, &state, TrayCommand::Verify { pass: 2 }).unwrap();
        assert_eq!(ops.live.len(), 1);
    }

    #[test]
    fn an_icon_the_os_took_but_does_not_show_is_removed_and_added_again_and_drawn_afresh() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        sync(&mut ops, &state, 2).unwrap();
        let specs = items(2);
        let frame = frames(&specs).remove(0).1;
        apply(
            &mut ops,
            &state,
            TrayCommand::Paint {
                item: "cpu-0".into(),
                frame: frame.clone(),
            },
        )
        .unwrap();
        let drawn = ops.drawn;
        ops.not_shown.insert("cpu-0".to_string());
        apply(&mut ops, &state, TrayCommand::Verify { pass: 0 }).unwrap();
        assert_eq!((ops.removed, ops.made), (1, 3), "only the hidden icon is made again");
        assert!(ops.not_shown.is_empty());
        // The new icon has nothing on it yet: the same frame is drawn again.
        apply(
            &mut ops,
            &state,
            TrayCommand::Paint {
                item: "cpu-0".into(),
                frame,
            },
        )
        .unwrap();
        assert!(ops.drawn > drawn, "the re-made icon gets its picture");
    }

    #[test]
    fn verify_on_macos_never_removes_an_icon() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        ops.remake = false;
        sync(&mut ops, &state, 4).unwrap();
        // The shown test says No for every item at every check (as when the menu bar is not ready).
        ops.not_shown.extend(ops.live.clone());
        for pass in 0..3 {
            apply(&mut ops, &state, TrayCommand::Verify { pass }).unwrap();
        }
        assert_eq!(
            ops.removed, 0,
            "a re-make is followed by a crash in one test run, and the check can be wrong; macOS only reports"
        );
        assert_eq!(ops.made, 4, "no icon is made again");
        assert_eq!(ops.live.len(), 4);
    }

    #[test]
    fn every_removal_of_an_icon_is_logged_with_its_reason_before_it_happens() {
        let _ = crate::logging::testlog::lines(); // installs the capture before anything is logged
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        let gone = ItemSpec::new("removal-log-probe", Metric::CpuTotal, crate::tray_model::Glyph::Number);
        let kept = ItemSpec::new("removal-log-kept", Metric::CpuTotal, crate::tray_model::Glyph::Number);
        let all = vec![gone.clone(), kept.clone()];
        apply(
            &mut ops,
            &state,
            TrayCommand::Sync {
                specs: all.clone(),
                initial: frames(&all),
            },
        )
        .unwrap();
        // The layout drops one item: its icon is removed, and the log says so (and why) first.
        apply(
            &mut ops,
            &state,
            TrayCommand::Sync {
                specs: vec![kept.clone()],
                initial: frames(&[kept]),
            },
        )
        .unwrap();
        let lines = crate::logging::testlog::lines();
        let at = lines
            .iter()
            .position(|l| l.contains("dyno-removal-log-probe") && l.contains("removing"))
            .expect("a removal line");
        assert!(lines[at].contains("no longer in the layout"), "{}", lines[at]);
        // Windows and Linux re-make an icon the OS does not show: that removal is logged too.
        let mut ops = FakeOps::new();
        let state = TrayState::default();
        let one = vec![ItemSpec::new(
            "removal-log-remake",
            Metric::CpuTotal,
            crate::tray_model::Glyph::Number,
        )];
        apply(
            &mut ops,
            &state,
            TrayCommand::Sync {
                specs: one.clone(),
                initial: frames(&one),
            },
        )
        .unwrap();
        ops.not_shown.insert("removal-log-remake".into());
        apply(&mut ops, &state, TrayCommand::Verify { pass: 0 }).unwrap();
        let lines = crate::logging::testlog::lines();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("dyno-removal-log-remake") && l.contains("removing it to add it again")),
            "{lines:?}"
        );
    }

    #[test]
    fn the_tray_host_appearing_adds_again_the_icons_it_was_not_there_to_show_through_the_same_check() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        sync(&mut ops, &state, 2).unwrap();
        // No host: the desktop shows neither icon.
        ops.not_shown.extend(["cpu-0".to_string(), "cpu-1".to_string()]);
        // The host appears: this check is not one of the timed follow-ups.
        assert!(verify_delay(HOST_CHECK_PASS).is_none());
        apply(&mut ops, &state, host_appeared()).unwrap();
        assert_eq!((ops.removed, ops.made), (2, 4));
        assert!(ops.not_shown.is_empty());
        // Asked again with nothing wrong: nothing is touched.
        apply(&mut ops, &state, host_appeared()).unwrap();
        assert_eq!((ops.removed, ops.made), (2, 4));
    }

    #[test]
    fn a_removed_item_is_not_added_again_by_a_check() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        sync(&mut ops, &state, 2).unwrap();
        sync(&mut ops, &state, 1).unwrap();
        apply(&mut ops, &state, TrayCommand::Verify { pass: 0 }).unwrap();
        assert_eq!(ops.live, BTreeSet::from(["cpu-0".to_string()]));
    }

    #[test]
    fn the_follow_up_checks_start_within_two_seconds_and_cover_two_minutes_then_stop() {
        let delays: Vec<_> = (0..).map_while(verify_delay).collect();
        assert!(delays[0] <= std::time::Duration::from_secs(2));
        assert!(delays.iter().sum::<std::time::Duration>() >= std::time::Duration::from_secs(120));
        assert!(delays.windows(2).all(|w| w[0] <= w[1]), "backs off, never speeds up");
        assert!(verify_delay(delays.len() as u32).is_none());
    }

    #[test]
    fn a_bulk_change_32_to_6_to_32_goes_through_one_owner_thread_and_stays_consistent() {
        let (tx, rx) = mpsc::channel::<TrayCommand>();
        // The "main thread": the only one that owns icons; the test thread plays the agent link and only sends messages.
        let owner = std::thread::spawn(move || {
            let state = TrayState::default();
            let mut ops = FakeOps::new();
            for cmd in rx {
                apply(&mut ops, &state, cmd).unwrap();
            }
            let tracked: BTreeSet<String> = lock(&state.items).keys().cloned().collect();
            (ops, tracked)
        });
        let sync = |n: usize| {
            let specs = items(n);
            let initial = frames(&specs);
            tx.send(TrayCommand::Sync { specs, initial }).unwrap();
        };
        let paint_all = |n: usize| {
            for (item, frame) in frames(&items(n)) {
                tx.send(TrayCommand::Paint { item, frame }).unwrap();
            }
        };
        sync(32);
        paint_all(32);
        sync(6);
        // Pictures for the 26 removed items are still in flight: they must be dropped, not drawn on a dead icon.
        paint_all(32);
        sync(32);
        paint_all(32);
        drop(tx);
        let (ops, tracked) = owner.join().unwrap();
        assert_eq!((ops.made, ops.removed), (32 + 26, 26));
        assert_eq!(ops.live.len(), 32);
        assert_eq!(tracked, ops.live, "the bookkeeping and the icons agree");
        // The 6 kept items get the same frames again and are not redrawn; the 26 made again are.
        assert_eq!(
            ops.drawn,
            32 + 26,
            "no picture reached a removed icon, and an unchanged one is not set again"
        );
    }

    // Each picture set redraws the status item, the window server's main cost for an idle Dyno (docs/performance.md
    // 2026-11-03): a frame whose only change is the tooltip sends the tooltip and sets no picture.
    #[test]
    fn a_tooltip_only_change_sets_no_picture() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        let specs = items(1);
        let initial = frames(&specs);
        apply(
            &mut ops,
            &state,
            TrayCommand::Sync {
                specs,
                initial: initial.clone(),
            },
        )
        .unwrap();
        let (item, frame) = initial[0].clone();
        apply(
            &mut ops,
            &state,
            TrayCommand::Paint {
                item: item.clone(),
                frame: frame.clone(),
            },
        )
        .unwrap();
        assert_eq!((ops.drawn, ops.pictures), (1, 1));
        let mut retitled = frame;
        retitled.tooltip.push_str(" (again)");
        apply(&mut ops, &state, TrayCommand::Paint { item, frame: retitled }).unwrap();
        assert_eq!(
            (ops.drawn, ops.pictures),
            (2, 1),
            "the tooltip went out, the picture was not set again"
        );
    }

    // The wiring: the text a live frame carries reaches the platform call for that icon (the metric's name and reading, not the app
    // name the icon was built with), and an unchanged text is not sent again.
    #[test]
    fn each_icon_gets_its_own_metric_tooltip_from_the_frame() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        let specs = vec![
            ItemSpec::new("cpu", Metric::CpuTotal, crate::tray_model::Glyph::Number),
            ItemSpec::new("mem", Metric::Memory, crate::tray_model::Glyph::Number),
        ];
        let initial = frames(&specs);
        apply(
            &mut ops,
            &state,
            TrayCommand::Sync {
                specs,
                initial: initial.clone(),
            },
        )
        .unwrap();
        for (item, mut frame) in initial {
            frame.tooltip = format!("{} 34%", if item == "cpu" { "CPU" } else { "Memory" });
            for _ in 0..2 {
                apply(
                    &mut ops,
                    &state,
                    TrayCommand::Paint {
                        item: item.clone(),
                        frame: frame.clone(),
                    },
                )
                .unwrap();
            }
        }
        let sent = |id: &str| -> Vec<String> { ops.tips.iter().filter(|(i, _)| i == id).map(|(_, t)| t.clone()).collect() };
        assert_eq!(sent("cpu").last().map(String::as_str), Some("CPU 34%"));
        assert_eq!(sent("mem").last().map(String::as_str), Some("Memory 34%"));
        assert_eq!(
            sent("cpu").len(),
            2,
            "made with the unavailable tip, then one live tip; the repeat is not sent"
        );
        assert!(
            sent("cpu")[0].starts_with("CPU"),
            "the first tip names the metric too: {:?}",
            sent("cpu")
        );
    }

    // A frame with nothing new returns before drawing; the every-30th position save must still happen on its count.
    #[test]
    fn the_position_is_saved_on_its_count_even_when_nothing_is_drawn() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        let specs = items(1);
        let initial = frames(&specs);
        apply(
            &mut ops,
            &state,
            TrayCommand::Sync {
                specs,
                initial: initial.clone(),
            },
        )
        .unwrap();
        let (item, frame) = initial[0].clone();
        for _ in 0..30 {
            apply(
                &mut ops,
                &state,
                TrayCommand::Paint {
                    item: item.clone(),
                    frame: frame.clone(),
                },
            )
            .unwrap();
        }
        assert_eq!(ops.drawn, 1, "the same frame is drawn once");
        assert_eq!(ops.saved, 2, "saved on the 1st and the 30th draw");
    }

    #[test]
    fn the_static_icons_are_png_files() {
        for dark in [false, true] {
            assert_eq!(&static_icon_bytes(dark)[1..4], b"PNG");
        }
    }

    /// Every icon has the menu of now: one that is there gets the new one, one that is made later has it from the start.
    #[test]
    fn a_menu_reaches_the_icons_that_are_there_and_the_ones_that_come() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        let (plain, mut menus) = (Menus::default().entries(), Menus::default());
        apply(&mut ops, &state, TrayCommand::Menu { entries: plain.clone() }).unwrap();
        sync(&mut ops, &state, 1).unwrap();
        assert_eq!(ops.menus.values().collect::<Vec<_>>(), [&plain]);
        menus.set_keeps_measuring(true);
        let keeps = menus.entries();
        apply(&mut ops, &state, TrayCommand::Menu { entries: keeps.clone() }).unwrap();
        sync(&mut ops, &state, 2).unwrap();
        assert_eq!(ops.menus.values().collect::<Vec<_>>(), [&keeps, &keeps]);
    }

    /// The first icons start the checks, also when the system refused them; nothing else starts them, and nothing starts them twice.
    #[test]
    fn the_first_sync_starts_the_checks_once_even_when_the_icons_were_refused() {
        let state = TrayState::default();
        let mut ops = FakeOps::new();
        ops.refuse_makes = 1;
        handle(&mut ops, &state, TrayCommand::Diagnose, |_| ()).unwrap();
        assert!(!state.verify_started.load(Ordering::SeqCst));
        let specs = items(1);
        let initial = frames(&specs);
        assert!(handle(&mut ops, &state, TrayCommand::Sync { specs, initial }, |_| ()).is_err());
        assert!(state.verify_started.load(Ordering::SeqCst));
    }

    #[test]
    fn the_checks_look_once_for_the_log_and_then_check_after_every_pause() {
        let state = TrayState::default();
        let (tx, rx) = mpsc::channel();
        let send = move |cmd| tx.send(cmd).unwrap();
        let three = |pass: u32| (pass < 3).then_some(Duration::ZERO);
        start_checks_at(&state, send.clone(), Duration::ZERO, three);
        start_checks_at(&state, send, Duration::ZERO, three);
        // The channel closes when both threads have ended.
        let (mut looks, mut passes) = (0, Vec::new());
        for cmd in rx {
            match cmd {
                TrayCommand::Diagnose => looks += 1,
                TrayCommand::Verify { pass } => passes.push(pass),
                other => panic!("not a check: {other:?}"),
            }
        }
        assert_eq!((looks, passes), (1, vec![0, 1, 2]), "and the second start did nothing");
    }

    /// What the shell asks of the tray arrives as commands, and a menu only when it changed.
    #[test]
    fn the_shells_wishes_reach_the_icons_as_commands() {
        use crate::shell::TrayPixels;
        let (tx, rx) = mpsc::channel();
        let line = TrayLine::new(Box::new(move |cmd| {
            let refused = matches!(cmd, TrayCommand::Sync { .. });
            tx.send(cmd).unwrap();
            if refused {
                Err("the taskbar is not ready".into())
            } else {
                Ok(())
            }
        }));
        let next = || rx.try_recv().ok();
        assert!(matches!(next(), Some(TrayCommand::Menu { .. })), "the plain menu comes first");
        let specs = items(1);
        let all = frames(&specs);
        assert_eq!(line.sync_items(&specs, &all).unwrap_err(), "the taskbar is not ready");
        assert!(matches!(next(), Some(TrayCommand::Sync { specs: s, initial }) if s == specs && initial.len() == 1));
        line.paint(&all[0].0, &all[0].1);
        assert!(matches!(next(), Some(TrayCommand::Paint { item, .. }) if item == all[0].0));
        line.show_disconnected(&all);
        assert!(matches!(next(), Some(TrayCommand::Disconnected { frames }) if frames.len() == 1));
        line.set_keeps_measuring(false);
        line.set_power_menu(None);
        line.set_wol_menu(None);
        assert!(next().is_none(), "nothing changed");
        line.set_keeps_measuring(true);
        assert!(matches!(next(), Some(TrayCommand::Menu { .. })));
        line.set_wol_menu(Some(&crate::wol_menu::Menu { entries: vec![] }));
        assert!(matches!(next(), Some(TrayCommand::Menu { .. })));
        let power = crate::power_menu::menu(&dyno_core::power::PowerView::default(), 0, &[], false);
        line.set_power_menu(Some(&power));
        assert!(matches!(next(), Some(TrayCommand::Menu { .. })));
    }
}
