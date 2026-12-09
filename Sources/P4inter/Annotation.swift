import AppKit

struct StrokePoint {
    var p: CGPoint
    var w: CGFloat
}

/// 画面上の1つの注釈（ストローク・図形・テキスト）
/// 座標は「コンテンツ座標」（ズームしていない状態の画面座標, 左下原点）で保持する
final class Annotation {
    let tool: Tool
    let color: NSColor
    let width: CGFloat
    let fades: Bool

    var points: [StrokePoint] = []
    var start: CGPoint = .zero
    var end: CGPoint = .zero

    var text = ""
    var fontSize: CGFloat = 24
    var textRect: CGRect = .zero

    var finishedAt: CFTimeInterval?

    static let fadeDuration: Double = 0.6

    init(tool: Tool, color: NSColor, width: CGFloat, fades: Bool) {
        self.tool = tool
        self.color = color
        self.width = width
        self.fades = fades
    }

    // MARK: - フェード

    func opacity(at now: CFTimeInterval, delay: Double) -> CGFloat {
        guard fades, let f = finishedAt else { return 1 }
        let t = now - f - delay
        if t <= 0 { return 1 }
        return max(0, 1 - CGFloat(t / Self.fadeDuration))
    }

    // MARK: - ジオメトリ

    private var maxWidth: CGFloat {
        if tool == .pen, let m = points.map(\.w).max() { return m }
        return width
    }

    private var arrowHeadLength: CGFloat { max(width * 4.5, 14) }

    private var shapeRect: CGRect {
        CGRect(x: min(start.x, end.x), y: min(start.y, end.y),
               width: abs(end.x - start.x), height: abs(end.y - start.y))
    }

    private static func mid(_ a: CGPoint, _ b: CGPoint) -> CGPoint {
        CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
    }

    /// 点列を中点＋二次ベジェで滑らかにしたパス
    private func smoothPath() -> CGPath {
        let path = CGMutablePath()
        guard let first = points.first else { return path }
        path.move(to: first.p)
        if points.count == 1 {
            path.addLine(to: first.p)
            return path
        }
        if points.count == 2 {
            path.addLine(to: points[1].p)
            return path
        }
        for i in 1..<points.count - 1 {
            path.addQuadCurve(to: Self.mid(points[i].p, points[i + 1].p), control: points[i].p)
        }
        path.addLine(to: points[points.count - 1].p)
        return path
    }

    private func arrowGeometry() -> (shaftEnd: CGPoint, head: CGPath) {
        let dx = end.x - start.x, dy = end.y - start.y
        let len = max(hypot(dx, dy), 0.001)
        let ux = dx / len, uy = dy / len
        let headLen = min(arrowHeadLength, len * 0.6)
        let headHalf = headLen * 0.55
        let base = CGPoint(x: end.x - ux * headLen, y: end.y - uy * headLen)
        let head = CGMutablePath()
        head.move(to: end)
        head.addLine(to: CGPoint(x: base.x - uy * headHalf, y: base.y + ux * headHalf))
        head.addLine(to: CGPoint(x: base.x + uy * headHalf, y: base.y - ux * headHalf))
        head.closeSubpath()
        // 線の端が三角形からはみ出さないよう、少し内側で止める
        let shaftEnd = CGPoint(x: end.x - ux * headLen * 0.6, y: end.y - uy * headLen * 0.6)
        return (shaftEnd, head)
    }

    func geometryPath() -> CGPath {
        switch tool {
        case .pen, .highlighter:
            return smoothPath()
        case .line, .arrow:
            let p = CGMutablePath()
            p.move(to: start)
            p.addLine(to: end)
            return p
        case .rectangle:
            return CGPath(rect: shapeRect, transform: nil)
        case .ellipse:
            return CGPath(ellipseIn: shapeRect, transform: nil)
        case .text:
            return CGPath(rect: textRect, transform: nil)
        default:
            return CGMutablePath()
        }
    }

    /// 再描画範囲（コンテンツ座標）
    var bounds: CGRect {
        if tool == .text { return textRect.insetBy(dx: -8, dy: -8) }
        var pad = maxWidth / 2 + 3
        if tool == .arrow { pad += arrowHeadLength }
        let box = geometryPath().boundingBoxOfPath
        return box.insetBy(dx: -pad, dy: -pad)
    }

