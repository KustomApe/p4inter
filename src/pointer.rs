//! カーソルまわりの表示：カーソルの強調、クリックの波紋、レーザーポインター。
//! 描画モードの外でも動くよう、マウスの動きはイベントモニターで受け取る
//! （マウスのイベントだけなので、アクセシビリティの権限は要らない）。

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ptr::{self, NonNull};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventType, NSGraphicsContext, NSView};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGContext, CGLineCap};
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSTimer};
use objc2_quartz_core::CACurrentMediaTime;

use crate::app::state;
use crate::geom::*;
use crate::overlay;
use crate::state::{Rgba, Tool};

/// レーザーの軌跡が消えるまでの秒数
const TRAIL_LIFE: f64 = 0.35;
const RIPPLE_LIFE: f64 = 0.5;
const RIPPLE_MAX_RADIUS: f64 = 42.0;
const HIGHLIGHT_RADIUS: f64 = 30.0;
const HIGHLIGHT_COLOR: Rgba = Rgba::new(1.0, 0.86, 0.18, 1.0);
const LEFT_CLICK_COLOR: Rgba = Rgba::new(1.0, 0.62, 0.1, 1.0);
const RIGHT_CLICK_COLOR: Rgba = Rgba::new(0.2, 0.6, 1.0, 1.0);

struct Ripple {
    p: CGPoint,
    start: f64,
    right: bool,
}

#[derive(Default)]
struct Controller {
    views: RefCell<Vec<Retained<PointerView>>>,
    /// カーソル位置（スクリーン座標）
    pos: Cell<Option<CGPoint>>,
    trail: RefCell<VecDeque<(CGPoint, f64)>>,
    ripples: RefCell<Vec<Ripple>>,
    /// 前回描いた範囲（スクリーン座標）
    drawn: Cell<Option<CGRect>>,
    timer: RefCell<Option<Retained<NSTimer>>>,
    monitors: RefCell<Vec<Retained<AnyObject>>>,
}

thread_local! {
    static CONTROLLER: Controller = Controller::default();
}

define_class!(
    /// オーバーレイの最前面で、カーソルまわりの表示を描くビュー
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interPointerView"]
    pub struct PointerView;

    unsafe impl NSObjectProtocol for PointerView {}

    impl PointerView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            ptr::null_mut()
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }
    }
);

impl PointerView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setWantsLayer(true);
        this
    }

    /// スクリーン座標でのこのビューの左下
    fn screen_origin(&self) -> Option<CGPoint> {
        self.window().map(|w| w.frame().origin)
    }

    fn draw(&self) {
        let Some(gc) = NSGraphicsContext::currentContext() else { return };
        let Some(origin) = self.screen_origin() else { return };
        let cg = gc.CGContext();
        let c = Some(&*cg);
        CGContext::save_g_state(c);
        CGContext::translate_ctm(c, -origin.x, -origin.y);
        CONTROLLER.with(|ctl| {
            let now = CACurrentMediaTime();
            let pos = ctl.pos.get();
            if let Some(p) = pos.filter(|_| highlight_visible()) {
                let r = HIGHLIGHT_RADIUS;
                let circle = rect(p.x - r, p.y - r, r * 2.0, r * 2.0);
                CGContext::set_fill_color_with_color(c, Some(&HIGHLIGHT_COLOR.with_alpha(0.32).cg()));
                CGContext::fill_ellipse_in_rect(c, circle);
                CGContext::set_stroke_color_with_color(c, Some(&HIGHLIGHT_COLOR.with_alpha(0.75).cg()));
                CGContext::set_line_width(c, 2.0);
                CGContext::stroke_ellipse_in_rect(c, inset(circle, 1.0, 1.0));
            }
            for r in ctl.ripples.borrow().iter() {
                let a = ((now - r.start) / RIPPLE_LIFE).clamp(0.0, 1.0);
                let ease = 1.0 - (1.0 - a).powi(3);
                let radius = 8.0 + (RIPPLE_MAX_RADIUS - 8.0) * ease;
                let color = if r.right { RIGHT_CLICK_COLOR } else { LEFT_CLICK_COLOR };
                let circle = rect(r.p.x - radius, r.p.y - radius, radius * 2.0, radius * 2.0);
                CGContext::set_fill_color_with_color(c, Some(&color.with_alpha(0.25 * (1.0 - a)).cg()));
                CGContext::fill_ellipse_in_rect(c, circle);
                CGContext::set_stroke_color_with_color(c, Some(&color.with_alpha(0.95 * (1.0 - a)).cg()));
                CGContext::set_line_width(c, 3.0);
                CGContext::stroke_ellipse_in_rect(c, circle);
            }
            if laser_active() {
                draw_laser(&cg, pos, &ctl.trail.borrow(), now);
            }
        });
        CGContext::restore_g_state(c);
    }
}

