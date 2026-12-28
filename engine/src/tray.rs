//! The icon in the system tray, with the number of unread messages. It belongs to the engine, so it
//! is there while the window is closed. Desktops without a tray simply never ask for it.
use crate::Hub;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use zbus::object_server::SignalEmitter;
use zbus::{block_on, interface, Connection, ObjectPath, OwnedVariant, Variant};

const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/StatusNotifierItem/Menu";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const SIDE: usize = 64;
/// The app's icon as alpha, red, green, blue.
static ICON: &[u8] = include_bytes!("tray.argb");

type Pixmap = (i32, i32, Vec<u8>);
type Properties = HashMap<String, OwnedVariant>;
type Layout = (i32, Properties, Vec<OwnedVariant>);

#[derive(Default)]
struct Shared {
    unread: i64,
    /// Lets the window come to the front under Wayland. Good for one click.
    token: Option<String>,
}

pub struct Tray {
    bus: Connection,
    shared: Arc<Mutex<Shared>>,
    /// Who shows tray icons now. A restarted panel has to be told about this one again.
    host: String,
}

struct Item {
    hub: Arc<Hub>,
    shared: Arc<Mutex<Shared>>,
}
struct Menu {
    hub: Arc<Hub>,
    shared: Arc<Mutex<Shared>>,
}

fn open(hub: &Arc<Hub>, shared: &Mutex<Shared>, compose: bool) {
    let (hub, token) = (hub.clone(), shared.lock().unwrap().token.take());
    std::thread::spawn(move || hub.show_window(None, compose, token.as_deref()));
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    fn activate(&self, _x: i32, _y: i32) {
        open(&self.hub, &self.shared, false);
    }
    fn secondary_activate(&self, _x: i32, _y: i32) {
        open(&self.hub, &self.shared, true);
    }
    fn context_menu(&self, _x: i32, _y: i32) {}
    fn scroll(&self, _delta: i32, _orientation: &str) {}
    fn provide_xdg_activation_token(&self, token: String) {
        self.shared.lock().unwrap().token = Some(token);
    }
    #[zbus(property)]
    fn category(&self) -> &str {
        "Communications"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        "lorikeet"
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        "Lorikeet"
    }
    /// Passive icons are tucked away by the panel until there is something to see.
    #[zbus(property)]
    fn status(&self) -> &str {
        status(self.shared.lock().unwrap().unread)
    }
    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        // A name wins over a picture, so it's only given when there is no number to show.
        if self.shared.lock().unwrap().unread > 0 {
            ""
        } else {
            "lorikeet"
        }
    }
    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        vec![(SIDE as i32, SIDE as i32, picture(self.shared.lock().unwrap().unread))]
    }
    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }
    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }
    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        let n = self.shared.lock().unwrap().unread;
        let text = match n {
            0 => self.hub.word("No unread mail"),
            1 => self.hub.word("1 unread message"),
            n => self.hub.word("%1 unread messages").replace("%1", &n.to_string()),
        };
        (String::new(), vec![], "Lorikeet".into(), text)
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'_> {
        ObjectPath::from_static_str_unchecked(MENU)
    }
    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

fn status(unread: i64) -> &'static str {
    if unread > 0 {
        "Active"
    } else {
        "Passive"
    }
}
fn value<'a>(v: impl Into<Variant<'a>>) -> OwnedVariant {
    v.into().try_into().expect("plain values can be owned")
}

const ENTRIES: [(i32, &str); 6] = [
    (1, "Open Lorikeet"),
    (2, "New message"),
    (3, "Check for new mail"),
    (4, ""),
    (5, "Pause notifications"),
    (6, "Hide this icon"),
];

impl Menu {
    fn entry(&self, id: i32) -> Properties {
        let name = ENTRIES.iter().find(|e| e.0 == id).map_or("", |e| e.1);
        let mut p = Properties::new();
        if id == 0 {
            p.insert("children-display".into(), value("submenu"));
        } else if name.is_empty() {
            p.insert("type".into(), value("separator"));
        } else {
            p.insert("label".into(), value(self.hub.word(name)));
        }
        if id == 5 {
            p.insert("toggle-type".into(), value("checkmark"));
            p.insert("toggle-state".into(), value(i32::from(self.hub.db.setting("notify") == false)));
        }
        p
    }
}

