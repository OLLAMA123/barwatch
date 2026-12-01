//! Battery charge limit (AlDente's main feature) through macOS's own Manual Charge Limit.
//!
//! Recent Mac firmware dropped the SMC keys AlDente-style tools write (`CH0B`, `CH0C`, `CHTE`)
//! and macOS took the job over: System Settings › Battery › Charging can stop at 80-100%. The
//! limit lives in macOS's power daemon and the battery firmware enforces it, so it also holds
//! while the Mac sleeps or Top Frame is not running, and it needs no root helper.
//!
//! The private PowerUI framework is only loaded by `barwatch --charge ...`, a short-lived
//! child process, so the menu bar process never maps it.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Info {
    /// This Mac and macOS support a charge limit.
    pub supported: bool,
    /// Current limit in percent; 100 = off.
    pub limit: u8,
    /// Limits macOS accepts, for example 80, 85, 90, 95, 100.
    pub limits: Vec<u8>,
}

#[cfg(target_os = "macos")]
mod mcl {
    use super::Info;
    use objc2::{
        msg_send,
        rc::{autoreleasepool, Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool},
    };
    use objc2_foundation::{NSArray, NSError, NSNumber, NSString};
    use std::ptr::null_mut;

    fn client() -> Option<Retained<AnyObject>> {
        // SAFETY: loading a system framework by absolute path; the handle is kept for the
        // (short) life of this process.
        let h = unsafe { libc::dlopen(c"/System/Library/PrivateFrameworks/PowerUI.framework/PowerUI".as_ptr(), libc::RTLD_NOW) };
        if h.is_null() {
            return None;
        }
        let cls = AnyClass::get(c"PowerUISmartChargeClient")?;
        let name = NSString::from_str("Top Frame");
        // SAFETY: `initWithClientName:` takes an NSString and returns an initialised client.
        unsafe {
            let a: Allocated<AnyObject> = msg_send![cls, alloc];
            msg_send![a, initWithClientName: &*name]
        }
    }

    fn err_text(e: *mut NSError) -> String {
        // SAFETY: an autoreleased NSError or null, read inside the caller's pool.
        unsafe { e.as_ref() }.map_or_else(|| "macOS refused the change".to_string(), |e| e.localizedDescription().to_string())
    }

    fn limit(c: &AnyObject) -> Result<u8, String> {
        let mut e: *mut NSError = null_mut();
        // SAFETY: `getMCLLimitWithError:` returns an unsigned char and takes an NSError**.
        let v: u8 = unsafe { msg_send![c, getMCLLimitWithError: &mut e as *mut *mut NSError] };
        if e.is_null() {
            Ok(v)
        } else {
            Err(err_text(e))
        }
    }

    /// Runs a `- (BOOL)...error:(NSError **)` call.
    fn call_bool(f: impl FnOnce(*mut *mut NSError) -> Bool) -> Result<(), String> {
        let mut e: *mut NSError = null_mut();
        if f(&mut e).as_bool() {
            Ok(())
        } else {
            Err(err_text(e))
        }
    }

    pub fn info() -> Result<Info, String> {
        autoreleasepool(|_| {
            let c = client().ok_or("this macOS has no charge limit (needs macOS 26.4 or later on a Mac laptop)")?;
            // SAFETY: plain BOOL getter.
            let supported: Bool = unsafe { msg_send![&*c, isMCLSupported] };
            if !supported.as_bool() {
                return Ok(Info::default());
            }
            let mut e: *mut NSError = null_mut();
            // SAFETY: returns an NSArray of NSNumbers (or nil) and takes an NSError**.
            let list: Option<Retained<NSArray<NSNumber>>> =
                unsafe { msg_send![&*c, availableChargeLimitsWithError: &mut e as *mut *mut NSError] };
            let mut limits: Vec<u8> = list.map(|l| l.iter().map(|n| n.as_u8()).collect()).unwrap_or_default();
            if limits.is_empty() {
                limits = vec![80, 85, 90, 95, 100];
            }
            Ok(Info { supported: true, limit: limit(&c)?, limits })
        })
    }

    /// Sets the limit (100 switches it off) and reads it back.
    pub fn set(to: u8) -> Result<Info, String> {
        autoreleasepool(|_| {
            let c = client().ok_or_else(|| "this macOS has no charge limit".to_string())?;
            // SAFETY: `setMCLLimit:error:` takes an unsigned char and an NSError**.
            call_bool(|e| unsafe { msg_send![&*c, setMCLLimit: to, error: e] })?;
            // SAFETY: `enableMCL:` / `disableMCL:` take an NSError** and return BOOL.
            if to < 100 {
                call_bool(|e| unsafe { msg_send![&*c, enableMCL: e] })?;
            } else {
                call_bool(|e| unsafe { msg_send![&*c, disableMCL: e] })?;
            }
            Ok::<(), String>(())
        })?;
        let now = info()?;
        if now.limit != to {
            return Err(format!("macOS kept the limit at {}%", now.limit));
        }
        Ok(now)
    }

    /// Charges to 100% once (for a trip); macOS goes back to the limit afterwards.
    pub fn full_once() -> Result<Info, String> {
        autoreleasepool(|_| {
            let c = client().ok_or("this macOS has no charge limit")?;
            // SAFETY: `temporarilyOverrideMCLTargetSoC:error:` takes an unsigned char and an NSError**.
            call_bool(|e| unsafe { msg_send![&*c, temporarilyOverrideMCLTargetSoC: 100u8, error: e] })
        })?;
        info()
    }
}

/// `barwatch --charge get|set <percent>|full`: prints the result as JSON. Exit code 1 on error.
#[cfg(target_os = "macos")]
pub fn child_main(args: &[String]) -> i32 {
    let res = match args.first().map(String::as_str) {
        Some("set") => match args.get(1).and_then(|s| s.parse::<u8>().ok()) {
            Some(p) if (50..=100).contains(&p) => mcl::set(p),
            _ => Err("use: --charge set <50-100>".into()),
        },
        Some("full") => mcl::full_once(),
        _ => mcl::info(),
    };
    match res {
        Ok(i) => {
            println!("{}", serde_json::to_string(&i).unwrap_or_default());
            0
        }
        Err(e) => {
            println!("{}", serde_json::json!({ "error": e }));
            1
        }
    }
}

/// Runs `barwatch --charge ...` and returns its answer.
pub fn run(args: &[&str]) -> Result<Info, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut a = vec!["--charge"];
    a.extend_from_slice(args);
    let out = crate::tools::run_timeout(&exe.to_string_lossy(), &a, 10).ok_or("the charge helper did not answer")?;
    parse(&out)
}

pub fn parse(out: &str) -> Result<Info, String> {
    let v: serde_json::Value = serde_json::from_str(out.trim()).map_err(|_| "the charge helper did not answer".to_string())?;
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Err(e.to_string());
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_parse() {
        assert_eq!(parse(r#"{"supported":true,"limit":80,"limits":[80,100]}"#).unwrap().limit, 80);
        assert_eq!(parse(r#"{"error":"nope"}"#).unwrap_err(), "nope");
        assert!(parse("garbage").is_err());
    }

    /// Read-only: asks macOS for the current limit without changing it.
    #[cfg(target_os = "macos")]
    #[test]
    fn reading_the_limit_changes_nothing() {
        match mcl::info() {
            Ok(i) if i.supported => assert!((50..=100).contains(&i.limit) && !i.limits.is_empty(), "{i:?}"),
            other => eprintln!("no charge limit here: {other:?}"),
        }
    }
}
