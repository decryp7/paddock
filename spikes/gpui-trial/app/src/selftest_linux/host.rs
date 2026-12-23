//! A stand-in for the desktop's tray host on a private D-Bus session: owns `org.kde.StatusNotifierWatcher`, notes which items register,
//! and talks to an item the way a panel does (its properties, its menu with `GetLayout`, a click with `Event`).
//!
//! Kept free of GPUI so that it compiles and type-checks on any system.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, Proxy, connection};
use zbus::interface;
use zbus::zvariant::{OwnedValue, Value};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// The watcher's object: only what `ksni` and a panel use of it.
struct Watcher {
    items: Arc<Mutex<Vec<String>>>,
}

#[interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    fn register_status_notifier_item(&self, service: &str) {
        log::info!("tray host: item registered: {service}");
        self.items.lock().unwrap_or_else(|e| e.into_inner()).push(service.to_string());
    }

    fn register_status_notifier_host(&self, _service: &str) {}

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.items.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// One entry of the item's menu as the panel reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
}

/// The watcher, serving, and the connection a panel would use.
pub struct Host {
    conn: Connection,
    items: Arc<Mutex<Vec<String>>>,
}

type Layout = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

impl Host {
    /// Takes the watcher's name on the session bus (`DBUS_SESSION_BUS_ADDRESS`, a private one in the proof).
    pub fn start() -> Result<Self, String> {
        let items = Arc::new(Mutex::new(Vec::new()));
        let conn = connection::Builder::session()
            .and_then(|b| b.name(WATCHER))
            .and_then(|b| b.serve_at("/StatusNotifierWatcher", Watcher { items: items.clone() }))
            .and_then(|b| b.build())
            .map_err(|e| format!("the tray host did not start: {e}"))?;
        Ok(Self { conn, items })
    }

    /// The bus name of the first item that registered, waiting at most `limit`.
    pub fn item(&self, limit: Duration) -> Result<String, String> {
        let start = Instant::now();
        loop {
            if let Some(first) = self.items.lock().unwrap_or_else(|e| e.into_inner()).first() {
                return Ok(first.clone());
            }
            if start.elapsed() > limit {
                return Err(format!("no tray item registered within {limit:?}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn proxy(&self, item: &str, path: &'static str, interface: &'static str) -> Result<Proxy<'static>, String> {
        Proxy::new(&self.conn, item.to_string(), path, interface).map_err(|e| format!("{interface} of {item}: {e}"))
    }

    /// The item's `Id` and `Title`, which a panel shows.
    pub fn identity(&self, item: &str) -> Result<(String, String), String> {
        let p = self.proxy(item, "/StatusNotifierItem", "org.kde.StatusNotifierItem")?;
        let get = |name: &str| p.get_property::<String>(name).map_err(|e| format!("{name}: {e}"));
        Ok((get("Id")?, get("Title")?))
    }

    /// The menu, flattened: submenus come after their parent.
    pub fn menu(&self, item: &str) -> Result<Vec<Entry>, String> {
        let p = self.proxy(item, "/MenuBar", "com.canonical.dbusmenu")?;
        let (_revision, root): (u32, Layout) = p
            .call("GetLayout", &(0i32, -1i32, Vec::<String>::new()))
            .map_err(|e| format!("GetLayout: {e}"))?;
        let mut out = Vec::new();
        for child in root.2 {
            collect(&child, &mut out)?;
        }
        Ok(out)
    }

    /// A click on a menu entry, as a panel sends it.
    pub fn click(&self, item: &str, id: i32) -> Result<(), String> {
        let p = self.proxy(item, "/MenuBar", "com.canonical.dbusmenu")?;
        p.call_method("Event", &(id, "clicked", &Value::from(0i32), 0u32))
            .map(|_| ())
            .map_err(|e| format!("Event {id}: {e}"))
    }
}

fn collect(child: &Value, out: &mut Vec<Entry>) -> Result<(), String> {
    let Value::Structure(s) = child else {
        return Err(format!("a menu child is not a structure: {child:?}"));
    };
    let fields = s.fields();
    let [Value::I32(id), Value::Dict(props), Value::Array(children)] = fields else {
        return Err(format!("a menu child has the wrong shape: {fields:?}"));
    };
    let props = HashMap::<String, OwnedValue>::try_from(props.try_clone().map_err(|e| format!("a menu entry's properties: {e}"))?)
        .map_err(|e| format!("a menu entry's properties: {e}"))?;
    let text = |key: &str| props.get(key).map(|v| &**v);
    let label = match text("label") {
        Some(Value::Str(s)) => s.to_string(),
        _ => String::new(),
    };
    let enabled = !matches!(text("enabled"), Some(Value::Bool(false)));
    let separator = matches!(text("type"), Some(Value::Str(s)) if s.as_str() == "separator");
    if !separator {
        out.push(Entry {
            id: *id,
            label,
            enabled,
        });
    }
    for c in children.iter() {
        match c {
            Value::Value(inner) => collect(inner, out)?,
            other => collect(other, out)?,
        }
    }
    Ok(())
}