    /// 消しゴムの当たり判定
    func hit(_ p: CGPoint, radius: CGFloat) -> Bool {
        if tool == .text { return textRect.insetBy(dx: -radius, dy: -radius).contains(p) }
        if (tool == .pen || tool == .highlighter), points.count == 1, let q = points.first {
            return hypot(q.p.x - p.x, q.p.y - p.y) <= radius + maxWidth / 2
        }
        var path = geometryPath()
        if tool == .arrow {
            let m = CGMutablePath()
            m.addPath(path)
            m.addPath(arrowGeometry().head)
            path = m
        }
        let hitArea = path.copy(strokingWithWidth: maxWidth + radius * 2,
                                lineCap: .round, lineJoin: .round, miterLimit: 10)
        return hitArea.contains(p)
    }

    // MARK: - 描画

    func draw(in ctx: CGContext, opacity: CGFloat) {
        let alpha = opacity * (tool == .highlighter ? 0.38 : 1)
        guard alpha > 0.001 else { return }
        ctx.saveGState()
        // 半透明時に線の重なりが濃くならないよう、透明レイヤーにまとめて合成する
        let layered = alpha < 0.999 && tool != .highlighter
        ctx.setAlpha(alpha)
        if layered { ctx.beginTransparencyLayer(auxiliaryInfo: nil) }
        drawOpaque(in: ctx)
        if layered { ctx.endTransparencyLayer() }
        ctx.restoreGState()
    }

    private func drawOpaque(in ctx: CGContext) {
        let cg = color.cgColor
        ctx.setStrokeColor(cg)
        ctx.setFillColor(cg)
        ctx.setLineCap(.round)
        ctx.setLineJoin(.round)

        switch tool {
        case .pen:
            drawPen(in: ctx)
        case .highlighter:
            ctx.setLineWidth(width)
            if points.count == 1, let p = points.first {
                ctx.fillEllipse(in: CGRect(x: p.p.x - width / 2, y: p.p.y - width / 2, width: width, height: width))
            } else {
                ctx.addPath(smoothPath())
                ctx.strokePath()
            }
        case .line:
            ctx.setLineWidth(width)
            ctx.move(to: start)
            ctx.addLine(to: end)
            ctx.strokePath()
        case .arrow:
            let g = arrowGeometry()
            ctx.setLineWidth(width)
            ctx.move(to: start)
            ctx.addLine(to: g.shaftEnd)
            ctx.strokePath()
            ctx.addPath(g.head)
            ctx.setLineWidth(max(1, width * 0.5))
            ctx.drawPath(using: .fillStroke)
        case .rectangle:
            ctx.setLineWidth(width)
            ctx.stroke(shapeRect)
        case .ellipse:
            ctx.setLineWidth(width)
            ctx.strokeEllipse(in: shapeRect)
        case .text:
            drawText()
        default:
            break
        }
    }

    private func drawPen(in ctx: CGContext) {
        guard let first = points.first else { return }
        if points.count == 1 {
            let w = first.w
            ctx.fillEllipse(in: CGRect(x: first.p.x - w / 2, y: first.p.y - w / 2, width: w, height: w))
            return
        }
        let widths = points.map(\.w)
        let uniform = (widths.max()! - widths.min()!) < 0.01
        if uniform {
            ctx.setLineWidth(first.w)
            ctx.addPath(smoothPath())
            ctx.strokePath()
            return
        }
        // 筆圧で太さが変わる場合は区間ごとに描く
        var prevEnd = first.p
        var prevW = first.w
        for i in 1..<points.count {
            let cur = points[i]
            let isLast = i == points.count - 1
            let segEnd = isLast ? cur.p : Self.mid(cur.p, points[i + 1].p)
            ctx.beginPath()
            ctx.move(to: prevEnd)
            if isLast {
                ctx.addLine(to: segEnd)
            } else {
                ctx.addQuadCurve(to: segEnd, control: cur.p)
            }
            ctx.setLineWidth((prevW + cur.w) / 2)
            ctx.strokePath()
            prevEnd = segEnd
            prevW = cur.w
        }
    }

    static func textAttributes(color: NSColor, fontSize: CGFloat) -> [NSAttributedString.Key: Any] {
        let shadow = NSShadow()
        shadow.shadowColor = NSColor.black.withAlphaComponent(0.35)
        shadow.shadowBlurRadius = 3
        shadow.shadowOffset = NSSize(width: 0, height: -1)
        return [
            .font: NSFont.systemFont(ofSize: fontSize, weight: .bold),
            .foregroundColor: color,
            .shadow: shadow,
        ]
    }

    private func drawText() {
        guard NSGraphicsContext.current != nil else { return }
        let str = NSAttributedString(string: text, attributes: Self.textAttributes(color: color, fontSize: fontSize))
        // NSTextField（枠なし）の文字位置に合わせる
        str.draw(with: CGRect(x: textRect.minX + 2, y: textRect.minY, width: textRect.width + 1000, height: textRect.height),
                 options: [.usesLineFragmentOrigin])
    }
}
