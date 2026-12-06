//! Menu bar presence, Stats style: one status item per enabled module. Each item is a single
//! compact widget image (see `widget`): a two-line label and value, plus an optional mini
//! chart, ring or capsule. Nothing here creates a window or web view.

use crate::{
    app, fmt, hide, ping,
    settings::Settings,
    stats::Snapshot,
    ui,
    widget::{self, Part},
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::{Duration, Instant},
};
use tauri::{
    image::Image,
    menu::Menu,
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
    AppHandle, Wry,
};

/// Tooltips are for accessibility and mouse-over; refreshing them every tick would be wasted work.
const TIP_EVERY: Duration = Duration::from_secs(8);
// Debug counters (BARWATCH_DEBUG): time spent in status item calls, nanoseconds and call counts.
static ICON_NS: AtomicU64 = AtomicU64::new(0);
static ICON_N: AtomicU64 = AtomicU64::new(0);
/// Item id used for the single combined item and as the app-glyph fallback.
const MAIN: &str = "main";
/// The hide/reveal chevron.
pub const CHEVRON: &str = "chevron";

const LABELS: [(&str, &str); 14] = [
    ("cpu", "CPU"),
    ("mem", "RAM"),
    ("gpu", "GPU"),
    ("disk", "SSD"),
    ("net", ""),
    ("batt", "BAT"),
    ("ping", "PING"),
    ("temp", "TEMP"),
    ("wifi", "WI-FI"),
    ("clock", "TIME"),
    ("timer", "TIMER"),
    ("awake", "AWAKE"),
    ("power", "PWR"),
    ("fan", "FAN"),
];

/// Everything besides the samples that a face can depend on.
#[derive(Default, Clone)]
pub struct Ctx {
    /// (seconds left, seconds in total) while the timer runs.
    pub timer: Option<(u64, u64)>,
    /// Icons are currently revealed (chevron points the other way).
    pub hide_open: bool,
    /// (label, `HH:MM`) of the clock module.
    pub clock: (String, String),
    /// Keep awake: `None` off, `Some(None)` on until stopped, `Some(Some(s))` seconds left.
    pub awake: Option<Option<u64>>,
}

/// Dimble-style extras: launchers, buttons and separators with their own item even in the
/// single-item layout, and never part of the combined picture.
pub fn is_extra(m: &str) -> bool {
    matches!(m, "airdrop" | "lock") || m.starts_with("app:") || m.starts_with("sc:") || m.starts_with("sep:")
}

/// Runs an extra's click; false for anything else.
fn click_extra(module: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        use crate::extras;
        if let Some(b) = module.strip_prefix("app:") {
            extras::open_app(b);
        } else if let Some(n) = module.strip_prefix("sc:") {
            extras::run_shortcut(n);
        } else if module == "airdrop" {
            extras::airdrop();
        } else if module == "lock" {
            extras::lock_screen();
        } else {
            return is_extra(module);
        }
        true
    }
    #[cfg(not(target_os = "macos"))]
    is_extra(module)
}

/// What one status item shows: the widget parts and a plain-text description.
pub struct Face {
    pub parts: Vec<Part>,
    pub tip: String,
}

fn label_of(module: &str) -> &'static str {
    LABELS.iter().find(|(m, _)| *m == module).map_or("", |(_, l)| *l)
}

/// Label above the value, or just the value when labels are switched off.
fn block(cfg: &Settings, label: &str, value: String, reserve: &'static str) -> Part {
    if cfg.bar_labels && !label.is_empty() {
        Part::Mini { label: label.into(), value, reserve }
    } else {
        Part::Value { text: value, reserve }
    }
}

/// Latency for the menu bar: the fastest host's last reply, `offline` when every host failed.
fn power_tip(s: &Snapshot, w: f32) -> String {
    let mut t = format!("Mac power draw {w:.1} W");
    if let Some(x) = &s.sensors {
        for (n, v) in &x.cpu_mhz {
            t += &format!("\n{n}: {v:.0} MHz");
        }
        if let Some(g) = x.gpu_mhz {
            t += &format!("\nGPU: {g:.0} MHz");
        }
    }
    t
}

pub fn ping_text(cfg: &Settings, v: &ping::View) -> Option<String> {
    if v.targets.is_empty() {
        return None;
    }
    if v.targets.iter().all(|t| t.samples == 0) {
        return Some("…".into());
    }
    match v.targets.iter().filter_map(|t| t.last).reduce(f32::min) {
        Some(ms) => Some(format!("{}{}", if ms >= cfg.ping_warn_ms as f32 { "⚠ " } else { "" }, fmt::ms(ms))),
        None => Some("offline".into()),
    }
}

