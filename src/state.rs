//! アプリ全体で共有する設定・状態

use std::cell::Cell;

use objc2::rc::Retained;
use objc2_app_kit::NSColor;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::CGColor;
use objc2_foundation::{NSString, NSUserDefaults};

/// 描画ツールの種類
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pen,
    Highlighter,
    Line,
    Arrow,
    Rectangle,
    Ellipse,
    Text,
    Stamp,
    Counter,
    Blur,
    Focus,
    Eraser,
    Laser,
    Spotlight,
    Magnifier,
    Zoom,
}

impl Tool {
    pub const ALL: [Tool; 16] = [
        Tool::Pen,
        Tool::Highlighter,
        Tool::Line,
        Tool::Arrow,
        Tool::Rectangle,
        Tool::Ellipse,
        Tool::Text,
        Tool::Stamp,
        Tool::Counter,
        Tool::Blur,
        Tool::Focus,
        Tool::Eraser,
        Tool::Laser,
        Tool::Spotlight,
        Tool::Magnifier,
        Tool::Zoom,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Tool::Pen => "ペン",
            Tool::Highlighter => "蛍光ペン",
            Tool::Line => "直線",
            Tool::Arrow => "矢印",
            Tool::Rectangle => "四角",
            Tool::Ellipse => "楕円",
            Tool::Text => "テキスト",
            Tool::Stamp => "スタンプ",
            Tool::Counter => "番号付きマーカー",
            Tool::Blur => "モザイク・ぼかし",
            Tool::Focus => "範囲の強調",
            Tool::Eraser => "消しゴム",
            Tool::Laser => "レーザーポインター",
            Tool::Spotlight => "スポットライト",
            Tool::Magnifier => "拡大鏡",
            Tool::Zoom => "範囲ズーム",
        }
    }

    /// SF Symbols の名前
    pub fn symbol(self) -> &'static str {
        match self {
            Tool::Pen => "pencil.tip",
            Tool::Highlighter => "highlighter",
            Tool::Line => "line.diagonal",
            Tool::Arrow => "arrow.up.right",
            Tool::Rectangle => "rectangle",
            Tool::Ellipse => "circle",
            Tool::Text => "textformat",
            Tool::Stamp => "star.fill",
            Tool::Counter => "1.circle.fill",
            Tool::Blur => "checkerboard.rectangle",
            Tool::Focus => "rectangle.dashed",
            Tool::Eraser => "eraser",
            Tool::Laser => "smallcircle.filled.circle",
            Tool::Spotlight => "flashlight.on.fill",
            Tool::Magnifier => "magnifyingglass.circle",
            Tool::Zoom => "plus.magnifyingglass",
        }
    }

    /// 描画モード中のショートカットキー
    pub fn key(self) -> &'static str {
        match self {
            Tool::Pen => "P",
            Tool::Highlighter => "H",
            Tool::Line => "L",
            Tool::Arrow => "A",
            Tool::Rectangle => "R",
            Tool::Ellipse => "O",
            Tool::Text => "T",
            Tool::Stamp => "G",
            Tool::Counter => "N",
            Tool::Blur => "U",
            Tool::Focus => "D",
            Tool::Eraser => "E",
            Tool::Laser => "V",
            Tool::Spotlight => "S",
            Tool::Magnifier => "M",
            Tool::Zoom => "Z",
        }
    }

    /// 注釈を生成するツールか
    pub fn creates_annotation(self) -> bool {
        matches!(
            self,
            Tool::Pen
                | Tool::Highlighter
                | Tool::Line
                | Tool::Arrow
                | Tool::Rectangle
                | Tool::Ellipse
                | Tool::Text
                | Tool::Stamp
                | Tool::Counter
                | Tool::Blur
                | Tool::Focus
        )
    }
}

/// スタンプの種類（Zoom の注釈スタンプと同じ顔ぶれ）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StampKind {
    Check,
    Cross,
    Star,
    Heart,
    Question,
}

impl StampKind {
    pub const ALL: [StampKind; 5] =
        [StampKind::Check, StampKind::Cross, StampKind::Star, StampKind::Heart, StampKind::Question];

    pub fn title(self) -> &'static str {
        match self {
            StampKind::Check => "✓",
            StampKind::Cross => "✕",
            StampKind::Star => "★",
            StampKind::Heart => "♥",
            StampKind::Question => "?",
        }
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|k| *k == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// 隠し方（モザイクかぼかしか）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlurKind {
    Mosaic,
    Blur,
}

