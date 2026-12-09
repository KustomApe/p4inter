import AppKit
import QuartzCore

private func noActions() -> [String: CAAction] {
    ["contents": NSNull(), "bounds": NSNull(), "position": NSNull(), "frame": NSNull(),
     "cornerRadius": NSNull(), "shadowPath": NSNull(), "hidden": NSNull(), "transform": NSNull()]
}

// MARK: - 範囲ズーム

/// 画面のライブ映像を拡大表示するビュー（注釈の下に配置）
final class ZoomView: NSView {
    let capturer: ScreenCapturer
    private let imageLayer = CALayer()

    /// ズーム中（ズームイン/アウトのアニメーション中も含む）
    private(set) var active = false
    private(set) var scale: CGFloat = 1
    private(set) var origin: CGPoint = .zero
    var onChange: (() -> Void)?

    private var hasFrame = false
    private var pendingTarget: CGRect?
    private var animTimer: Timer?
    private var animFrom: CGRect = .zero
    private var animTo: CGRect = .zero
    private var animStart: CFTimeInterval = 0
    private var animCompletion: (() -> Void)?
    private let animDuration: CFTimeInterval = 0.35

    init(frame: NSRect, capturer: ScreenCapturer) {
        self.capturer = capturer
        super.init(frame: frame)
        wantsLayer = true
        imageLayer.contentsGravity = .resize
        imageLayer.actions = noActions()
        layer?.addSublayer(imageLayer)
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError() }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    /// コンテンツ座標 → ビュー座標
    var transform: CGAffineTransform {
        CGAffineTransform(a: scale, b: 0, c: 0, d: scale, tx: -origin.x * scale, ty: -origin.y * scale)
    }

    func toContent(_ v: CGPoint) -> CGPoint {
        CGPoint(x: origin.x + v.x / scale, y: origin.y + v.y / scale)
    }

    /// 現在見えている範囲（コンテンツ座標）
    private var shownContentRect: CGRect {
        CGRect(x: origin.x, y: origin.y, width: bounds.width / scale, height: bounds.height / scale)
    }

    private func setVisible(_ r: CGRect) {
        scale = bounds.width / max(r.width, 1)
        origin = r.origin
        applyLayer()
    }

    private func clampedVisible(center: CGPoint, scale s: CGFloat) -> CGRect {
        let w = bounds.width / s, h = bounds.height / s
        var x = center.x - w / 2, y = center.y - h / 2
        x = min(max(0, x), bounds.width - w)
        y = min(max(0, y), bounds.height - h)
        return CGRect(x: x, y: y, width: w, height: h)
    }

