//! 範囲ズームと拡大鏡

use std::cell::{Cell, RefCell};
use std::ptr::{self, NonNull};
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::NSView;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGPath;
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSTimer};
use objc2_quartz_core::{CACurrentMediaTime, CALayer, CATransaction, kCAGravityResize};

use crate::capture::Capturer;
use crate::geom::*;
use crate::state::Rgba;

/// レイヤーの暗黙のアニメーションを切って変更する
pub fn without_animation(f: impl FnOnce()) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    f();
    CATransaction::commit();
}

fn new_layer() -> Retained<CALayer> {
    let l = CALayer::new();
    unsafe { l.setContentsGravity(kCAGravityResize) };
    l
}

fn set_contents(layer: &CALayer, contents: Option<&AnyObject>) {
    without_animation(|| unsafe { layer.setContents(contents) });
}

fn view_key(v: &NSView) -> usize {
    v as *const NSView as usize
}

// ---------------------------------------------------------------------------
// 範囲ズーム
// ---------------------------------------------------------------------------

pub struct ZoomIvars {
    capturer: Rc<Capturer>,
    image_layer: Retained<CALayer>,
    /// ズーム中（ズームイン/アウトのアニメーション中も含む）
    active: Cell<bool>,
    scale: Cell<f64>,
    origin: Cell<CGPoint>,
    on_change: RefCell<Option<Box<dyn Fn()>>>,
    has_frame: Cell<bool>,
    pending_target: Cell<Option<CGRect>>,
    anim_timer: RefCell<Option<Retained<NSTimer>>>,
    anim_from: Cell<CGRect>,
    anim_to: Cell<CGRect>,
    anim_start: Cell<f64>,
    anim_completion: RefCell<Option<Box<dyn FnOnce()>>>,
    /// ライブズーム中（下のアプリを操作でき、表示がカーソルに追従する）
    live: Cell<bool>,
    /// 画面の端での自動パン用のカーソル位置（ビュー座標）
    edge_pointer: Cell<Option<CGPoint>>,
    edge_timer: RefCell<Option<Retained<NSTimer>>>,
    edge_last: Cell<f64>,
}

const ANIM_DURATION: f64 = 0.35;
/// 自動パンが始まる、画面の端からの距離
const EDGE_MARGIN: f64 = 40.0;
/// 端に寄せきったときの自動パンの速さ（画面上のポイント/秒）
const EDGE_SPEED: f64 = 1400.0;

define_class!(
    /// 画面のライブ映像を拡大表示するビュー（注釈の下に配置）
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interZoomView"]
    #[ivars = ZoomIvars]
    pub struct ZoomView;

    unsafe impl NSObjectProtocol for ZoomView {}

    impl ZoomView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            ptr::null_mut()
        }
    }
);

