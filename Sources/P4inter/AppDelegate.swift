import AppKit
import Combine
import Carbon.HIToolbox

final class AppDelegate: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private let state = AppState.shared
    private let controller = OverlayController.shared
    private var statusItem: NSStatusItem!
    private var palette: PalettePanel!
    private var cancellables = Set<AnyCancellable>()

    func applicationDidFinishLaunching(_ notification: Notification) {
        // ペンの入力をなめらかにするため、イベントの間引きを無効化
        NSEvent.isMouseCoalescingEnabled = false

        setupMainMenu()
        controller.start()

        palette = PalettePanel()  // 前回の表示／非表示の状態で復元される
        controller.togglePalette = { [weak self] in self?.palette.toggle() }

        NSColorPanel.shared.level = NSWindow.Level(rawValue: NSWindow.Level.screenSaver.rawValue + 2)

        setupStatusItem()
        registerHotKeys()

        state.$drawing.receive(on: RunLoop.main).sink { [weak self] _ in self?.updateStatusIcon() }
            .store(in: &cancellables)
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        palette.setVisible(true)
        return true
    }

    func applicationWillTerminate(_ notification: Notification) {
        // 終了時は描画モード・黒板・白板をすべて解除しておく
        controller.setDrawing(false)
        state.board = .none
    }

    // MARK: - ホットキー

    private func registerHotKeys() {
        let mods = controlKey | optionKey
        let hk = HotKeyCenter.shared
        hk.register(keyCode: kVK_ANSI_D, modifiers: mods, label: "⌃⌥D") { [weak self] in self?.controller.toggleDrawing() }
        hk.register(keyCode: kVK_ANSI_Z, modifiers: mods, label: "⌃⌥Z") { [weak self] in self?.controller.toggleZoomTool() }
        hk.register(keyCode: kVK_ANSI_M, modifiers: mods, label: "⌃⌥M") { [weak self] in
            guard let self else { return }
            if self.state.drawing && self.state.tool == .magnifier { self.controller.setDrawing(false) } else { self.controller.select(.magnifier) }
        }
        hk.register(keyCode: kVK_ANSI_S, modifiers: mods, label: "⌃⌥S") { [weak self] in
            guard let self else { return }
            if self.state.drawing && self.state.tool == .spotlight { self.controller.setDrawing(false) } else { self.controller.select(.spotlight) }
        }
        hk.register(keyCode: kVK_ANSI_X, modifiers: mods, label: "⌃⌥X") { [weak self] in self?.controller.clearAll() }
        hk.register(keyCode: kVK_ANSI_P, modifiers: mods, label: "⌃⌥P") { [weak self] in self?.palette.toggle() }
    }

    // MARK: - メニューバー

    private func setupStatusItem() {
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        let menu = NSMenu()
        menu.delegate = self
        statusItem.menu = menu
        updateStatusIcon()
    }

    private func updateStatusIcon() {
        let name = state.drawing ? "pencil.tip.crop.circle.fill" : "pencil.tip.crop.circle"
        let img = NSImage(systemSymbolName: name, accessibilityDescription: "P4inter")
        img?.isTemplate = true
        statusItem?.button?.image = img
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        menu.removeAllItems()
        @discardableResult func item(_ title: String, _ action: Selector, key: String = "", mods: NSEvent.ModifierFlags = [.control, .option]) -> NSMenuItem {
            let i = NSMenuItem(title: title, action: action, keyEquivalent: key)
            i.keyEquivalentModifierMask = mods
            i.target = self
            menu.addItem(i)
            return i
        }
        item(state.drawing ? "描画モードを終了" : "描画モードを開始", #selector(toggleDrawing), key: "d")
        item("範囲ズーム", #selector(zoomTool), key: "z")
        item("拡大鏡", #selector(magnifier), key: "m")
        item("スポットライト", #selector(spotlight), key: "s")
        item("すべて消去", #selector(clearAll), key: "x")
        menu.addItem(.separator())
        item("パレットを表示", #selector(togglePalette), key: "p").state = palette.isVisible ? .on : .off
        item("ショートカット一覧…", #selector(showHelp))
        if !HotKeyCenter.shared.failures.isEmpty {
            let warn = NSMenuItem(title: "登録できなかったホットキー: \(HotKeyCenter.shared.failures.joined(separator: " "))", action: nil, keyEquivalent: "")
            warn.isEnabled = false
            menu.addItem(warn)
        }
        menu.addItem(.separator())
        item("P4inter を終了", #selector(quit), key: "q", mods: [.command])
    }

    @objc private func toggleDrawing() { controller.toggleDrawing() }
    @objc private func zoomTool() { controller.toggleZoomTool() }
    @objc private func magnifier() { controller.select(.magnifier) }
    @objc private func spotlight() { controller.select(.spotlight) }
    @objc private func clearAll() { controller.clearAll() }
    @objc private func togglePalette() { palette.toggle() }
    @objc private func quit() { NSApp.terminate(nil) }

    @objc private func showHelp() {
        controller.setDrawing(false)
        let alert = NSAlert()
        alert.messageText = "P4inter ショートカット"
        alert.informativeText = """
        【どこでも使えるホットキー】
        ⌃⌥D  描画モード 開始／終了
        ⌃⌥Z  範囲ズーム（ズーム中は解除）
        ⌃⌥M  拡大鏡
        ⌃⌥S  スポットライト
        ⌃⌥X  すべて消去
        ⌃⌥P  パレット表示／非表示

        【描画モード中のキー】
        P ペン　H 蛍光ペン　L 直線　A 矢印
        R 四角　O 楕円　T テキスト　E 消しゴム
        S スポットライト　M 拡大鏡　Z 範囲ズーム
        1〜8 色　[ ] または - = または ↑↓ 太さ
        F 自動消去 切替　W 白板　B 黒板
        （白板・黒板は描画モード終了で自動的に解除）
        ⌘Z 元に戻す　⇧⌘Z やり直し
        Delete / X すべて消去　Tab パレット
        Esc 操作キャンセル → ズーム解除 → 描画モード終了

        【マウス・ペン】
        Shift＋ドラッグ：直線/矢印は45°刻み、四角/楕円は正方形/正円
        ペンの消しゴム側：自動で消しゴム
        拡大鏡：スクロールで倍率、⌥＋スクロールでサイズ
        スポットライト：スクロールで半径
        範囲ズーム：ドラッグで範囲指定（クリックで2倍）
          ズーム中はスクロール/ピンチで倍率、2本指スクロール/右ドラッグで移動
        """
        alert.window.level = NSWindow.Level(rawValue: NSWindow.Level.screenSaver.rawValue + 2)
        NSApp.activate(ignoringOtherApps: true)
        alert.runModal()
    }

    // MARK: - メインメニュー（テキスト入力のコピー＆ペースト用）

    private func setupMainMenu() {
        let main = NSMenu()
        let appItem = NSMenuItem()
        main.addItem(appItem)
        let appMenu = NSMenu()
        appMenu.addItem(withTitle: "P4inter を終了", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu

        let editItem = NSMenuItem()
        main.addItem(editItem)
        let edit = NSMenu(title: "編集")
        edit.addItem(withTitle: "カット", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        edit.addItem(withTitle: "コピー", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        edit.addItem(withTitle: "ペースト", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        edit.addItem(withTitle: "すべてを選択", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        editItem.submenu = edit
        NSApp.mainMenu = main
    }
}
