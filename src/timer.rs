//! ブレイクタイマー（ZoomIt のタイマーと同じ使い方）。
//! カーソルのある画面を覆って、残り時間を大きく表示する。

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSAttributedStringNSStringDrawing, NSEvent,
    NSEventModifierFlags, NSFont, NSFontAttributeName, NSFontWeightBold, NSFontWeightMedium,
    NSForegroundColorAttributeName, NSGraphicsContext, NSRunningApplication, NSScreen, NSView,
    NSWorkspace,
};
use objc2_core_graphics::CGContext;
use objc2_foundation::{
    NSAttributedString, NSAttributedStringKey, NSDictionary, NSObjectProtocol, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSString, NSTimer,
};
use objc2_quartz_core::CACurrentMediaTime;

use crate::app::state;
use crate::geom::*;
use crate::keycodes as kc;
use crate::overlay::{self, OverlayWindow};
use crate::state::Rgba;

/// 調整できる最大の時間（秒）
const MAX_SECONDS: f64 = 99.0 * 60.0 + 59.0;

struct Session {
    window: Retained<OverlayWindow>,
    view: Retained<TimerView>,
    tick: Retained<NSTimer>,
    previous_app: Option<Retained<NSRunningApplication>>,
    /// 終了予定の時刻（一時停止中は使わない）
    end: Cell<f64>,
    /// 一時停止中なら、その時点の残り時間
    paused: Cell<Option<f64>>,
    /// 最初から（R）で戻る長さ
    total: Cell<f64>,
}

impl Session {
    fn remaining(&self) -> f64 {
        self.paused.get().unwrap_or_else(|| self.end.get() - CACurrentMediaTime()).max(0.0)
    }

    fn set_remaining(&self, v: f64) {
        let v = v.clamp(0.0, MAX_SECONDS);
        if self.paused.get().is_some() {
            self.paused.set(Some(v));
        } else {
            self.end.set(CACurrentMediaTime() + v);
        }
    }
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&Session) -> R) -> Option<R> {
    SESSION.with(|s| s.borrow().as_ref().map(f))
}

pub fn active() -> bool {
    SESSION.with(|s| s.borrow().is_some())
}

/// グローバルホットキー用：タイマーの開始／終了
pub fn toggle() {
    if active() {
        close();
    } else {
        start();
    }
}

fn start() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    // タイマーは画面を覆うので、描画モードは終えておく
    overlay::set_drawing(false);

    let mouse = NSEvent::mouseLocation();
    let screens = NSScreen::screens(mtm);
    let Some(screen) = screens.iter().find(|s| contains(s.frame(), mouse)).or_else(|| screens.firstObject()) else {
        return;
    };
    let size = screen.frame().size;
    let window = OverlayWindow::new(mtm, &screen);
    window.setIgnoresMouseEvents(false);
    let view = TimerView::new(mtm, rect(0.0, 0.0, size.width, size.height));
    window.setContentView(Some(&view));

    let previous_app = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .filter(|a| a.processIdentifier() != std::process::id() as i32);

    let block = RcBlock::new(|_t: NonNull<NSTimer>| {
        with(|s| s.view.setNeedsDisplay(true));
    });
    let tick = unsafe { NSTimer::timerWithTimeInterval_repeats_block(0.2, true, &block) };
    unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&tick, NSRunLoopCommonModes) };

    let total = state().timer_minutes() * 60.0;
    let session = Session {
        window: window.clone(),
        view: view.clone(),
        tick,
        previous_app,
        end: Cell::new(CACurrentMediaTime() + total),
        paused: Cell::new(None),
        total: Cell::new(total),
    };
    SESSION.with(|s| *s.borrow_mut() = Some(session));

    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    window.makeKeyAndOrderFront(None);
    window.makeFirstResponder(Some(&view));
}

