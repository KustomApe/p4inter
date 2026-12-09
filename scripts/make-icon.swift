// アプリアイコン(1024px PNG)を生成する: swift scripts/make-icon.swift out.png
import AppKit
let out = CommandLine.arguments[1]
let size: CGFloat = 1024
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size), pixelsHigh: Int(size), bitsPerSample: 8,
                           samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
let rect = NSRect(x: 100, y: 100, width: 824, height: 824)
let bg = NSBezierPath(roundedRect: rect, xRadius: 185, yRadius: 185)
NSGradient(colors: [NSColor(srgbRed: 0.13, green: 0.16, blue: 0.24, alpha: 1), NSColor(srgbRed: 0.05, green: 0.06, blue: 0.10, alpha: 1)])!.draw(in: bg, angle: -90)
// 赤い丸囲み
let ring = NSBezierPath(ovalIn: NSRect(x: 230, y: 300, width: 470, height: 360))
ring.lineWidth = 46
NSColor(srgbRed: 1, green: 0.25, blue: 0.2, alpha: 1).setStroke()
ring.stroke()
// 黄色の矢印
let arrow = NSBezierPath()
arrow.move(to: NSPoint(x: 780, y: 230)); arrow.line(to: NSPoint(x: 640, y: 370))
arrow.lineWidth = 44; arrow.lineCapStyle = .round
NSColor(srgbRed: 1, green: 0.84, blue: 0.1, alpha: 1).setStroke(); arrow.stroke()
let head = NSBezierPath()
head.move(to: NSPoint(x: 590, y: 420)); head.line(to: NSPoint(x: 600, y: 300)); head.line(to: NSPoint(x: 710, y: 410)); head.close()
NSColor(srgbRed: 1, green: 0.84, blue: 0.1, alpha: 1).setFill(); head.fill()
NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: out))
