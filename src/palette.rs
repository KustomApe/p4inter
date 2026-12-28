//! 常に最前面に浮かぶツールパレット

use std::cell::RefCell;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBackingStoreType, NSBezelStyle, NSBezierPath, NSButton, NSColor, NSColorWell,
    NSControlSize, NSFont, NSFontWeightMedium, NSFontWeightSemibold, NSImage,
    NSImageSymbolConfiguration, NSPanel, NSScreen, NSSegmentSwitchTracking,
    NSSegmentedControl, NSSlider, NSTextAlignment, NSTextField, NSView, NSWindowCollectionBehavior,
    NSWindowSharingType, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGSize};
use objc2_foundation::{NSArray, NSObjectProtocol, NSRect, NSString, ns_string};

use crate::app::state;
use crate::geom::*;
use crate::overlay::{self, PALETTE_LEVEL};
use crate::state::{BlurKind, Board, PRESET_COLORS, Rgba, StampKind, Tool};

const WIDTH: f64 = 236.0;
const PAD: f64 = 14.0;
const INNER: f64 = WIDTH - PAD * 2.0;
const AUTOSAVE: &str = "P4interPalette";

define_class!(
    /// 上から順に並べやすいよう、座標系を上下反転したビュー
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interFlippedView"]
    pub struct FlippedView;

    unsafe impl NSObjectProtocol for FlippedView {}

    impl FlippedView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

define_class!(
    #[unsafe(super(NSPanel))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interPalettePanel"]
    pub struct PalettePanel;

    unsafe impl NSObjectProtocol for PalettePanel {}

    impl PalettePanel {
        /// タイトルバーの閉じるボタンで閉じたときも「非表示」として記録する
        #[unsafe(method(close))]
        fn close(&self) {
            let _: () = unsafe { msg_send![super(self), close] };
            if state().palette_visible() {
                state().set_palette_visible(false);
            }
        }
    }
);

define_class!(
    /// パレットの各コントロールのアクションを受け取る
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interPaletteTarget"]
    pub struct PaletteTarget;

    unsafe impl NSObjectProtocol for PaletteTarget {}

    impl PaletteTarget {
        #[unsafe(method(toggleDrawing:))]
        fn toggle_drawing(&self, _sender: Option<&AnyObject>) {
            overlay::toggle_drawing();
        }

        #[unsafe(method(selectTool:))]
        fn select_tool(&self, sender: &NSButton) {
            if let Some(t) = Tool::ALL.get(sender.tag() as usize) {
                overlay::select(*t);
            }
        }

        #[unsafe(method(selectColor:))]
        fn select_color(&self, sender: &NSButton) {
            state().set_preset_color(sender.tag() as usize);
        }

        #[unsafe(method(colorWellChanged:))]
        fn color_well_changed(&self, sender: &NSColorWell) {
            if let Some(c) = Rgba::from_ns(&sender.color()) {
                state().set_color(c.with_alpha(1.0));
            }
        }

        #[unsafe(method(widthChanged:))]
        fn width_changed(&self, sender: &NSSlider) {
            state().set_width(sender.doubleValue());
        }

        #[unsafe(method(pressureToggled:))]
        fn pressure_toggled(&self, sender: &NSButton) {
            state().set_pressure_enabled(sender.state() != 0);
        }

        #[unsafe(method(fadeToggled:))]
        fn fade_toggled(&self, sender: &NSButton) {
            state().set_fade_enabled(sender.state() != 0);
        }

        #[unsafe(method(fadeDelayChanged:))]
        fn fade_delay_changed(&self, sender: &NSSlider) {
            state().set_fade_delay((sender.doubleValue() * 2.0).round() / 2.0);
        }

        #[unsafe(method(boardChanged:))]
        fn board_changed(&self, sender: &NSSegmentedControl) {
            if let Some(b) = Board::ALL.get(sender.selectedSegment() as usize) {
                state().set_board(*b);
            }
        }

        #[unsafe(method(stampChanged:))]
        fn stamp_changed(&self, sender: &NSSegmentedControl) {
            if let Some(k) = StampKind::ALL.get(sender.selectedSegment() as usize) {
                state().set_stamp(*k);
            }
        }

        #[unsafe(method(blurKindChanged:))]
        fn blur_kind_changed(&self, sender: &NSSegmentedControl) {
            if let Some(k) = BlurKind::ALL.get(sender.selectedSegment() as usize) {
                state().set_blur_kind(*k);
            }
        }

        #[unsafe(method(breakTimer:))]
        fn break_timer(&self, _sender: Option<&AnyObject>) {
            crate::timer::toggle();
        }

        #[unsafe(method(cursorHighlightToggled:))]
        fn cursor_highlight_toggled(&self, sender: &NSButton) {
            state().set_cursor_highlight(sender.state() != 0);
        }

        #[unsafe(method(showClicksToggled:))]
        fn show_clicks_toggled(&self, sender: &NSButton) {
            state().set_show_clicks(sender.state() != 0);
        }

        #[unsafe(method(liveZoom:))]
        fn live_zoom(&self, _sender: Option<&AnyObject>) {
            overlay::toggle_live_zoom();
        }

        #[unsafe(method(undo:))]
        fn undo(&self, _sender: Option<&AnyObject>) {
            overlay::undo();
        }

        #[unsafe(method(clearAll:))]
        fn clear_all(&self, _sender: Option<&AnyObject>) {
            overlay::clear_all();
        }

        #[unsafe(method(hideFromCaptureToggled:))]
        fn hide_from_capture_toggled(&self, sender: &NSButton) {
            state().set_hide_palette_from_capture(sender.state() != 0);
        }

        #[unsafe(method(hidePalette:))]
        fn hide_palette(&self, _sender: Option<&AnyObject>) {
            state().set_palette_visible(false);
        }
    }
);

struct Palette {
    panel: Retained<PalettePanel>,
    _target: Retained<PaletteTarget>,
    content: Retained<FlippedView>,
    draw_button: Retained<NSButton>,
    tool_buttons: Vec<Retained<NSButton>>,
    color_buttons: Vec<Retained<NSButton>>,
    color_well: Retained<NSColorWell>,
    width_slider: Retained<NSSlider>,
    width_label: Retained<NSTextField>,
    pressure_check: Retained<NSButton>,
    fade_check: Retained<NSButton>,
    fade_slider: Retained<NSSlider>,
    fade_label: Retained<NSTextField>,
    board_control: Retained<NSSegmentedControl>,
    stamp_control: Retained<NSSegmentedControl>,
    blur_control: Retained<NSSegmentedControl>,
    cursor_check: Retained<NSButton>,
    clicks_check: Retained<NSButton>,
    hide_capture_check: Retained<NSButton>,
    /// 上から順に並べる行
    rows: Vec<Row>,
}

/// パレットの1行（高さと、その行に置くビューと横位置）
struct Row {
    height: f64,
    gap: f64,
    items: Vec<(Retained<NSView>, f64, f64)>, // (view, x, width)
    /// 条件付きで表示する行（None なら常に表示）
    when: Option<fn() -> bool>,
}

impl Row {
    fn visible(&self) -> bool {
        self.when.is_none_or(|f| f())
    }
}

fn fade_on() -> bool {
    state().fade_enabled()
}

fn stamp_selected() -> bool {
    let st = state();
    st.drawing() && st.tool() == Tool::Stamp
}

fn blur_selected() -> bool {
    let st = state();
    st.drawing() && st.tool() == Tool::Blur
}

thread_local! {
    static PALETTE: RefCell<Option<Palette>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&Palette) -> R) -> Option<R> {
    PALETTE.with(|p| p.borrow().as_ref().map(f))
}

