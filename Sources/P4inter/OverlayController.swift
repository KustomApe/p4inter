import AppKit
import Combine
import Carbon.HIToolbox

/// 画面全体を覆う透明ウィンドウ
final class OverlayWindow: NSWindow {
    init(screen: NSScreen) {
        super.init(contentRect: screen.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        setFrame(screen.frame, display: false)
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        level = .screenSaver
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary, .ignoresCycle]
        ignoresMouseEvents = true
        acceptsMouseMovedEvents = true
        isReleasedWhenClosed = false
        animationBehavior = .none
    }

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { true }
}

/// 各ディスプレイのオーバーレイと描画モードを管理する
final class OverlayController: NSObject {
    static let shared = OverlayController()

    final class ScreenOverlay {
        let displayID: CGDirectDisplayID
        let window: OverlayWindow
        let canvas: CanvasView
        let zoom: ZoomView
        let lens: LensView
        let capturer: ScreenCapturer

        init(displayID: CGDirectDisplayID, window: OverlayWindow, canvas: CanvasView,
             zoom: ZoomView, lens: LensView, capturer: ScreenCapturer) {
            self.displayID = displayID
            self.window = window
            self.canvas = canvas
            self.zoom = zoom
            self.lens = lens
            self.capturer = capturer
        }
    }

    let state = AppState.shared
    private(set) var overlays: [ScreenOverlay] = []
    private var cancellables = Set<AnyCancellable>()
    private var previousApp: NSRunningApplication?
    private weak var lastCanvas: CanvasView?
    private var monitors: [Any] = []
    private var showingCaptureAlert = false

    var togglePalette: (() -> Void)?

    // MARK: - 起動・画面構成

    func start() {
        rebuild()

        NotificationCenter.default.addObserver(forName: NSApplication.didChangeScreenParametersNotification,
                                               object: nil, queue: .main) { [weak self] _ in
            self?.rebuild()
        }

        state.$tool.receive(on: RunLoop.main).sink { [weak self] _ in self?.toolChanged() }.store(in: &cancellables)
        state.$color.receive(on: RunLoop.main).sink { [weak self] _ in self?.refreshCursors() }.store(in: &cancellables)
        state.$width.receive(on: RunLoop.main).sink { [weak self] _ in self?.refreshCursors() }.store(in: &cancellables)
        state.$board.receive(on: RunLoop.main).sink { [weak self] _ in
            self?.overlays.forEach { $0.canvas.needsDisplay = true }
        }.store(in: &cancellables)
        state.$magnification.merge(with: state.$lensSize).receive(on: RunLoop.main).sink { [weak self] _ in
            self?.overlays.forEach { $0.canvas.updateLens() }
        }.store(in: &cancellables)

        // ペンタブの消しゴム側（ペンを裏返した時）を検出
        let proximity: (NSEvent) -> Void = { [weak self] e in
            guard let self else { return }
            let eraser = e.isEnteringProximity && e.pointingDeviceType == .eraser
            if eraser != self.state.tabletEraser {
                self.state.tabletEraser = eraser
                self.refreshCursors()
            }
        }
        if let m = NSEvent.addLocalMonitorForEvents(matching: .tabletProximity, handler: { proximity($0); return $0 }) {
            monitors.append(m)
        }
        if let m = NSEvent.addGlobalMonitorForEvents(matching: .tabletProximity, handler: proximity) {
            monitors.append(m)
        }
    }

    private func rebuild() {
        // 既存の注釈はディスプレイIDごとに引き継ぐ
        var saved: [CGDirectDisplayID: CanvasView] = [:]
        for o in overlays {
            o.zoom.zoomOut(animated: false)
            o.canvas.discardZoomAnnotations()
            o.lens.hide()
            saved[o.displayID] = o.canvas
            o.window.orderOut(nil)
        }
        overlays.removeAll()

        for screen in NSScreen.screens {
            guard let id = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID else { continue }
            let window = OverlayWindow(screen: screen)
            let size = screen.frame.size
            let root = NSView(frame: CGRect(origin: .zero, size: size))
            root.wantsLayer = true

            let capturer = ScreenCapturer(displayID: id, scaleFactor: screen.backingScaleFactor)
            capturer.onError = { [weak self] error in self?.captureFailed(error) }

            let zoom = ZoomView(frame: root.bounds, capturer: capturer)
            let canvas = saved[id] ?? CanvasView(frame: root.bounds)
            canvas.frame = root.bounds
            canvas.wantsLayer = true
            let lens = LensView(frame: root.bounds, capturer: capturer)
            for v in [zoom, canvas, lens] as [NSView] {
                v.removeFromSuperview()
                v.autoresizingMask = [.width, .height]
                root.addSubview(v)
            }
            canvas.zoomView = zoom
            canvas.lensView = lens
            canvas.controller = self
            zoom.onChange = { [weak canvas] in canvas?.needsDisplay = true }

            window.contentView = root
            window.ignoresMouseEvents = !state.drawing
            window.orderFrontRegardless()
            overlays.append(ScreenOverlay(displayID: id, window: window, canvas: canvas,
                                          zoom: zoom, lens: lens, capturer: capturer))
        }
        if state.drawing { focusOverlayUnderMouse() }
    }