impl BlurKind {
    pub const ALL: [BlurKind; 2] = [BlurKind::Mosaic, BlurKind::Blur];

    pub fn title(self) -> &'static str {
        match self {
            BlurKind::Mosaic => "モザイク",
            BlurKind::Blur => "ぼかし",
        }
    }

    pub fn next(self) -> Self {
        match self {
            BlurKind::Mosaic => BlurKind::Blur,
            BlurKind::Blur => BlurKind::Mosaic,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Board {
    None,
    White,
    Black,
}

impl Board {
    pub const ALL: [Board; 3] = [Board::None, Board::White, Board::Black];

    pub fn title(self) -> &'static str {
        match self {
            Board::None => "なし",
            Board::White => "白板",
            Board::Black => "黒板",
        }
    }

    pub fn color(self) -> Option<Rgba> {
        match self {
            Board::None => None,
            Board::White => Some(Rgba::new(0.98, 0.98, 0.97, 1.0)),
            Board::Black => Some(Rgba::new(0.11, 0.14, 0.13, 1.0)),
        }
    }
}

/// sRGB の色
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub const fn new(r: f64, g: f64, b: f64, a: f64) -> Self {
        Self { r, g, b, a }
    }

    pub const WHITE: Rgba = Rgba::new(1.0, 1.0, 1.0, 1.0);
    pub const BLACK: Rgba = Rgba::new(0.0, 0.0, 0.0, 1.0);

    pub fn with_alpha(self, a: f64) -> Self {
        Self { a, ..self }
    }

    pub fn cg(self) -> CFRetained<CGColor> {
        CGColor::new_srgb(self.r, self.g, self.b, self.a)
    }

    pub fn ns(self) -> Retained<NSColor> {
        NSColor::colorWithSRGBRed_green_blue_alpha(self.r, self.g, self.b, self.a)
    }

    pub fn from_ns(color: &NSColor) -> Option<Self> {
        let srgb = objc2_app_kit::NSColorSpace::sRGBColorSpace();
        let c = color.colorUsingColorSpace(&srgb)?;
        Some(Self::new(
            c.redComponent(),
            c.greenComponent(),
            c.blueComponent(),
            c.alphaComponent(),
        ))
    }

    pub fn same_rgb(self, other: Rgba) -> bool {
        (self.r - other.r).abs() < 0.01
            && (self.g - other.g).abs() < 0.01
            && (self.b - other.b).abs() < 0.01
    }
}

pub const PRESET_COLORS: [Rgba; 8] = [
    Rgba::new(1.00, 0.23, 0.19, 1.0), // 赤
    Rgba::new(1.00, 0.58, 0.00, 1.0), // オレンジ
    Rgba::new(1.00, 0.84, 0.04, 1.0), // 黄
    Rgba::new(0.20, 0.78, 0.35, 1.0), // 緑
    Rgba::new(0.04, 0.52, 1.00, 1.0), // 青
    Rgba::new(0.69, 0.32, 0.87, 1.0), // 紫
    Rgba::new(1.00, 1.00, 1.00, 1.0), // 白
    Rgba::new(0.00, 0.00, 0.00, 1.0), // 黒
];

/// 状態の変更通知の種類
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    Drawing,
    Tool,
    Color,
    Width,
    Pressure,
    Fade,
    Board,
    Lens,
    Spotlight,
    PaletteVisible,
    HidePaletteFromCapture,
    Stamp,
    BlurKind,
    /// カーソル強調・クリック表示
    Pointer,
}

/// アプリ全体で共有する設定・状態（メインスレッド専用）
pub struct State {
    drawing: Cell<bool>,
    tool: Cell<Tool>,
    color: Cell<Rgba>,
    width: Cell<f64>,
    pressure_enabled: Cell<bool>,
    fade_enabled: Cell<bool>,
    fade_delay: Cell<f64>,
    board: Cell<Board>,
    magnification: Cell<f64>,
    lens_size: Cell<f64>,
    spotlight_radius: Cell<f64>,
    palette_visible: Cell<bool>,
    hide_palette_from_capture: Cell<bool>,
    stamp: Cell<StampKind>,
    blur_kind: Cell<BlurKind>,
    /// ブレイクタイマーの長さ（分）
    timer_minutes: Cell<f64>,
    cursor_highlight: Cell<bool>,
    show_clicks: Cell<bool>,
    /// 範囲ズーム・ライブズームの倍率（前回の倍率を覚えておく）
    zoom_scale: Cell<f64>,
    /// ズーム後などに戻る、直近の描画ツール
    pub last_drawing_tool: Cell<Tool>,
    /// ペンタブレットの消しゴム側が近接中か
    pub tablet_eraser: Cell<bool>,
}

