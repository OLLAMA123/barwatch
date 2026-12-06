//! Menu bar widgets. Each status item is ONE template image (black + alpha, so macOS tints it
//! for light and dark menu bars) drawn with AppKit: the text is the system font, the shapes are
//! anti-aliased, and every widget has a fixed width so the bar never jitters.
//!
//! A widget is a row of `Part`s: a two-line label/value block, a mini chart, a ring, a battery...
//! Everything is laid out in points and drawn at 2x into an 18 pt high bitmap.

use objc2::{rc::Retained, runtime::AnyObject, AnyThread};
use objc2_app_kit::{
    NSBezierPath, NSBitmapImageRep, NSColor, NSCompositingOperation, NSDeviceRGBColorSpace, NSFont, NSFontAttributeName,
    NSFontWeightMedium, NSFontWeightSemibold, NSForegroundColorAttributeName, NSGraphicsContext, NSImage, NSKernAttributeName,
    NSLineCapStyle, NSLineJoinStyle, NSStringDrawing,
};
use objc2_foundation::{NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString};

/// Pixels per point.
const S: f64 = 2.0;
/// 18 pt at 2x: the height macOS draws status item images at.
pub const H: u32 = 36;
const GAP: f64 = 5.0 * S;
const CHART_W: f64 = 18.0 * S;
const COLS: usize = 12;

pub struct Img {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// Small caps label above a value. `reserve` is the widest value expected: the widget
    /// never gets narrower than it, so the menu bar does not jump around.
    Mini {
        label: String,
        value: String,
        reserve: &'static str,
    },
    /// One line value, vertically centred.
    Value {
        text: String,
        reserve: &'static str,
    },
    /// Two rows with an arrow and a rate each (network).
    Rows {
        up: String,
        down: String,
    },
    Bars {
        vals: Vec<f32>,
        max: f32,
    },
    Line {
        vals: Vec<f32>,
        max: f32,
    },
    /// Filled clockwise from 12 o'clock.
    Ring(f32),
    /// Slim progress capsule.
    Capsule(f32),
    Battery {
        frac: f32,
        charging: bool,
    },
    /// 0..=4 bars.
    Signal(u8),
    /// Icon of the hide chevron: `chevron`, `arrow`, `dots` or `eye`.
    Glyph {
        style: String,
        open: bool,
    },
    Separator,
}

// ------------------------------------------------------------------ fonts and text

/// A font with its text attributes, built once: AppKit attribute dictionaries are costly to make
/// and every measured or drawn string used to build its own.
struct Style {
    font: Retained<NSFont>,
    attrs: Retained<NSDictionary<NSString, AnyObject>>,
    kern: f64,
}

impl Style {
    fn new(font: Retained<NSFont>, kern: f64) -> Self {
        let black = NSColor::blackColor();
        let num = NSNumber::new_f64(kern);
        // SAFETY: the keys are AppKit's attribute-name constants and the values are the matching types.
        let attrs = unsafe {
            NSDictionary::from_slices(
                &[NSFontAttributeName, NSForegroundColorAttributeName, NSKernAttributeName],
                &[font.as_ref(), (*black).as_ref(), (*num).as_ref()],
            )
        };
        Self { font, attrs, kern }
    }

    fn cap(&self) -> f64 {
        self.font.capHeight()
    }

    fn width(&self, s: &str) -> f64 {
        // SAFETY: plain measurement call.
        unsafe { NSString::from_str(s).sizeWithAttributes(Some(&self.attrs)).width + self.kern }
    }

    /// Draws `s` with its baseline at `baseline` (pixels from the bottom) and left edge at `x`.
    fn draw(&self, s: &str, x: f64, baseline: f64) {
        // `drawAtPoint` puts the bottom of the line box (descender included) at the point.
        let origin = NSPoint::new(x, baseline + self.font.descender());
        // SAFETY: drawing into the current bitmap context set up by `render`.
        unsafe { NSString::from_str(s).drawAtPoint_withAttributes(origin, Some(&self.attrs)) };
    }
}

