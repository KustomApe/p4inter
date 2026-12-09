import AppKit

enum UndoAction {
    case add(Annotation, zoom: Bool)
    case erase([(annotation: Annotation, index: Int, zoom: Bool)])
    case clear(normal: [Annotation], zoom: [Annotation])
}

/// 1画面分の描画キャンバス。注釈の描画とマウス／ペン入力を担当する。
final class CanvasView: NSView, NSTextFieldDelegate {
    let state = AppState.shared
    weak var zoomView: ZoomView?
    weak var lensView: LensView?
    weak var controller: OverlayController?

    private(set) var annotations: [Annotation] = []
    /// ズーム中に描いた注釈（ズーム解除で消える）
    private(set) var zoomAnnotations: [Annotation] = []
    private var current: Annotation?
    private(set) var pointer: CGPoint?

    private var dragTool: Tool = .pen
    private var zoomSelectionStart: CGPoint?
    private var zoomSelection: CGRect?
    private var panLast: CGPoint?
    private var erased: [(annotation: Annotation, index: Int, zoom: Bool)] = []

    private var undoStack: [UndoAction] = []
    private var redoStack: [UndoAction] = []
    private var fadeTimer: Timer?

    private var textField: NSTextField?
    private var textFontSize: CGFloat = 24
    private var textColor: NSColor = .red

    private var cursorCache: (key: String, cursor: NSCursor)?
    private var trackingArea: NSTrackingArea?

    override var isFlipped: Bool { false }
    override var acceptsFirstResponder: Bool { true }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    var zoomActive: Bool { zoomView?.active ?? false }
    private var zoomScale: CGFloat { zoomView?.scale ?? 1 }
    private var contentTransform: CGAffineTransform { zoomView?.transform ?? .identity }
    private func toContent(_ v: CGPoint) -> CGPoint { zoomView?.toContent(v) ?? v }

    var hasAnnotations: Bool { !annotations.isEmpty || !zoomAnnotations.isEmpty }

    // MARK: - 描画

    override func draw(_ dirtyRect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }

        if !zoomActive, let bg = state.board.color {
            ctx.setFillColor(bg.cgColor)
            ctx.fill(dirtyRect)
        }

        let now = CACurrentMediaTime()
        let delay = state.fadeDelay
        let t = contentTransform
        ctx.saveGState()
        ctx.concatenate(t)
        for a in annotations + zoomAnnotations {
            guard a.bounds.applying(t).intersects(dirtyRect) else { continue }
            a.draw(in: ctx, opacity: a.opacity(at: now, delay: delay))
        }
        current?.draw(in: ctx, opacity: 1)
        ctx.restoreGState()

        if let sel = zoomSelection {
            ctx.setFillColor(NSColor.white.withAlphaComponent(0.12).cgColor)
            ctx.fill(sel)
            ctx.setStrokeColor(NSColor.white.cgColor)
            ctx.setLineWidth(2)
            ctx.setLineDash(phase: 0, lengths: [8, 5])
            ctx.stroke(sel)
            ctx.setStrokeColor(NSColor.black.withAlphaComponent(0.6).cgColor)
            ctx.setLineDash(phase: 6.5, lengths: [8, 5])
            ctx.stroke(sel)
            ctx.setLineDash(phase: 0, lengths: [])
        }

