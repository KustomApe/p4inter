import AppKit
import Combine

/// 描画ツールの種類
enum Tool: String, CaseIterable, Identifiable {
    case pen, highlighter, line, arrow, rectangle, ellipse, text, eraser, spotlight, magnifier, zoom

    var id: String { rawValue }

    var title: String {
        switch self {
        case .pen: "ペン"
        case .highlighter: "蛍光ペン"
        case .line: "直線"
        case .arrow: "矢印"
        case .rectangle: "四角"
        case .ellipse: "楕円"
        case .text: "テキスト"
        case .eraser: "消しゴム"
        case .spotlight: "スポットライト"
        case .magnifier: "拡大鏡"
        case .zoom: "範囲ズーム"
        }
    }

    var symbol: String {
        switch self {
        case .pen: "pencil.tip"
        case .highlighter: "highlighter"
        case .line: "line.diagonal"
        case .arrow: "arrow.up.right"
        case .rectangle: "rectangle"
        case .ellipse: "circle"
        case .text: "textformat"
        case .eraser: "eraser"
        case .spotlight: "flashlight.on.fill"
        case .magnifier: "magnifyingglass.circle"
        case .zoom: "plus.magnifyingglass"
        }
    }

    /// 描画モード中のショートカットキー
    var key: String {
        switch self {
        case .pen: "P"
        case .highlighter: "H"
        case .line: "L"
        case .arrow: "A"
        case .rectangle: "R"
        case .ellipse: "O"
        case .text: "T"
        case .eraser: "E"
        case .spotlight: "S"
        case .magnifier: "M"
        case .zoom: "Z"
        }
    }

    /// 注釈を生成するツールか
    var createsAnnotation: Bool {
        switch self {
        case .pen, .highlighter, .line, .arrow, .rectangle, .ellipse, .text: true
        default: false
        }
    }
}

enum Board: String, CaseIterable, Identifiable {
    case none, white, black
    var id: String { rawValue }
    var title: String {
        switch self {
        case .none: "なし"
        case .white: "白板"
        case .black: "黒板"
        }
    }
    var color: NSColor? {
        switch self {
        case .none: nil
        case .white: NSColor(srgbRed: 0.98, green: 0.98, blue: 0.97, alpha: 1)
        case .black: NSColor(srgbRed: 0.11, green: 0.14, blue: 0.13, alpha: 1)
        }
    }
}

/// アプリ全体で共有する設定・状態
final class AppState: ObservableObject {
    static let shared = AppState()

    static let presetColors: [NSColor] = [
        NSColor(srgbRed: 1.00, green: 0.23, blue: 0.19, alpha: 1), // 赤
        NSColor(srgbRed: 1.00, green: 0.58, blue: 0.00, alpha: 1), // オレンジ
        NSColor(srgbRed: 1.00, green: 0.84, blue: 0.04, alpha: 1), // 黄
        NSColor(srgbRed: 0.20, green: 0.78, blue: 0.35, alpha: 1), // 緑
        NSColor(srgbRed: 0.04, green: 0.52, blue: 1.00, alpha: 1), // 青
        NSColor(srgbRed: 0.69, green: 0.32, blue: 0.87, alpha: 1), // 紫
        NSColor(srgbRed: 1.00, green: 1.00, blue: 1.00, alpha: 1), // 白
        NSColor(srgbRed: 0.00, green: 0.00, blue: 0.00, alpha: 1), // 黒
    ]

    private let defaults = UserDefaults.standard

    @Published var drawing = false
    @Published var tool: Tool = .pen
    @Published var color: NSColor = AppState.presetColors[0]
    @Published var width: CGFloat = 4 {
        didSet { defaults.set(Double(width), forKey: "width") }
    }
    @Published var pressureEnabled = true {
        didSet { defaults.set(pressureEnabled, forKey: "pressureEnabled") }
    }
    @Published var fadeEnabled = false {
        didSet { defaults.set(fadeEnabled, forKey: "fadeEnabled") }
    }
    @Published var fadeDelay: Double = 3 {
        didSet { defaults.set(fadeDelay, forKey: "fadeDelay") }
    }
    @Published var board: Board = .none
    @Published var magnification: CGFloat = 2 {
        didSet { defaults.set(Double(magnification), forKey: "magnification") }
    }
    @Published var lensSize: CGFloat = 320 {
        didSet { defaults.set(Double(lensSize), forKey: "lensSize") }
    }
    @Published var spotlightRadius: CGFloat = 150
    /// ツールパレットを表示するか（次回起動時にも引き継ぐ）
    @Published var paletteVisible = true {
        didSet { defaults.set(paletteVisible, forKey: "paletteVisible") }
    }
    @Published var hidePaletteFromCapture = true {
        didSet { defaults.set(hidePaletteFromCapture, forKey: "hidePaletteFromCapture") }
    }

    /// ズーム後などに戻る、直近の描画ツール
    var lastDrawingTool: Tool = .pen
    /// ペンタブレットの消しゴム側が近接中か
    var tabletEraser = false

    private init() {
        if defaults.object(forKey: "width") != nil { width = CGFloat(defaults.double(forKey: "width")) }
        if defaults.object(forKey: "pressureEnabled") != nil { pressureEnabled = defaults.bool(forKey: "pressureEnabled") }
        if defaults.object(forKey: "fadeEnabled") != nil { fadeEnabled = defaults.bool(forKey: "fadeEnabled") }
        if defaults.object(forKey: "fadeDelay") != nil { fadeDelay = defaults.double(forKey: "fadeDelay") }
        if defaults.object(forKey: "magnification") != nil { magnification = CGFloat(defaults.double(forKey: "magnification")) }
        if defaults.object(forKey: "lensSize") != nil { lensSize = CGFloat(defaults.double(forKey: "lensSize")) }
        if defaults.object(forKey: "paletteVisible") != nil { paletteVisible = defaults.bool(forKey: "paletteVisible") }
        if defaults.object(forKey: "hidePaletteFromCapture") != nil { hidePaletteFromCapture = defaults.bool(forKey: "hidePaletteFromCapture") }
    }

    var eraserRadius: CGFloat { max(10, width * 2.5) }

    func setPresetColor(_ index: Int) {
        guard Self.presetColors.indices.contains(index) else { return }
        color = Self.presetColors[index]
    }

    func isSelected(_ preset: NSColor) -> Bool {
        guard let a = color.usingColorSpace(.sRGB), let b = preset.usingColorSpace(.sRGB) else { return false }
        return abs(a.redComponent - b.redComponent) < 0.01
            && abs(a.greenComponent - b.greenComponent) < 0.01
            && abs(a.blueComponent - b.blueComponent) < 0.01
    }
}