fn symbol(name: &str, size: f64) -> Option<Retained<NSImage>> {
    let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?;
    let config = unsafe { NSImageSymbolConfiguration::configurationWithPointSize_weight(size, NSFontWeightMedium) };
    img.imageWithSymbolConfiguration(&config)
}

fn label(mtm: MainThreadMarker, text: &str, font: &NSFont, color: &NSColor) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(font));
    l.setTextColor(Some(color));
    l
}

fn section(mtm: MainThreadMarker, text: &str) -> Retained<NSTextField> {
    let font = unsafe { NSFont::systemFontOfSize_weight(11.0, NSFontWeightSemibold) };
    label(mtm, text, &font, &NSColor::secondaryLabelColor())
}

fn as_view<T: AsRef<NSView>>(v: &T) -> Retained<NSView> {
    v.as_ref().retain()
}

use objc2::Message;

fn swatch_image(color: Rgba, selected: bool) -> Retained<NSImage> {
    let block = RcBlock::new(move |r: NSRect| -> Bool {
        let inner = inset(r, 2.0, 2.0);
        let circle = NSBezierPath::bezierPathWithOvalInRect(inner);
        color.ns().setFill();
        circle.fill();
        NSColor::labelColor().colorWithAlphaComponent(0.35).setStroke();
        circle.setLineWidth(1.0);
        circle.stroke();
        if selected {
            let ring = NSBezierPath::bezierPathWithOvalInRect(inset(r, 1.0, 1.0));
            NSColor::controlAccentColor().setStroke();
            ring.setLineWidth(2.0);
            ring.stroke();
        }
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(CGSize::new(24.0, 24.0), false, &block)
}

/// パレットを作る（前回の表示／非表示の状態で復元される）
pub fn create(mtm: MainThreadMarker) {
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::UtilityWindow
        | NSWindowStyleMask::NonactivatingPanel
        | NSWindowStyleMask::HUDWindow;
    let panel = PalettePanel::alloc(mtm).set_ivars(());
    let panel: Retained<PalettePanel> = unsafe {
        msg_send![super(panel),
            initWithContentRect: rect(0.0, 0.0, WIDTH, 520.0),
            styleMask: style,
            backing: NSBackingStoreType::Buffered,
            defer: false]
    };
    panel.setTitle(ns_string!("P4inter"));
    panel.setFloatingPanel(true);
    panel.setLevel(PALETTE_LEVEL);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    panel.setHidesOnDeactivate(false);
    panel.setBecomesKeyOnlyIfNeeded(true);
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setMovableByWindowBackground(true);

    let target: Retained<PaletteTarget> = unsafe { msg_send![super(PaletteTarget::alloc(mtm).set_ivars(())), init] };
    let t: &AnyObject = &target;
    let content: Retained<FlippedView> =
        unsafe { msg_send![super(FlippedView::alloc(mtm).set_ivars(())), initWithFrame: rect(0.0, 0.0, WIDTH, 520.0)] };

    let button = |title: &str, image: &str, action: Sel| -> Retained<NSButton> {
        let b = unsafe {
            NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(t), Some(action), mtm)
        };
        if let Some(img) = symbol(image, 13.0) {
            b.setImage(Some(&img));
            b.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeading);
        }
        b
    };
    let checkbox = |title: &str, action: Sel| -> Retained<NSButton> {
        unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(title), Some(t), Some(action), mtm) }
    };
    let small = NSFont::systemFontOfSize(11.0);
    let mono = NSFont::monospacedDigitSystemFontOfSize_weight(13.0, unsafe { objc2_app_kit::NSFontWeightRegular });

    // 描画モードの開始／終了
    let draw_button = button("描画モードを開始", "pencil.tip.crop.circle", sel!(toggleDrawing:));
    draw_button.setBezelStyle(NSBezelStyle::Push);
    draw_button.setControlSize(NSControlSize::Large);
    draw_button.setToolTip(Some(ns_string!("⌃⌥D")));

    // ツール
    let tool_buttons: Vec<_> = Tool::ALL
        .iter()
        .enumerate()
        .map(|(i, tool)| {
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(ns_string!(""), Some(t), Some(sel!(selectTool:)), mtm)
            };
            b.setTag(i as isize);
            b.setBordered(false);
            if let Some(img) = symbol(tool.symbol(), 15.0) {
                b.setImage(Some(&img));
            }
            b.setWantsLayer(true);
            if let Some(l) = b.layer() {
                l.setCornerRadius(7.0);
            }
            b.setToolTip(Some(&NSString::from_str(&format!("{}（{}）", tool.title(), tool.key()))));
            b
        })
        .collect();

    // 色
    let color_buttons: Vec<_> = PRESET_COLORS
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(ns_string!(""), Some(t), Some(sel!(selectColor:)), mtm)
            };
            b.setTag(i as isize);
            b.setBordered(false);
            b.setToolTip(Some(&NSString::from_str(&format!("{}", i + 1))));
            b
        })
        .collect();
    let color_well = NSColorWell::new(mtm);
    unsafe {
        color_well.setTarget(Some(t));
        color_well.setAction(Some(sel!(colorWellChanged:)));
    }
    let other_color = label(mtm, "その他の色", &small, &NSColor::labelColor());

    // 太さ
    let width_slider = unsafe {
        NSSlider::sliderWithValue_minValue_maxValue_target_action(4.0, 1.0, 40.0, Some(t), Some(sel!(widthChanged:)), mtm)
    };
    let width_label = label(mtm, "4", &mono, &NSColor::labelColor());
    width_label.setAlignment(NSTextAlignment::Right);

    let pressure_check = checkbox("筆圧で太さを変える", sel!(pressureToggled:));
    let fade_check = checkbox("一定時間で自動消去", sel!(fadeToggled:));
    let fade_slider = unsafe {
        NSSlider::sliderWithValue_minValue_maxValue_target_action(3.0, 1.0, 10.0, Some(t), Some(sel!(fadeDelayChanged:)), mtm)
    };
    let fade_label = label(mtm, "3.0秒", &mono, &NSColor::labelColor());
    fade_label.setAlignment(NSTextAlignment::Right);

    // 背景
    let titles: Vec<Retained<NSString>> = Board::ALL.iter().map(|b| NSString::from_str(b.title())).collect();
    let board_control = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &NSArray::from_retained_slice(&titles),
            NSSegmentSwitchTracking::SelectOne,
            Some(t),
            Some(sel!(boardChanged:)),
            mtm,
        )
    };

    let stamp_titles: Vec<Retained<NSString>> =
        StampKind::ALL.iter().map(|k| NSString::from_str(k.title())).collect();
    let stamp_control = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &NSArray::from_retained_slice(&stamp_titles),
            NSSegmentSwitchTracking::SelectOne,
            Some(t),
            Some(sel!(stampChanged:)),
            mtm,
        )
    };
    stamp_control.setToolTip(Some(ns_string!("G を押すたびに切り替わります")));

    let blur_titles: Vec<Retained<NSString>> = BlurKind::ALL.iter().map(|k| NSString::from_str(k.title())).collect();
    let blur_control = unsafe {
        NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
            &NSArray::from_retained_slice(&blur_titles),
            NSSegmentSwitchTracking::SelectOne,
            Some(t),
            Some(sel!(blurKindChanged:)),
            mtm,
        )
    };
    blur_control.setToolTip(Some(ns_string!("U を押すたびに切り替わります。隠すには「画面収録」の権限が必要です")));

    let cursor_check = checkbox("カーソルを強調", sel!(cursorHighlightToggled:));
    cursor_check.setToolTip(Some(ns_string!("⌃⌥C")));
    let clicks_check = checkbox("クリックを表示", sel!(showClicksToggled:));
    let live_button = button("ライブズーム", "plus.magnifyingglass", sel!(liveZoom:));
    live_button.setToolTip(Some(ns_string!("⌃⌥L：ズームしたまま下のアプリを操作できます。⌃⌥↑↓ で倍率")));
    let timer_button = button("タイマー", "timer", sel!(breakTimer:));
    timer_button.setToolTip(Some(ns_string!("⌃⌥T：ブレイクタイマー。↑↓ で 1 分ずつ調整、Esc で終了")));

    let undo_button = button("元に戻す", "arrow.uturn.backward", sel!(undo:));
    let clear_button = button("全消去", "trash", sel!(clearAll:));
    clear_button.setContentTintColor(Some(&NSColor::systemRedColor()));

    let hide_capture_check = checkbox("パレットを録画に映さない", sel!(hideFromCaptureToggled:));
    hide_capture_check.setFont(Some(&small));

    let hide_button = button("パレットを隠す", "eye.slash", sel!(hidePalette:));
    hide_button.setToolTip(Some(ns_string!("⌃⌥P またはメニューバーのアイコンから再表示できます")));
    let hint = label(mtm, "⌃⌥P で再表示", &NSFont::systemFontOfSize(10.0), &NSColor::secondaryLabelColor());
    hint.setAlignment(NSTextAlignment::Right);

    // ---- 行の構成 ----
    let mut rows = Vec::new();
    let row = |height: f64, gap: f64, items: Vec<(Retained<NSView>, f64, f64)>| Row { height, gap, items, when: None };

    rows.push(row(32.0, 0.0, vec![(as_view(&draw_button), 0.0, INNER)]));
    rows.push(row(14.0, 12.0, vec![(as_view(&section(mtm, "ツール")), 0.0, INNER)]));
    let grid_w = 4.0 * 44.0 + 3.0 * 6.0;
    let grid_x = (INNER - grid_w) / 2.0;
    for chunk in tool_buttons.chunks(4).enumerate() {
        let (r, buttons) = chunk;
        let items = buttons
            .iter()
            .enumerate()
            .map(|(i, b)| (as_view(b), grid_x + i as f64 * 50.0, 44.0))
            .collect();
        rows.push(row(34.0, if r == 0 { 8.0 } else { 6.0 }, items));
    }
    rows.push(Row { height: 24.0, gap: 8.0, items: vec![(as_view(&stamp_control), 0.0, INNER)], when: Some(stamp_selected) });
    rows.push(Row { height: 24.0, gap: 8.0, items: vec![(as_view(&blur_control), 0.0, INNER)], when: Some(blur_selected) });
    rows.push(row(14.0, 12.0, vec![(as_view(&section(mtm, "色")), 0.0, INNER)]));
    let sw_x = (INNER - (8.0 * 24.0 + 7.0 * 2.0)) / 2.0;
    rows.push(row(
        24.0,
        8.0,
        color_buttons.iter().enumerate().map(|(i, b)| (as_view(b), sw_x + i as f64 * 26.0, 24.0)).collect(),
    ));
    rows.push(row(24.0, 8.0, vec![(as_view(&other_color), 0.0, 120.0), (as_view(&color_well), INNER - 44.0, 44.0)]));
    rows.push(row(14.0, 12.0, vec![(as_view(&section(mtm, "太さ")), 0.0, INNER)]));
    rows.push(row(22.0, 6.0, vec![(as_view(&width_slider), 0.0, INNER - 32.0), (as_view(&width_label), INNER - 28.0, 28.0)]));
    rows.push(row(18.0, 10.0, vec![(as_view(&pressure_check), 0.0, INNER)]));
    rows.push(row(18.0, 8.0, vec![(as_view(&fade_check), 0.0, INNER)]));
    rows.push(Row {
        height: 22.0,
        gap: 6.0,
        items: vec![(as_view(&fade_slider), 0.0, INNER - 50.0), (as_view(&fade_label), INNER - 46.0, 46.0)],
        when: Some(fade_on),
    });
    rows.push(row(14.0, 12.0, vec![(as_view(&section(mtm, "背景")), 0.0, INNER)]));
    rows.push(row(24.0, 8.0, vec![(as_view(&board_control), 0.0, INNER)]));
    rows.push(row(14.0, 12.0, vec![(as_view(&section(mtm, "ポインター・ズーム")), 0.0, INNER)]));
    rows.push(row(18.0, 8.0, vec![(as_view(&cursor_check), 0.0, INNER)]));
    rows.push(row(18.0, 6.0, vec![(as_view(&clicks_check), 0.0, INNER)]));
    rows.push(row(28.0, 8.0, vec![(as_view(&live_button), 0.0, 124.0), (as_view(&timer_button), INNER - 76.0, 76.0)]));
    rows.push(row(28.0, 12.0, vec![(as_view(&undo_button), 0.0, 100.0), (as_view(&clear_button), INNER - 88.0, 88.0)]));
    rows.push(row(18.0, 10.0, vec![(as_view(&hide_capture_check), 0.0, INNER)]));
    rows.push(row(28.0, 8.0, vec![(as_view(&hide_button), 0.0, 124.0), (as_view(&hint), 124.0, INNER - 124.0)]));

    for r in &rows {
        for (v, _, _) in &r.items {
            content.addSubview(v);
        }
    }
    panel.setContentView(Some(&content));

    let palette = Palette {
        panel: panel.clone(),
        _target: target,
        content,
        draw_button,
        tool_buttons,
        color_buttons,
        color_well,
        width_slider,
        width_label,
        pressure_check,
        fade_check,
        fade_slider,
        fade_label,
        board_control,
        stamp_control,
        blur_control,
        cursor_check,
        clicks_check,
        hide_capture_check,
        rows,
    };
    PALETTE.with(|p| *p.borrow_mut() = Some(palette));

    refresh();
    let name = NSString::from_str(AUTOSAVE);
    if !panel.setFrameUsingName(&name) {
        if let Some(screen) = NSScreen::mainScreen(mtm) {
            let vf = screen.visibleFrame();
            let f = panel.frame();
            panel.setFrameTopLeftPoint(CGPoint::new(max_x(vf) - f.size.width - 24.0, max_y(vf) - 24.0));
        }
    }
    layout(); // 保存されていた大きさではなく、今の内容に合わせる
    panel.setFrameAutosaveName(&name);
    apply_sharing();
    apply_visibility();
}