impl ZoomView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect, capturer: Rc<Capturer>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ZoomIvars {
            capturer,
            image_layer: new_layer(),
            active: Cell::new(false),
            scale: Cell::new(1.0),
            origin: Cell::new(pt(0.0, 0.0)),
            on_change: RefCell::new(None),
            has_frame: Cell::new(false),
            pending_target: Cell::new(None),
            anim_timer: RefCell::new(None),
            anim_from: Cell::new(frame),
            anim_to: Cell::new(frame),
            anim_start: Cell::new(0.0),
            anim_completion: RefCell::new(None),
            live: Cell::new(false),
            edge_pointer: Cell::new(None),
            edge_timer: RefCell::new(None),
            edge_last: Cell::new(0.0),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            layer.addSublayer(&this.ivars().image_layer);
        }
        this.setHidden(true);
        this
    }

    pub fn set_on_change(&self, f: impl Fn() + 'static) {
        *self.ivars().on_change.borrow_mut() = Some(Box::new(f));
    }

    pub fn active(&self) -> bool {
        self.ivars().active.get()
    }

    pub fn scale(&self) -> f64 {
        self.ivars().scale.get()
    }

    pub fn is_live(&self) -> bool {
        self.active() && self.ivars().live.get()
    }

    /// ライブズームを通常のズームに切り替える（描画モードに入ったとき）
    pub fn set_live(&self, live: bool) {
        self.ivars().live.set(live && self.active());
    }

    /// コンテンツ座標 → ビュー座標 の変換
    pub fn transform(&self) -> ZoomTransform {
        ZoomTransform { scale: self.ivars().scale.get(), origin: self.ivars().origin.get() }
    }

    pub fn to_content(&self, v: CGPoint) -> CGPoint {
        self.transform().to_content(v)
    }

    fn size(&self) -> CGSize {
        self.bounds().size
    }

    /// 現在見えている範囲（コンテンツ座標）
    fn shown_content_rect(&self) -> CGRect {
        let s = self.scale();
        let o = self.ivars().origin.get();
        rect(o.x, o.y, self.size().width / s, self.size().height / s)
    }

    fn set_visible(&self, r: CGRect) {
        self.ivars().scale.set(self.size().width / r.size.width.max(1.0));
        self.ivars().origin.set(r.origin);
        self.apply_layer();
    }

    fn clamped_visible(&self, center: CGPoint, s: f64) -> CGRect {
        let size = self.size();
        let (w, h) = (size.width / s, size.height / s);
        let x = (center.x - w / 2.0).max(0.0).min(size.width - w);
        let y = (center.y - h / 2.0).max(0.0).min(size.height - h);
        rect(x, y, w, h)
    }

    fn apply_layer(&self) {
        let s = self.scale();
        let o = self.ivars().origin.get();
        let size = self.size();
        without_animation(|| {
            self.ivars().image_layer.setFrame(rect(
                -o.x * s,
                -o.y * s,
                size.width * s,
                size.height * s,
            ));
        });
        if let Some(f) = self.ivars().on_change.borrow().as_ref() {
            f();
        }
    }

    /// 指定範囲（ビュー座標・非ズーム時）が画面いっぱいになるようズームイン
    pub fn zoom_in(&self, r: CGRect) {
        if self.active() {
            return;
        }
        let size = self.size();
        let s = (size.width / r.size.width.max(1.0))
            .min(size.height / r.size.height.max(1.0))
            .clamp(1.25, 12.0);
        self.begin(self.clamped_visible(pt(mid_x(r), mid_y(r)), s), false);
    }

    /// ライブズームを始める。`cursor` の下にある物が、拡大後もカーソルの真下に来る
    pub fn zoom_in_live(&self, cursor: CGPoint, scale: f64) {
        if self.active() {
            return;
        }
        self.begin(self.follow_rect(cursor, scale.clamp(1.25, 12.0)), true);
    }

    /// カーソル位置を不動点にした表示範囲。画面の端へ寄せると、その端まで見える
    fn follow_rect(&self, cursor: CGPoint, s: f64) -> CGRect {
        let size = self.size();
        let (w, h) = (size.width / s, size.height / s);
        let c = pt(cursor.x.clamp(0.0, size.width), cursor.y.clamp(0.0, size.height));
        rect(c.x - c.x / s, c.y - c.y / s, w, h)
    }

    fn begin(&self, target: CGRect, live: bool) {
        let iv = self.ivars();
        iv.active.set(true);
        iv.live.set(live);
        self.setHidden(false);
        iv.scale.set(1.0);
        iv.origin.set(pt(0.0, 0.0));
        self.apply_layer();
        iv.pending_target.set(Some(target));

        let weak = objc2::rc::Weak::from_retained(&self.retain());
        iv.capturer.subscribe(view_key(self), move |surface| {
            let Some(this) = weak.load() else { return };
            let iv = this.ivars();
            set_contents(&iv.image_layer, Some(surface));
            if !iv.has_frame.get() {
                iv.has_frame.set(true);
                if let Some(t) = iv.pending_target.take() {
                    let weak = objc2::rc::Weak::from_retained(&this.retain());
                    this.animate(
                        t,
                        Some(Box::new(move || {
                            if let Some(this) = weak.load() {
                                this.remember_scale();
                            }
                        })),
                    );
                }
            }
        });
    }

    /// ライブズーム中にカーソルが動いたら、表示範囲を追従させる
    pub fn follow(&self, cursor: CGPoint) {
        if !self.is_live() {
            return;
        }
        let iv = self.ivars();
        if let Some(t) = iv.pending_target.get() {
            iv.pending_target.set(Some(self.follow_rect(cursor, self.size().width / t.size.width)));
        } else if iv.anim_timer.borrow().is_some() {
            let to = iv.anim_to.get();
            iv.anim_to.set(self.follow_rect(cursor, self.size().width / to.size.width));
        } else {
            self.set_visible(self.follow_rect(cursor, self.scale()));
        }
    }

    /// 次のズームでも同じ倍率を使えるよう覚えておく
    fn remember_scale(&self) {
        if self.active() && self.scale() > 1.01 {
            crate::app::state().set_zoom_scale(self.scale());
        }
    }

    pub fn zoom_out(&self, animated: bool) {
        if !self.active() {
            return;
        }
        self.ivars().pending_target.set(None);
        self.ivars().live.set(false);
        self.set_edge_pointer(None);
        let weak = objc2::rc::Weak::from_retained(&self.retain());
        let finish = move || {
            let Some(this) = weak.load() else { return };
            let iv = this.ivars();
            iv.capturer.unsubscribe(view_key(&this));
            iv.active.set(false);
            iv.has_frame.set(false);
            this.setHidden(true);
            set_contents(&iv.image_layer, None);
            iv.scale.set(1.0);
            iv.origin.set(pt(0.0, 0.0));
            this.apply_layer();
        };
        if animated && self.ivars().has_frame.get() {
            self.animate(self.bounds(), Some(Box::new(finish)));
        } else {
            self.stop_animation();
            finish();
        }
    }

    fn can_adjust(&self) -> bool {
        self.active() && self.ivars().has_frame.get() && self.ivars().anim_timer.borrow().is_none()
    }

    /// 指定点を中心に拡大率を変える
    pub fn adjust_scale(&self, factor: f64, around: CGPoint) {
        if !self.can_adjust() {
            return;
        }
        let q = self.to_content(around);
        let s = (self.scale() * factor).clamp(1.0, 16.0);
        let size = self.size();
        let (w, h) = (size.width / s, size.height / s);
        let x = (q.x - around.x / s).max(0.0).min(size.width - w);
        let y = (q.y - around.y / s).max(0.0).min(size.height - h);
        self.ivars().scale.set(s);
        self.ivars().origin.set(pt(x, y));
        self.apply_layer();
        self.remember_scale();
    }

    /// ビュー座標での移動量だけ表示範囲をずらす（内容が指に追従する）
    pub fn pan(&self, dx: f64, dy: f64) {
        if !self.can_adjust() {
            return;
        }
        let s = self.scale();
        let size = self.size();
        let (w, h) = (size.width / s, size.height / s);
        let o = self.ivars().origin.get();
        let x = (o.x - dx / s).max(0.0).min(size.width - w);
        let y = (o.y - dy / s).max(0.0).min(size.height - h);
        self.ivars().origin.set(pt(x, y));
        self.apply_layer();
    }

    // ---- 画面の端での自動パン ----

    /// カーソルが画面の端に近づいたら、その方向へ表示範囲を動かし続ける。
    /// ボタンを押している間やカーソルが画面外のときは `None` を渡す。
    pub fn set_edge_pointer(&self, p: Option<CGPoint>) {
        let iv = self.ivars();
        iv.edge_pointer.set(p);
        if self.edge_velocity() == (0.0, 0.0) {
            self.stop_edge_timer();
            return;
        }
        if iv.edge_timer.borrow().is_some() {
            return;
        }
        iv.edge_last.set(CACurrentMediaTime());
        let weak = objc2::rc::Weak::from_retained(&self.retain());
        let block = RcBlock::new(move |_t: NonNull<NSTimer>| {
            if let Some(this) = weak.load() {
                this.edge_step();
            }
        });
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(1.0 / 120.0, true, &block) };
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        *iv.edge_timer.borrow_mut() = Some(timer);
    }

    /// 端への近さに応じた速度（ビュー座標・ポイント/秒）
    fn edge_velocity(&self) -> (f64, f64) {
        let Some(p) = self.ivars().edge_pointer.get() else { return (0.0, 0.0) };
        if !self.active() || self.ivars().live.get() || self.scale() <= 1.01 {
            return (0.0, 0.0);
        }
        let size = self.size();
        let axis = |v: f64, len: f64| -> f64 {
            let k = if v < EDGE_MARGIN {
                -(EDGE_MARGIN - v) / EDGE_MARGIN
            } else if v > len - EDGE_MARGIN {
                (v - (len - EDGE_MARGIN)) / EDGE_MARGIN
            } else {
                0.0
            };
            // 端に寄せるほど加速する
            k.clamp(-1.0, 1.0).powi(2).copysign(k) * EDGE_SPEED
        };
        (axis(p.x, size.width), axis(p.y, size.height))
    }

    fn edge_step(&self) {
        let now = CACurrentMediaTime();
        let dt = (now - self.ivars().edge_last.replace(now)).min(0.05);
        let (vx, vy) = self.edge_velocity();
        if (vx, vy) == (0.0, 0.0) {
            self.stop_edge_timer();
            return;
        }
        if !self.can_adjust() {
            return; // アニメーション中は待つ
        }
        let before = self.ivars().origin.get();
        self.pan(-vx * dt, -vy * dt);
        let after = self.ivars().origin.get();
        if before.x == after.x && before.y == after.y {
            self.stop_edge_timer(); // これ以上は動かせない
        }
    }

    fn stop_edge_timer(&self) {
        if let Some(t) = self.ivars().edge_timer.borrow_mut().take() {
            t.invalidate();
        }
    }

    // ---- アニメーション ----

    fn animate(&self, target: CGRect, completion: Option<Box<dyn FnOnce()>>) {
        self.stop_animation();
        let iv = self.ivars();
        iv.anim_from.set(self.shown_content_rect());
        iv.anim_to.set(target);
        iv.anim_start.set(CACurrentMediaTime());
        *iv.anim_completion.borrow_mut() = completion;
        let weak = objc2::rc::Weak::from_retained(&self.retain());
        let block = RcBlock::new(move |_t: NonNull<NSTimer>| {
            if let Some(this) = weak.load() {
                this.anim_step();
            }
        });
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(1.0 / 120.0, true, &block) };
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        *iv.anim_timer.borrow_mut() = Some(timer);
    }

    fn anim_step(&self) {
        let iv = self.ivars();
        let t = ((CACurrentMediaTime() - iv.anim_start.get()) / ANIM_DURATION).min(1.0);
        // easeInOutCubic
        let e = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
        let lerp = |a: f64, b: f64| a + (b - a) * e;
        let (f, to) = (iv.anim_from.get(), iv.anim_to.get());
        self.set_visible(rect(
            lerp(f.origin.x, to.origin.x),
            lerp(f.origin.y, to.origin.y),
            lerp(f.size.width, to.size.width),
            lerp(f.size.height, to.size.height),
        ));
        if t >= 1.0 {
            let c = iv.anim_completion.borrow_mut().take();
            self.stop_animation();
            if let Some(c) = c {
                c();
            }
        }
    }

    fn stop_animation(&self) {
        if let Some(t) = self.ivars().anim_timer.borrow_mut().take() {
            t.invalidate();
        }
        self.ivars().anim_completion.borrow_mut().take();
    }
}