struct Fonts {
    label: Style,
    value: Style,
    single: Style,
    row: Style,
}

const LABEL_KERN: f64 = 0.55 * S;

fn fonts() -> Fonts {
    // SAFETY: reading AppKit's global weight constants.
    let (semibold, medium) = unsafe { (NSFontWeightSemibold, NSFontWeightMedium) };
    Fonts {
        label: Style::new(NSFont::systemFontOfSize_weight(6.6 * S, semibold), LABEL_KERN),
        value: Style::new(NSFont::monospacedDigitSystemFontOfSize_weight(10.6 * S, semibold), 0.0),
        single: Style::new(NSFont::monospacedDigitSystemFontOfSize_weight(11.2 * S, semibold), 0.0),
        row: Style::new(NSFont::monospacedDigitSystemFontOfSize_weight(8.7 * S, medium), 0.0),
    }
}

thread_local! {
    // Widgets are drawn on the main thread only (AppKit); tests draw on their own threads.
    static FONTS: Fonts = fonts();
}

// ------------------------------------------------------------------ shapes

fn ink(alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithWhite_alpha(0.0, alpha)
}

fn rrect(x: f64, y: f64, w: f64, h: f64, r: f64) -> Retained<NSBezierPath> {
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)), r, r)
}

fn fill_rrect(x: f64, y: f64, w: f64, h: f64, r: f64, alpha: f64) {
    ink(alpha).setFill();
    rrect(x, y, w, h, r.min(w / 2.0).min(h / 2.0)).fill();
}

fn disc(cx: f64, cy: f64, r: f64, alpha: f64) {
    ink(alpha).setFill();
    NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new(cx - r, cy - r), NSSize::new(2.0 * r, 2.0 * r))).fill();
}

fn stroke(path: &NSBezierPath, width: f64, alpha: f64) {
    ink(alpha).setStroke();
    path.setLineWidth(width);
    path.setLineCapStyle(NSLineCapStyle::Round);
    path.setLineJoinStyle(NSLineJoinStyle::Round);
    path.stroke();
}

fn polyline(points: &[(f64, f64)]) -> Retained<NSBezierPath> {
    let p = NSBezierPath::bezierPath();
    for (i, (x, y)) in points.iter().enumerate() {
        let pt = NSPoint::new(*x, *y);
        if i == 0 {
            p.moveToPoint(pt);
        } else {
            p.lineToPoint(pt);
        }
    }
    p
}

/// Scale a 0..=1 value into the chart's height; empty history draws a flat line.
fn level(v: f32, max: f32) -> f64 {
    let max = if max.is_finite() && max > 0.0 { max } else { 1.0 };
    let v = if v.is_finite() { v } else { 0.0 };
    (v / max).clamp(0.0, 1.0) as f64
}

fn newest(vals: &[f32], n: usize) -> &[f32] {
    &vals[vals.len().saturating_sub(n)..]
}

// ------------------------------------------------------------------ parts

fn part_width(p: &Part, f: &Fonts) -> f64 {
    match p {
        Part::Mini { label, value, reserve } => f.label.width(label).max(f.value.width(value)).max(f.value.width(reserve)).ceil(),
        Part::Value { text, reserve } => f.single.width(text).max(f.single.width(reserve)).ceil(),
        Part::Rows { up, down } => {
            let arrow = f.row.width("↓");
            (arrow + 2.0 * S + f.row.width(up).max(f.row.width(down)).max(f.row.width("999M"))).ceil()
        }
        Part::Bars { .. } | Part::Line { .. } | Part::Capsule(_) => CHART_W,
        Part::Ring(_) => 15.0 * S,
        Part::Battery { .. } => 21.0 * S,
        Part::Signal(_) => 15.0 * S,
        Part::Glyph { .. } => 18.0 * S,
        Part::Separator => 1.0 * S,
    }
}