/// タイマーを閉じて、元のアプリに戻る
pub fn close() {
    if let Some(app) = dismiss() {
        if !app.isTerminated() {
            app.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }
}

/// タイマーを閉じる。元のアプリには戻らず、それを返す（描画モードを始めるとき用）
pub fn dismiss() -> Option<Retained<NSRunningApplication>> {
    let session = SESSION.with(|s| s.borrow_mut().take())?;
    session.tick.invalidate();
    session.window.orderOut(None);
    session.previous_app
}

/// 残り時間を変え、次回の長さとしても覚える
fn adjust(delta: f64) {
    with(|s| {
        s.set_remaining(s.remaining() + delta);
        let v = s.remaining();
        s.total.set(v.max(60.0));
        state().set_timer_minutes((v / 60.0).ceil());
        s.view.setNeedsDisplay(true);
    });
}

fn toggle_pause() {
    with(|s| {
        match s.paused.get() {
            Some(rest) => {
                s.paused.set(None);
                s.end.set(CACurrentMediaTime() + rest);
            }
            None => s.paused.set(Some(s.remaining())),
        }
        s.view.setNeedsDisplay(true);
    });
}

fn restart() {
    with(|s| {
        s.paused.set(None);
        s.end.set(CACurrentMediaTime() + s.total.get());
        s.view.setNeedsDisplay(true);
    });
}

fn handle_key(event: &NSEvent) -> bool {
    let flags = event.modifierFlags();
    if flags.intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Control | NSEventModifierFlags::Option) {
        return false;
    }
    match event.keyCode() {
        kc::ESCAPE | kc::RETURN => close(),
        kc::UP_ARROW | kc::RIGHT_ARROW | kc::EQUAL | kc::KEYPAD_PLUS => adjust(60.0),
        kc::DOWN_ARROW | kc::LEFT_ARROW | kc::MINUS | kc::KEYPAD_MINUS => adjust(-60.0),
        kc::SPACE => toggle_pause(),
        kc::R => restart(),
        _ => return false,
    }
    true
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interTimerView"]
    pub struct TimerView;

    unsafe impl NSObjectProtocol for TimerView {}

    impl TimerView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !handle_key(event) {
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            // ホイール 1 目盛りで 1 分（トラックパッドは無視して誤操作を防ぐ）
            if !event.hasPreciseScrollingDeltas() && event.scrollingDeltaY() != 0.0 {
                adjust(60.0f64.copysign(event.scrollingDeltaY()));
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }
    }
);

impl TimerView {
    fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    fn draw(&self) {
        let Some(gc) = NSGraphicsContext::currentContext() else { return };
        let cg = gc.CGContext();
        let c = Some(&*cg);
        let b = self.bounds();
        CGContext::set_fill_color_with_color(c, Some(&Rgba::new(0.06, 0.07, 0.08, 0.9).cg()));
        CGContext::fill_rect(c, b);

        let Some((remaining, paused)) = with(|s| (s.remaining(), s.paused.get().is_some())) else { return };
        let secs = remaining.ceil() as i64;
        let finished = secs <= 0;
        let (w, h) = (b.size.width, b.size.height);
        let unit = w.min(h * 1.6);

        let digits_color = if finished { Rgba::new(1.0, 0.36, 0.32, 1.0) } else { Rgba::WHITE };
        let digits = styled(
            &format!("{:02}:{:02}", secs / 60, secs % 60),
            &NSFont::monospacedDigitSystemFontOfSize_weight(unit * 0.2, unsafe { NSFontWeightBold }),
            digits_color,
        );
        let ds = digits.size();
        let digits_y = h / 2.0 - ds.height / 2.0;
        digits.drawAtPoint(pt((w - ds.width) / 2.0, digits_y));

        let (title, title_color) = if finished {
            ("休憩終了", Rgba::new(1.0, 0.36, 0.32, 1.0))
        } else if paused {
            ("一時停止中", Rgba::new(1.0, 0.84, 0.04, 1.0))
        } else {
            ("休憩中", Rgba::WHITE.with_alpha(0.7))
        };
        let medium = |size: f64| unsafe { NSFont::systemFontOfSize_weight(size, NSFontWeightMedium) };
        let t = styled(title, &medium(unit * 0.035), title_color);
        let ts = t.size();
        t.drawAtPoint(pt((w - ts.width) / 2.0, digits_y + ds.height));

        let hint = styled(
            "↑ ↓ で 1 分ずつ調整　　Space 一時停止　　R 最初から　　Esc 終了",
            &medium(15.0),
            Rgba::WHITE.with_alpha(0.45),
        );
        let hs = hint.size();
        hint.drawAtPoint(pt((w - hs.width) / 2.0, 48.0));
    }
}

fn styled(text: &str, font: &NSFont, color: Rgba) -> Retained<NSAttributedString> {
    let fg = color.ns();
    unsafe {
        let keys: [&NSAttributedStringKey; 2] = [NSFontAttributeName, NSForegroundColorAttributeName];
        let values: [&AnyObject; 2] = [font, &fg];
        let attrs = NSDictionary::from_slices(&keys, &values);
        NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attrs))
    }
}