// ---------------------------------------------------------------------------
// 拡大鏡
// ---------------------------------------------------------------------------

pub struct LensIvars {
    capturer: Rc<Capturer>,
    shadow_layer: Retained<CALayer>,
    clip_layer: Retained<CALayer>,
    image_layer: Retained<CALayer>,
    showing: Cell<bool>,
}

define_class!(
    /// カーソル位置を丸く拡大表示するレンズ（注釈の上に配置）
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interLensView"]
    #[ivars = LensIvars]
    pub struct LensView;

    unsafe impl NSObjectProtocol for LensView {}

    impl LensView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            ptr::null_mut()
        }
    }
);

impl LensView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect, capturer: Rc<Capturer>) -> Retained<Self> {
        let shadow_layer = CALayer::new();
        shadow_layer.setShadowColor(Some(&Rgba::BLACK.cg()));
        shadow_layer.setShadowOpacity(0.45);
        shadow_layer.setShadowRadius(14.0);
        shadow_layer.setShadowOffset(CGSize::new(0.0, -4.0));

        let clip_layer = CALayer::new();
        clip_layer.setMasksToBounds(true);
        clip_layer.setBorderWidth(3.0);
        clip_layer.setBorderColor(Some(&Rgba::WHITE.with_alpha(0.95).cg()));
        clip_layer.setBackgroundColor(Some(&Rgba::BLACK.cg()));