/// 行を上から並べ、パレットの高さを内容に合わせる（左上の位置は保つ）
fn layout() {
    with(|p| {
        let mut y = PAD;
        for r in &p.rows {
            let visible = r.visible();
            for (v, _, _) in &r.items {
                v.setHidden(!visible);
            }
            if !visible {
                continue;
            }
            y += r.gap;
            for (v, x, w) in &r.items {
                // ラベルなどは行の高さの中で縦中央に置く
                let h = v.fittingSize().height.max(1.0).min(r.height);
                v.setFrame(rect(PAD + x, y + (r.height - h) / 2.0, *w, h));
            }
            y += r.height;
        }
        let height = y + PAD;
        let old = p.panel.frame();
        let top = max_y(old);
        p.content.setFrameSize(CGSize::new(WIDTH, height));
        let frame = p.panel.frameRectForContentRect(rect(0.0, 0.0, WIDTH, height));
        p.panel.setFrame_display(rect(old.origin.x, top - frame.size.height, frame.size.width, frame.size.height), true);
    });
}

/// 状態をコントロールに反映する
pub fn refresh() {
    let relayout = with(|p| {
        let st = state();
        let drawing = st.drawing();
        p.draw_button.setTitle(&NSString::from_str(if drawing { "描画モードを終了" } else { "描画モードを開始" }));
        if let Some(img) = symbol(if drawing { "stop.circle.fill" } else { "pencil.tip.crop.circle" }, 13.0) {
            p.draw_button.setImage(Some(&img));
        }
        p.draw_button.setBezelColor(Some(&*if drawing {
            NSColor::systemRedColor()
        } else {
            NSColor::controlAccentColor()
        }));

        for (i, b) in p.tool_buttons.iter().enumerate() {
            let selected = drawing && st.tool() == Tool::ALL[i];
            if let Some(l) = b.layer() {
                let bg = if selected {
                    NSColor::controlAccentColor()
                } else {
                    NSColor::labelColor().colorWithAlphaComponent(0.08)
                };
                l.setBackgroundColor(Some(&bg.CGColor()));
            }
            b.setContentTintColor(Some(&*if selected { NSColor::whiteColor() } else { NSColor::labelColor() }));
        }

        let color = st.color();
        for (i, b) in p.color_buttons.iter().enumerate() {
            b.setImage(Some(&swatch_image(PRESET_COLORS[i], color.same_rgb(PRESET_COLORS[i]))));
        }
        p.color_well.setColor(&color.ns());

        p.width_slider.setDoubleValue(st.width());
        p.width_label.setStringValue(&NSString::from_str(&format!("{}", st.width().round() as i64)));
        p.pressure_check.setState(st.pressure_enabled() as isize);
        p.fade_check.setState(st.fade_enabled() as isize);
        p.fade_slider.setDoubleValue(st.fade_delay());
        p.fade_label.setStringValue(&NSString::from_str(&format!("{:.1}秒", st.fade_delay())));
        let board = Board::ALL.iter().position(|b| *b == st.board()).unwrap_or(0);
        p.board_control.setSelectedSegment(board as isize);
        p.hide_capture_check.setState(st.hide_palette_from_capture() as isize);
        let stamp = StampKind::ALL.iter().position(|k| *k == st.stamp()).unwrap_or(0);
        p.stamp_control.setSelectedSegment(stamp as isize);
        let blur = BlurKind::ALL.iter().position(|k| *k == st.blur_kind()).unwrap_or(0);
        p.blur_control.setSelectedSegment(blur as isize);
        p.cursor_check.setState(st.cursor_highlight() as isize);
        p.clicks_check.setState(st.show_clicks() as isize);

        // 条件付きの行（自動消去の秒数、スタンプの種類）の表示が変わったら並べ直す
        p.rows.iter().any(|r| r.when.is_some() && r.items.first().is_some_and(|(v, _, _)| v.isHidden() == r.visible()))
    });
    if relayout == Some(true) {
        layout();
    }
}

pub fn apply_sharing() {
    with(|p| {
        p.panel.setSharingType(if state().hide_palette_from_capture() {
            NSWindowSharingType::None
        } else {
            NSWindowSharingType::ReadOnly
        });
    });
}

/// 表示／非表示は State::palette_visible に従う
pub fn apply_visibility() {
    with(|p| {
        if state().palette_visible() {
            p.panel.orderFrontRegardless();
        } else {
            p.panel.orderOut(None);
        }
    });
}

pub fn is_visible() -> bool {
    with(|p| p.panel.isVisible()).unwrap_or(false)
}

pub fn toggle() {
    state().set_palette_visible(!is_visible());
}