fn laser_radius() -> f64 {
    state().width() * 0.8 + 5.0
}

fn draw_laser(ctx: &CGContext, pos: Option<CGPoint>, trail: &VecDeque<(CGPoint, f64)>, now: f64) {
    let c = Some(ctx);
    let color = state().color();
    let r = laser_radius();
    CGContext::set_line_cap(c, CGLineCap::Round);
    // 軌跡：古いほど細く薄く
    for pair in trail.iter().zip(trail.iter().skip(1)) {
        let ((a, _), (b, tb)) = (pair.0, pair.1);
        let life = (1.0 - (now - tb) / TRAIL_LIFE).clamp(0.0, 1.0);
        if life <= 0.0 {
            continue;
        }
        CGContext::set_stroke_color_with_color(c, Some(&color.with_alpha(0.75 * life).cg()));
        CGContext::set_line_width(c, r * 1.6 * life);
        CGContext::move_to_point(c, a.x, a.y);
        CGContext::add_line_to_point(c, b.x, b.y);
        CGContext::stroke_path(c);
    }
    let Some(p) = pos else { return };
    // 光点：色付きの光彩と白い芯
    CGContext::save_g_state(c);
    CGContext::set_shadow_with_color(c, CGSize::new(0.0, 0.0), r * 1.8, Some(&color.cg()));
    CGContext::set_fill_color_with_color(c, Some(&color.cg()));
    CGContext::fill_ellipse_in_rect(c, rect(p.x - r, p.y - r, r * 2.0, r * 2.0));
    CGContext::restore_g_state(c);
    let core = r * 0.45;
    CGContext::set_fill_color_with_color(c, Some(&Rgba::WHITE.with_alpha(0.9).cg()));
    CGContext::fill_ellipse_in_rect(c, rect(p.x - core, p.y - core, core * 2.0, core * 2.0));
}

fn highlight_visible() -> bool {
    let st = state();
    st.cursor_highlight() && !st.drawing()
}

fn laser_active() -> bool {
    let st = state();
    st.drawing() && st.tool() == Tool::Laser && !st.tablet_eraser.get()
}

fn needs_tracking() -> bool {
    let st = state();
    st.cursor_highlight() || st.show_clicks() || laser_active() || overlay::live_zoom_active()
}

/// オーバーレイを作り直したときに、各画面のビューを登録する
pub fn set_views(views: Vec<Retained<PointerView>>) {
    CONTROLLER.with(|c| {
        *c.views.borrow_mut() = views;
        c.drawn.set(None);
    });
    refresh();
}

/// 設定や描画モードが変わったら呼ぶ：イベントの監視を始める／止め、表示を更新する
pub fn refresh() {
    let need = needs_tracking();
    let installed = CONTROLLER.with(|c| !c.monitors.borrow().is_empty());
    if need && !installed {
        install_monitors();
    } else if !need && installed {
        remove_monitors();
    }
    CONTROLLER.with(|c| {
        if need {
            c.pos.set(Some(NSEvent::mouseLocation()));
        }
        if !laser_active() {
            c.trail.borrow_mut().clear();
        }
        if !state().show_clicks() {
            c.ripples.borrow_mut().clear();
        }
    });
    update();
}

fn install_monitors() {
    let mask = NSEventMask::MouseMoved
        | NSEventMask::LeftMouseDragged
        | NSEventMask::RightMouseDragged
        | NSEventMask::OtherMouseDragged
        | NSEventMask::LeftMouseDown
        | NSEventMask::RightMouseDown
        | NSEventMask::OtherMouseDown;
    let local = RcBlock::new(|e: NonNull<NSEvent>| -> *mut NSEvent {
        on_event(unsafe { e.as_ref() });
        e.as_ptr()
    });
    let global = RcBlock::new(|e: NonNull<NSEvent>| on_event(unsafe { e.as_ref() }));
    let mut monitors = Vec::new();
    if let Some(m) = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &local) } {
        monitors.push(m);
    }
    if let Some(m) = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &global) {
        monitors.push(m);
    }
    CONTROLLER.with(|c| *c.monitors.borrow_mut() = monitors);
}