fn default_style(module: &str) -> &'static str {
    match module {
        "cpu" | "gpu" | "ping" | "wifi" => "bars",
        "mem" | "disk" | "batt" | "temp" => "gauge",
        "timer" => "ring",
        _ => "text",
    }
}

pub fn style_of<'a>(cfg: &'a Settings, module: &str) -> &'a str {
    if cfg.bar_text_only {
        return "text";
    }
    cfg.widgets.get(module).map_or_else(|| default_style(module), String::as_str)
}

/// Adds the chart, capsule or ring for `style` next to `block`. Styles that need a history fall
/// back to a capsule for modules that have none.
fn styled(style: &str, block: Part, hist: &[f32], max: f32, frac: f32) -> Vec<Part> {
    let style = if hist.is_empty() && matches!(style, "bars" | "line") { "gauge" } else { style };
    match style {
        "text" => vec![block],
        "line" => vec![block, Part::Line { vals: hist.to_vec(), max }],
        "gauge" => vec![block, Part::Capsule(frac)],
        "ring" => vec![Part::Ring(frac), block],
        _ => vec![block, Part::Bars { vals: hist.to_vec(), max }],
    }
}

/// Local time in the first configured zone as (label, `HH:MM`); local time when none or unknown.
pub fn clock(cfg: &Settings) -> (String, String) {
    use chrono::{Local, Utc};
    if let Some(tz) = cfg.clocks.first().and_then(|z| z.parse::<chrono_tz::Tz>().ok()) {
        let city = cfg.clocks[0].rsplit('/').next().unwrap_or("").replace('_', " ").to_uppercase();
        return (city, Utc::now().with_timezone(&tz).format("%H:%M").to_string());
    }
    ("TIME".into(), Local::now().format("%H:%M").to_string())
}

fn mmss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Compact time left for the menu bar: `25m`, `1h05`.
pub fn left_short(secs: u64) -> String {
    let m = secs.div_ceil(60);
    if m >= 60 {
        format!("{}h{:02}", m / 60, m % 60)
    } else {
        format!("{m}m")
    }
}

