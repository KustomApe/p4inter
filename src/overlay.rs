//! 各ディスプレイのオーバーレイと描画モードを管理する

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationOptions,
    NSAutoresizingMaskOptions, NSBackingStoreType, NSColor, NSEvent, NSEventMask,
    NSEventModifierFlags, NSPointingDeviceType, NSRunningApplication, NSScreen, NSView, NSWindow,
    NSWindowAnimationBehavior, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
};
use objc2_core_foundation::{CGPoint, CGRect};
use objc2_foundation::{NSNumber, NSObjectProtocol, NSString, NSURL, ns_string};

use crate::app::{self, state};
use crate::blur::BlurView;
use crate::canvas::{self, CanvasView};
use crate::capture::Capturer;
use crate::geom::*;
use crate::keycodes as kc;
use crate::pointer::{self, PointerView};
use crate::state::{Board, Change, Tool};
use crate::zoom::{LensView, ZoomView};

/// オーバーレイ・パレット・アラートの重なり順
pub const OVERLAY_LEVEL: isize = 1000; // NSScreenSaverWindowLevel
pub const PALETTE_LEVEL: isize = OVERLAY_LEVEL + 1;
pub const ALERT_LEVEL: isize = OVERLAY_LEVEL + 2;

define_class!(
    /// 画面全体を覆う透明ウィンドウ
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interOverlayWindow"]
    pub struct OverlayWindow;

    unsafe impl NSObjectProtocol for OverlayWindow {}

    impl OverlayWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key(&self) -> bool {
            true
        }

        #[unsafe(method(canBecomeMainWindow))]
        fn can_become_main(&self) -> bool {
            true
        }
    }
);

impl OverlayWindow {
    pub fn new(mtm: MainThreadMarker, screen: &NSScreen) -> Retained<Self> {
        let frame = screen.frame();
        let this = Self::alloc(mtm).set_ivars(());
        let this: Retained<Self> = unsafe {
            msg_send![super(this),
                initWithContentRect: frame,
                styleMask: NSWindowStyleMask::Borderless,
                backing: NSBackingStoreType::Buffered,
                defer: false]
        };
        this.setFrame_display(frame, false);
        this.setOpaque(false);
        this.setBackgroundColor(Some(&NSColor::clearColor()));
        this.setHasShadow(false);
        this.setLevel(OVERLAY_LEVEL);
        this.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        this.setIgnoresMouseEvents(true);
        this.setAcceptsMouseMovedEvents(true);
        unsafe { this.setReleasedWhenClosed(false) };
        this.setAnimationBehavior(NSWindowAnimationBehavior::None);
        this
    }
}

#[derive(Clone)]
struct ScreenOverlay {
    display_id: u32,
    window: Retained<OverlayWindow>,
    canvas: Retained<CanvasView>,
    zoom: Retained<ZoomView>,
    blur: Retained<BlurView>,
    lens: Retained<LensView>,
    pointer: Retained<PointerView>,
    _capturer: Rc<Capturer>,
}

#[derive(Default)]
struct Controller {
    overlays: RefCell<Vec<ScreenOverlay>>,
    previous_app: RefCell<Option<Retained<NSRunningApplication>>>,
    last_canvas: RefCell<Option<objc2::rc::Weak<CanvasView>>>,
    showing_capture_alert: Cell<bool>,
    monitors: RefCell<Vec<Retained<AnyObject>>>,
}

thread_local! {
    static CONTROLLER: Controller = Controller::default();
}

/// 借用を持ったまま AppKit を呼ばないよう、オーバーレイの一覧は複製して使う
fn overlays() -> Vec<ScreenOverlay> {
    CONTROLLER.with(|c| c.overlays.borrow().clone())
}

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("must be on the main thread")
}

// ---------------------------------------------------------------------------
// 起動・画面構成
// ---------------------------------------------------------------------------

pub fn start() {
    rebuild();

    // ペンタブの消しゴム側（ペンを裏返した時）を検出
    fn proximity(e: &NSEvent) {
        let st = state();
        let eraser = e.isEnteringProximity() && e.pointingDeviceType() == NSPointingDeviceType::Eraser;
        if eraser != st.tablet_eraser.get() {
            st.tablet_eraser.set(eraser);
            refresh_cursors();
        }
    }
    let local = RcBlock::new(|e: NonNull<NSEvent>| -> *mut NSEvent {
        proximity(unsafe { e.as_ref() });
        e.as_ptr()
    });
    let global = RcBlock::new(|e: NonNull<NSEvent>| proximity(unsafe { e.as_ref() }));
    let mut monitors = Vec::new();
    if let Some(m) = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::TabletProximity, &local) } {
        monitors.push(m);
    }
    if let Some(m) = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(NSEventMask::TabletProximity, &global) {
        monitors.push(m);
    }
    CONTROLLER.with(|c| *c.monitors.borrow_mut() = monitors);
}

