//! Menu bar presence, Stats style: one status item per enabled module, each with a tiny
//! graph (a template image from `widget`) and a native text title. Nothing here creates a
//! window or web view.

use crate::{
    app, fmt, hide, ping,
    settings::Settings,
    stats::Snapshot,
    ui,
    widget::{self, Img},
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

const COLS: u32 = 12;
/// Graphs redraw at most this often while titles follow every tick. Updating a status item
/// image costs about 7 ms of main-thread time (measured), so this roughly halves the bar's CPU.
const GRAPH_EVERY: Duration = Duration::from_secs(6);
// Debug counters (BARWATCH_DEBUG): time spent in status item calls, nanoseconds and call counts.
static ICON_NS: AtomicU64 = AtomicU64::new(0);
static ICON_N: AtomicU64 = AtomicU64::new(0);
static TITLE_NS: AtomicU64 = AtomicU64::new(0);
static TITLE_N: AtomicU64 = AtomicU64::new(0);
/// Item id used for the single combined item and as the app-glyph fallback.
const MAIN: &str = "main";
/// The hide/reveal chevron.
pub const CHEVRON: &str = "chevron";

const LABELS: [(&str, &str); 11] = [
    ("cpu", "CPU"),
    ("mem", "RAM"),
    ("gpu", "GPU"),
    ("disk", "SSD"),
    ("net", ""),
    ("batt", "BAT"),
    ("ping", ""),
    ("temp", "TEMP"),
    ("wifi", ""),
    ("clock", ""),
    ("timer", ""),
];

/// Everything besides the samples that a face can depend on.
#[derive(Default, Clone)]
pub struct Ctx {
    /// (seconds left, seconds in total) while the timer runs.
    pub timer: Option<(u64, u64)>,
    /// Icons are currently revealed (chevron points the other way).
    pub hide_open: bool,
    pub clock: String,
}

pub enum Pic {
    /// Title only.
    None,
    /// The app's own glyph.
    Glyph,
    Img(Img),
}

pub struct Face {
    pub title: String,
    pub pic: Pic,
}

fn with_label(cfg: &Settings, module: &str, value: String) -> String {
    let label = LABELS.iter().find(|(m, _)| *m == module).map_or("", |(_, l)| *l);
    if cfg.bar_labels && !label.is_empty() {
        format!("{label} {value}")
    } else {
        value
    }
}

/// Latency text for the menu bar: fastest host's last reply, `⚠` above the threshold,
/// `offline` when every host failed.
pub fn ping_text(cfg: &Settings, v: &ping::View) -> Option<String> {
    if v.targets.is_empty() {
        return None;
    }
    if v.targets.iter().all(|t| t.samples == 0) {
        return Some("…".into());
    }
    match v.targets.iter().filter_map(|t| t.last).reduce(f32::min) {
        Some(ms) => {
            let warn = if ms >= cfg.ping_warn_ms as f32 { "⚠ " } else { "" };
            Some(format!("{warn}{}", fmt::pad(&fmt::ms(ms), 5)))
        }
        None => Some("offline".into()),
    }
}

fn default_style(module: &str) -> &'static str {
    match module {
        "cpu" | "gpu" | "net" | "ping" | "wifi" => "bars",
        "mem" | "disk" | "batt" | "temp" => "gauge",
        "timer" => "ring",
        _ => "text",
    }
}

pub fn style_of<'a>(cfg: &'a Settings, module: &str) -> &'a str {
    cfg.widgets.get(module).map_or_else(|| default_style(module), String::as_str)
}

/// Draws `style` for a value: `hist` feeds bars/line, `frac` feeds gauge/ring. Styles that need
/// a history fall back to a gauge for modules that have none.
fn picture(style: &str, hist: &[f32], max: f32, frac: f32, nub: bool) -> Pic {
    let style = if hist.is_empty() && matches!(style, "bars" | "line") { "gauge" } else { style };
    match style {
        "text" => Pic::None,
        "line" => Pic::Img(widget::line(hist, max, COLS)),
        "gauge" => Pic::Img(widget::gauge(frac, nub)),
        "ring" => Pic::Img(widget::ring(frac)),
        _ => Pic::Img(widget::bars(hist, max, COLS)),
    }
}