fn remove_monitors() {
    let monitors = CONTROLLER.with(|c| std::mem::take(&mut *c.monitors.borrow_mut()));
    for m in monitors {
        unsafe { NSEvent::removeMonitor(&m) };
    }
    CONTROLLER.with(|c| c.pos.set(None));
}

fn on_event(e: &NSEvent) {
    let p = NSEvent::mouseLocation();
    let now = CACurrentMediaTime();
    let st = state();
    CONTROLLER.with(|c| {
        c.pos.set(Some(p));
        if laser_active() {
            c.trail.borrow_mut().push_back((p, now));
        }
        let kind = e.r#type();
        let down = matches!(kind, NSEventType::LeftMouseDown | NSEventType::RightMouseDown | NSEventType::OtherMouseDown);
        // 描画モード中のクリックは書き込みなので、波紋は出さない
        if down && st.show_clicks() && !st.drawing() {
            c.ripples.borrow_mut().push(Ripple { p, start: now, right: kind != NSEventType::LeftMouseDown });
        }
    });
    overlay::pointer_moved(p);
    update();
}

/// 今描くべき範囲（スクリーン座標）
fn current_extent(c: &Controller) -> Option<CGRect> {
    let mut out: Option<CGRect> = None;
    let mut add = |r: CGRect| out = Some(out.map_or(r, |o| union(o, r)));
    let pos = c.pos.get();
    if let Some(p) = pos.filter(|_| highlight_visible()) {
        let r = HIGHLIGHT_RADIUS + 2.0;
        add(rect(p.x - r, p.y - r, r * 2.0, r * 2.0));
    }
    for rp in c.ripples.borrow().iter() {
        let r = RIPPLE_MAX_RADIUS + 3.0;
        add(rect(rp.p.x - r, rp.p.y - r, r * 2.0, r * 2.0));
    }
    if laser_active() {
        let r = laser_radius() * 3.0 + 4.0;
        for (p, _) in c.trail.borrow().iter().chain(pos.map(|p| (p, 0.0)).iter()) {
            add(rect(p.x - r, p.y - r, r * 2.0, r * 2.0));
        }
    }
    out
}

/// 変化した範囲を描き直し、アニメーションが続くならタイマーを動かす
fn update() {
    let now = CACurrentMediaTime();
    let (dirty, views, animating) = CONTROLLER.with(|c| {
        c.trail.borrow_mut().retain(|(_, t)| now - t < TRAIL_LIFE);
        c.ripples.borrow_mut().retain(|r| now - r.start < RIPPLE_LIFE);
        let extent = current_extent(c);
        let dirty = match (c.drawn.replace(extent), extent) {
            (Some(a), Some(b)) => Some(union(a, b)),
            (a, b) => a.or(b),
        };
        let animating = !c.trail.borrow().is_empty() || !c.ripples.borrow().is_empty();
        (dirty, c.views.borrow().clone(), animating)
    });
    if let Some(d) = dirty {
        for v in &views {
            let Some(o) = v.screen_origin() else { continue };
            let local = rect(min_x(d) - o.x, min_y(d) - o.y, d.size.width, d.size.height);
            if intersects(local, v.bounds()) {
                v.setNeedsDisplayInRect(inset(local, -4.0, -4.0));
            }
        }
    }
    set_animating(animating);
}

fn set_animating(on: bool) {
    let running = CONTROLLER.with(|c| c.timer.borrow().is_some());
    if on == running {
        return;
    }
    if on {
        let block = RcBlock::new(|_t: NonNull<NSTimer>| update());
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(1.0 / 60.0, true, &block) };
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        CONTROLLER.with(|c| *c.timer.borrow_mut() = Some(timer));
    } else if let Some(t) = CONTROLLER.with(|c| c.timer.borrow_mut().take()) {
        t.invalidate();
    }
}