fn screen_number(screen: &NSScreen) -> Option<u32> {
    let desc = screen.deviceDescription();
    let n = desc.objectForKey(ns_string!("NSScreenNumber"))?;
    Some(n.downcast::<NSNumber>().ok()?.unsignedIntValue())
}

/// ディスプレイ構成が変わったら作り直す（既存の注釈はディスプレイごとに引き継ぐ）
pub fn rebuild() {
    let mtm = mtm();
    let old = CONTROLLER.with(|c| std::mem::take(&mut *c.overlays.borrow_mut()));
    let mut saved: Vec<(u32, Retained<CanvasView>)> = Vec::new();
    for o in old {
        o.zoom.zoom_out(false);
        o.canvas.discard_zoom_annotations();
        o.lens.hide();
        o.blur.sync(&[], ZoomTransform::IDENTITY);
        o.window.orderOut(None);
        o.canvas.removeFromSuperview();
        saved.push((o.display_id, o.canvas));
    }

    let drawing = state().drawing();
    let mut list = Vec::new();
    for screen in NSScreen::screens(mtm).iter() {
        let Some(id) = screen_number(&screen) else { continue };
        let window = OverlayWindow::new(mtm, &screen);
        let size = screen.frame().size;
        let bounds = rect(0.0, 0.0, size.width, size.height);
        let root = NSView::initWithFrame(NSView::alloc(mtm), bounds);
        root.setWantsLayer(true);

        let capturer = Capturer::new(id, screen.backingScaleFactor());
        capturer.set_on_error(Rc::new(capture_failed));

        let zoom = ZoomView::new(mtm, bounds, capturer.clone());
        let blur = BlurView::new(mtm, bounds, capturer.clone());
        let canvas = saved
            .iter()
            .find(|(d, _)| *d == id)
            .map(|(_, c)| c.clone())
            .unwrap_or_else(|| CanvasView::new(mtm, bounds));
        canvas.setFrame(bounds);
        canvas.setWantsLayer(true);
        let lens = LensView::new(mtm, bounds, capturer.clone());
        let pointer = PointerView::new(mtm, bounds);
        let views: [&NSView; 5] = [&zoom, &blur, &canvas, &lens, &pointer];
        for v in views {
            v.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
            root.addSubview(v);
        }
        canvas.attach(&zoom, &blur, &lens);
        let weak = objc2::rc::Weak::from_retained(&canvas);
        zoom.set_on_change(move || {
            if let Some(c) = weak.load() {
                c.redraw();
            }
        });

        window.setContentView(Some(&root));
        canvas.redraw(); // 引き継いだモザイクを新しいビューに反映する
        window.setIgnoresMouseEvents(!drawing);
        window.orderFrontRegardless();
        list.push(ScreenOverlay { display_id: id, window, canvas, zoom, blur, lens, pointer, _capturer: capturer });
    }
    let pointer_views = list.iter().map(|o| o.pointer.clone()).collect();
    CONTROLLER.with(|c| *c.overlays.borrow_mut() = list);
    pointer::set_views(pointer_views);
    if drawing {
        focus_overlay_under_mouse();
    }
}

fn overlay_under_mouse() -> Option<ScreenOverlay> {
    let p = NSEvent::mouseLocation();
    let list = overlays();
    list.iter().find(|o| contains(o.window.frame(), p)).cloned().or_else(|| list.first().cloned())
}

/// スクリーン座標 → そのオーバーレイのビュー座標
fn view_point(o: &ScreenOverlay, p: CGPoint) -> CGPoint {
    let f = o.window.frame();
    pt(p.x - f.origin.x, p.y - f.origin.y)
}

fn overlay_for(canvas: &CanvasView) -> Option<ScreenOverlay> {
    overlays().into_iter().find(|o| canvas::same(&o.canvas, canvas))
}

fn focus_overlay_under_mouse() {
    let Some(o) = overlay_under_mouse() else { return };
    o.window.makeKeyAndOrderFront(None);
    o.window.makeFirstResponder(Some(&o.canvas));
}

pub fn canvas_did_become_active(canvas: &CanvasView) {
    let weak = objc2::rc::Weak::from_retained(&canvas.retain());
    CONTROLLER.with(|c| *c.last_canvas.borrow_mut() = Some(weak));
}

