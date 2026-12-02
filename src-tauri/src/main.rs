// Top Frame: hide menu bar icons, watch your network, monitor your Mac. One tiny Rust/Tauri app.
//
// Three modes of one binary: the tray process (default, no web view), the short-lived UI
// process (`--ui popover|settings`) that shows the dashboard or the settings, and a tiny
// command line client (`barwatch toggle`, `barwatch timer 25`, ...) that talks to the tray
// process.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "macos")]
mod agents;
mod alerts;
mod app;
mod bar;
mod charge;
mod dns;
#[cfg(target_os = "macos")]
mod dock;
#[cfg(target_os = "macos")]
mod extras;
mod fmt;
mod hide;
mod history;
#[cfg(target_os = "macos")]
mod iokit;
#[cfg(target_os = "macos")]
mod lid;
#[cfg(target_os = "macos")]
mod mach;
mod mouse;
#[cfg(target_os = "macos")]
mod netapps;
mod ping;
mod rpc;
#[cfg(target_os = "macos")]
mod sensors;
mod settings;
mod stats;
mod tools;
mod ui;
mod widget;
mod wifi;

/// The one embedded copy of the app assets, shared by every mode.
pub fn context() -> tauri::Context {
    tauri::generate_context!()
}

const HELP: &str = "\
Top Frame: hide menu bar icons, watch your network, monitor your Mac.

Usage: barwatch [COMMAND]

  (no command)        start the menu bar app
  toggle              reveal hidden icons, or hide them again
  hide | reveal       hide icons, or reveal the Hidden section
  reveal-all          reveal everything, including Always Hidden
  open | settings     open the dashboard or the settings window
  pause | resume      stop or restart monitoring
  awake [on|off|min]  keep the Mac awake, for <min> minutes or until stopped
  timer <minutes>     start a timer; `timer stop` cancels it
  lid [on|off|min]    arm the lid action (power off on lid close), for <min> minutes,
                      or: lid skip | cancel | status | preview | report | test [seconds]
  charge [80-100|off|full]
                      battery charge limit (macOS 26.4+): stop charging at that level,
                      switch it off, or charge to 100% once; no argument shows it
  layout [set JSON|FILE]
                      print the Hide sections as JSON, or set them (Dimble's layout actions)
  move <app> visible|hidden|always-hidden
                      put a menu bar app's icon in that section
  update              install the latest release now (also automatic)
  status              print the current state as JSON
  quit                quit the menu bar app

Also: barwatch://toggle, barwatch://reveal-all, barwatch://timer?minutes=25,
      barwatch://move?icon=Tailscale&to=hidden ...
";

const COMMANDS: [&str; 22] = [
    "toggle",
    "hide",
    "reveal",
    "show",
    "reveal-all",
    "show-all",
    "open",
    "dashboard",
    "settings",
    "pause",
    "resume",
    "awake",
    "timer",
    "lid",
    "charge",
    "layout",
    "move",
    "update",
    "status",
    "quit",
    "help",
    "version",
];

fn cli(cmd: &str, arg: Option<&str>) -> i32 {
    match cmd {
        "help" => print!("{HELP}"),
        "version" => println!("barwatch {}", env!("CARGO_PKG_VERSION")),
        action => {
            let arg = match (action, arg) {
                ("awake", None) => "toggle",
                ("lid", None) => "status",
                ("charge", None) => "status",
                (_, a) => a.unwrap_or(""),
            };
            match rpc::call_blocking("cli", serde_json::json!({ "action": action, "arg": arg })) {
                Ok(v) => println!("{v}"),
                Err(e) => {
                    eprintln!("barwatch: {e}");
                    return 1;
                }
            }
        }
    }
    0
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--ui") => {
            let kind = args.get(2).map_or("popover", String::as_str);
            let anchor = args.iter().position(|a| a == "--anchor").and_then(|j| args.get(j + 1)).and_then(|s| ui::parse_anchor(s));
            let focus = args.iter().position(|a| a == "--focus").and_then(|j| args.get(j + 1)).map(String::as_str);
            let material = args.iter().position(|a| a == "--material").and_then(|j| args.get(j + 1)).map_or("solid", String::as_str);
            let keep = args.iter().position(|a| a == "--keep").and_then(|j| args.get(j + 1)).and_then(|s| s.parse().ok()).unwrap_or(0);
            ui::run_child(kind, anchor, args.iter().any(|a| a == "--welcome"), focus, material, keep);
        }
        Some("--lidpage") => ui::run_lidpage(
            args.get(2).map_or("", String::as_str),
            args.get(3).and_then(|s| s.parse().ok()).unwrap_or(25).clamp(1, 300),
            args.get(4).map_or("preview", String::as_str),
        ),
        #[cfg(target_os = "macos")]
        Some("--charge") => std::process::exit(charge::child_main(&args[2..])),
        Some("--help" | "-h") => print!("{HELP}"),
        Some("--version" | "-V") => println!("barwatch {}", env!("CARGO_PKG_VERSION")),
        Some(cmd) if COMMANDS.contains(&cmd) => std::process::exit(cli(cmd, (args.len() > 2).then(|| args[2..].join(" ")).as_deref())),
        _ => app::run(),
    }
}