    private func overlayUnderMouse() -> ScreenOverlay? {
        let p = NSEvent.mouseLocation
        return overlays.first { $0.window.frame.contains(p) } ?? overlays.first
    }

    private func overlay(for canvas: CanvasView) -> ScreenOverlay? {
        overlays.first { $0.canvas === canvas }
    }

    private func focusOverlayUnderMouse() {
        guard let o = overlayUnderMouse() else { return }
        o.window.makeKeyAndOrderFront(nil)
        o.window.makeFirstResponder(o.canvas)
    }

    func canvasDidBecomeActive(_ canvas: CanvasView) {
        lastCanvas = canvas
    }

    private var targetCanvas: CanvasView? {
        if let c = lastCanvas, overlays.contains(where: { $0.canvas === c }) { return c }
        return overlayUnderMouse()?.canvas
    }

    // MARK: - 描画モード

    func toggleDrawing() { setDrawing(!state.drawing) }

    func setDrawing(_ on: Bool) {
        guard on != state.drawing else { return }
        if on {
            let front = NSWorkspace.shared.frontmostApplication
            if front?.processIdentifier != ProcessInfo.processInfo.processIdentifier { previousApp = front }
            state.drawing = true
            overlays.forEach { $0.window.ignoresMouseEvents = false }
            NSApp.activate(ignoringOtherApps: true)
            focusOverlayUnderMouse()
        } else {
            for o in overlays {
                _ = o.canvas.cancelInteraction()
                if o.zoom.active {
                    o.canvas.discardZoomAnnotations()
                    o.zoom.zoomOut(animated: true)
                }
                o.window.ignoresMouseEvents = true
            }
            // 黒板・白板は画面を覆って下のアプリが見えなくなるため、描画モード終了と同時に解除する
            state.board = .none
            state.drawing = false
            if let app = previousApp, !app.isTerminated {
                app.activate()
            }
            previousApp = nil
        }
        overlays.forEach {
            $0.canvas.updateLens()
            $0.canvas.needsDisplay = true
        }
        refreshCursors()
    }

    // MARK: - ツール

    func select(_ tool: Tool) {
        if tool == .zoom, let z = overlays.first(where: { $0.zoom.active }) {
            zoomOut(z)
            if !state.drawing { setDrawing(true) }
            return
        }
        if tool == .magnifier { overlays.filter { $0.zoom.active }.forEach(zoomOut) }
        if !state.drawing { setDrawing(true) }
        if tool.createsAnnotation { state.lastDrawingTool = tool }
        state.tool = tool
    }

    private func toolChanged() {
        for o in overlays {
            if state.tool != .text { o.canvas.commitText() }
            o.canvas.refreshPointer()
            o.canvas.needsDisplay = true
        }
        refreshCursors()
    }

    private func refreshCursors() {
        overlays.forEach { $0.canvas.refreshCursor() }
    }

    // MARK: - ズーム

    func zoomIn(canvas: CanvasView, rect: CGRect) {
        guard let o = overlay(for: canvas) else { return }
        overlays.filter { $0 !== o && $0.zoom.active }.forEach(zoomOut)
        o.lens.hide()
        o.zoom.zoomIn(to: rect)
        // ズーム後はそのまま書き込めるよう描画ツールに戻す
        state.tool = state.lastDrawingTool
    }

    private func zoomOut(_ o: ScreenOverlay) {
        o.canvas.discardZoomAnnotations()
        o.zoom.zoomOut(animated: true)
        o.canvas.refreshCursor()
    }

    /// グローバルホットキー用：ズーム中なら解除、そうでなければ範囲ズームツールへ
    func toggleZoomTool() {
        if let z = overlays.first(where: { $0.zoom.active }) {
            zoomOut(z)
            return
        }
        select(.zoom)
    }