/// `HH:MM` in the first configured zone (local time when none or unknown).
pub fn clock_text(cfg: &Settings) -> String {
    use chrono::{Local, Utc};
    if let Some(tz) = cfg.clocks.first().and_then(|z| z.parse::<chrono_tz::Tz>().ok()) {
        let city = cfg.clocks[0].rsplit('/').next().unwrap_or("").replace('_', " ");
        let t = Utc::now().with_timezone(&tz).format("%H:%M");
        return if cfg.bar_labels { format!("{city} {t}") } else { t.to_string() };
    }
    Local::now().format("%H:%M").to_string()
}

fn mmss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// Title and picture for one module. A module with nothing to show yet reads `—`.
pub fn face(module: &str, cfg: &Settings, s: &Snapshot, v: &ping::View, ctx: &Ctx) -> Face {
    let pct = |p: f32| fmt::pad(&fmt::pct(p), 3);
    let style = style_of(cfg, module);
    let dash = || Face { title: "—".into(), pic: picture(style, &[], 1.0, 0.0, false) };
    match module {
        "cpu" => Face { title: with_label(cfg, module, pct(s.cpu)), pic: picture(style, &s.cpu_hist, 100.0, s.cpu / 100.0, false) },
        "mem" => {
            let p = 100.0 * s.mem_used as f32 / s.mem_total.max(1) as f32;
            Face { title: with_label(cfg, module, pct(p)), pic: picture(style, &s.mem_hist, 100.0, p / 100.0, false) }
        }
        "gpu" => match s.gpu {
            Some(g) => Face { title: with_label(cfg, module, pct(g)), pic: picture(style, &s.gpu_hist, 100.0, g / 100.0, false) },
            None => dash(),
        },
        "disk" => {
            let p = 100.0 * s.disk_used as f32 / s.disk_total.max(1) as f32;
            Face { title: with_label(cfg, module, pct(p)), pic: picture(style, &[], 100.0, p / 100.0, false) }
        }
        "net" => {
            let top = s.down_hist.iter().copied().fold(1024.0, f32::max);
            Face {
                title: format!("↓{} ↑{}", fmt::pad(&fmt::rate(s.net_down), 4), fmt::pad(&fmt::rate(s.net_up), 4)),
                pic: picture(style, &s.down_hist, top, s.net_down as f32 / top, false),
            }
        }
        "batt" => match &s.battery {
            Some(b) => {
                let bolt = if b.charging { "⚡" } else { "" };
                Face {
                    title: with_label(cfg, module, format!("{}{bolt}", pct(b.percent))),
                    pic: picture(style, &[], 100.0, b.percent / 100.0, true),
                }
            }
            None => dash(),
        },
        "ping" => match ping_text(cfg, v) {
            Some(title) => {
                let hist: Vec<f32> = v.targets.first().map(|t| t.hist.iter().map(|h| h.unwrap_or(0.0)).collect()).unwrap_or_default();
                let loss = v.targets.iter().map(|t| t.loss).fold(0.0, f32::max);
                Face { title, pic: picture(style, &hist, cfg.ping_warn_ms as f32, loss / 100.0, false) }
            }
            None => dash(),
        },
        "temp" => match s.cpu_temp {
            Some(t) => Face { title: with_label(cfg, module, format!("{t:.0}°")), pic: picture(style, &[], 1.0, t / 110.0, false) },
            None => dash(),
        },
        "wifi" => match &s.wifi {
            Some(w) => {
                Face { title: format!("{}", w.rssi), pic: if style == "text" { Pic::None } else { Pic::Img(widget::signal(w.bars())) } }
            }
            // Wi-Fi is only read while the dashboard is open, so the bar shows a dash until then.
            None => Face { title: "—".into(), pic: Pic::Img(widget::signal(0)) },
        },
        "clock" => Face { title: ctx.clock.clone(), pic: Pic::None },
        "timer" => match ctx.timer {
            Some((left, total)) => Face { title: mmss(left), pic: picture(style, &[], 1.0, left as f32 / total.max(1) as f32, false) },
            None => Face { title: String::new(), pic: picture(style, &[], 1.0, 0.0, false) },
        },
        CHEVRON => Face { title: String::new(), pic: Pic::Img(widget::glyph(&cfg.hide.chevron_style, ctx.hide_open)) },
        _ => dash(),
    }
}

/// All enabled titles on one line (single-item mode).
pub fn combined(cfg: &Settings, s: &Snapshot, v: &ping::View, ctx: &Ctx) -> String {
    cfg.bar.iter().map(|m| face(m, cfg, s, v, ctx).title).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("  ")
}