#[interface(name = "com.canonical.dbusmenu")]
impl Menu {
    fn get_layout(&self, parent: i32, _depth: i32, _names: Vec<String>) -> (u32, Layout) {
        let below = if parent == 0 {
            ENTRIES.iter().map(|e| value(Variant::from((e.0, self.entry(e.0), Vec::<OwnedVariant>::new())))).collect()
        } else {
            vec![]
        };
        (1, (parent, self.entry(parent), below))
    }
    fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, Properties)> {
        let all: Vec<i32> = if ids.is_empty() { (0..=6).collect() } else { ids };
        all.into_iter().map(|i| (i, self.entry(i))).collect()
    }
    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedVariant> {
        self.entry(id).remove(&name).ok_or(zbus::fdo::Error::InvalidArgs("no such property".into()))
    }
    fn event(&self, id: i32, kind: &str, _data: Variant<'_>, _time: u32) {
        if kind != "clicked" {
            return;
        }
        match id {
            1 => open(&self.hub, &self.shared, false),
            2 => open(&self.hub, &self.shared, true),
            3 => self.hub.check_all(),
            5 => self.hub.set(json!({"notify": self.hub.db.setting("notify") == false})),
            6 => self.hub.set(json!({"tray": false})),
            _ => {}
        }
    }
    fn event_group(&self, events: Vec<(i32, String, OwnedVariant, u32)>) -> Vec<i32> {
        for (id, kind, data, time) in events {
            self.event(id, &kind, data.into(), time);
        }
        vec![]
    }
    /// The tick next to "Pause notifications" may have changed in the settings.
    fn about_to_show(&self, _id: i32) -> bool {
        true
    }
    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (vec![0], vec![])
    }
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        vec![]
    }
    #[zbus(signal)]
    async fn layout_updated(emitter: &SignalEmitter<'_>, revision: u32, parent: i32) -> zbus::Result<()>;
}

impl Tray {
    fn start(hub: &Arc<Hub>) -> zbus::Result<Tray> {
        let shared = Arc::new(Mutex::new(Shared { unread: hub.db.unread().unwrap_or(0), token: None }));
        let bus = block_on(
            zbus::connection::Builder::session()
                .serve_at(ITEM, Item { hub: hub.clone(), shared: shared.clone() })
                .serve_at(MENU, Menu { hub: hub.clone(), shared: shared.clone() })
                .build(),
        )?;
        Ok(Tray { bus, shared, host: String::new() })
    }
    /// Tells the panel about this icon, again after the panel was restarted.
    fn announce(&mut self) -> zbus::Result<()> {
        let bus = &self.bus;
        let dbus = Some("org.freedesktop.DBus");
        let owner = block_on(bus.call_method(dbus, "/org/freedesktop/DBus", dbus, "GetNameOwner", &(WATCHER,)));
        let host: String = owner.ok().and_then(|m| m.body().deserialize().ok()).unwrap_or_default();
        if host != self.host {
            self.host = host.clone();
            if !host.is_empty() {
                let me = bus.unique_name().map(|n| n.to_string()).unwrap_or_default();
                block_on(bus.call_method(
                    Some(WATCHER),
                    "/StatusNotifierWatcher",
                    Some(WATCHER),
                    "RegisterStatusNotifierItem",
                    &(me,),
                ))?;
            }
        }
        Ok(())
    }
    fn show(&self, unread: i64) -> zbus::Result<()> {
        if std::mem::replace(&mut self.shared.lock().unwrap().unread, unread) == unread {
            return Ok(());
        }
        let to = SignalEmitter::new(&self.bus, ITEM)?;
        block_on(async {
            Item::new_icon(&to).await?;
            Item::new_tool_tip(&to).await?;
            Item::new_status(&to, status(unread)).await
        })
    }
}