        let image_layer = new_layer();
        clip_layer.addSublayer(&image_layer);

        let this = Self::alloc(mtm).set_ivars(LensIvars {
            capturer,
            shadow_layer,
            clip_layer,
            image_layer,
            showing: Cell::new(false),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            layer.addSublayer(&this.ivars().shadow_layer);
            layer.addSublayer(&this.ivars().clip_layer);
        }
        this.setHidden(true);
        this
    }

    pub fn showing(&self) -> bool {
        self.ivars().showing.get()
    }

    pub fn show(&self) {
        if self.showing() {
            return;
        }
        self.ivars().showing.set(true);
        self.setHidden(false);
        let weak = objc2::rc::Weak::from_retained(&self.retain());
        self.ivars().capturer.subscribe(view_key(self), move |surface| {
            if let Some(this) = weak.load() {
                set_contents(&this.ivars().image_layer, Some(surface));
            }
        });
    }

    pub fn hide(&self) {
        if !self.showing() {
            return;
        }
        self.ivars().showing.set(false);
        self.setHidden(true);
        self.ivars().capturer.unsubscribe(view_key(self));
        set_contents(&self.ivars().image_layer, None);
    }

    pub fn update(&self, c: CGPoint, size: f64, m: f64) {
        let iv = self.ivars();
        let b = self.bounds().size;
        without_animation(|| {
            let r = rect(c.x - size / 2.0, c.y - size / 2.0, size, size);
            iv.clip_layer.setFrame(r);
            iv.clip_layer.setCornerRadius(size / 2.0);
            iv.shadow_layer.setFrame(r);
            let shadow = unsafe { CGPath::with_ellipse_in_rect(rect(0.0, 0.0, size, size), ptr::null()) };
            iv.shadow_layer.setShadowPath(Some(&shadow));
            iv.image_layer.setFrame(rect(
                size / 2.0 - c.x * m,
                size / 2.0 - c.y * m,
                b.width * m,
                b.height * m,
            ));
        });
    }
}
