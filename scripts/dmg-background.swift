// Draws the disk image background (660 x 400 pt) as dmg-bg.png and dmg-bg@2x.png.
// Usage: swift scripts/dmg-background.swift <output dir>
// Icon centres are set in dmg-settings.py: the app at (180, 200), Applications at (480, 200).
import AppKit

let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "."
let W: CGFloat = 660, H: CGFloat = 400

func color(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, _ a: CGFloat = 1) -> NSColor {
    NSColor(srgbRed: r, green: g, blue: b, alpha: a)
}

func draw(_ text: String, size: CGFloat, weight: NSFont.Weight, color: NSColor, centerX: CGFloat, y: CGFloat) {
    let para = NSMutableParagraphStyle()
    para.alignment = .center
    let attrs: [NSAttributedString.Key: Any] = [
        .font: NSFont.systemFont(ofSize: size, weight: weight),
        .foregroundColor: color,
        .paragraphStyle: para,
    ]
    NSAttributedString(string: text, attributes: attrs).draw(in: NSRect(x: centerX - W / 2, y: y, width: W, height: size * 1.6))
}

func render(scale: CGFloat, name: String) {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: Int(W * scale), pixelsHigh: Int(H * scale), bitsPerSample: 8,
        samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = NSSize(width: W, height: H)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)

    // Soft light background: Finder draws icon labels in black, so it has to stay light.
    NSGradient(colors: [color(0.985, 0.985, 1.0), color(0.90, 0.92, 0.99)])!.draw(in: NSRect(x: 0, y: 0, width: W, height: H), angle: -90)
    // A faint glow behind each icon.
    for cx in [CGFloat(180), CGFloat(480)] {
        NSGradient(colors: [color(1, 1, 1, 0.95), color(1, 1, 1, 0)])!
            .draw(fromCenter: NSPoint(x: cx, y: 200), radius: 0, toCenter: NSPoint(x: cx, y: 200), radius: 110, options: [])
    }

    draw("Install Top Frame", size: 24, weight: .semibold, color: color(0.12, 0.12, 0.16), centerX: W / 2, y: 336)
    draw("Drag it onto Applications", size: 13, weight: .regular, color: color(0.38, 0.38, 0.46), centerX: W / 2, y: 308)

    // Arrow between the two icons.
    let arrow = NSBezierPath()
    arrow.lineWidth = 5
    arrow.lineCapStyle = .round
    arrow.lineJoinStyle = .round
    arrow.move(to: NSPoint(x: 268, y: 204))
    arrow.line(to: NSPoint(x: 392, y: 204))
    arrow.move(to: NSPoint(x: 372, y: 224))
    arrow.line(to: NSPoint(x: 394, y: 204))
    arrow.line(to: NSPoint(x: 372, y: 184))
    color(0.40, 0.42, 0.80, 0.70).setStroke()
    arrow.stroke()

    draw(
        "First launch: macOS asks you to confirm. Open System Settings > Privacy & Security and click Open Anyway.",
        size: 11, weight: .regular, color: color(0.45, 0.45, 0.54), centerX: W / 2, y: 22)

    NSGraphicsContext.restoreGraphicsState()
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "\(out)/\(name)"))
}

render(scale: 1, name: "dmg-bg.png")
render(scale: 2, name: "dmg-bg@2x.png")
