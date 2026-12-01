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
                      or: lid skip | lid cancel | lid status
  charge [80-100|off|full]
                      battery charge limit (macOS 26.4+): stop charging at that level,
                      switch it off, or charge to 100% once; no argument shows it
  update              install the latest release now (also automatic)
  status              print the current state as JSON
  quit                quit the menu bar app

Also: barwatch://toggle, barwatch://reveal-all, barwatch://timer?minutes=25 ...
";

const COMMANDS: [&str; 20] = [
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
            let material = args.iter().position(|a| a == "--material").and_then(|j| args.get(j + 1)).map_or("glass", String::as_str);
            let keep = args.iter().position(|a| a == "--keep").and_then(|j| args.get(j + 1)).and_then(|s| s.parse().ok()).unwrap_or(0);
            ui::run_child(kind, anchor, args.iter().any(|a| a == "--welcome"), focus, material, keep);
        }
        #[cfg(target_os = "macos")]
        Some("--charge") => std::process::exit(charge::child_main(&args[2..])),
        Some("--help" | "-h") => print!("{HELP}"),
        Some("--version" | "-V") => println!("barwatch {}", env!("CARGO_PKG_VERSION")),
        Some(cmd) if COMMANDS.contains(&cmd) => std::process::exit(cli(cmd, args.get(2).map(String::as_str))),
        _ => app::run(),
    }
}