fn draw_part(p: &Part, x: f64, f: &Fonts) {
    let mid = H as f64 / 2.0;
    match p {
        Part::Mini { label, value, .. } => {
            let (cap_l, cap_v) = (f.label.cap(), f.value.cap());
            f.label.draw(label, x, H as f64 - 3.0 * S / 2.0 - cap_l);
            f.value.draw(value, x, 4.0 + 0.0 * cap_v);
        }
        Part::Value { text: t, .. } => f.single.draw(t, x, (H as f64 - f.single.cap()) / 2.0),
        Part::Rows { up, down } => {
            let cap = f.row.cap();
            let arrow_w = f.row.width("↓");
            f.row.draw("↑", x, H as f64 - 3.0 - cap);
            f.row.draw(up, x + arrow_w + 2.0 * S, H as f64 - 3.0 - cap);
            f.row.draw("↓", x, 3.5);
            f.row.draw(down, x + arrow_w + 2.0 * S, 3.5);
        }
        Part::Bars { vals, max } => {
            let shown = newest(vals, COLS);
            let first = COLS - shown.len();
            let (base, tall) = (5.0, 26.0);
            for i in 0..COLS {
                let (bx, v) = (x + i as f64 * 3.0, if i < first { 0.0 } else { level(shown[i - first], *max) });
                let alpha = 0.40 + 0.60 * i as f64 / (COLS - 1) as f64;
                fill_rrect(bx, base, 2.0, (tall * v).max(3.0), 1.0, alpha);
            }
        }
        Part::Line { vals, max } => {
            let shown = newest(vals, COLS * 2);
            let n = shown.len().max(2);
            let (base, tall, w) = (6.0, 22.0, CHART_W - 4.0);
            let pts: Vec<(f64, f64)> = if shown.len() < 2 {
                vec![(x + 2.0, base), (x + 2.0 + w, base)]
            } else {
                shown.iter().enumerate().map(|(i, v)| (x + 2.0 + w * i as f64 / (n - 1) as f64, base + tall * level(*v, *max))).collect()
            };
            // area under the line, then the line, then a dot on the newest sample
            let area = polyline(&pts);
            let (last, first_pt) = (pts[pts.len() - 1], pts[0]);
            area.lineToPoint(NSPoint::new(last.0, base - 1.0));
            area.lineToPoint(NSPoint::new(first_pt.0, base - 1.0));
            area.closePath();
            ink(0.22).setFill();
            area.fill();
            stroke(&polyline(&pts), 2.2, 1.0);
            disc(last.0, last.1, 2.2, 1.0);
        }
        Part::Ring(frac) => {
            let (cx, r, lw) = (x + 7.5 * S, 6.2 * S, 3.0);
            let frac = level(*frac, 1.0);
            let track = NSBezierPath::bezierPathWithOvalInRect(NSRect::new(NSPoint::new(cx - r, mid - r), NSSize::new(2.0 * r, 2.0 * r)));
            stroke(&track, lw, 0.26);
            if frac >= 0.995 {
                stroke(&track, lw, 1.0);
            } else if frac > 0.0 {
                let arc = NSBezierPath::bezierPath();
                arc.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle_clockwise(
                    NSPoint::new(cx, mid),
                    r,
                    90.0,
                    90.0 - 360.0 * frac,
                    true,
                );
                stroke(&arc, lw, 1.0);
            }
        }
        Part::Capsule(frac) => {
            let (h, y) = (4.6 * S, mid - 2.3 * S);
            let frac = level(*frac, 1.0);
            fill_rrect(x, y, CHART_W, h, h / 2.0, 0.26);
            if frac > 0.0 {
                fill_rrect(x, y, (CHART_W * frac).max(h), h, h / 2.0, 1.0);
            }
        }
        Part::Battery { frac, charging } => {
            let frac = level(*frac, 1.0);
            let (bw, bh) = (18.0 * S, 9.0 * S);
            let (bx, by) = (x + 0.6, mid - bh / 2.0);
            stroke(&rrect(bx + 0.6, by + 0.6, bw - 1.2, bh - 1.2, 2.6 * S / 2.0 + 1.0), 1.5, 0.9);
            fill_rrect(bx + bw + 0.4, mid - 1.8 * S, 1.5 * S, 3.6 * S, 1.0, 0.9);
            let inner = bw - 2.0 * 2.6;
            if frac > 0.0 {
                fill_rrect(bx + 2.6, by + 2.6, (inner * frac).max(3.0), bh - 5.2, 1.6, 1.0);
            }
            if *charging {
                let bolt = polyline(&[
                    (bx + 11.4, by + bh - 1.6),
                    (bx + 6.2, by + 4.9),
                    (bx + 9.6, by + 4.9),
                    (bx + 8.2, by + 1.6),
                    (bx + 13.6, by + 7.6),
                    (bx + 10.0, by + 7.6),
                ]);
                bolt.closePath();
                if let Some(ctx) = NSGraphicsContext::currentContext() {
                    ctx.setCompositingOperation(NSCompositingOperation::DestinationOut);
                    bolt.setLineWidth(3.0);
                    bolt.setLineJoinStyle(NSLineJoinStyle::Round);
                    ink(1.0).setStroke();
                    bolt.stroke();
                    bolt.fill();
                    ctx.setCompositingOperation(NSCompositingOperation::SourceOver);
                }
                ink(1.0).setFill();
                bolt.fill();
            }
        }
        Part::Signal(bars) => {
            for i in 0..4usize {
                let h = (4.5 + 3.0 * i as f64) * S;
                fill_rrect(x + i as f64 * 4.0 * S, mid - 7.5 * S, 3.0 * S, h, 1.2, if (i as u8) < *bars { 1.0 } else { 0.26 });
            }
        }
        Part::Glyph { style, open } => {
            let flip = |px: f64| if *open { 18.0 * S - px } else { px };
            let pt = |px: f64, py: f64| NSPoint::new(x + flip(px * S), py * S);
            match style.as_str() {
                "arrow" => {
                    let line = polyline(&[(x + flip(3.0 * S), mid), (x + flip(15.0 * S), mid)]);
                    stroke(&line, 2.6, 1.0);
                    let head = NSBezierPath::bezierPath();
                    head.moveToPoint(pt(7.0, 13.5));
                    head.lineToPoint(pt(3.0, 9.0));
                    head.lineToPoint(pt(7.0, 4.5));
                    stroke(&head, 2.6, 1.0);
                }
                "dots" => {
                    for (i, cx) in [4.5, 9.0, 13.5].into_iter().enumerate() {
                        let big = if *open { i == 2 } else { i == 0 };
                        disc(x + cx * S, mid, if big { 2.1 * S } else { 1.5 * S }, if big { 1.0 } else { 0.55 });
                    }
                }
                "cup" => {
                    // Keep-awake mug: outlined when off, filled with steam when on.
                    let body = rrect(x + 2.5 * S, mid - 6.0 * S, 10.0 * S, 10.5 * S, 2.2 * S);
                    if *open {
                        ink(1.0).setFill();
                        body.fill();
                        for sx in [5.0, 9.0] {
                            stroke(&polyline(&[(x + sx * S, mid + 6.0 * S), (x + (sx + 1.0) * S, mid + 8.5 * S)]), 1.6, 0.8);
                        }
                    } else {
                        stroke(&body, 2.0, 1.0);
                    }
                    let handle = NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                        NSPoint::new(x + 10.5 * S, mid - 3.5 * S),
                        NSSize::new(5.5 * S, 6.0 * S),
                    ));
                    stroke(&handle, 1.9, 1.0);
                }
                "line" => {
                    // A slim bar that leans when revealed.
                    let (top, bottom) = if *open { (12.5, 5.5) } else { (9.0, 9.0) };
                    stroke(&polyline(&[(x + 9.0 * S - (top - 9.0) * S, 15.0 * S), (x + 9.0 * S + (bottom - 9.0) * S, 3.0 * S)]), 2.6, 1.0);
                }
                "circle" => {
                    let ring = NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                        NSPoint::new(x + 3.0 * S, mid - 6.0 * S),
                        NSSize::new(12.0 * S, 12.0 * S),
                    ));
                    if *open {
                        stroke(&ring, 2.2, 1.0);
                    } else {
                        disc(x + 9.0 * S, mid, 6.0 * S, 1.0);
                    }
                }
                "eye" => {
                    let eye = NSBezierPath::bezierPathWithOvalInRect(NSRect::new(
                        NSPoint::new(x + 2.0 * S, mid - 4.4 * S),
                        NSSize::new(14.0 * S, 8.8 * S),
                    ));
                    stroke(&eye, 2.4, 1.0);
                    disc(x + 9.0 * S, mid, 2.3 * S, 1.0);
                    if !*open {
                        stroke(&polyline(&[(x + 3.0 * S, mid - 7.0 * S), (x + 15.0 * S, mid + 7.0 * S)]), 2.6, 1.0);
                    }
                }
                _ => {
                    for off in [0.0, 5.0] {
                        let c = NSBezierPath::bezierPath();
                        c.moveToPoint(pt(8.0 + off - 1.5, 13.5));
                        c.lineToPoint(pt(3.5 + off - 1.5, 9.0));
                        c.lineToPoint(pt(8.0 + off - 1.5, 4.5));
                        stroke(&c, 3.0, if off == 0.0 { 1.0 } else { 0.55 });
                    }
                }
            }
        }
        Part::Separator => fill_rrect(x, mid - 5.0 * S, 1.0, 10.0 * S, 0.5, 0.28),
    }
}