/// Widget parts and description for one module. A module with nothing to show yet reads `—`.
pub fn face(module: &str, cfg: &Settings, s: &Snapshot, v: &ping::View, ctx: &Ctx) -> Face {
    let (style, label) = (style_of(cfg, module), label_of(module));
    let pct = |p: f32| if p.round() >= 100.0 { "100".to_string() } else { fmt::pct(p) };
    let simple = |value: String, hist: &[f32], max: f32, frac: f32, tip: String| Face {
        parts: styled(style, block(cfg, label, value, "99%"), hist, max, frac),
        tip,
    };
    let dash = |tip: &str| Face { parts: styled(style, block(cfg, label, "—".into(), "99%"), &[], 1.0, 0.0), tip: tip.into() };
    match module {
        "cpu" => simple(pct(s.cpu), &s.cpu_hist, 100.0, s.cpu / 100.0, format!("CPU {}", pct(s.cpu))),
        "mem" => {
            let p = 100.0 * s.mem_used as f32 / s.mem_total.max(1) as f32;
            simple(pct(p), &s.mem_hist, 100.0, p / 100.0, format!("Memory {} of {}", fmt::gb(s.mem_used), fmt::gb(s.mem_total)))
        }
        "gpu" => match s.gpu {
            Some(g) => simple(pct(g), &s.gpu_hist, 100.0, g / 100.0, format!("GPU {}", pct(g))),
            None => dash("GPU unavailable"),
        },
        "disk" => {
            let p = 100.0 * s.disk_used as f32 / s.disk_total.max(1) as f32;
            simple(pct(p), &[], 100.0, p / 100.0, format!("Disk {} of {}", fmt::gb(s.disk_used), fmt::gb(s.disk_total)))
        }
        "net" => {
            let top = s.down_hist.iter().copied().fold(1024.0, f32::max);
            let rows = Part::Rows { up: fmt::rate(s.net_up), down: fmt::rate(s.net_down) };
            let parts = match style {
                "bars" => vec![rows, Part::Bars { vals: s.down_hist.clone(), max: top }],
                "line" => vec![rows, Part::Line { vals: s.down_hist.clone(), max: top }],
                _ => vec![rows],
            };
            Face { parts, tip: format!("Network ↓ {}/s ↑ {}/s", fmt::rate(s.net_down), fmt::rate(s.net_up)) }
        }
        "batt" => match &s.battery {
            Some(b) => {
                let value = pct(b.percent);
                let parts = match style {
                    "text" => vec![block(cfg, label, value.clone(), "99%")],
                    "ring" => vec![Part::Ring(b.percent / 100.0), Part::Value { text: value.clone(), reserve: "99%" }],
                    _ => vec![
                        Part::Battery { frac: b.percent / 100.0, charging: b.charging },
                        Part::Value { text: value.clone(), reserve: "99%" },
                    ],
                };
                Face { parts, tip: format!("Battery {value}{}", if b.charging { ", charging" } else { "" }) }
            }
            None => dash("No battery"),
        },
        "ping" => match ping_text(cfg, v) {
            Some(text) => {
                let hist: Vec<f32> = v.targets.first().map(|t| t.hist.iter().map(|h| h.unwrap_or(0.0)).collect()).unwrap_or_default();
                let loss = v.targets.iter().map(|t| t.loss).fold(0.0, f32::max);
                let warn = text.starts_with('⚠');
                let (value, name) = if text == "offline" {
                    ("—".to_string(), "OFFLINE")
                } else {
                    (text.trim_start_matches("⚠ ").to_string(), if warn { "SLOW" } else { label })
                };
                Face {
                    parts: styled(style, block(cfg, name, value, "99ms"), &hist, cfg.ping_warn_ms as f32, loss / 100.0),
                    tip: format!("Ping {text}"),
                }
            }
            None => dash("Ping off"),
        },
        "temp" => match s.cpu_temp {
            Some(t) => Face {
                parts: styled(style, block(cfg, label, format!("{t:.0}°"), "99°"), &[], 1.0, t / 110.0),
                tip: format!("CPU temperature {t:.0} °C"),
            },
            None => dash("No temperature sensor"),
        },
        "power" => match s.sensors.as_ref().and_then(|x| x.system_w) {
            Some(w) => {
                Face { parts: styled(style, block(cfg, label, format!("{w:.0}W"), "199W"), &[], 1.0, w / 150.0), tip: power_tip(s, w) }
            }
            None => dash("No power sensor on this Mac"),
        },
        "fan" => match s.sensors.as_ref().map(|x| &x.fans[..]).filter(|f| !f.is_empty()) {
            Some(f) => {
                // Rounded to 50 rpm: the picture (and its redraw) only changes when the speed does.
                let rpm = (f.iter().map(|f| f.rpm).fold(0.0, f32::max) / 50.0).round() * 50.0;
                let frac = f.iter().map(|f| if f.max > 0.0 { f.rpm / f.max } else { 0.0 }).fold(0.0, f32::max);
                Face {
                    parts: styled(style, block(cfg, label, format!("{rpm:.0}"), "9999"), &[], 1.0, frac),
                    tip: f.iter().enumerate().map(|(i, f)| format!("Fan {}: {:.0} rpm", i + 1, f.rpm)).collect::<Vec<_>>().join("\n"),
                }
            }
            None => dash("No fans on this Mac"),
        },
        "wifi" => match &s.wifi {
            Some(w) if w.connected() => Face {
                parts: vec![Part::Signal(w.bars()), block(cfg, label, w.rssi.to_string(), "-100")],
                tip: format!(
                    "Wi-Fi {}{} dBm, {:.0} Mbit/s",
                    w.ssid.as_deref().map(|n| format!("{n} · ")).unwrap_or_default(),
                    w.rssi,
                    w.tx_rate
                ),
            },
            Some(w) if w.on => {
                Face { parts: vec![Part::Signal(0), block(cfg, label, "—".into(), "-100")], tip: "Wi-Fi is on, not connected".into() }
            }
            Some(_) => Face { parts: vec![Part::Signal(0), block(cfg, label, "Off".into(), "-100")], tip: "Wi-Fi is off".into() },
            None => Face { parts: vec![Part::Signal(0), block(cfg, label, "—".into(), "-100")], tip: "No Wi-Fi".into() },
        },
        "clock" => {
            let (city, time) = &ctx.clock;
            Face { parts: vec![block(cfg, city, time.clone(), "00:00")], tip: format!("{city} {time}") }
        }
        "timer" => {
            let (value, frac) = ctx.timer.map_or(("—".to_string(), 0.0), |(left, total)| (mmss(left), left as f32 / total.max(1) as f32));
            Face { parts: styled(style, block(cfg, label, value.clone(), "00:00"), &[], 1.0, frac), tip: format!("Timer {value}") }
        }
        "awake" => {
            let on = ctx.awake.is_some();
            let mut parts = vec![Part::Glyph { style: "cup".into(), open: on }];
            let tip = match ctx.awake {
                None => "Keep awake is off. Click to keep the Mac awake".to_string(),
                Some(None) => "Keeping the Mac awake until you stop it. Click to stop".to_string(),
                Some(Some(left)) => {
                    parts.push(Part::Value { text: left_short(left), reserve: "8h00" });
                    format!("Keeping the Mac awake, {} left. Click to stop", left_short(left))
                }
            };
            Face { parts, tip }
        }
        "airdrop" => Face { parts: vec![Part::Value { text: "AirDrop".into(), reserve: "" }], tip: "Open AirDrop".into() },
        "lock" => Face { parts: vec![Part::Value { text: "Lock".into(), reserve: "" }], tip: "Lock the screen".into() },
        m if m.starts_with("sep:") => Face { parts: vec![Part::Separator], tip: String::new() },
        m if m.starts_with("sc:") => {
            let name: String = m[3..].chars().take(16).collect();
            Face { parts: vec![Part::Value { text: name, reserve: "" }], tip: format!("Run the Shortcut \u{201c}{}\u{201d}", &m[3..]) }
        }
        // Drawn once from the app's icon in `rebuild`.
        m if m.starts_with("app:") => Face { parts: vec![], tip: String::new() },
        CHEVRON => Face {
            parts: vec![Part::Glyph { style: cfg.hide.chevron_style.clone(), open: ctx.hide_open }],
            tip: "Reveal or hide menu bar icons".into(),
        },
        _ => dash(""),
    }
}