    private func captureFailed(_ error: Error) {
        for o in overlays {
            o.lens.hide()
            o.zoom.zoomOut(animated: false)
            o.canvas.discardZoomAnnotations()
        }
        if state.tool == .magnifier || state.tool == .zoom { state.tool = state.lastDrawingTool }
        guard !showingCaptureAlert else { return }
        showingCaptureAlert = true
        setDrawing(false)

        let alert = NSAlert()
        alert.messageText = "画面の拡大には「画面収録」の権限が必要です"
        alert.informativeText = """
        システム設定 › プライバシーとセキュリティ › 画面とシステムオーディオ録音（画面収録）で \
        P4inter を許可してから、アプリを再起動してください。

        詳細: \(error.localizedDescription)
        """
        alert.addButton(withTitle: "システム設定を開く")
        alert.addButton(withTitle: "閉じる")
        NSApp.activate(ignoringOtherApps: true)
        alert.window.level = NSWindow.Level(rawValue: NSWindow.Level.screenSaver.rawValue + 2)
        if alert.runModal() == .alertFirstButtonReturn,
           let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture") {
            NSWorkspace.shared.open(url)
        }
        showingCaptureAlert = false
    }

    // MARK: - 編集

    func undo() { targetCanvas?.undo() }
    func redo() { targetCanvas?.redo() }

    func clearAll() {
        overlays.forEach { $0.canvas.clearAll() }
    }

    func adjustWidth(_ delta: CGFloat) {
        state.width = min(max(state.width + delta, 1), 40)
    }

    // MARK: - キーボード（描画モード中）

    private static let colorKeys: [Int: Int] = [
        kVK_ANSI_1: 0, kVK_ANSI_2: 1, kVK_ANSI_3: 2, kVK_ANSI_4: 3,
        kVK_ANSI_5: 4, kVK_ANSI_6: 5, kVK_ANSI_7: 6, kVK_ANSI_8: 7,
        kVK_ANSI_Keypad1: 0, kVK_ANSI_Keypad2: 1, kVK_ANSI_Keypad3: 2, kVK_ANSI_Keypad4: 3,
        kVK_ANSI_Keypad5: 4, kVK_ANSI_Keypad6: 5, kVK_ANSI_Keypad7: 6, kVK_ANSI_Keypad8: 7,
    ]

    private static let toolKeys: [Int: Tool] = [
        kVK_ANSI_P: .pen, kVK_ANSI_H: .highlighter, kVK_ANSI_L: .line, kVK_ANSI_A: .arrow,
        kVK_ANSI_R: .rectangle, kVK_ANSI_O: .ellipse, kVK_ANSI_T: .text, kVK_ANSI_E: .eraser,
        kVK_ANSI_S: .spotlight, kVK_ANSI_M: .magnifier, kVK_ANSI_Z: .zoom,
    ]

    /// キー入力を処理したら true
    func handleKey(_ event: NSEvent, from canvas: CanvasView) -> Bool {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let code = Int(event.keyCode)

        if flags.contains(.command) {
            if code == kVK_ANSI_Z {
                if flags.contains(.shift) { redo() } else { undo() }
                return true
            }
            return false
        }
        if flags.contains(.control) || flags.contains(.option) { return false }

        if let tool = Self.toolKeys[code] {
            select(tool)
            return true
        }
        if let idx = Self.colorKeys[code] {
            state.setPresetColor(idx)
            return true
        }
        switch code {
        case kVK_Escape:
            if !canvas.cancelInteraction() {
                if let z = overlays.first(where: { $0.zoom.active }) {
                    zoomOut(z)
                } else {
                    setDrawing(false)
                }
            }
        case kVK_Delete, kVK_ForwardDelete, kVK_ANSI_X:
            clearAll()
        case kVK_ANSI_LeftBracket, kVK_ANSI_Minus, kVK_DownArrow, kVK_ANSI_KeypadMinus:
            adjustWidth(-1)
        case kVK_ANSI_RightBracket, kVK_ANSI_Equal, kVK_UpArrow, kVK_ANSI_KeypadPlus:
            adjustWidth(1)
        case kVK_ANSI_F:
            state.fadeEnabled.toggle()
        case kVK_ANSI_W:
            state.board = state.board == .white ? .none : .white
        case kVK_ANSI_B, kVK_ANSI_K:
            state.board = state.board == .black ? .none : .black
        case kVK_Tab:
            togglePalette?()
        default:
            return false
        }
        return true
    }
}