/// An empty 8-bit RGBA bitmap that owns its buffer.
fn rgba_rep(w: usize, h: usize) -> Option<Retained<NSBitmapImageRep>> {
    // SAFETY: standard RGBA bitmap, the buffer is allocated by AppKit.
    unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w as isize,
            h as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            0,
            0,
        )
    }
}

/// An app's icon as a `px` × `px` PNG (for the layout editor). `icon` is an `NSImage`.
pub fn icon_png(icon: &AnyObject, px: usize) -> Option<Vec<u8>> {
    use objc2::msg_send;
    // SAFETY: standard RGBA bitmap rep; the NSImage draw call and the PNG export are documented
    // AppKit messages on live objects; the NSData bytes are copied before it is released.
    unsafe {
        let rep = rgba_rep(px, px)?;
        let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&ctx));
        let to = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(px as f64, px as f64));
        let all = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
        let _: () = msg_send![icon, drawInRect: to, fromRect: all, operation: NSCompositingOperation::SourceOver, fraction: 1.0f64];
        ctx.flushGraphics();
        NSGraphicsContext::restoreGraphicsState_class();
        let props = NSDictionary::<NSString, AnyObject>::new();
        let data: *mut AnyObject = msg_send![&*rep, representationUsingType: 4usize, properties: &*props]; // NSBitmapImageFileTypePNG
        if data.is_null() {
            return None;
        }
        let len: usize = msg_send![data, length];
        let bytes: *const u8 = msg_send![data, bytes];
        (!bytes.is_null() && len > 0).then(|| std::slice::from_raw_parts(bytes, len).to_vec())
    }
}