fn target_canvas() -> Option<Retained<CanvasView>> {
    let last = CONTROLLER.with(|c| c.last_canvas.borrow().as_ref().and_then(|w| w.load()));
    if let Some(c) = last {
        if overlay_for(&c).is_some() {
            return Some(c);
        }
    }
    overlay_under_mouse().map(|o| o.canvas)
}

#[allow(deprecated)]
fn activate_self() {
    NSApplication::sharedApplication(mtm()).activateIgnoringOtherApps(true);
}

// ---------------------------------------------------------------------------
// 描画モード
// ---------------------------------------------------------------------------

pub fn toggle_drawing() {
    set_drawing(!state().drawing());
}

pub fn set_drawing(on: bool) {
    let st = state();
    if on == st.drawing() {
        return;
    }
    if on {
        // ブレイクタイマーを表示中なら閉じて、タイマーの前に使っていたアプリを戻り先にする
        if let Some(prev) = crate::timer::dismiss() {
            CONTROLLER.with(|c| *c.previous_app.borrow_mut() = Some(prev));
        }
        let front = NSWorkspace::sharedWorkspace().frontmostApplication();
        if let Some(front) = front {
            if front.processIdentifier() != std::process::id() as i32 {
                CONTROLLER.with(|c| *c.previous_app.borrow_mut() = Some(front));
            }
        }
        st.set_drawing(true);
        for o in overlays() {
            o.window.setIgnoresMouseEvents(false);
            // ライブズーム中なら、その表示のまま書き込めるズームに切り替える
            o.zoom.set_live(false);
        }
        activate_self();
        focus_overlay_under_mouse();
    } else {
        for o in overlays() {
            o.canvas.cancel_interaction();
            if o.zoom.active() {
                o.canvas.discard_zoom_annotations();
                o.zoom.zoom_out(true);
            }
            o.window.setIgnoresMouseEvents(true);
        }
        // 黒板・白板は画面を覆って下のアプリが見えなくなるため、描画モード終了と同時に解除する
        st.set_board(Board::None);
        st.set_drawing(false);
        let prev = CONTROLLER.with(|c| c.previous_app.borrow_mut().take());
        if let Some(app) = prev {
            if !app.isTerminated() {
                app.activateWithOptions(NSApplicationActivationOptions::empty());
            }
        }
    }
    for o in overlays() {
        o.canvas.update_lens();
        o.canvas.redraw();
    }
    refresh_cursors();
}

// ---------------------------------------------------------------------------
// ツール
// ---------------------------------------------------------------------------

pub fn select(tool: Tool) {
    let st = state();
    let was_drawing = st.drawing();
    if tool == Tool::Zoom {
        if let Some(z) = overlays().into_iter().find(|o| o.zoom.active()) {
            zoom_out(&z);
            if !st.drawing() {
                set_drawing(true);
            }
            return;
        }
    }
    if tool == Tool::Magnifier {
        for o in overlays().iter().filter(|o| o.zoom.active()) {
            zoom_out(o);
        }
    }
    if !st.drawing() {
        set_drawing(true);
    }
    if tool.creates_annotation() {
        st.last_drawing_tool.set(tool);
    }
    // スタンプを選んだ状態でもう一度選ぶと、スタンプの種類が変わる
    if was_drawing && tool == Tool::Stamp && st.tool() == Tool::Stamp {
        st.set_stamp(st.stamp().next());
        return;
    }
    // モザイクも同様に、もう一度選ぶとぼかしに切り替わる
    if was_drawing && tool == Tool::Blur && st.tool() == Tool::Blur {
        st.set_blur_kind(st.blur_kind().next());
        return;
    }
    st.set_tool(tool);
}

/// 次に置く番号付きマーカーの番号（すべての画面を通して続き番号にする）
pub fn next_counter_number() -> u32 {
    overlays().iter().map(|o| o.canvas.max_counter_number()).max().unwrap_or(0) + 1
}

fn tool_changed() {
    let tool = state().tool();
    for o in overlays() {
        if tool != Tool::Text {
            o.canvas.commit_text();
        }
        o.canvas.refresh_pointer();
        o.canvas.redraw();
    }
    refresh_cursors();
}

fn refresh_cursors() {
    for o in overlays() {
        o.canvas.refresh_cursor();
    }
}

