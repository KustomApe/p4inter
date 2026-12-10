import AppKit
import SwiftUI

/// 常に最前面に浮かぶツールパレット
final class PalettePanel: NSPanel {
    private var cancellables: [Any] = []

    init() {
        super.init(contentRect: NSRect(x: 0, y: 0, width: 236, height: 520),
                   styleMask: [.titled, .closable, .utilityWindow, .nonactivatingPanel, .hudWindow],
                   backing: .buffered, defer: false)
        title = "P4inter"
        isFloatingPanel = true
        level = NSWindow.Level(rawValue: NSWindow.Level.screenSaver.rawValue + 1)
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        hidesOnDeactivate = false
        becomesKeyOnlyIfNeeded = true
        isReleasedWhenClosed = false
        isMovableByWindowBackground = true

        let host = NSHostingView(rootView: PaletteView())
        contentView = host
        setContentSize(host.fittingSize)

        if !setFrameUsingName("P4interPalette"), let screen = NSScreen.main {
            let vf = screen.visibleFrame
            setFrameTopLeftPoint(NSPoint(x: vf.maxX - frame.width - 24, y: vf.maxY - 24))
        }
        setFrameAutosaveName("P4interPalette")

        let state = AppState.shared
        sharingType = state.hidePaletteFromCapture ? .none : .readOnly
        cancellables.append(state.$hidePaletteFromCapture.sink { [weak self] hide in
            self?.sharingType = hide ? .none : .readOnly
        })
        // 表示／非表示は AppState.paletteVisible に従う（起動時の状態もここで反映）
        cancellables.append(state.$paletteVisible.sink { [weak self] visible in
            guard let self else { return }
            if visible { self.orderFrontRegardless() } else { self.orderOut(nil) }
        })
    }

    func setVisible(_ visible: Bool) {
        AppState.shared.paletteVisible = visible
    }

    func toggle() {
        setVisible(!isVisible)
    }

    /// タイトルバーの閉じるボタンで閉じたときも「非表示」として記録する
    override func close() {
        super.close()
        if AppState.shared.paletteVisible { AppState.shared.paletteVisible = false }
    }
}

struct PaletteView: View {
    @ObservedObject var state = AppState.shared
    private let controller = OverlayController.shared

    private var colorBinding: Binding<Color> {
        Binding(get: { Color(nsColor: state.color) },
                set: { state.color = NSColor($0) })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Button {
                controller.toggleDrawing()
            } label: {
                Label(state.drawing ? "描画モードを終了" : "描画モードを開始",
                      systemImage: state.drawing ? "stop.circle.fill" : "pencil.tip.crop.circle")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .tint(state.drawing ? .red : .accentColor)
            .controlSize(.large)
            .help("⌃⌥D")

            section("ツール")
            LazyVGrid(columns: Array(repeating: GridItem(.fixed(44), spacing: 6), count: 4), spacing: 6) {
                ForEach(Tool.allCases) { tool in
                    let selected = state.drawing && state.tool == tool
                    Button {
                        controller.select(tool)
                    } label: {
                        Image(systemName: tool.symbol)
                            .font(.system(size: 15, weight: .medium))
                            .frame(width: 44, height: 34)
                            .foregroundStyle(selected ? Color.white : Color.primary)
                            .background(RoundedRectangle(cornerRadius: 7)
                                .fill(selected ? Color.accentColor : Color.primary.opacity(0.08)))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .help("\(tool.title)（\(tool.key)）")
                }
            }

            section("色")
            LazyVGrid(columns: Array(repeating: GridItem(.fixed(22), spacing: 6), count: 8), spacing: 6) {
                ForEach(Array(AppState.presetColors.enumerated()), id: \.offset) { idx, c in
                    Button {
                        state.setPresetColor(idx)
                    } label: {
                        Circle()
                            .fill(Color(nsColor: c))
                            .frame(width: 20, height: 20)
                            .overlay(Circle().stroke(Color.primary.opacity(0.35), lineWidth: 1))
                            .padding(2)
                            .overlay(Circle().stroke(state.isSelected(c) ? Color.accentColor : .clear, lineWidth: 2))
                    }
                    .buttonStyle(.plain)
                    .help("\(idx + 1)")
                }
            }
            ColorPicker("その他の色", selection: colorBinding, supportsOpacity: false)
                .font(.caption)

            section("太さ")
            HStack {
                Slider(value: $state.width, in: 1...40)
                Text("\(Int(state.width.rounded()))")
                    .monospacedDigit()
                    .frame(width: 24, alignment: .trailing)
            }

            Toggle("筆圧で太さを変える", isOn: $state.pressureEnabled)
            Toggle("一定時間で自動消去", isOn: $state.fadeEnabled)
            if state.fadeEnabled {
                HStack {
                    Slider(value: $state.fadeDelay, in: 1...10, step: 0.5)
                    Text(String(format: "%.1f秒", state.fadeDelay))
                        .monospacedDigit()
                        .frame(width: 42, alignment: .trailing)
                }
            }

            section("背景")
            Picker("", selection: $state.board) {
                ForEach(Board.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()

            HStack {
                Button {
                    controller.undo()
                } label: {
                    Label("元に戻す", systemImage: "arrow.uturn.backward")
                }
                Spacer()
                Button(role: .destructive) {
                    controller.clearAll()
                } label: {
                    Label("全消去", systemImage: "trash")
                }
            }

            Toggle("パレットを録画に映さない", isOn: $state.hidePaletteFromCapture)
                .font(.caption)

            HStack {
                Button {
                    state.paletteVisible = false
                } label: {
                    Label("パレットを隠す", systemImage: "eye.slash")
                }
                .help("⌃⌥P またはメニューバーのアイコンから再表示できます")
                Spacer()
                Text("⌃⌥P で再表示")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .toggleStyle(.checkbox)
        .padding(14)
        .frame(width: 236)
    }

    private func section(_ title: String) -> some View {
        Text(title)
            .font(.caption.weight(.semibold))
            .foregroundStyle(.secondary)
    }
}