/// Lays the parts out left to right and draws them into one template image.
pub fn compose(parts: &[Part]) -> Img {
    FONTS.with(|f| compose_with(parts, f))
}

fn compose_with(parts: &[Part], f: &Fonts) -> Img {
    let widths: Vec<f64> = parts.iter().map(|p| part_width(p, f)).collect();
    let gaps = |i: usize| {
        if i == 0 {
            0.0
        } else if matches!(parts[i], Part::Separator) || matches!(parts[i - 1], Part::Separator) {
            GAP * 0.8
        } else {
            GAP
        }
    };
    let total: f64 = widths.iter().sum::<f64>() + (0..parts.len()).map(gaps).sum::<f64>();
    let w = total.ceil().max(2.0) as usize;
    render(w, |_| {
        let mut x = 0.0;
        for (i, p) in parts.iter().enumerate() {
            x += gaps(i);
            draw_part(p, x, f);
            x += widths[i];
        }
    })
}

/// The template image for `img`, built straight from its pixels.
/// Handing tray-icon an RGBA image PNG-encodes and decodes it on every update, about 1 ms each.
pub fn to_nsimage(img: &Img) -> Option<Retained<NSImage>> {
    let (w, h) = (img.w as usize, img.h as usize);
    if img.rgba.len() != w * h * 4 {
        return None;
    }
    let rep = rgba_rep(w, h)?;
    let stride = rep.bytesPerRow() as usize;
    // SAFETY: `bitmapData` points at `stride * h` writable bytes owned by `rep`; each row copy
    // stays inside its row (`w * 4 <= stride`). The ink is black, so straight and premultiplied
    // alpha are the same pixels.
    unsafe {
        let dst = std::slice::from_raw_parts_mut(rep.bitmapData(), stride * h);
        for (y, row) in img.rgba.chunks_exact(w * 4).enumerate() {
            dst[y * stride..y * stride + w * 4].copy_from_slice(row);
        }
    }
    // Same size as tray-icon's path gave it (pixels as points, capped at the 22 pt bar height),
    // so the menu bar looks exactly as before.
    let k = (22.0 / h as f64).min(1.0);
    let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(w as f64 * k, h as f64 * k));
    image.addRepresentation(&rep);
    image.setTemplate(true);
    Some(image)
}

