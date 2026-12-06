//! Compact number formatting shared by the menu bar text and the native menu.

/// Bytes per second as a short string: `0B`, `340K`, `1.5M`, `12M`.
pub fn rate(bps: f64) -> String {
    let mut v = if bps.is_finite() { bps.max(0.0) } else { 0.0 };
    let mut i = 0;
    // Switch units before a value rounds to 4 digits ("1000K"): the network widget reserves 4.
    while v >= 999.5 && i < 3 {
        v /= 1024.0;
        i += 1;
    }
    let unit = ["B", "K", "M", "G"][i];
    if i == 0 || v >= 9.95 {
        format!("{v:.0}{unit}")
    } else {
        format!("{v:.1}{unit}")
    }
}

/// Bytes as GiB with one decimal (Activity Monitor style): `8.0 GB`.
pub fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
}

/// Percentage without decimals: `12%`.
pub fn pct(v: f32) -> String {
    // `+ 0.0` turns -0.0 (which clamp lets through) into 0.0, so it never prints "-0%".
    format!("{:.0}%", if v.is_finite() { v.clamp(0.0, 999.0) + 0.0 } else { 0.0 })
}

/// Latency in milliseconds: `4.2ms`, `14ms`, `230ms`.
pub fn ms(v: f32) -> String {
    let v = if v.is_finite() { v.max(0.0) } else { 0.0 };
    // 9.95..10 would round to "10.0ms", one character wider than the item reserves.
    if v < 9.95 {
        format!("{v:.1}ms")
    } else {
        format!("{v:.0}ms")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_scales_and_guards() {
        assert_eq!(rate(0.0), "0B");
        assert_eq!(rate(f64::NAN), "0B");
        assert_eq!(rate(-5.0), "0B");
        assert_eq!(rate(1536.0), "1.5K");
        assert_eq!(rate(10.0 * 1024.0 * 1024.0), "10M");
        assert_eq!(rate(3.0 * 1024.0 * 1024.0 * 1024.0), "3.0G");
        // never five characters: these used to read "1010K" and "10.0K"
        assert_eq!(rate(1010.0 * 1024.0), "1.0M");
        assert_eq!(rate(9.97 * 1024.0), "10K");
        assert_eq!(rate(1000.0), "1.0K");
    }

    #[test]
    fn units() {
        assert_eq!(gb(8_589_934_592), "8.0 GB");
        assert_eq!(pct(12.4), "12%");
        assert_eq!(pct(f32::NAN), "0%");
        assert_eq!(pct(-0.0), "0%");
        assert_eq!(ms(4.24), "4.2ms");
        assert_eq!(ms(230.4), "230ms");
        assert_eq!(ms(9.97), "10ms");
        assert_eq!(ms(f32::NAN), "0.0ms");
    }
}