/// 状態が変わったときに画面へ反映する
pub fn state_changed(change: Change) {
    match change {
        Change::Tool => {
            tool_changed();
            pointer::refresh();
        }
        Change::Color | Change::Width => {
            refresh_cursors();
            pointer::refresh();
        }
        Change::Drawing | Change::Pointer => pointer::refresh(),
        Change::Board | Change::Spotlight => {
            for o in overlays() {
                o.canvas.redraw();
            }
        }
        Change::Lens => {
            for o in overlays() {
                o.canvas.update_lens();
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// ズーム
// ---------------------------------------------------------------------------

pub fn zoom_in(canvas: &CanvasView, r: CGRect) {
    let Some(o) = overlay_for(canvas) else { return };
    for other in overlays() {
        if !canvas::same(&other.canvas, &o.canvas) && other.zoom.active() {
            zoom_out(&other);
        }
    }
    o.lens.hide();
    o.zoom.zoom_in(r);
    // ズーム後はそのまま書き込めるよう描画ツールに戻す
    let st = state();
    st.set_tool(st.last_drawing_tool.get());
}

fn zoom_out(o: &ScreenOverlay) {
    o.canvas.discard_zoom_annotations();
    o.zoom.zoom_out(true);
    o.canvas.refresh_cursor();
    pointer::refresh();
}

fn active_zoom() -> Option<ScreenOverlay> {
    overlays().into_iter().find(|o| o.zoom.active())
}

pub fn live_zoom_active() -> bool {
    overlays().iter().any(|o| o.zoom.is_live())
}

/// グローバルホットキー用：ライブズームの開始／終了。
/// ライブズーム中も下のアプリをそのまま操作でき、表示はカーソルに追従する
pub fn toggle_live_zoom() {
    if let Some(z) = active_zoom() {
        zoom_out(&z);
        return;
    }
    start_live_zoom();
}

fn start_live_zoom() {
    // ライブズームは下のアプリを操作するためのものなので、描画モードは終える
    set_drawing(false);
    let Some(o) = overlay_under_mouse() else { return };
    o.lens.hide();
    o.zoom.zoom_in_live(view_point(&o, NSEvent::mouseLocation()), state().zoom_scale());
    pointer::refresh();
}

/// グローバルホットキー用：ズームの倍率を変える。ズームしていなければ前回の倍率でズームする
pub fn zoom_by(factor: f64) {
    if let Some(o) = active_zoom() {
        if o.zoom.scale() * factor <= 1.05 {
            zoom_out(&o);
        } else {
            o.zoom.adjust_scale(factor, view_point(&o, NSEvent::mouseLocation()));
        }
        return;
    }
    if factor <= 1.0 {
        return;
    }
    if !state().drawing() {
        start_live_zoom();
        return;
    }
    let Some(o) = overlay_under_mouse() else { return };
    let p = view_point(&o, NSEvent::mouseLocation());
    let s = state().zoom_scale();
    let b = o.window.frame().size;
    let (w, h) = (b.width / s, b.height / s);
    zoom_in(&o.canvas, rect(p.x - w / 2.0, p.y - h / 2.0, w, h));
}

/// カーソルが動いたとき（描画モードの外でも呼ばれる）
pub fn pointer_moved(p: CGPoint) {
    let list = overlays();
    let Some(live) = list.iter().find(|o| o.zoom.is_live()) else { return };
    if contains(live.window.frame(), p) {
        live.zoom.follow(view_point(live, p));
        return;
    }
    // 別のディスプレイへ移ったら、そちらでライブズームし直す
    if let Some(other) = list.iter().find(|o| contains(o.window.frame(), p)) {
        live.zoom.zoom_out(false);
        other.lens.hide();
        other.zoom.zoom_in_live(view_point(other, p), state().zoom_scale());
    }
}

/// グローバルホットキー用：ズーム中なら解除、そうでなければ範囲ズームツールへ
pub fn toggle_zoom_tool() {
    if let Some(z) = overlays().into_iter().find(|o| o.zoom.active()) {
        zoom_out(&z);
        return;
    }
    select(Tool::Zoom);
}

fn capture_failed(message: String) {
    for o in overlays() {
        o.lens.hide();
        o.blur.capture_failed();
        o.zoom.zoom_out(false);
        o.canvas.discard_zoom_annotations();
    }
    let st = state();
    if matches!(st.tool(), Tool::Magnifier | Tool::Zoom) {
        st.set_tool(st.last_drawing_tool.get());
    }
    pointer::refresh();
    if CONTROLLER.with(|c| c.showing_capture_alert.replace(true)) {
        return;
    }
    set_drawing(false);

    let alert = NSAlert::new(mtm());
    alert.setMessageText(ns_string!("画面の拡大には「画面収録」の権限が必要です"));
    alert.setInformativeText(&NSString::from_str(&format!(
        "システム設定 › プライバシーとセキュリティ › 画面とシステムオーディオ録音（画面収録）で \
         P4inter を許可してから、アプリを再起動してください。\n\n詳細: {message}"
    )));
    alert.addButtonWithTitle(ns_string!("システム設定を開く"));
    alert.addButtonWithTitle(ns_string!("閉じる"));
    activate_self();
    alert.window().setLevel(ALERT_LEVEL);
    if alert.runModal() == NSAlertFirstButtonReturn {
        let url = NSURL::URLWithString(ns_string!(
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        ));
        if let Some(url) = url {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }
    CONTROLLER.with(|c| c.showing_capture_alert.set(false));
}

// ---------------------------------------------------------------------------
// 編集
// ---------------------------------------------------------------------------

pub fn undo() {
    if let Some(c) = target_canvas() {
        c.undo();
    }
}

pub fn redo() {
    if let Some(c) = target_canvas() {
        c.redo();
    }
}

pub fn clear_all() {
    for o in overlays() {
        o.canvas.clear_all();
    }
}

fn adjust_width(delta: f64) {
    let st = state();
    st.set_width(st.width() + delta);
}

/// アプリ終了時：描画モード・黒板・白板をすべて解除する
pub fn shutdown() {
    set_drawing(false);
    state().set_board(Board::None);
}

// ---------------------------------------------------------------------------
// キーボード（描画モード中）
// ---------------------------------------------------------------------------

fn color_index(code: u16) -> Option<usize> {
    use kc::*;
    Some(match code {
        N1 | KEYPAD1 => 0,
        N2 | KEYPAD2 => 1,
        N3 | KEYPAD3 => 2,
        N4 | KEYPAD4 => 3,
        N5 | KEYPAD5 => 4,
        N6 | KEYPAD6 => 5,
        N7 | KEYPAD7 => 6,
        N8 | KEYPAD8 => 7,
        _ => return None,
    })
}

fn tool_for_key(code: u16) -> Option<Tool> {
    use kc::*;
    Some(match code {
        P => Tool::Pen,
        H => Tool::Highlighter,
        L => Tool::Line,
        A => Tool::Arrow,
        R => Tool::Rectangle,
        O => Tool::Ellipse,
        T => Tool::Text,
        E => Tool::Eraser,
        S => Tool::Spotlight,
        M => Tool::Magnifier,
        G => Tool::Stamp,
        V => Tool::Laser,
        Z => Tool::Zoom,
        N => Tool::Counter,
        U => Tool::Blur,
        D => Tool::Focus,
        _ => return None,
    })
}

/// キー入力を処理したら true（キーは物理的な位置で判定する）
pub fn handle_key(event: &NSEvent, canvas: &CanvasView) -> bool {
    let flags = event.modifierFlags();
    let code = event.keyCode();
    let st = state();

    if flags.contains(NSEventModifierFlags::Command) {
        if code == kc::Z {
            if flags.contains(NSEventModifierFlags::Shift) {
                redo();
            } else {
                undo();
            }
            return true;
        }
        return false;
    }
    if flags.contains(NSEventModifierFlags::Control) || flags.contains(NSEventModifierFlags::Option) {
        return false;
    }

    if let Some(tool) = tool_for_key(code) {
        select(tool);
        return true;
    }
    if let Some(i) = color_index(code) {
        st.set_preset_color(i);
        return true;
    }
    match code {
        kc::ESCAPE => {
            if !canvas.cancel_interaction() {
                if let Some(z) = overlays().into_iter().find(|o| o.zoom.active()) {
                    zoom_out(&z);
                } else {
                    set_drawing(false);
                }
            }
        }
        kc::DELETE | kc::FORWARD_DELETE | kc::X => clear_all(),
        kc::LEFT_BRACKET | kc::MINUS | kc::DOWN_ARROW | kc::KEYPAD_MINUS => adjust_width(-1.0),
        kc::RIGHT_BRACKET | kc::EQUAL | kc::UP_ARROW | kc::KEYPAD_PLUS => adjust_width(1.0),
        kc::F => st.set_fade_enabled(!st.fade_enabled()),
        kc::W => st.set_board(if st.board() == Board::White { Board::None } else { Board::White }),
        kc::B | kc::K => st.set_board(if st.board() == Board::Black { Board::None } else { Board::Black }),
        kc::TAB => app::toggle_palette(),
        _ => return false,
    }
    true
}