fn render(w: usize, draw: impl FnOnce(&NSGraphicsContext)) -> Img {
    let h = H as usize;
    let rep = rgba_rep(w, h);
    let Some(rep) = rep else { return Img { w: w as u32, h: H, rgba: vec![0; w * h * 4] } };
    let stride = rep.bytesPerRow() as usize;
    // SAFETY: `bitmapData` points at `stride * h` bytes owned by `rep`.
    unsafe { std::ptr::write_bytes(rep.bitmapData(), 0, stride * h) };
    if let Some(ctx) = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep) {
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&ctx));
        draw(&ctx);
        ctx.flushGraphics();
        NSGraphicsContext::restoreGraphicsState_class();
    }
    // AppKit's rows are top-down; copy the alpha channel and keep the ink black.
    let mut rgba = vec![0u8; w * h * 4];
    // SAFETY: reading the bytes written above, row by row within `stride`.
    let src = unsafe { std::slice::from_raw_parts(rep.bitmapData(), stride * h) };
    for y in 0..h {
        for x in 0..w {
            rgba[(y * w + x) * 4 + 3] = src[y * stride + x * 4 + 3];
        }
    }
    Img { w: w as u32, h: H, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha_sum(i: &Img) -> u64 {
        i.rgba.chunks(4).map(|p| p[3] as u64).sum()
    }

    fn mini(value: &str) -> Part {
        Part::Mini { label: "CPU".into(), value: value.into(), reserve: "99%" }
    }

    #[test]
    fn native_image_keeps_size_and_is_a_template() {
        let img = compose(&[mini("42%")]);
        let ns = to_nsimage(&img).expect("image");
        assert!(ns.isTemplate());
        assert_eq!(ns.size().height, 22.0);
        assert!((ns.size().width - img.w as f64 * 22.0 / img.h as f64).abs() < 1e-9);
    }

    #[test]
    fn width_is_stable_across_values() {
        // The reserve string keeps the widget from changing width as the value changes.
        let widths: Vec<u32> = ["5%", "42%", "99%", "100"].iter().map(|v| compose(&[mini(v)]).w).collect();
        assert!(widths.windows(2).all(|w| w[0] == w[1]), "{widths:?}");
        assert_eq!(compose(&[mini("7%")]).h, H);
    }

    #[test]
    fn every_part_draws_something() {
        let parts = vec![
            mini("42%"),
            Part::Value { text: "14ms".into(), reserve: "99ms" },
            Part::Rows { up: "30K".into(), down: "1.2M".into() },
            Part::Bars { vals: vec![10.0, 50.0, 90.0], max: 100.0 },
            Part::Line { vals: vec![10.0, 50.0, 20.0, 90.0], max: 100.0 },
            Part::Ring(0.5),
            Part::Capsule(0.4),
            Part::Battery { frac: 0.7, charging: true },
            Part::Signal(3),
            Part::Glyph { style: "chevron".into(), open: false },
            Part::Glyph { style: "eye".into(), open: true },
            Part::Separator,
        ];
        for p in &parts {
            let img = compose(std::slice::from_ref(p));
            assert!(alpha_sum(&img) > 0, "{p:?} drew nothing");
            assert!(img.w >= 2 && img.rgba.len() == (img.w * img.h * 4) as usize);
        }
    }

    #[test]
    fn rings_and_capsules_track_their_value() {
        assert!(alpha_sum(&compose(&[Part::Ring(0.9)])) > alpha_sum(&compose(&[Part::Ring(0.1)])));
        assert!(alpha_sum(&compose(&[Part::Capsule(1.0)])) > alpha_sum(&compose(&[Part::Capsule(0.1)])));
        // garbage in, picture out
        assert!(alpha_sum(&compose(&[Part::Ring(f32::NAN), Part::Bars { vals: vec![f32::NAN], max: 0.0 }])) > 0);
    }

    #[test]
    fn glyph_changes_with_state() {
        for s in ["chevron", "arrow", "dots", "eye", "line", "circle", "cup"] {
            let (a, b) =
                (compose(&[Part::Glyph { style: s.into(), open: false }]), compose(&[Part::Glyph { style: s.into(), open: true }]));
            assert_ne!(a.rgba, b.rgba, "{s}");
        }
    }

    /// `cargo test -- --ignored --nocapture bench_compose`: per-call time of `compose`.
    #[test]
    #[ignore]
    fn bench_compose() {
        let hist: Vec<f32> = (0..20).map(|i| 30.0 + i as f32).collect();
        let cases: Vec<(&str, Vec<Part>)> = vec![
            ("cpu bars", vec![mini("42%"), Part::Bars { vals: hist.clone(), max: 100.0 }]),
            ("separator only", vec![Part::Separator]),
            ("value text", vec![Part::Value { text: "42%".into(), reserve: "99%" }]),
            ("bars only", vec![Part::Bars { vals: hist.clone(), max: 100.0 }]),
            ("net rows", vec![Part::Rows { up: "30K".into(), down: "1.2M".into() }]),
            (
                "combined 3",
                vec![
                    mini("42%"),
                    Part::Bars { vals: hist.clone(), max: 100.0 },
                    Part::Separator,
                    mini("63%"),
                    Part::Capsule(0.6),
                    Part::Separator,
                    Part::Rows { up: "30K".into(), down: "1.2M".into() },
                ],
            ),
        ];
        for (name, parts) in &cases {
            (0..50).for_each(|_| drop(compose(parts)));
            let mut t: Vec<f64> = (0..500)
                .map(|_| {
                    let t0 = std::time::Instant::now();
                    std::hint::black_box(compose(parts));
                    t0.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            t.sort_by(f64::total_cmp);
            println!("compose {name}: mean {:.3} ms, median {:.3} ms", t.iter().sum::<f64>() / t.len() as f64, t[t.len() / 2]);
        }
    }

    /// `cargo test -- --ignored --nocapture gallery` writes PNGs of every widget (black on light,
    /// white on dark) so the artwork can be looked at without a screen.
    #[test]
    #[ignore]
    fn gallery() {
        let hist: Vec<f32> = (0..20).map(|i| 30.0 + 25.0 * ((i as f32) * 0.7).sin() + i as f32).collect();
        let rows: Vec<(&str, Vec<Part>)> = vec![
            ("cpu bars", vec![mini("42%"), Part::Bars { vals: hist.clone(), max: 100.0 }]),
            ("cpu line", vec![mini("42%"), Part::Line { vals: hist.clone(), max: 100.0 }]),
            ("cpu text", vec![mini("42%")]),
            ("ram gauge", vec![Part::Mini { label: "RAM".into(), value: "63%".into(), reserve: "99%" }, Part::Capsule(0.63)]),
            ("cpu ring", vec![Part::Ring(0.42), mini("42%")]),
            ("no label", vec![Part::Value { text: "42%".into(), reserve: "99%" }, Part::Bars { vals: hist.clone(), max: 100.0 }]),
            ("net", vec![Part::Rows { up: "30K".into(), down: "1.2M".into() }]),
            ("net bars", vec![Part::Rows { up: "30K".into(), down: "1.2M".into() }, Part::Bars { vals: hist.clone(), max: 100.0 }]),
            (
                "ping",
                vec![
                    Part::Mini { label: "PING".into(), value: "14ms".into(), reserve: "99ms" },
                    Part::Bars { vals: hist.clone(), max: 100.0 },
                ],
            ),
            ("battery", vec![Part::Battery { frac: 0.72, charging: false }, Part::Value { text: "72%".into(), reserve: "99%" }]),
            ("charging", vec![Part::Battery { frac: 0.34, charging: true }, Part::Value { text: "34%".into(), reserve: "99%" }]),
            ("wifi", vec![Part::Signal(3), Part::Mini { label: "WI-FI".into(), value: "-63".into(), reserve: "-99" }]),
            ("temp", vec![Part::Mini { label: "TEMP".into(), value: "67°".into(), reserve: "99°" }, Part::Capsule(0.6)]),
            ("clock", vec![Part::Mini { label: "BERLIN".into(), value: "00:11".into(), reserve: "00:00" }]),
            ("timer", vec![Part::Ring(0.6), Part::Mini { label: "TIMER".into(), value: "14:59".into(), reserve: "00:00" }]),
            ("chevron", vec![Part::Glyph { style: "chevron".into(), open: false }, Part::Glyph { style: "chevron".into(), open: true }]),
            (
                "arrow/dots/eye",
                vec![
                    Part::Glyph { style: "arrow".into(), open: false },
                    Part::Glyph { style: "dots".into(), open: false },
                    Part::Glyph { style: "eye".into(), open: false },
                    Part::Glyph { style: "eye".into(), open: true },
                ],
            ),
            (
                "single item",
                vec![
                    mini("42%"),
                    Part::Separator,
                    Part::Mini { label: "RAM".into(), value: "63%".into(), reserve: "99%" },
                    Part::Separator,
                    Part::Mini { label: "PING".into(), value: "14ms".into(), reserve: "99ms" },
                ],
            ),
        ];
        let imgs: Vec<Img> = rows.iter().map(|(_, p)| compose(p)).collect();
        let (zoom, pad, row_h) = (3usize, 14usize, (H as usize) * 3 + 14);
        let width = imgs.iter().map(|i| i.w as usize * zoom).max().unwrap_or(0) + 2 * pad;
        for (name, bg, fg) in [("light", [236u8, 236, 240], 0u8), ("dark", [40, 40, 44], 255u8)] {
            let height = row_h * imgs.len() + pad;
            let mut px = vec![0u8; width * height * 3];
            for chunk in px.chunks_mut(3) {
                chunk.copy_from_slice(&bg);
            }
            for (r, img) in imgs.iter().enumerate() {
                for y in 0..img.h as usize * zoom {
                    for x in 0..img.w as usize * zoom {
                        let a = img.rgba[((y / zoom) * img.w as usize + x / zoom) * 4 + 3] as u32;
                        let o = ((pad + r * row_h + y) * width + pad + x) * 3;
                        for c in 0..3 {
                            px[o + c] = ((bg[c] as u32 * (255 - a) + fg as u32 * a) / 255) as u8;
                        }
                    }
                }
            }
            let path = std::env::temp_dir().join(format!("barwatch-widgets-{name}.png"));
            let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&path).unwrap()), width as u32, height as u32);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&px).unwrap();
            println!("wrote {}", path.display());
        }
    }
}
