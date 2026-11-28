//! Compact number formatting shared by the menu bar text and the native menu.

/// Bytes per second as a short string: `0B`, `340K`, `1.5M`, `12M`.
pub fn rate(bps: f64) -> String {
    let mut v = if bps.is_finite() { bps.max(0.0) } else { 0.0 };
    let mut i = 0;
    while v >= 1024.0 && i < 3 {
        v /= 1024.0;
        i += 1;
    }
    let unit = ["B", "K", "M", "G"][i];
    if i == 0 || v >= 10.0 {
        format!("{v:.0}{unit}")
    } else {
        format!("{v:.1}{unit}")
    }
}

/// Bytes as GiB with one decimal (Activity Monitor style): `8.0 GB`.
pub fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1_073_741_824.0)
}

/// Left-pads with figure spaces (U+2007, as wide as a digit) so menu bar text keeps its width.
pub fn pad(s: &str, width: usize) -> String {
    format!("{}{s}", "\u{2007}".repeat(width.saturating_sub(s.chars().count())))
}

/// Percentage without decimals: `12%`.
pub fn pct(v: f32) -> String {
    format!("{:.0}%", if v.is_finite() { v.clamp(0.0, 999.0) } else { 0.0 })
}

/// Latency in milliseconds: `4.2ms`, `14ms`, `230ms`.
pub fn ms(v: f32) -> String {
    if v < 10.0 {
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
    }

    #[test]
    fn units() {
        assert_eq!(gb(8_589_934_592), "8.0 GB");
        assert_eq!(pct(12.4), "12%");
        assert_eq!(pct(f32::NAN), "0%");
        assert_eq!(ms(4.24), "4.2ms");
        assert_eq!(ms(230.4), "230ms");
        assert_eq!(pad("5%", 3), "\u{2007}5%");
        assert_eq!(pad("100%", 3), "100%");
    }
}