        if state.drawing, state.tool == .spotlight, let p = pointer {
            let r = state.spotlightRadius
            let path = CGMutablePath()
            path.addRect(bounds)
            path.addEllipse(in: CGRect(x: p.x - r, y: p.y - r, width: r * 2, height: r * 2))
            ctx.addPath(path)
            ctx.setFillColor(NSColor.black.withAlphaComponent(0.62).cgColor)
            ctx.fillPath(using: .evenOdd)
            ctx.setStrokeColor(NSColor.white.withAlphaComponent(0.35).cgColor)
            ctx.setLineWidth(2)
            ctx.strokeEllipse(in: CGRect(x: p.x - r, y: p.y - r, width: r * 2, height: r * 2))
        }
    }

    private func invalidate(content rect: CGRect) {
        setNeedsDisplay(rect.applying(contentTransform).insetBy(dx: -4, dy: -4))
    }

    // MARK: - ポインタ追跡

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let t = trackingArea { removeTrackingArea(t) }
        let t = NSTrackingArea(rect: .zero,
                               options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways, .inVisibleRect, .cursorUpdate],
                               owner: self, userInfo: nil)
        addTrackingArea(t)
        trackingArea = t
    }

    override func mouseMoved(with event: NSEvent) {
        pointer = convert(event.locationInWindow, from: nil)
        pointerDidMove()
    }

    override func mouseEntered(with event: NSEvent) {
        pointer = convert(event.locationInWindow, from: nil)
        pointerDidMove()
    }

    override func mouseExited(with event: NSEvent) {
        pointer = nil
        pointerDidMove()
    }

    override func cursorUpdate(with event: NSEvent) {
        if state.drawing { currentCursor().set() } else { super.cursorUpdate(with: event) }
    }

    /// 現在のマウス位置を取り直す（ツール変更時など）
    func refreshPointer() {
        guard let w = window else { return }
        let sp = NSEvent.mouseLocation
        pointer = w.frame.contains(sp) ? convert(w.convertPoint(fromScreen: sp), from: nil) : nil
        pointerDidMove()
    }

    private func pointerDidMove() {
        updateLens()
        if state.tool == .spotlight { needsDisplay = true }
    }

    func updateLens() {
        guard let lens = lensView else { return }
        if state.drawing, state.tool == .magnifier, let p = pointer {
            lens.update(center: p, size: state.lensSize, magnification: state.magnification)
            if !lens.showing { lens.show() }
        } else if lens.showing {
            lens.hide()
        }
    }

    // MARK: - カーソル

    func currentCursor() -> NSCursor {
        let tool = state.tabletEraser ? Tool.eraser : state.tool
        let key: String
        switch tool {
        case .pen: key = "pen-\(state.color)-\(state.width)"
        case .highlighter: key = "hl-\(state.color)-\(state.width)"
        case .eraser: key = "eraser-\(state.eraserRadius)"
        default: key = tool.rawValue
        }
        if let c = cursorCache, c.key == key { return c.cursor }
        let cursor: NSCursor
        switch tool {
        case .pen: cursor = Self.dotCursor(color: state.color, diameter: state.width)
        case .highlighter: cursor = Self.dotCursor(color: state.color.withAlphaComponent(0.5), diameter: state.width * 4)
        case .eraser: cursor = Self.dotCursor(color: NSColor.white.withAlphaComponent(0.3), diameter: state.eraserRadius * 2)
        case .text: cursor = .iBeam
        case .spotlight: cursor = .arrow
        case .zoom: cursor = zoomActive ? .openHand : .crosshair
        default: cursor = .crosshair
        }
        cursorCache = (key + (zoomActive ? "-z" : ""), cursor)
        return cursor
    }

    func refreshCursor() {
        cursorCache = nil
        window?.invalidateCursorRects(for: self)
        if state.drawing, pointer != nil, window?.isKeyWindow == true { currentCursor().set() }
    }

    override func resetCursorRects() {
        if state.drawing { addCursorRect(bounds, cursor: currentCursor()) }
    }

    static func dotCursor(color: NSColor, diameter: CGFloat) -> NSCursor {
        let d = min(max(diameter, 5), 160)
        let size = ceil(d + 6)
        let img = NSImage(size: NSSize(width: size, height: size), flipped: false) { r in
            let circle = NSBezierPath(ovalIn: r.insetBy(dx: 3, dy: 3))
            color.withAlphaComponent(min(color.alphaComponent, 0.85)).setFill()
            circle.fill()
            NSColor.black.withAlphaComponent(0.55).setStroke()
            circle.lineWidth = 2.5
            circle.stroke()
            NSColor.white.setStroke()
            circle.lineWidth = 1.2
            circle.stroke()
            return true
        }
        return NSCursor(image: img, hotSpot: NSPoint(x: size / 2, y: size / 2))
    }

    // MARK: - マウス／ペン入力

    private func penWidth(for event: NSEvent) -> CGFloat {
        let base = state.width
        if state.pressureEnabled, event.subtype == .tabletPoint {
            let p = CGFloat(event.pressure)
            return max(0.6, base * (0.2 + 1.6 * p))
        }
        return base
    }

    override func mouseDown(with event: NSEvent) {
        guard state.drawing else { return }
        controller?.canvasDidBecomeActive(self)
        let v = convert(event.locationInWindow, from: nil)
        pointer = v

        if textField != nil {
            commitText()
            if state.tool != .text { return }
        }

        dragTool = state.tabletEraser ? .eraser : state.tool
        let s = zoomScale
        switch dragTool {
        case .pen:
            let a = Annotation(tool: .pen, color: state.color, width: state.width / s, fades: state.fadeEnabled)
            a.points.append(StrokePoint(p: toContent(v), w: penWidth(for: event) / s))
            current = a
            invalidate(content: a.bounds)
        case .highlighter:
            let a = Annotation(tool: .highlighter, color: state.color, width: state.width * 4 / s, fades: state.fadeEnabled)
            a.points.append(StrokePoint(p: toContent(v), w: a.width))
            current = a
            invalidate(content: a.bounds)
        case .line, .arrow, .rectangle, .ellipse:
            let a = Annotation(tool: dragTool, color: state.color, width: state.width / s, fades: state.fadeEnabled)
            a.start = toContent(v)
            a.end = a.start
            current = a
        case .text:
            beginText(at: v)
        case .eraser:
            erased = []
            erase(at: v)
        case .zoom:
            if zoomActive {
                panLast = v
                NSCursor.closedHand.set()
            } else {
                zoomSelectionStart = v
                zoomSelection = CGRect(origin: v, size: .zero)
            }
        case .spotlight, .magnifier:
            break
        }
    }

    override func mouseDragged(with event: NSEvent) {
        guard state.drawing else { return }
        let v = convert(event.locationInWindow, from: nil)
        pointer = v
        let s = zoomScale

        switch dragTool {
        case .pen, .highlighter:
            guard let a = current, let last = a.points.last else { return }
            let p = toContent(v)
            guard hypot(p.x - last.p.x, p.y - last.p.y) >= 0.6 / s else { return }
            var w = a.tool == .pen ? penWidth(for: event) / s : a.width
            if a.tool == .pen { w = last.w * 0.6 + w * 0.4 } // 太さの急変を抑える
            a.points.append(StrokePoint(p: p, w: w))
            let n = a.points.count
            let recent = a.points[max(0, n - 4)..<n]
            var r = CGRect(origin: recent.first!.p, size: .zero)
            var maxW: CGFloat = 0
            for q in recent {
                r = r.union(CGRect(origin: q.p, size: .zero))
                maxW = max(maxW, q.w)
            }
            invalidate(content: r.insetBy(dx: -maxW - 2, dy: -maxW - 2))
        case .line, .arrow, .rectangle, .ellipse:
            guard let a = current else { return }
            let old = a.bounds
            a.end = constrained(from: a.start, to: toContent(v), tool: a.tool,
                                shift: event.modifierFlags.contains(.shift))
            invalidate(content: old.union(a.bounds))
        case .eraser:
            erase(at: v)
        case .zoom:
            if let last = panLast {
                zoomView?.pan(by: CGVector(dx: v.x - last.x, dy: v.y - last.y))
                panLast = v
            } else if let start = zoomSelectionStart {
                let old = zoomSelection ?? .zero
                zoomSelection = CGRect(x: min(start.x, v.x), y: min(start.y, v.y),
                                       width: abs(v.x - start.x), height: abs(v.y - start.y))
                setNeedsDisplay(old.union(zoomSelection!).insetBy(dx: -6, dy: -6))
            }
        case .spotlight:
            needsDisplay = true
        case .magnifier:
            updateLens()
        case .text:
            break
        }
    }

    override func mouseUp(with event: NSEvent) {
        guard state.drawing else { return }
        let v = convert(event.locationInWindow, from: nil)

        switch dragTool {
        case .pen, .highlighter:
            if let a = current { finish(a) }
        case .line, .arrow, .rectangle, .ellipse:
            if let a = current {
                let tiny = hypot(a.end.x - a.start.x, a.end.y - a.start.y) * zoomScale < 3
                if tiny {
                    current = nil
                    invalidate(content: a.bounds)
                } else {
                    finish(a)
                }
            }
        case .eraser:
            if !erased.isEmpty {
                pushUndo(.erase(erased))
                erased = []
            }
        case .zoom:
            if panLast != nil {
                panLast = nil
                refreshCursor()
            } else if let sel = zoomSelection {
                zoomSelection = nil
                zoomSelectionStart = nil
                needsDisplay = true
                let rect: CGRect
                if sel.width < 12 || sel.height < 12 {
                    // クリックのみ：クリック位置を中心に2倍
                    rect = CGRect(x: v.x - bounds.width / 4, y: v.y - bounds.height / 4,
                                  width: bounds.width / 2, height: bounds.height / 2)
                } else {
                    rect = sel
                }
                controller?.zoomIn(canvas: self, rect: rect)
            }
        default:
            break
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        guard state.drawing, zoomActive else { return super.rightMouseDown(with: event) }
        panLast = convert(event.locationInWindow, from: nil)
    }

    override func rightMouseDragged(with event: NSEvent) {
        guard let last = panLast else { return }
        let v = convert(event.locationInWindow, from: nil)
        zoomView?.pan(by: CGVector(dx: v.x - last.x, dy: v.y - last.y))
        panLast = v
    }

    override func rightMouseUp(with event: NSEvent) {
        panLast = nil
    }

    override func scrollWheel(with event: NSEvent) {
        guard state.drawing else { return }
        let precise = event.hasPreciseScrollingDeltas
        let dy = event.scrollingDeltaY
        let option = event.modifierFlags.contains(.option)
        let v = convert(event.locationInWindow, from: nil)

        switch state.tool {
        case .spotlight:
            state.spotlightRadius = min(max(state.spotlightRadius + (precise ? dy : dy * 10), 40), 800)
            needsDisplay = true
        case .magnifier:
            if option {
                state.lensSize = min(max(state.lensSize + (precise ? dy * 2 : dy * 20), 120), 900)
            } else {
                let f = precise ? pow(1.01, dy) : (dy > 0 ? 1.12 : 1 / 1.12)
                state.magnification = min(max(state.magnification * f, 1.2), 10)
            }
            updateLens()
        default:
            guard zoomActive else { return }
            if precise && !option {
                zoomView?.pan(by: CGVector(dx: event.scrollingDeltaX, dy: -dy))
            } else {
                let f = precise ? pow(1.01, dy) : (dy > 0 ? 1.15 : 1 / 1.15)
                zoomView?.adjust(scaleBy: f, around: v)
            }
        }
    }

    override func magnify(with event: NSEvent) {
        guard state.drawing, zoomActive else { return }
        zoomView?.adjust(scaleBy: 1 + event.magnification, around: convert(event.locationInWindow, from: nil))
    }

    private func constrained(from a: CGPoint, to b: CGPoint, tool: Tool, shift: Bool) -> CGPoint {
        guard shift else { return b }
        let dx = b.x - a.x, dy = b.y - a.y
        switch tool {
        case .line, .arrow:
            let angle = atan2(dy, dx)
            let step = CGFloat.pi / 4
            let snapped = (angle / step).rounded() * step
            let len = hypot(dx, dy)
            return CGPoint(x: a.x + cos(snapped) * len, y: a.y + sin(snapped) * len)
        case .rectangle, .ellipse:
            let m = max(abs(dx), abs(dy))
            return CGPoint(x: a.x + (dx < 0 ? -m : m), y: a.y + (dy < 0 ? -m : m))
        default:
            return b
        }
    }

    // MARK: - 注釈の確定・消去

    private func finish(_ a: Annotation) {
        current = nil
        a.finishedAt = CACurrentMediaTime()
        let z = zoomActive
        if z { zoomAnnotations.append(a) } else { annotations.append(a) }
        pushUndo(.add(a, zoom: z))
        invalidate(content: a.bounds)
        startFadeTimerIfNeeded()
    }

    private func pushUndo(_ action: UndoAction) {
        undoStack.append(action)
        if undoStack.count > 300 { undoStack.removeFirst() }
        redoStack.removeAll()
    }

    private func erase(at v: CGPoint) {
        let p = toContent(v)
        let r = state.eraserRadius / zoomScale
        for zoom in [false, true] {
            var list = zoom ? zoomAnnotations : annotations
            var i = list.count - 1
            while i >= 0 {
                if list[i].hit(p, radius: r) {
                    let a = list.remove(at: i)
                    erased.append((a, i, zoom))
                    invalidate(content: a.bounds)
                }
                i -= 1
            }
            if zoom { zoomAnnotations = list } else { annotations = list }
        }
    }

    private func remove(_ a: Annotation, zoom: Bool) {
        if zoom { zoomAnnotations.removeAll { $0 === a } } else { annotations.removeAll { $0 === a } }
    }

    private func revive(_ a: Annotation) {
        if a.fades { a.finishedAt = CACurrentMediaTime() }
    }

    @discardableResult
    func undo() -> Bool {
        guard textField == nil, let action = undoStack.popLast() else { return false }
        switch action {
        case .add(let a, let z):
            remove(a, zoom: z)
        case .erase(let items):
            for item in items.reversed() {
                revive(item.annotation)
                if item.zoom {
                    zoomAnnotations.insert(item.annotation, at: min(item.index, zoomAnnotations.count))
                } else {
                    annotations.insert(item.annotation, at: min(item.index, annotations.count))
                }
            }
        case .clear(let n, let z):
            n.forEach(revive)
            z.forEach(revive)
            annotations = n + annotations
            zoomAnnotations = z + zoomAnnotations
        }
        redoStack.append(action)
        needsDisplay = true
        startFadeTimerIfNeeded()
        return true
    }

    @discardableResult
    func redo() -> Bool {
        guard textField == nil, let action = redoStack.popLast() else { return false }
        switch action {
        case .add(let a, let z):
            revive(a)
            if z { zoomAnnotations.append(a) } else { annotations.append(a) }
        case .erase(let items):
            for item in items { remove(item.annotation, zoom: item.zoom) }
        case .clear(let n, let z):
            n.forEach { remove($0, zoom: false) }
            z.forEach { remove($0, zoom: true) }
        }
        undoStack.append(action)
        needsDisplay = true
        startFadeTimerIfNeeded()
        return true
    }

    func clearAll() {
        commitText()
        current = nil
        guard hasAnnotations else { return }
        pushUndo(.clear(normal: annotations, zoom: zoomAnnotations))
        annotations.removeAll()
        zoomAnnotations.removeAll()
        needsDisplay = true
    }

    /// ズーム解除時：ズーム中の注釈と、その取り消し履歴を破棄
    func discardZoomAnnotations() {
        zoomAnnotations.removeAll()
        func strip(_ list: [UndoAction]) -> [UndoAction] {
            list.compactMap { action in
                switch action {
                case .add(_, let z): return z ? nil : action
                case .erase(let items):
                    let kept = items.filter { !$0.zoom }
                    return kept.isEmpty ? nil : .erase(kept)
                case .clear(let n, _): return n.isEmpty ? nil : .clear(normal: n, zoom: [])
                }
            }
        }
        undoStack = strip(undoStack)
        redoStack = strip(redoStack)
        needsDisplay = true
    }

    /// 進行中の操作をキャンセル。何かキャンセルしたら true
    func cancelInteraction() -> Bool {
        if textField != nil {
            commitText()
            return true
        }
        if let a = current {
            current = nil
            invalidate(content: a.bounds)
            return true
        }
        if zoomSelection != nil {
            zoomSelection = nil
            zoomSelectionStart = nil
            needsDisplay = true
            return true
        }
        return false
    }

    // MARK: - フェード

    private func startFadeTimerIfNeeded() {
        guard fadeTimer == nil, (annotations + zoomAnnotations).contains(where: { $0.fades }) else { return }
        let timer = Timer(timeInterval: 1.0 / 30.0, repeats: true) { [weak self] _ in self?.fadeTick() }
        RunLoop.main.add(timer, forMode: .common)
        fadeTimer = timer
    }

    private func fadeTick() {
        let now = CACurrentMediaTime()
        let delay = state.fadeDelay
        var changed = false
        for zoom in [false, true] {
            var list = zoom ? zoomAnnotations : annotations
            let before = list.count
            list.removeAll { $0.opacity(at: now, delay: delay) <= 0 }
            if list.count != before { changed = true }
            if list.contains(where: { $0.opacity(at: now, delay: delay) < 1 }) { changed = true }
            if zoom { zoomAnnotations = list } else { annotations = list }
        }
        if changed { needsDisplay = true }
        if !(annotations + zoomAnnotations).contains(where: { $0.fades }) {
            fadeTimer?.invalidate()
            fadeTimer = nil
        }
    }

    // MARK: - テキスト

    private func beginText(at v: CGPoint) {
        commitText()
        textFontSize = max(16, state.width * 5)
        textColor = state.color
        let tf = NSTextField(string: "")
        tf.font = .systemFont(ofSize: textFontSize, weight: .bold)
        tf.textColor = textColor
        tf.isBezeled = false
        tf.isBordered = false
        tf.drawsBackground = false
        tf.focusRingType = .none
        tf.isEditable = true
        tf.usesSingleLineMode = true
        tf.cell?.wraps = false
        tf.cell?.isScrollable = true
        tf.delegate = self
        tf.placeholderAttributedString = NSAttributedString(
            string: "テキストを入力",
            attributes: [.font: NSFont.systemFont(ofSize: textFontSize, weight: .bold),
                         .foregroundColor: textColor.withAlphaComponent(0.45)])
        tf.sizeToFit()
        let h = tf.frame.height
        tf.frame = CGRect(x: v.x, y: v.y - h / 2, width: max(tf.frame.width, 60), height: h)
        addSubview(tf)
        window?.makeFirstResponder(tf)
        textField = tf
    }

    func controlTextDidChange(_ obj: Notification) {
        guard let tf = textField else { return }
        let size = NSAttributedString(string: tf.stringValue + "  ",
                                      attributes: [.font: tf.font as Any]).size()
        tf.frame.size.width = max(60, ceil(size.width) + 8)
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        if commandSelector == #selector(NSResponder.insertNewline(_:))
            || commandSelector == #selector(NSResponder.cancelOperation(_:)) {
            commitText()
            return true
        }
        return false
    }

    func controlTextDidEndEditing(_ obj: Notification) {
        commitText()
    }

    func commitText() {
        guard let tf = textField else { return }
        textField = nil
        let string = tf.stringValue
        let frame = tf.frame
        tf.delegate = nil
        tf.removeFromSuperview()
        window?.makeFirstResponder(self)
        guard !string.trimmingCharacters(in: .whitespaces).isEmpty else { return }

        let s = zoomScale
        let a = Annotation(tool: .text, color: textColor, width: state.width / s, fades: state.fadeEnabled)
        a.text = string
        a.fontSize = textFontSize / s
        let o = toContent(frame.origin)
        let textSize = NSAttributedString(string: string, attributes: Annotation.textAttributes(color: textColor, fontSize: textFontSize)).size()
        a.textRect = CGRect(x: o.x, y: o.y, width: (textSize.width + 4) / s, height: frame.height / s)
        finish(a)
    }

    // MARK: - キーボード

    override func keyDown(with event: NSEvent) {
        if controller?.handleKey(event, from: self) != true {
            super.keyDown(with: event)
        }
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard textField == nil, state.drawing, event.modifierFlags.contains(.command) else {
            return super.performKeyEquivalent(with: event)
        }
        if controller?.handleKey(event, from: self) == true { return true }
        return super.performKeyEquivalent(with: event)
    }
}