/// Every enabled module side by side in one image (single-item mode).
pub fn combined(cfg: &Settings, s: &Snapshot, v: &ping::View, ctx: &Ctx) -> Face {
    let faces: Vec<Face> = cfg.bar.iter().filter(|m| !is_extra(m)).map(|m| face(m, cfg, s, v, ctx)).collect();
    let tip = faces.iter().map(|f| f.tip.clone()).collect::<Vec<_>>().join(" · ");
    let mut parts = vec![];
    for (i, f) in faces.into_iter().enumerate() {
        if i > 0 {
            parts.push(Part::Separator);
        }
        parts.extend(f.parts);
    }
    if parts.is_empty() {
        parts.push(Part::Glyph { style: "dots".into(), open: false });
    }
    Face { parts, tip }
}

/// Which status items exist for these settings, left to right.
pub fn item_modules(cfg: &Settings) -> Vec<String> {
    let mut modules = if cfg.bar_mode == "items" && !cfg.bar.is_empty() {
        cfg.bar.clone()
    } else {
        let mut m = vec![MAIN.to_string()];
        m.extend(cfg.bar.iter().filter(|m| is_extra(m)).cloned());
        m
    };
    if cfg.hide.enabled && cfg.hide.chevron && hide::supported() {
        modules.insert(0, CHEVRON.to_string());
    }
    modules
}

struct Item {
    module: String,
    tray: TrayIcon<Wry>,
    /// What the picture was drawn from: unchanged parts skip the AppKit drawing entirely.
    parts: Vec<Part>,
    picture: u64,
    tip: String,
    tip_at: Instant,
}

#[derive(Default)]
pub struct Bar {
    items: Vec<Item>,
}

fn hash(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

fn click_handler(module: String) -> impl Fn(&TrayIcon<Wry>, TrayIconEvent) + Send + Sync + 'static {
    move |tray, ev| {
        let app = tray.app_handle();
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, rect, .. } = ev {
            if click_extra(&module) {
            } else if module == CHEVRON {
                // tray-icon reports no double clicks on macOS: the second click of one reveals all.
                let mut last = ping::lock(&CHEVRON_CLICK);
                let now = Instant::now();
                if double_click(*last, now, double_click_time()) {
                    *last = None;
                    app::hide_reveal_all(app);
                } else {
                    *last = Some(now);
                    app::hide_toggle(app);
                }
            } else if module == "awake" {
                app::awake_toggle(app);
            } else {
                ui::open_at(app, rect, &module);
            }
        }
    }
}