/// Which status items exist for these settings, left to right.
pub fn item_modules(cfg: &Settings) -> Vec<String> {
    let mut modules = if cfg.bar_mode == "items" && !cfg.bar.is_empty() { cfg.bar.clone() } else { vec![MAIN.to_string()] };
    if cfg.hide.enabled && cfg.hide.chevron && hide::supported() {
        modules.insert(0, CHEVRON.to_string());
    }
    modules
}

struct Item {
    module: String,
    tray: TrayIcon<Wry>,
    title: String,
    picture: u64,
    graph_at: Instant,
}

#[derive(Default)]
pub struct Bar {
    items: Vec<Item>,
}

fn glyph() -> Image<'static> {
    Image::from_bytes(include_bytes!("../icons/tray.png")).expect("embedded tray icon")
}

fn hash(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

fn click_handler(module: String) -> impl Fn(&TrayIcon<Wry>, TrayIconEvent) + Send + Sync + 'static {
    move |tray, ev| {
        let app = tray.app_handle();
        match ev {
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, rect, .. } => {
                if module == CHEVRON {
                    app::hide_toggle(app);
                } else {
                    ui::open(app, "popover", Some(rect));
                }
            }
            TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } if module == CHEVRON => app::hide_reveal_all(app),
            _ => {}
        }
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
        (Snapshot::default(), ping::View::default(), Ctx { clock: clock_text(cfg), hide_open: hide::is_active(), ..Ctx::default() });
    for (i, module) in modules.iter().enumerate().rev() {
        let mut builder = TrayIconBuilder::with_id(format!("bar-{module}"))
            .tooltip("Barwatch")
            .show_menu_on_left_click(false)
            .on_tray_icon_event(click_handler(module.clone()));
        let (title, picture) = if module == MAIN {
            builder = builder.icon_templated(glyph());
            (String::new(), 0)
        } else {
            let f = face(module, cfg, &snap, &view, &ctx);
            let key = match &f.pic {
                Pic::Img(img) => hash(&img.rgba),
                _ => 1,
            };
            if let Pic::Img(img) = f.pic {
                builder = builder.icon_templated(Image::new_owned(img.rgba, img.w, img.h));
            }
            builder = builder.title(&f.title);
            (f.title, key)
        };
        if i == 0 {
            builder = builder.menu(menu);
        }
        let tray = builder.build(app)?;
        let graph_at = Instant::now().checked_sub(GRAPH_EVERY).unwrap_or_else(Instant::now);
        bar.items.push(Item { module: module.clone(), tray, title, picture, graph_at });
    }
    bar.items.reverse();
    Ok(())
}

/// Pushes fresh pictures and titles. Only touches an item when something changed.
pub fn update(bar: &mut Bar, cfg: &Settings, s: &Snapshot, v: &ping::View, ctx: &Ctx) {
    for it in &mut bar.items {
        let (title, pic) = if it.module == MAIN {
            (combined(cfg, s, v, ctx), Pic::Glyph)
        } else {
            let f = face(&it.module, cfg, s, v, ctx);
            (f.title, f.pic)
        };
        // Graphs are throttled; the chevron must follow the state at once.
        if it.module == CHEVRON || it.graph_at.elapsed() >= GRAPH_EVERY {
            let key = match &pic {
                Pic::Img(img) => hash(&img.rgba),
                Pic::Glyph => 0,
                Pic::None => 1,
            };
            it.graph_at = Instant::now();
            if key != it.picture {
                let t0 = Instant::now();
                let image = match pic {
                    Pic::Img(img) => Some(Image::new_owned(img.rgba, img.w, img.h)),
                    Pic::Glyph => Some(glyph()),
                    Pic::None => None,
                };
                let _ = it.tray.set_icon_templated(image);
                ICON_NS.fetch_add(t0.elapsed().as_nanos() as u64, Relaxed);
                ICON_N.fetch_add(1, Relaxed);
                it.picture = key;
            }
        }
        if it.title != title {
            let t0 = Instant::now();
            let _ = it.tray.set_title(if title.is_empty() { None } else { Some(title.as_str()) });
            TITLE_NS.fetch_add(t0.elapsed().as_nanos() as u64, Relaxed);
            TITLE_N.fetch_add(1, Relaxed);
            it.title = title;
        }
    }
}

/// Screen rectangle of the leftmost status item, to anchor the dashboard when it is opened
/// from the menu rather than from a click.
pub fn anchor(bar: &Bar) -> Option<tauri::Rect> {
    bar.items.first().and_then(|it| it.tray.rect().ok().flatten())
}