    private func applyLayer() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        imageLayer.frame = CGRect(x: -origin.x * scale, y: -origin.y * scale,
                                  width: bounds.width * scale, height: bounds.height * scale)
        CATransaction.commit()
        onChange?()
    }

    /// 指定範囲（ビュー座標・非ズーム時）が画面いっぱいになるようズームイン
    func zoomIn(to rect: CGRect) {
        guard !active else { return }
        var s = min(bounds.width / max(rect.width, 1), bounds.height / max(rect.height, 1))
        s = min(max(s, 1.25), 12)
        let target = clampedVisible(center: CGPoint(x: rect.midX, y: rect.midY), scale: s)

        active = true
        isHidden = false
        scale = 1
        origin = .zero
        applyLayer()
        pendingTarget = target
        capturer.subscribe(self) { [weak self] surface in
            guard let self else { return }
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            self.imageLayer.contents = surface
            CATransaction.commit()
            if !self.hasFrame {
                self.hasFrame = true
                if let t = self.pendingTarget {
                    self.pendingTarget = nil
                    self.animate(to: t, completion: nil)
                }
            }
        }
    }

    func zoomOut(animated: Bool = true) {
        guard active else { return }
        pendingTarget = nil
        let finish = { [weak self] in
            guard let self else { return }
            self.capturer.unsubscribe(self)
            self.active = false
            self.hasFrame = false
            self.isHidden = true
            self.imageLayer.contents = nil
            self.scale = 1
            self.origin = .zero
            self.applyLayer()
        }
        if animated && hasFrame {
            animate(to: bounds, completion: finish)
        } else {
            stopAnimation()
            finish()
        }
    }

    /// 指定点を中心に拡大率を変える
    func adjust(scaleBy factor: CGFloat, around v: CGPoint) {
        guard active, hasFrame, animTimer == nil else { return }
        let q = toContent(v)
        let s = min(max(scale * factor, 1), 16)
        let w = bounds.width / s, h = bounds.height / s
        var x = q.x - v.x / s, y = q.y - v.y / s
        x = min(max(0, x), bounds.width - w)
        y = min(max(0, y), bounds.height - h)
        scale = s
        origin = CGPoint(x: x, y: y)
        applyLayer()
    }

    /// ビュー座標での移動量だけ表示範囲をずらす（内容が指に追従する）
    func pan(by d: CGVector) {
        guard active, hasFrame, animTimer == nil else { return }
        let w = bounds.width / scale, h = bounds.height / scale
        let x = min(max(0, origin.x - d.dx / scale), bounds.width - w)
        let y = min(max(0, origin.y - d.dy / scale), bounds.height - h)
        origin = CGPoint(x: x, y: y)
        applyLayer()
    }

    // MARK: アニメーション

    private func animate(to target: CGRect, completion: (() -> Void)?) {
        stopAnimation()
        animFrom = shownContentRect
        animTo = target
        animStart = CACurrentMediaTime()
        animCompletion = completion
        let timer = Timer(timeInterval: 1.0 / 120.0, repeats: true) { [weak self] _ in self?.animStep() }
        RunLoop.main.add(timer, forMode: .common)
        animTimer = timer
    }

    private func animStep() {
        let t = min(1, (CACurrentMediaTime() - animStart) / animDuration)
        let e = CGFloat(t < 0.5 ? 4 * t * t * t : 1 - pow(-2 * t + 2, 3) / 2) // easeInOutCubic
        func lerp(_ a: CGFloat, _ b: CGFloat) -> CGFloat { a + (b - a) * e }
        setVisible(CGRect(x: lerp(animFrom.minX, animTo.minX), y: lerp(animFrom.minY, animTo.minY),
                          width: lerp(animFrom.width, animTo.width), height: lerp(animFrom.height, animTo.height)))
        if t >= 1 {
            let c = animCompletion
            stopAnimation()
            c?()
        }
    }

    private func stopAnimation() {
        animTimer?.invalidate()
        animTimer = nil
        animCompletion = nil
    }
}

// MARK: - 拡大鏡

/// カーソル位置を丸く拡大表示するレンズ（注釈の上に配置）
final class LensView: NSView {
    let capturer: ScreenCapturer
    private let shadowLayer = CALayer()
    private let clipLayer = CALayer()
    private let imageLayer = CALayer()
    private(set) var showing = false

    init(frame: NSRect, capturer: ScreenCapturer) {
        self.capturer = capturer
        super.init(frame: frame)
        wantsLayer = true

        shadowLayer.shadowColor = NSColor.black.cgColor
        shadowLayer.shadowOpacity = 0.45
        shadowLayer.shadowRadius = 14
        shadowLayer.shadowOffset = CGSize(width: 0, height: -4)
        shadowLayer.actions = noActions()

        clipLayer.masksToBounds = true
        clipLayer.borderWidth = 3
        clipLayer.borderColor = NSColor.white.withAlphaComponent(0.95).cgColor
        clipLayer.backgroundColor = NSColor.black.cgColor
        clipLayer.actions = noActions()

        imageLayer.contentsGravity = .resize
        imageLayer.actions = noActions()

        layer?.addSublayer(shadowLayer)
        layer?.addSublayer(clipLayer)
        clipLayer.addSublayer(imageLayer)
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError() }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    func show() {
        guard !showing else { return }
        showing = true
        isHidden = false
        capturer.subscribe(self) { [weak self] surface in
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            self?.imageLayer.contents = surface
            CATransaction.commit()
        }
    }

    func hide() {
        guard showing else { return }
        showing = false
        isHidden = true
        capturer.unsubscribe(self)
        imageLayer.contents = nil
    }

    func update(center c: CGPoint, size: CGFloat, magnification m: CGFloat) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let r = CGRect(x: c.x - size / 2, y: c.y - size / 2, width: size, height: size)
        clipLayer.frame = r
        clipLayer.cornerRadius = size / 2
        shadowLayer.frame = r
        shadowLayer.shadowPath = CGPath(ellipseIn: CGRect(origin: .zero, size: r.size), transform: nil)
        imageLayer.frame = CGRect(x: size / 2 - c.x * m, y: size / 2 - c.y * m,
                                  width: bounds.width * m, height: bounds.height * m)
        CATransaction.commit()
    }
}
