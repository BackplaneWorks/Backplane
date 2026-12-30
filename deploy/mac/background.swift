// Draw at both Finder scales. Keep the icon labels clear in light and dark mode.
import AppKit

for scale in [1, 2] {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 640 * scale,
        pixelsHigh: 360 * scale, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
        isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    let context = NSGraphicsContext(bitmapImageRep: bitmap)!
    NSGraphicsContext.current = context
    let cg = context.cgContext
    cg.scaleBy(x: CGFloat(scale), y: CGFloat(scale))
    let bounds = NSRect(x: 0, y: 0, width: 640, height: 360)
    let top = NSColor(srgbRed: 0.105, green: 0.13, blue: 0.16, alpha: 1)
    NSGradient(starting: top, ending: NSColor(white: 0.058, alpha: 1))!.draw(in: bounds, angle: -90)
    let accent = NSColor(srgbRed: 0.56, green: 0.84, blue: 0.82, alpha: 1)
    for y in stride(from: 12, to: 360, by: 24) {
        accent.withAlphaComponent(0.24 * pow(abs(CGFloat(y) - 180) / 180, 2)).setFill()
        for x in stride(from: 8, to: 640, by: 24) {
            cg.fillEllipse(in: CGRect(x: x, y: y, width: 2, height: 2))
        }
    }
    cg.setStrokeColor(accent.cgColor)
    cg.setLineWidth(3)
    cg.setLineCap(.round)
    cg.setLineJoin(.round)
    cg.addLines(between: [CGPoint(x: 276, y: 196), CGPoint(x: 364, y: 196)])
    cg.addLines(between: [CGPoint(x: 347, y: 213), CGPoint(x: 364, y: 196), CGPoint(x: 347, y: 179)])
    cg.strokePath()
    let label = "Backplane" as NSString
    let style: [NSAttributedString.Key: Any] = [
        .font: NSFont.monospacedSystemFont(ofSize: 14, weight: .semibold),
        .foregroundColor: NSColor(white: 0.78, alpha: 1), .kern: 1.2]
    label.draw(at: CGPoint(x: (640 - label.size(withAttributes: style).width) / 2, y: 35), withAttributes: style)
    context.flushGraphics()
    let suffix = scale == 1 ? ".png" : "@2x.png"
    try bitmap.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: CommandLine.arguments[1] + suffix))
}