fn defaults() -> Retained<NSUserDefaults> {
    NSUserDefaults::standardUserDefaults()
}

fn has_key(key: &str) -> bool {
    defaults().objectForKey(&NSString::from_str(key)).is_some()
}

fn load_f64(key: &str, fallback: f64) -> f64 {
    if has_key(key) {
        defaults().doubleForKey(&NSString::from_str(key))
    } else {
        fallback
    }
}

fn load_bool(key: &str, fallback: bool) -> bool {
    if has_key(key) {
        defaults().boolForKey(&NSString::from_str(key))
    } else {
        fallback
    }
}

fn save_f64(key: &str, v: f64) {
    defaults().setDouble_forKey(v, &NSString::from_str(key));
}

fn save_bool(key: &str, v: bool) {
    defaults().setBool_forKey(v, &NSString::from_str(key));
}

impl State {
    pub fn load() -> Self {
        Self {
            drawing: Cell::new(false),
            tool: Cell::new(Tool::Pen),
            color: Cell::new(PRESET_COLORS[0]),
            width: Cell::new(load_f64("width", 4.0)),
            pressure_enabled: Cell::new(load_bool("pressureEnabled", true)),
            fade_enabled: Cell::new(load_bool("fadeEnabled", false)),
            fade_delay: Cell::new(load_f64("fadeDelay", 3.0)),
            board: Cell::new(Board::None),
            magnification: Cell::new(load_f64("magnification", 2.0)),
            lens_size: Cell::new(load_f64("lensSize", 320.0)),
            spotlight_radius: Cell::new(150.0),
            palette_visible: Cell::new(load_bool("paletteVisible", true)),
            hide_palette_from_capture: Cell::new(load_bool("hidePaletteFromCapture", true)),
            stamp: Cell::new(StampKind::Check),
            blur_kind: Cell::new(if load_bool("blurIsGaussian", false) { BlurKind::Blur } else { BlurKind::Mosaic }),
            timer_minutes: Cell::new(load_f64("timerMinutes", 10.0).clamp(1.0, 99.0)),
            cursor_highlight: Cell::new(load_bool("cursorHighlight", false)),
            show_clicks: Cell::new(load_bool("showClicks", false)),
            zoom_scale: Cell::new(load_f64("zoomScale", 2.0).clamp(1.25, 12.0)),
            last_drawing_tool: Cell::new(Tool::Pen),
            tablet_eraser: Cell::new(false),
        }
    }

    pub fn drawing(&self) -> bool {
        self.drawing.get()
    }
    pub fn tool(&self) -> Tool {
        self.tool.get()
    }
    pub fn color(&self) -> Rgba {
        self.color.get()
    }
    pub fn width(&self) -> f64 {
        self.width.get()
    }
    pub fn pressure_enabled(&self) -> bool {
        self.pressure_enabled.get()
    }
    pub fn fade_enabled(&self) -> bool {
        self.fade_enabled.get()
    }
    pub fn fade_delay(&self) -> f64 {
        self.fade_delay.get()
    }
    pub fn board(&self) -> Board {
        self.board.get()
    }
    pub fn magnification(&self) -> f64 {
        self.magnification.get()
    }
    pub fn lens_size(&self) -> f64 {
        self.lens_size.get()
    }
    pub fn spotlight_radius(&self) -> f64 {
        self.spotlight_radius.get()
    }
    pub fn palette_visible(&self) -> bool {
        self.palette_visible.get()
    }
    pub fn hide_palette_from_capture(&self) -> bool {
        self.hide_palette_from_capture.get()
    }