/// One line per status item with its on-screen rectangle (`BARWATCH_DEBUG=1`), the only way
/// to check the layout without screen-recording permission.
pub fn debug_rects(bar: &Bar) -> String {
    let avg = |ns: &AtomicU64, n: &AtomicU64| ns.load(Relaxed) as f64 / n.load(Relaxed).max(1) as f64 / 1e6;
    let timing = format!(
        "set_icon {} calls avg {:.2} ms, set_title {} calls avg {:.2} ms",
        ICON_N.load(Relaxed),
        avg(&ICON_NS, &ICON_N),
        TITLE_N.load(Relaxed),
        avg(&TITLE_NS, &TITLE_N)
    );
    let items = bar
        .items
        .iter()
        .map(|it| {
            let r = it.tray.rect().ok().flatten().map_or("not on screen".to_string(), |r| format!("{:?} {:?}", r.position, r.size));
            format!("{}: \"{}\" {r}", it.module, it.title)
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{timing}\n{items}")
}

/// Shows `⏸` on the first text item while sampling is paused.
pub fn mark_paused(bar: &mut Bar) {
    if let Some(it) = bar.items.iter_mut().find(|i| i.module != CHEVRON) {
        if it.title != "⏸" {
            let _ = it.tray.set_title(Some("⏸"));
            it.title = "⏸".into();
        }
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

    fn plain(s: String) -> String {
        s.replace('\u{2007}', " ")
    }

    #[test]
    fn titles_follow_settings() {
        let (mut cfg, ctx) = (Settings::default(), Ctx::default());
        assert_eq!(plain(combined(&cfg, &snap(), &view(Some(14.2)), &ctx)), "CPU 12%  RAM 50%   14ms");
        cfg.bar_labels = false;
        cfg.bar = vec!["net".into(), "ping".into(), "temp".into()];
        assert_eq!(plain(combined(&cfg, &snap(), &view(Some(14.2)), &ctx)), "↓1.5K ↑  0B   14ms  52°");
    }

    #[test]
    fn ping_states() {
        let cfg = Settings::default();
        assert_eq!(ping_text(&cfg, &view(Some(250.0))).map(plain).as_deref(), Some("⚠ 250ms"));
        assert_eq!(ping_text(&cfg, &view(None)).as_deref(), Some("offline"));
        assert_eq!(ping_text(&cfg, &ping::View::default()), None);
    }

    #[test]
    fn missing_data_reads_as_dash() {
        let (cfg, ctx) = (Settings::default(), Ctx::default());
        assert_eq!(face("batt", &cfg, &Snapshot::default(), &ping::View::default(), &ctx).title, "—");
        assert_eq!(face("gpu", &cfg, &Snapshot::default(), &ping::View::default(), &ctx).title, "—");
        assert_eq!(face("temp", &cfg, &Snapshot::default(), &ping::View::default(), &ctx).title, "—");
    }

    #[test]
    fn widget_styles_pick_the_picture() {
        let (mut cfg, ctx) = (Settings::default(), Ctx::default());
        let is_img = |f: Face| matches!(f.pic, Pic::Img(_));
        assert!(is_img(face("cpu", &cfg, &snap(), &view(None), &ctx)));
        cfg.widgets.insert("cpu".into(), "text".into());
        assert!(matches!(face("cpu", &cfg, &snap(), &view(None), &ctx).pic, Pic::None));
        // a style that needs history degrades to a gauge for a module without one
        cfg.widgets.insert("mem".into(), "line".into());
        assert!(is_img(face("mem", &cfg, &snap(), &view(None), &ctx)));
        assert_eq!(style_of(&cfg, "disk"), "gauge");
    }

    #[test]
    fn timer_and_clock_faces() {
        let cfg = Settings::default();
        let ctx = Ctx { timer: Some((125, 300)), clock: "09:41".into(), ..Ctx::default() };
        assert_eq!(face("timer", &cfg, &snap(), &view(None), &ctx).title, "2:05");
        assert_eq!(face("clock", &cfg, &snap(), &view(None), &ctx).title, "09:41");
        assert_eq!(face("timer", &cfg, &snap(), &view(None), &Ctx::default()).title, "");
        let mut c = Settings { clocks: vec!["Europe/Berlin".into()], bar_labels: false, ..Settings::default() };
        assert_eq!(clock_text(&c).len(), 5);
        c.bar_labels = true;
        assert!(clock_text(&c).starts_with("Berlin "));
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
}
