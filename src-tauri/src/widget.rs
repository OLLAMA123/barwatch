//! Tiny template-image renderer for the menu bar widgets. Pixels are black with an alpha
//! channel, so macOS tints them for light and dark menu bars. No fonts, no dependencies:
//! the text next to the picture is the status item's native title.

/// 18 pt at 2x: the height macOS draws status item images at.
pub const H: u32 = 36;
const COL_W: u32 = 2;
const GAP: u32 = 1;
const GRAPH_MAX: u32 = 26;
const BASE_Y: u32 = 31;

pub struct Img {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Img {
    fn new(w: u32) -> Self {
        Self { w, h: H, rgba: vec![0; (w * H * 4) as usize] }
    }

    fn px(&mut self, x: u32, y: u32, alpha: u8) {
        if x < self.w && y < self.h {
            self.rgba[((y * self.w + x) * 4 + 3) as usize] = alpha;
        }
    }

    fn pen(&mut self, x: i32, y: i32, alpha: u8) {
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            if x + dx >= 0 && y + dy >= 0 {
                self.px((x + dx) as u32, (y + dy) as u32, alpha);
            }
        }
    }

    /// Bresenham line with a 2 px pen.
    fn segment(&mut self, (mut x0, mut y0): (i32, i32), (x1, y1): (i32, i32), alpha: u8) {
        let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
        let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
        let mut err = dx + dy;
        loop {
            self.pen(x0, y0, alpha);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    fn disc(&mut self, cx: i32, cy: i32, r: f32, alpha: u8) {
        for y in 0..self.h as i32 {
            for x in 0..self.w as i32 {
                let (dx, dy) = (x as f32 + 0.5 - cx as f32, y as f32 + 0.5 - cy as f32);
                let cover = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
                if cover > 0.0 {
                    self.px(x as u32, y as u32, (cover * alpha as f32) as u8);
                }
            }
        }
    }

    fn rect(&mut self, x0: u32, y0: u32, x1: u32, y1: u32, alpha: u8) {
        for y in y0..y1 {
            for x in x0..x1 {
                self.px(x, y, alpha);
            }
        }
    }
}

/// Histogram of the newest `cols` samples, newest on the right. `0..=max` maps to the full
/// graph height; every column is at least 2 px so an idle graph still reads as a line.
pub fn bars(samples: &[f32], max: f32, cols: u32) -> Img {
    let mut img = Img::new(cols * (COL_W + GAP) - GAP);
    let max = if max.is_finite() && max > 0.0 { max } else { 1.0 };
    let shown = &samples[samples.len().saturating_sub(cols as usize)..];
    let first = cols as usize - shown.len();
    for (i, v) in shown.iter().enumerate() {
        let v = if v.is_finite() { *v } else { 0.0 };
        let h = (((v / max).clamp(0.0, 1.0) * GRAPH_MAX as f32).round() as u32).max(2);
        let x = (first + i) as u32 * (COL_W + GAP);
        // Older samples fade a little so the newest column stands out.
        let alpha = 150 + (105 * (first + i) as u32 / cols.max(1)) as u8;
        img.rect(x, BASE_Y - h, x + COL_W, BASE_Y, alpha);
    }
    img
}

/// Horizontal fill gauge (memory, disk, battery). `nub` adds the battery terminal.
pub fn gauge(frac: f32, nub: bool) -> Img {
    let mut img = Img::new(if nub { 42 } else { 38 });
    let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    let (top, bottom, right) = (9, 27, 38);
    img.rect(0, top, right, top + 2, 255);
    img.rect(0, bottom - 2, right, bottom, 255);
    img.rect(0, top, 2, bottom, 255);
    img.rect(right - 2, top, right, bottom, 255);
    if nub {
        img.rect(right, 14, right + 4, 22, 255);
    }
    let inner = right - 8;
    img.rect(4, top + 4, 4 + (inner as f32 * frac).round() as u32, bottom - 4, 255);
    img
}

/// Sparkline through the newest `cols` samples (2 px pen), same scale as `bars`.
pub fn line(samples: &[f32], max: f32, cols: u32) -> Img {
    let mut img = Img::new(cols * (COL_W + GAP) - GAP);
    let max = if max.is_finite() && max > 0.0 { max } else { 1.0 };
    let shown = &samples[samples.len().saturating_sub(cols as usize)..];
    let first = cols as usize - shown.len();
    let mut prev: Option<(i32, i32)> = None;
    for (i, v) in shown.iter().enumerate() {
        let v = if v.is_finite() { *v } else { 0.0 };
        let h = ((v / max).clamp(0.0, 1.0) * GRAPH_MAX as f32).round() as i32;
        let p = (((first + i) as u32 * (COL_W + GAP) + 1) as i32, BASE_Y as i32 - 1 - h);
        img.segment(prev.unwrap_or(p), p, 255);
        prev = Some(p);
    }
    img
}

/// Circular gauge, filled clockwise from 12 o'clock; the unfilled part stays faintly visible.
pub fn ring(frac: f32) -> Img {
    let mut img = Img::new(H);
    let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    let (c, r_out, r_in) = (H as f32 / 2.0, 16.0f32, 11.0f32);
    for y in 0..H {
        for x in 0..H {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let r = (dx * dx + dy * dy).sqrt();
            let cover = (r_out - r + 0.5).clamp(0.0, 1.0) * (r - r_in + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let mut theta = dx.atan2(-dy);
            if theta < 0.0 {
                theta += std::f32::consts::TAU;
            }
            let strength = if theta <= frac * std::f32::consts::TAU { 255.0 } else { 70.0 };
            img.px(x, y, (cover * strength) as u8);
        }
    }
    img
}

/// Four ascending signal bars, `bars` of them filled (Wi-Fi).
pub fn signal(bars: u8) -> Img {
    let mut img = Img::new(33);
    for i in 0..4u32 {
        let h = 8 + 6 * i;
        img.rect(i * 9, BASE_Y - h, i * 9 + 6, BASE_Y, if (i as u8) < bars { 255 } else { 70 });
    }
    img
}

/// Icon for the hide/reveal status item. `open` = icons are currently revealed.
pub fn glyph(style: &str, open: bool) -> Img {
    let mut img = Img::new(H);
    let flip = |x: i32| if open { H as i32 - 1 - x } else { x };
    match style {
        "arrow" => {
            img.segment((flip(6), 18), (flip(30), 18), 255);
            img.segment((flip(6), 18), (flip(15), 9), 255);
            img.segment((flip(6), 18), (flip(15), 27), 255);
        }
        "dots" => {
            for cx in [8, 18, 28] {
                img.disc(cx, 18, if open { 3.0 } else { 4.0 }, if open { 130 } else { 255 });
            }
        }
        "eye" => {
            for y in 0..H {
                for x in 0..H {
                    let (dx, dy) = ((x as f32 + 0.5 - 18.0) / 15.0, (y as f32 + 0.5 - 18.0) / 8.0);
                    let e = (dx * dx + dy * dy).sqrt();
                    if (0.78..=1.0).contains(&e) {
                        img.px(x, y, 255);
                    }
                }
            }
            img.disc(18, 18, 4.0, 255);
            if !open {
                img.segment((7, 29), (29, 7), 255);
            }
        }
        _ => {
            // two chevrons: « when hidden, » when revealed
            for off in [0, 10] {
                img.segment((flip(14 + off), 8), (flip(5 + off), 18), 255);
                img.segment((flip(5 + off), 18), (flip(14 + off), 28), 255);
            }
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_at(i: &Img, x: u32, y: u32) -> u8 {
        i.rgba[((y * i.w + x) * 4 + 3) as usize]
    }

    #[test]
    fn bars_scale_and_clamp() {
        let img = bars(&[0.0, 50.0, 100.0, 500.0], 100.0, 4);
        assert_eq!((img.w, img.h), (11, H));
        assert_eq!(img.rgba.len(), (img.w * img.h * 4) as usize);
        let height = |x| (0..H).filter(|y| alpha_at(&img, x, *y) > 0).count() as u32;
        assert_eq!(height(0), 2); // idle minimum
        assert_eq!(height(3), 13); // half scale
        assert_eq!(height(6), GRAPH_MAX); // full
        assert_eq!(height(9), GRAPH_MAX); // clamped
    }

    #[test]
    fn bars_pad_short_history_and_survive_garbage() {
        let img = bars(&[f32::NAN, 10.0], 0.0, 12);
        assert_eq!(img.w, 12 * 3 - 1);
        assert_eq!(alpha_at(&img, 0, BASE_Y - 1), 0); // padded columns stay empty
        assert!(alpha_at(&img, 10 * 3, BASE_Y - 1) > 0);
    }

    #[test]
    fn gauge_fill_tracks_fraction() {
        let filled = |f| {
            let g = gauge(f, true);
            (0..g.w).filter(|x| alpha_at(&g, *x, 18) > 0 && *x >= 4 && *x < 34).count()
        };
        assert_eq!(filled(0.0), 0);
        assert_eq!(filled(1.0), 30);
        assert_eq!(filled(0.5), 15);
        assert_eq!(gauge(f32::NAN, false).w, 38);
    }

    #[test]
    fn line_ring_signal_and_glyphs() {
        let l = line(&[0.0, 50.0, 100.0], 100.0, 6);
        assert_eq!((l.w, l.h), (17, H));
        assert!(l.rgba.chunks(4).any(|p| p[3] > 0));
        let r = ring(0.5);
        assert_eq!((r.w, r.h), (H, H));
        assert!(alpha_at(&r, 33, 18) > 200, "right side is the filled half");
        assert!(alpha_at(&r, 2, 18) < 100 && alpha_at(&r, 2, 18) > 0, "left side is the faint track");
        assert_eq!(alpha_at(&r, 18, 18), 0, "hole in the middle");
        let s = signal(2);
        assert!(alpha_at(&s, 3, BASE_Y - 2) == 255 && alpha_at(&s, 3 * 9 + 3, BASE_Y - 2) == 70);
        for style in ["chevron", "arrow", "dots", "eye"] {
            let (a, b) = (glyph(style, false), glyph(style, true));
            assert!(a.rgba.chunks(4).any(|p| p[3] > 0), "{style} draws something");
            assert_ne!(a.rgba, b.rgba, "{style} differs when open");
        }
    }
}