/// Time of the chevron's last single click.
static CHEVRON_CLICK: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// The system's double-click time (System Settings › Accessibility › Pointer Control).
fn double_click_time() -> Duration {
    #[cfg(target_os = "macos")]
    return Duration::from_secs_f64(objc2_app_kit::NSEvent::doubleClickInterval().clamp(0.15, 5.0));
    #[cfg(not(target_os = "macos"))]
    Duration::from_millis(500)
}

fn double_click(last: Option<Instant>, now: Instant, within: Duration) -> bool {
    last.is_some_and(|t| now.saturating_duration_since(t) <= within)
}

fn face_for(module: &str, cfg: &Settings, s: &Snapshot, v: &ping::View, ctx: &Ctx) -> Face {
    if module == MAIN {
        combined(cfg, s, v, ctx)
    } else {
        face(module, cfg, s, v, ctx)
    }
}

/// Removes every status item and creates them again for `cfg`. Main thread.
///
/// macOS puts the newest item leftmost, so items are created last to first. The first
/// (leftmost) item hosts the native right-click menu.
pub fn rebuild(app: &AppHandle, bar: &mut Bar, cfg: &Settings, menu: &Menu<Wry>) -> tauri::Result<()> {
    for it in bar.items.drain(..) {
        app.remove_tray_by_id(it.tray.id().as_ref());
    }
    let modules = item_modules(cfg);
    let (snap, view, ctx) =
        (Snapshot::default(), ping::View::default(), Ctx { clock: clock(cfg), hide_open: hide::is_active(), ..Ctx::default() });
    for (i, module) in modules.iter().enumerate().rev() {
        let mut f = face_for(module, cfg, &snap, &view, &ctx);
        // An empty face (an idle camera light) is a hidden item.
        let hidden = f.parts.is_empty() && !module.starts_with("app:");
        let img = widget::compose(if f.parts.is_empty() { &[Part::Separator] } else { &f.parts });
        let key = hash(&img.rgba);
        let mut builder = TrayIconBuilder::with_id(format!("bar-{module}"))
            .show_menu_on_left_click(false)
            .on_tray_icon_event(click_handler(module.clone()));
        #[cfg(target_os = "macos")]
        let icon = module.strip_prefix("app:").and_then(|b| crate::extras::app_icon(b, 36));
        #[cfg(not(target_os = "macos"))]
        let icon: Option<(String, Vec<u8>)> = None;
        builder = match icon.as_ref().and_then(|(name, png)| Some((name, Image::from_bytes(png).ok()?))) {
            Some((name, img)) => {
                f.tip = format!("Open {name}");
                builder.icon(img.to_owned())
            }
            None => {
                if let Some(b) = module.strip_prefix("app:") {
                    f.parts = vec![Part::Value { text: b.rsplit('.').next().unwrap_or(b).to_string(), reserve: "" }];
                    let img = widget::compose(&f.parts);
                    builder.icon_templated(Image::new_owned(img.rgba, img.w, img.h))
                } else {
                    builder.icon_templated(Image::new_owned(img.rgba, img.w, img.h))
                }
            }
        };
        builder = builder.tooltip(&f.tip);
        if i == 0 {
            builder = builder.menu(menu);
        }
        let tray = builder.build(app)?;
        if hidden {
            let _ = tray.set_visible(false);
        }
        bar.items.push(Item { module: module.clone(), tray, parts: f.parts, picture: key, tip: f.tip, tip_at: Instant::now() });
    }
    bar.items.reverse();
    Ok(())
}

/// Pushes fresh widgets. Main thread (AppKit drawing and status item calls). Only touches an
/// item when its picture changed.
pub fn update(bar: &mut Bar, cfg: &Settings, s: &Snapshot, v: &ping::View, ctx: &Ctx) {
    for it in &mut bar.items {
        if it.module.starts_with("app:") {
            continue;
        }
        let f = face_for(&it.module, cfg, s, v, ctx);
        if f.parts.is_empty() != it.parts.is_empty() {
            let _ = it.tray.set_visible(!f.parts.is_empty());
        }
        if f.parts.is_empty() {
            it.parts = f.parts;
            continue;
        }
        if f.parts != it.parts {
            let img = widget::compose(&f.parts);
            let key = hash(&img.rgba);
            if key != it.picture {
                let t0 = Instant::now();
                set_picture(&it.tray, img);
                ICON_NS.fetch_add(t0.elapsed().as_nanos() as u64, Relaxed);
                ICON_N.fetch_add(1, Relaxed);
                it.picture = key;
            }
            it.parts = f.parts;
        }
        if it.tip != f.tip && it.tip_at.elapsed() >= TIP_EVERY {
            let _ = it.tray.set_tooltip(Some(f.tip.as_str()));
            it.tip = f.tip;
            it.tip_at = Instant::now();
        }
    }
}