/// Called every few seconds: shows, updates or removes the icon as the settings say.
pub fn tick(hub: &Arc<Hub>, tray: &mut Option<Tray>) {
    let wanted = hub.db.setting("tray").as_bool().unwrap_or(true) && std::env::var_os("LORIKEET_NO_NOTIFY").is_none();
    if !wanted {
        if let Some(t) = tray.take() {
            let _ = block_on(t.bus.close());
        }
        return;
    }
    if tray.is_none() {
        *tray = Tray::start(hub).ok();
    }
    let Some(t) = tray else { return };
    let unread = hub.db.unread().unwrap_or(0);
    if t.announce().and_then(|_| t.show(unread)).is_err() && t.bus.is_closed() {
        *tray = None; // the session bus went away; start afresh
    }
}

/// Digits, 5 wide and 7 high, one bit for each dot.
const DIGITS: [[u8; 7]; 11] = [
    [14, 17, 19, 21, 25, 17, 14],
    [4, 12, 4, 4, 4, 4, 14],
    [14, 17, 1, 2, 4, 8, 31],
    [31, 2, 4, 2, 1, 17, 14],
    [2, 6, 10, 18, 31, 2, 2],
    [31, 16, 30, 1, 1, 17, 14],
    [6, 8, 16, 30, 17, 17, 14],
    [31, 1, 2, 4, 8, 8, 8],
    [14, 17, 17, 14, 17, 17, 14],
    [14, 17, 17, 15, 1, 2, 12],
    [0, 4, 4, 31, 4, 4, 0], // plus
];

/// The icon with a red badge that holds the number.
fn picture(unread: i64) -> Vec<u8> {
    let mut out = ICON.to_vec();
    if unread <= 0 {
        return out;
    }
    let signs: Vec<usize> = match unread {
        1..=99 => unread.to_string().bytes().map(|b| usize::from(b - b'0')).collect(),
        _ => vec![9, 9, 10],
    };
    let dot = if signs.len() > 2 { 3 } else { 4 };
    let text = signs.len() * 6 * dot - dot;
    let (h, w) = (7 * dot + 10, (text + 12).max(7 * dot + 10).min(SIDE));
    let (left, top) = (SIDE - w, SIDE - h);
    let r = h as f32 / 2.0;
    for y in 0..h {
        for x in 0..w {
            // Distance from the line through the middle of a pill shape.
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let dx = fx - fx.clamp(r, (w as f32 - r).max(r));
            let cover = (r - (dx * dx + (fy - r) * (fy - r)).sqrt() + 0.5).clamp(0.0, 1.0);
            let at = ((top + y) * SIDE + left + x) * 4;
            for (i, c) in [255.0, 200.0, 30.0, 45.0].into_iter().enumerate() {
                out[at + i] = (f32::from(out[at + i]) * (1.0 - cover) + c * cover) as u8;
            }
        }
    }
    let (tx, ty) = (left + (w - text) / 2, top + 5);
    for (n, s) in signs.into_iter().enumerate() {
        for (row, bits) in DIGITS[s].iter().enumerate() {
            for col in (0..5).filter(|c| bits >> (4 - c) & 1 == 1) {
                for (py, px) in (0..dot).flat_map(|a| (0..dot).map(move |b| (a, b))) {
                    let at = ((ty + row * dot + py) * SIDE + tx + (n * 6 + col) * dot + px) * 4;
                    out[at..at + 4].fill(255);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn badges_fit() {
        assert_eq!(ICON.len(), SIDE * SIDE * 4);
        assert_eq!(picture(0), ICON);
        for n in [1, 9, 10, 88, 100, 5000] {
            let p = picture(n);
            assert_eq!(p.len(), ICON.len());
            assert!(p != ICON && p[..SIDE * 4 * 10] == ICON[..SIDE * 4 * 10], "{n} leaves the top alone");
        }
        if let Ok(dir) = std::env::var("LORIKEET_BADGES") {
            for n in [3, 42, 100] {
                let rgba: Vec<u8> = picture(n).as_chunks::<4>().0.iter().flat_map(|c| [c[1], c[2], c[3], c[0]]).collect();
                std::fs::write(format!("{dir}/badge-{n}.rgba"), rgba).unwrap();
            }
        }
    }
}
