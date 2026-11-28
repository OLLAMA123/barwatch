//! PingBar's one-click DNS management for the default network service.
//!
//! Changing DNS needs administrator rights, so the change goes through macOS's own
//! authorization dialog (`osascript ... with administrator privileges`). Nothing is
//! ever stored: no password, no helper tool.

use serde::Serialize;
use std::process::Command;

pub const PRESETS: &[(&str, &[&str])] = &[
    ("default", &[]),
    ("cloudflare", &["1.1.1.1", "1.0.0.1"]),
    ("google", &["8.8.8.8", "8.8.4.4"]),
    ("quad9", &["9.9.9.9", "149.112.112.112"]),
    ("114dns", &["114.114.114.114", "114.114.115.115"]),
    // Local encrypted DNS proxy (https://github.com/DNSCrypt/dnscrypt-proxy).
    ("dnscrypt-proxy", &["127.0.0.1"]),
];

#[derive(Serialize, Clone, Debug, Default)]
pub struct DnsInfo {
    pub servers: Vec<String>,
    pub service: Option<String>,
    pub interface: Option<String>,
    pub presets: Vec<String>,
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `interface: en0` line of `route -n get default`.
pub fn parse_default_interface(route: &str) -> Option<String> {
    route.lines().find_map(|l| l.trim().strip_prefix("interface:")).map(|s| s.trim().to_string())
}

/// Network service name owning `device` in `networksetup -listnetworkserviceorder` output.
pub fn parse_service(order: &str, device: &str) -> Option<String> {
    let mut current: Option<String> = None;
    for line in order.lines() {
        let l = line.trim();
        if l.starts_with('(') && !l.starts_with("(Hardware Port") {
            current = l.split_once(") ").map(|(_, n)| n.to_string());
        } else if l.starts_with("(Hardware Port") && l.contains(&format!("Device: {device})")) {
            return current;
        }
    }
    None
}

pub fn info() -> DnsInfo {
    let interface = run("/sbin/route", &["-n", "get", "default"]).and_then(|r| parse_default_interface(&r));
    let service = interface
        .as_deref()
        .and_then(|dev| run("/usr/sbin/networksetup", &["-listnetworkserviceorder"]).and_then(|o| parse_service(&o, dev)));
    DnsInfo {
        servers: crate::ping::system_resolvers().iter().map(|i| i.to_string()).collect(),
        service,
        interface,
        presets: PRESETS.iter().map(|(n, _)| n.to_string()).collect(),
    }
}

/// Service names come from the system, but they end up inside a shell string, so only
/// accept plain characters.
fn safe_service(s: &str) -> bool {
    !s.is_empty() && s.len() < 64 && s.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_' | '(' | ')'))
}

/// Runs a shell command with administrator rights through macOS's own authorization dialog.
pub fn admin(shell: &str) -> Result<(), String> {
    let script = format!("do shell script \"{}\" with administrator privileges", shell.replace('\\', "\\\\").replace('"', "\\\""));
    let out = Command::new("/usr/bin/osascript").arg("-e").arg(script).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn apply(servers: &[String], label: &str) -> Result<String, String> {
    let service = info().service.ok_or("could not find the active network service")?;
    if !safe_service(&service) {
        return Err("unsupported network service name".into());
    }
    let list = if servers.is_empty() { "Empty".to_string() } else { servers.join(" ") };
    admin(&format!(
        "/usr/sbin/networksetup -setdnsservers '{service}' {list} && /usr/bin/dscacheutil -flushcache && /usr/bin/killall -HUP mDNSResponder"
    ))?;
    Ok(format!("DNS for {service}: {label}"))
}

pub fn set(preset: &str) -> Result<String, String> {
    let servers = PRESETS.iter().find(|(n, _)| *n == preset).map(|(_, s)| *s).ok_or("unknown DNS preset")?;
    apply(&servers.iter().map(|s| s.to_string()).collect::<Vec<_>>(), preset)
}

/// Up to four IPv4/IPv6 addresses typed by the user.
pub fn parse_servers(text: &str) -> Result<Vec<String>, String> {
    let list: Vec<String> = text.split([',', ' ', ';']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
    if list.is_empty() || list.len() > 4 {
        return Err("enter one to four DNS server addresses".into());
    }
    list.iter().try_for_each(|s| s.parse::<std::net::IpAddr>().map(|_| ()).map_err(|_| format!("`{s}` is not an IP address")))?;
    Ok(list)
}

pub fn set_custom(text: &str) -> Result<String, String> {
    let servers = parse_servers(text)?;
    apply(&servers, &servers.join(", "))
}

pub fn flush() -> Result<(), String> {
    admin("/usr/bin/dscacheutil -flushcache && /usr/bin/killall -HUP mDNSResponder")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_service_for_device() {
        let order = "An asterisk (*) denotes that a network service is disabled.\n(1) Wi-Fi\n(Hardware Port: Wi-Fi, Device: en0)\n\n(2) Thunderbolt Bridge\n(Hardware Port: Thunderbolt Bridge, Device: bridge0)\n";
        assert_eq!(parse_service(order, "en0").as_deref(), Some("Wi-Fi"));
        assert_eq!(parse_service(order, "bridge0").as_deref(), Some("Thunderbolt Bridge"));
        assert_eq!(parse_service(order, "en9"), None);
    }

    #[test]
    fn finds_default_interface() {
        let route = "   route to: default\ndestination: default\n    gateway: 192.168.1.1\n  interface: en0\n      flags: <UP,GATEWAY>\n";
        assert_eq!(parse_default_interface(route).as_deref(), Some("en0"));
    }

    #[test]
    fn custom_servers_are_validated() {
        assert_eq!(parse_servers("1.1.1.1, 9.9.9.9").unwrap(), vec!["1.1.1.1", "9.9.9.9"]);
        assert_eq!(parse_servers("2606:4700:4700::1111").unwrap().len(), 1);
        assert!(parse_servers("").is_err());
        assert!(parse_servers("example.com").is_err());
        assert!(parse_servers("1.1.1.1 1.0.0.1 8.8.8.8 8.8.4.4 9.9.9.9").is_err());
        assert!(parse_servers("1.1.1.1; rm -rf /").is_err());
    }

    #[test]
    fn rejects_unsafe_service_names() {
        assert!(safe_service("Wi-Fi"));
        assert!(!safe_service("x'; rm -rf ~; '"));
        assert!(!safe_service(""));
    }
}