    pub fn stamp(&self) -> StampKind {
        self.stamp.get()
    }
    pub fn blur_kind(&self) -> BlurKind {
        self.blur_kind.get()
    }
    pub fn timer_minutes(&self) -> f64 {
        self.timer_minutes.get()
    }
    pub fn cursor_highlight(&self) -> bool {
        self.cursor_highlight.get()
    }
    pub fn show_clicks(&self) -> bool {
        self.show_clicks.get()
    }
    pub fn zoom_scale(&self) -> f64 {
        self.zoom_scale.get()
    }

    pub fn eraser_radius(&self) -> f64 {
        (self.width() * 2.5).max(10.0)
    }

    // ---- 変更（変更があれば通知する） ----

    pub fn set_drawing(&self, v: bool) {
        if self.drawing.replace(v) != v {
            crate::app::notify(Change::Drawing);
        }
    }

    pub fn set_tool(&self, v: Tool) {
        self.tool.set(v);
        crate::app::notify(Change::Tool);
    }

    pub fn set_color(&self, v: Rgba) {
        if self.color.replace(v) != v {
            crate::app::notify(Change::Color);
        }
    }

    pub fn set_preset_color(&self, index: usize) {
        if let Some(c) = PRESET_COLORS.get(index) {
            self.set_color(*c);
        }
    }

    pub fn set_width(&self, v: f64) {
        let v = v.clamp(1.0, 40.0);
        if self.width.replace(v) != v {
            save_f64("width", v);
            crate::app::notify(Change::Width);
        }
    }

    pub fn set_pressure_enabled(&self, v: bool) {
        self.pressure_enabled.set(v);
        save_bool("pressureEnabled", v);
        crate::app::notify(Change::Pressure);
    }

    pub fn set_fade_enabled(&self, v: bool) {
        self.fade_enabled.set(v);
        save_bool("fadeEnabled", v);
        crate::app::notify(Change::Fade);
    }

    pub fn set_fade_delay(&self, v: f64) {
        self.fade_delay.set(v);
        save_f64("fadeDelay", v);
        crate::app::notify(Change::Fade);
    }

    pub fn set_board(&self, v: Board) {
        if self.board.replace(v) != v {
            crate::app::notify(Change::Board);
        }
    }

    pub fn set_magnification(&self, v: f64) {
        self.magnification.set(v);
        save_f64("magnification", v);
        crate::app::notify(Change::Lens);
    }

    pub fn set_lens_size(&self, v: f64) {
        self.lens_size.set(v);
        save_f64("lensSize", v);
        crate::app::notify(Change::Lens);
    }

    pub fn set_spotlight_radius(&self, v: f64) {
        self.spotlight_radius.set(v);
        crate::app::notify(Change::Spotlight);
    }

    pub fn set_palette_visible(&self, v: bool) {
        self.palette_visible.set(v);
        save_bool("paletteVisible", v);
        crate::app::notify(Change::PaletteVisible);
    }

    pub fn set_hide_palette_from_capture(&self, v: bool) {
        self.hide_palette_from_capture.set(v);
        save_bool("hidePaletteFromCapture", v);
        crate::app::notify(Change::HidePaletteFromCapture);
    }

    pub fn set_stamp(&self, v: StampKind) {
        self.stamp.set(v);
        crate::app::notify(Change::Stamp);
    }

    pub fn set_blur_kind(&self, v: BlurKind) {
        self.blur_kind.set(v);
        save_bool("blurIsGaussian", v == BlurKind::Blur);
        crate::app::notify(Change::BlurKind);
    }

    /// 次のブレイクタイマーの長さを覚える（通知はしない）
    pub fn set_timer_minutes(&self, v: f64) {
        let v = v.round().clamp(1.0, 99.0);
        if self.timer_minutes.replace(v) != v {
            save_f64("timerMinutes", v);
        }
    }

    pub fn set_cursor_highlight(&self, v: bool) {
        self.cursor_highlight.set(v);
        save_bool("cursorHighlight", v);
        crate::app::notify(Change::Pointer);
    }

    pub fn set_show_clicks(&self, v: bool) {
        self.show_clicks.set(v);
        save_bool("showClicks", v);
        crate::app::notify(Change::Pointer);
    }

    /// 次のズームで使う倍率を覚える（通知はしない）
    pub fn set_zoom_scale(&self, v: f64) {
        let v = v.clamp(1.25, 12.0);
        if self.zoom_scale.replace(v) != v {
            save_f64("zoomScale", v);
        }
    }
}