/// Puts a new picture on a status item. Main thread. On macOS the image goes straight onto the
/// item's button (no PNG round trip); tray-icon's own path is the fallback.
fn set_picture(tray: &TrayIcon, img: widget::Img) {
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        let done = tray.with_inner_tray_icon(move |t| {
            let (Some(item), Some(mtm)) = (t.ns_status_item(), MainThreadMarker::new()) else { return Err(img) };
            match (item.button(mtm), widget::to_nsimage(&img)) {
                (Some(button), Some(image)) => {
                    button.setImage(Some(&image));
                    Ok(())
                }
                _ => Err(img),
            }
        });
        if let Ok(Err(img)) = done {
            let _ = tray.set_icon_templated(Some(Image::new_owned(img.rgba, img.w, img.h)));
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = tray.set_icon_templated(Some(Image::new_owned(img.rgba, img.w, img.h)));
}

/// Screen rectangle of the leftmost status item, to anchor the dashboard when it is opened
/// from the menu rather than from a click.
pub fn anchor(bar: &Bar) -> Option<tauri::Rect> {
    bar.items.first().and_then(|it| it.tray.rect().ok().flatten())
}

/// Whether macOS left one of our items off the bar: an item it never placed sits at the bottom
/// of the screen with no height. Happens to items (re)created while icons are hidden.
pub fn unplaced(bar: &Bar) -> bool {
    bar.items.iter().filter(|it| !it.parts.is_empty() || it.module.starts_with("app:")).any(|it| {
        it.tray.rect().ok().flatten().is_none_or(|r| {
            let (h, x) = match (r.size, r.position) {
                (tauri::Size::Physical(s), tauri::Position::Physical(p)) => (s.height as f64, p.x as f64),
                (tauri::Size::Logical(s), tauri::Position::Logical(p)) => (s.height, p.x),
                _ => return false,
            };
            h <= 0.0 || x == 0.0
        })
    })
}

/// One line per status item with its on-screen rectangle (`BARWATCH_DEBUG=1`), the only way
/// to check the layout without screen-recording permission.
pub fn debug_rects(bar: &Bar) -> String {
    let avg = ICON_NS.load(Relaxed) as f64 / ICON_N.load(Relaxed).max(1) as f64 / 1e6;
    let items = bar
        .items
        .iter()
        .map(|it| {
            let r = it.tray.rect().ok().flatten().map_or("not on screen".to_string(), |r| format!("{:?} {:?}", r.position, r.size));
            format!("{}: \"{}\" {r}", it.module, it.tip)
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("set_icon {} calls avg {avg:.2} ms\n{items}", ICON_N.load(Relaxed))
}

/// Shows `paused` on the first value item while sampling is paused. Main thread.
pub fn mark_paused(bar: &mut Bar) {
    if let Some(it) = bar.items.iter_mut().find(|i| i.module != CHEVRON) {
        let parts = vec![Part::Value { text: "paused".into(), reserve: "paused" }];
        if parts == it.parts {
            return;
        }
        let img = widget::compose(&parts);
        let key = hash(&img.rgba);
        if key != it.picture {
            set_picture(&it.tray, img);
            it.picture = key;
        }
        it.parts = parts;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap() -> Snapshot {
        Snapshot {
            cpu: 12.4,
            mem_used: 8,
            mem_total: 16,
            net_down: 1536.0,
            net_up: 0.0,
            cpu_hist: vec![5.0, 12.4],
            cpu_temp: Some(52.4),
            ..Default::default()
        }
    }

    fn view(last: Option<f32>) -> ping::View {
        ping::View {
            targets: vec![ping::Summary { host: "1.1.1.1".into(), last, samples: 3, hist: vec![last], ..Default::default() }],
            ..Default::default()
        }
    }

    fn mini(label: &str, value: &str, reserve: &'static str) -> Part {
        Part::Mini { label: label.into(), value: value.into(), reserve }
    }

    /// `cargo test -- --ignored --nocapture bench_face`: per-call time of `combined` (three
    /// default modules) and of the hash `update` takes of every new picture.
    #[test]
    #[ignore]
    fn bench_face() {
        let (cfg, ctx, s, v) = (Settings::default(), Ctx::default(), snap(), view(Some(14.2)));
        let img = widget::compose(&combined(&cfg, &s, &v, &ctx).parts);
        for (name, f) in [
            ("combined", &(|| drop(std::hint::black_box(combined(&cfg, &s, &v, &ctx)))) as &dyn Fn()),
            ("hash", &(|| _ = std::hint::black_box(hash(&img.rgba)))),
        ] {
            (0..100).for_each(|_| f());
            let t0 = Instant::now();
            (0..5000).for_each(|_| f());
            println!("{name}: {:.4} ms per call", t0.elapsed().as_secs_f64() * 1e3 / 5000.0);
        }
    }

    #[test]
    fn default_widgets() {
        let (cfg, ctx) = (Settings::default(), Ctx::default());
        let cpu = face("cpu", &cfg, &snap(), &view(None), &ctx);
        assert_eq!(cpu.parts[0], mini("CPU", "12%", "99%"));
        assert!(matches!(cpu.parts[1], Part::Bars { .. }));
        let mem = face("mem", &cfg, &snap(), &view(None), &ctx);
        assert_eq!(mem.parts[0], mini("RAM", "50%", "99%"));
        assert_eq!(mem.parts[1], Part::Capsule(0.5));
        assert_eq!(mem.tip, "Memory 0.0 GB of 0.0 GB");
        let net = face("net", &cfg, &snap(), &view(None), &ctx);
        assert_eq!(net.parts, vec![Part::Rows { up: "0B".into(), down: "1.5K".into() }]);
    }

    #[test]
    fn labels_off_gives_single_line_values() {
        let cfg = Settings { bar_labels: false, ..Settings::default() };
        let f = face("cpu", &cfg, &snap(), &view(None), &Ctx::default());
        assert_eq!(f.parts[0], Part::Value { text: "12%".into(), reserve: "99%" });
    }

    #[test]
    fn ping_states() {
        let (cfg, ctx) = (Settings::default(), Ctx::default());
        assert_eq!(ping_text(&cfg, &view(Some(250.0))).as_deref(), Some("⚠ 250ms"));
        assert_eq!(ping_text(&cfg, &view(None)).as_deref(), Some("offline"));
        assert_eq!(ping_text(&cfg, &ping::View::default()), None);
        let slow = face("ping", &cfg, &snap(), &view(Some(250.0)), &ctx);
        assert_eq!(slow.parts[0], mini("SLOW", "250ms", "99ms"));
        let down = face("ping", &cfg, &snap(), &view(None), &ctx);
        assert_eq!(down.parts[0], mini("OFFLINE", "—", "99ms"));
        assert_eq!(face("ping", &cfg, &snap(), &view(Some(14.2)), &ctx).parts[0], mini("PING", "14ms", "99ms"));
    }

    #[test]
    fn missing_data_reads_as_dash() {
        let (cfg, ctx) = (Settings::default(), Ctx::default());
        for m in ["batt", "gpu", "temp"] {
            let f = face(m, &cfg, &Snapshot::default(), &ping::View::default(), &ctx);
            assert!(f.parts.iter().any(|p| matches!(p, Part::Mini { value, .. } if value == "—")), "{m}: {:?}", f.parts);
        }
    }

    #[test]
    fn wifi_face_states() {
        use crate::wifi::Wifi;
        let (cfg, ctx) = (Settings::default(), Ctx::default());
        let value = |w: Option<Wifi>| {
            let s = Snapshot { wifi: w, ..Snapshot::default() };
            let f = face("wifi", &cfg, &s, &ping::View::default(), &ctx);
            let v = f.parts.iter().find_map(|p| match p {
                Part::Mini { value, .. } | Part::Value { text: value, .. } => Some(value.clone()),
                _ => None,
            });
            (v.unwrap_or_default(), f.parts.contains(&Part::Signal(0)))
        };
        assert_eq!(value(Some(Wifi { on: true, rssi: -50, ..Wifi::default() })), ("-50".to_string(), false));
        assert_eq!(value(Some(Wifi { on: true, ..Wifi::default() })), ("—".to_string(), true));
        assert_eq!(value(Some(Wifi::default())), ("Off".to_string(), true));
        assert_eq!(value(None), ("—".to_string(), true));
    }

    #[test]
    fn keep_awake_face_follows_the_session() {
        let (cfg, mut ctx) = (Settings::default(), Ctx::default());
        assert_eq!(face("awake", &cfg, &snap(), &view(None), &ctx).parts, vec![Part::Glyph { style: "cup".into(), open: false }]);
        ctx.awake = Some(None);
        assert_eq!(face("awake", &cfg, &snap(), &view(None), &ctx).parts.len(), 1);
        ctx.awake = Some(Some(3900));
        let f = face("awake", &cfg, &snap(), &view(None), &ctx);
        assert!(matches!(&f.parts[1], Part::Value { text, .. } if text == "1h05"), "{:?}", f.parts);
        assert_eq!((left_short(59), left_short(1500)), ("1m".to_string(), "25m".to_string()));
    }

    #[test]
    fn widget_styles_pick_the_parts() {
        let (mut cfg, ctx) = (Settings::default(), Ctx::default());
        cfg.widgets.insert("cpu".into(), "text".into());
        assert_eq!(face("cpu", &cfg, &snap(), &view(None), &ctx).parts.len(), 1);
        cfg.widgets.insert("cpu".into(), "ring".into());
        assert!(matches!(face("cpu", &cfg, &snap(), &view(None), &ctx).parts[0], Part::Ring(_)));
        cfg.widgets.insert("cpu".into(), "line".into());
        assert!(matches!(face("cpu", &cfg, &snap(), &view(None), &ctx).parts[1], Part::Line { .. }));
        // a style that needs history degrades to a capsule for a module without one
        cfg.widgets.insert("mem".into(), "line".into());
        assert!(matches!(face("mem", &cfg, &snap(), &view(None), &ctx).parts[1], Part::Capsule(_)));
        cfg.widgets.insert("disk".into(), "bars".into());
        assert!(matches!(face("disk", &cfg, &snap(), &view(None), &ctx).parts[1], Part::Capsule(_)));
        assert_eq!(style_of(&cfg, "batt"), "gauge");
        cfg.bar_text_only = true;
        assert_eq!(face("mem", &cfg, &snap(), &view(None), &ctx).parts.len(), 1);
    }

    #[test]
    fn timer_clock_and_chevron_faces() {
        let cfg = Settings::default();
        let ctx = Ctx { timer: Some((125, 300)), clock: ("BERLIN".into(), "09:41".into()), ..Ctx::default() };
        assert_eq!(face("timer", &cfg, &snap(), &view(None), &ctx).parts[1], mini("TIMER", "2:05", "00:00"));
        assert_eq!(face("clock", &cfg, &snap(), &view(None), &ctx).parts[0], mini("BERLIN", "09:41", "00:00"));
        assert_eq!(face("timer", &cfg, &snap(), &view(None), &Ctx::default()).parts[1], mini("TIMER", "—", "00:00"));
        let c = Settings { clocks: vec!["Europe/Berlin".into()], ..Settings::default() };
        let (label, time) = clock(&c);
        assert_eq!((label.as_str(), time.len()), ("BERLIN", 5));
        assert_eq!(face(CHEVRON, &cfg, &snap(), &view(None), &ctx).parts, vec![Part::Glyph { style: "chevron".into(), open: false }]);
    }

    #[test]
    fn single_item_joins_modules() {
        let (cfg, ctx) = (Settings::default(), Ctx::default());
        let f = combined(&cfg, &snap(), &view(Some(14.2)), &ctx);
        assert_eq!(f.parts.iter().filter(|p| **p == Part::Separator).count(), 2);
        assert!(f.tip.contains("CPU 12%") && f.tip.contains("Ping 14ms"));
        let empty = Settings { bar: vec![], ..Settings::default() };
        assert!(!combined(&empty, &snap(), &view(None), &ctx).parts.is_empty());
    }

    #[test]
    fn item_layout_by_mode() {
        let mut cfg = Settings::default();
        assert_eq!(item_modules(&cfg), vec!["cpu", "mem", "ping"]);
        cfg.bar_mode = "single".into();
        assert_eq!(item_modules(&cfg), vec![MAIN]);
        cfg.bar_mode = "items".into();
        cfg.bar.clear();
        assert_eq!(item_modules(&cfg), vec![MAIN]);
    }

    #[test]
    fn chevron_double_click() {
        let (t, within) = (Instant::now(), Duration::from_millis(400));
        assert!(!double_click(None, t, within), "first click");
        assert!(double_click(Some(t), t + Duration::from_millis(300), within));
        assert!(!double_click(Some(t), t + Duration::from_millis(500), within), "two single clicks");
        assert!(double_click_time() >= Duration::from_millis(150));
    }
}
