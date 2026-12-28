//! 1画面分の描画キャンバス。注釈の描画とマウス／ペン入力を担当する。

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAttributedStringNSStringDrawing, NSBezierPath, NSControl, NSControlTextEditingDelegate, NSCursor, NSEvent, NSEventModifierFlags,
    NSEventSubtype, NSFocusRingType, NSFontAttributeName, NSForegroundColorAttributeName,
    NSGraphicsContext, NSImage, NSTextField, NSTextFieldDelegate, NSTextView, NSTrackingArea,
    NSTrackingAreaOptions, NSView,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBlendMode, CGContext, CGMutablePath};
use objc2_foundation::{
    NSAttributedString, NSAttributedStringKey, NSDictionary, NSNotification, NSObjectProtocol,
    NSRect, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer,
};
use objc2_quartz_core::CACurrentMediaTime;

use crate::annotation::{Annotation, StrokePoint, bold_font, text_size, text_string};
use crate::app::state;
use crate::blur::{BlurItem, BlurView};
use crate::geom::*;
use crate::overlay;
use crate::state::{Rgba, Tool};
use crate::zoom::{LensView, ZoomView};

type Erased = (Rc<Annotation>, usize, bool);

#[derive(Clone)]
enum UndoAction {
    Add(Rc<Annotation>, bool),
    Erase(Vec<Erased>),
    Clear(Vec<Rc<Annotation>>, Vec<Rc<Annotation>>),
}

struct CanvasData {
    annotations: Vec<Rc<Annotation>>,
    /// ズーム中に描いた注釈（ズーム解除で消える）
    zoom_annotations: Vec<Rc<Annotation>>,
    current: Option<Annotation>,
    pointer: Option<CGPoint>,
    drag_tool: Tool,
    zoom_selection_start: Option<CGPoint>,
    zoom_selection: Option<CGRect>,
    pan_last: Option<CGPoint>,
    erased: Vec<Erased>,
    undo_stack: Vec<UndoAction>,
    redo_stack: Vec<UndoAction>,
    text_font_size: f64,
    text_color: Rgba,
}

pub struct CanvasIvars {
    zoom: RefCell<Option<Retained<ZoomView>>>,
    blur: RefCell<Option<Retained<BlurView>>>,
    lens: RefCell<Option<Retained<LensView>>>,
    data: RefCell<CanvasData>,
    text_field: RefCell<Option<Retained<NSTextField>>>,
    tracking_area: RefCell<Option<Retained<NSTrackingArea>>>,
    cursor_cache: RefCell<Option<(String, Retained<NSCursor>)>>,
    fade_timer: RefCell<Option<Retained<NSTimer>>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interCanvasView"]
    #[ivars = CanvasIvars]
    pub struct CanvasView;

    unsafe impl NSObjectProtocol for CanvasView {}

    unsafe impl NSControlTextEditingDelegate for CanvasView {
        #[unsafe(method(controlTextDidChange:))]
        fn control_text_did_change(&self, _n: &NSNotification) {
            self.text_did_change();
        }

        #[unsafe(method(controlTextDidEndEditing:))]
        fn control_text_did_end_editing(&self, _n: &NSNotification) {
            self.commit_text();
        }

        #[unsafe(method(control:textView:doCommandBySelector:))]
        fn do_command(&self, _control: &NSControl, _tv: &NSTextView, command: Sel) -> Bool {
            if command == sel!(insertNewline:) || command == sel!(cancelOperation:) {
                self.commit_text();
                return Bool::YES;
            }
            Bool::NO
        }
    }

    unsafe impl NSTextFieldDelegate for CanvasView {}

    impl CanvasView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            self.draw(dirty);
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            if let Some(t) = self.ivars().tracking_area.borrow_mut().take() {
                self.removeTrackingArea(&t);
            }
            let options = NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect
                | NSTrackingAreaOptions::CursorUpdate;
            let t = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    rect(0.0, 0.0, 0.0, 0.0),
                    options,
                    Some(self),
                    None,
                )
            };
            self.addTrackingArea(&t);
            *self.ivars().tracking_area.borrow_mut() = Some(t);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.set_pointer(Some(self.location(event)));
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, event: &NSEvent) {
            self.set_pointer(Some(self.location(event)));
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.set_pointer(None);
        }

        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, event: &NSEvent) {
            if state().drawing() {
                self.current_cursor().set();
            } else {
                let _: () = unsafe { msg_send![super(self), cursorUpdate: event] };
            }
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            if state().drawing() {
                self.addCursorRect_cursor(self.bounds(), &self.current_cursor());
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.on_mouse_down(event);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.on_mouse_dragged(event);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.on_mouse_up(event);
        }

        #[unsafe(method(rightMouseDown:))]
        fn right_mouse_down(&self, event: &NSEvent) {
            if state().drawing() && self.zoom_active() {
                self.data_mut().pan_last = Some(self.location(event));
            } else {
                let _: () = unsafe { msg_send![super(self), rightMouseDown: event] };
            }
        }

        #[unsafe(method(rightMouseDragged:))]
        fn right_mouse_dragged(&self, event: &NSEvent) {
            let Some(last) = self.data().pan_last else { return };
            let v = self.location(event);
            self.data_mut().pan_last = Some(v);
            if let Some(z) = self.zoom_view() {
                z.pan(v.x - last.x, v.y - last.y);
            }
        }

        #[unsafe(method(rightMouseUp:))]
        fn right_mouse_up(&self, _event: &NSEvent) {
            self.data_mut().pan_last = None;
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            self.on_scroll(event);
        }

        #[unsafe(method(magnifyWithEvent:))]
        fn magnify_with_event(&self, event: &NSEvent) {
            if !state().drawing() || !self.zoom_active() {
                return;
            }
            let v = self.location(event);
            if let Some(z) = self.zoom_view() {
                z.adjust_scale(1.0 + event.magnification(), v);
            }
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            if !overlay::handle_key(event, self) {
                let _: () = unsafe { msg_send![super(self), keyDown: event] };
            }
        }

        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> Bool {
            let cmd = event.modifierFlags().contains(NSEventModifierFlags::Command);
            if self.ivars().text_field.borrow().is_none()
                && state().drawing()
                && cmd
                && overlay::handle_key(event, self)
            {
                return Bool::YES;
            }
            unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }
    }
);

impl CanvasView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(CanvasIvars {
            zoom: RefCell::new(None),
            blur: RefCell::new(None),
            lens: RefCell::new(None),
            data: RefCell::new(CanvasData {
                annotations: Vec::new(),
                zoom_annotations: Vec::new(),
                current: None,
                pointer: None,
                drag_tool: Tool::Pen,
                zoom_selection_start: None,
                zoom_selection: None,
                pan_last: None,
                erased: Vec::new(),
                undo_stack: Vec::new(),
                redo_stack: Vec::new(),
                text_font_size: 24.0,
                text_color: Rgba::new(1.0, 0.0, 0.0, 1.0),
            }),
            text_field: RefCell::new(None),
            tracking_area: RefCell::new(None),
            cursor_cache: RefCell::new(None),
            fade_timer: RefCell::new(None),
        });
        unsafe { msg_send![super(this), initWithFrame: frame] }
    }

    pub fn attach(&self, zoom: &ZoomView, blur: &BlurView, lens: &LensView) {
        *self.ivars().zoom.borrow_mut() = Some(zoom.retain());
        *self.ivars().blur.borrow_mut() = Some(blur.retain());
        *self.ivars().lens.borrow_mut() = Some(lens.retain());
    }

    fn data(&self) -> std::cell::Ref<'_, CanvasData> {
        self.ivars().data.borrow()
    }

    fn data_mut(&self) -> std::cell::RefMut<'_, CanvasData> {
        self.ivars().data.borrow_mut()
    }

    fn zoom_view(&self) -> Option<Retained<ZoomView>> {
        self.ivars().zoom.borrow().clone()
    }

    fn blur_view(&self) -> Option<Retained<BlurView>> {
        self.ivars().blur.borrow().clone()
    }

    fn lens_view(&self) -> Option<Retained<LensView>> {
        self.ivars().lens.borrow().clone()
    }

    pub fn zoom_active(&self) -> bool {
        self.zoom_view().is_some_and(|z| z.active())
    }

    fn zoom_scale(&self) -> f64 {
        self.zoom_view().map_or(1.0, |z| z.scale())
    }

    fn content_transform(&self) -> ZoomTransform {
        self.zoom_view().map_or(ZoomTransform::IDENTITY, |z| z.transform())
    }

    fn to_content(&self, v: CGPoint) -> CGPoint {
        self.content_transform().to_content(v)
    }

    fn location(&self, event: &NSEvent) -> CGPoint {
        self.convertPoint_fromView(event.locationInWindow(), None)
    }

    fn has_annotations(&self) -> bool {
        let d = self.data();
        !d.annotations.is_empty() || !d.zoom_annotations.is_empty()
    }

    // ---- 描画 ----

    fn draw(&self, dirty: CGRect) {
        let Some(gc) = NSGraphicsContext::currentContext() else { return };
        let cg = gc.CGContext();
        let ctx: &CGContext = &cg;
        let c = Some(ctx);
        let st = state();

        if !self.zoom_active() {
            if let Some(bg) = st.board().color() {
                CGContext::set_fill_color_with_color(c, Some(&bg.cg()));
                CGContext::fill_rect(c, dirty);
            }
        }

        let now = CACurrentMediaTime();
        let delay = st.fade_delay();
        let t = self.content_transform();
        let d = self.data();
        let all = || d.annotations.iter().map(|a| &**a).chain(d.zoom_annotations.iter().map(|a| &**a));
        let opacity = |a: &Annotation| if d.current.as_ref().is_some_and(|c| std::ptr::eq(c, a)) { 1.0 } else { a.opacity(now, delay) };

        // モザイク・ぼかし（別のビューに表示する）
        if let Some(blur) = self.blur_view() {
            let items: Vec<BlurItem> = all()
                .chain(d.current.iter())
                .filter(|a| a.tool == Tool::Blur)
                .map(|a| BlurItem { rect: a.shape_rect(), kind: a.blur, opacity: opacity(a) })
                .collect();
            blur.sync(&items, t);
        }

        // 範囲の強調：範囲の外側を暗くする
        let focus: Vec<(CGRect, f64)> = all()
            .chain(d.current.iter())
            .filter(|a| a.tool == Tool::Focus)
            .map(|a| (t.apply_rect(a.shape_rect()), opacity(a)))
            .filter(|(_, o)| *o > 0.0)
            .collect();
        if !focus.is_empty() {
            let o = focus.iter().map(|(_, o)| *o).fold(0.0, f64::max);
            CGContext::save_g_state(c);
            unsafe { CGContext::begin_transparency_layer(c, None) };
            CGContext::set_fill_color_with_color(c, Some(&Rgba::BLACK.with_alpha(0.62 * o).cg()));
            CGContext::fill_rect(c, self.bounds());
            CGContext::set_blend_mode(c, CGBlendMode::Clear);
            for (r, _) in &focus {
                CGContext::fill_rect(c, *r);
            }
            CGContext::set_blend_mode(c, CGBlendMode::Normal);
            for (r, o) in &focus {
                CGContext::set_stroke_color_with_color(c, Some(&Rgba::WHITE.with_alpha(0.55 * o).cg()));
                CGContext::set_line_width(c, 1.5);
                CGContext::stroke_rect(c, inset(*r, -0.75, -0.75));
            }
            CGContext::end_transparency_layer(c);
            CGContext::restore_g_state(c);
        }

        CGContext::save_g_state(c);
        CGContext::concat_ctm(c, t.affine());
        for a in d.annotations.iter().chain(d.zoom_annotations.iter()) {
            if !intersects(t.apply_rect(a.bounds()), dirty) {
                continue;
            }
            a.draw(ctx, a.opacity(now, delay));
        }
        if let Some(a) = &d.current {
            a.draw(ctx, 1.0);
        }
        CGContext::restore_g_state(c);

        if let Some(sel) = d.zoom_selection {
            CGContext::set_fill_color_with_color(c, Some(&Rgba::WHITE.with_alpha(0.12).cg()));
            CGContext::fill_rect(c, sel);
            CGContext::set_stroke_color_with_color(c, Some(&Rgba::WHITE.cg()));
            CGContext::set_line_width(c, 2.0);
            let dash = [8.0, 5.0];
            unsafe { CGContext::set_line_dash(c, 0.0, dash.as_ptr(), 2) };
            CGContext::stroke_rect(c, sel);
            CGContext::set_stroke_color_with_color(c, Some(&Rgba::BLACK.with_alpha(0.6).cg()));
            unsafe { CGContext::set_line_dash(c, 6.5, dash.as_ptr(), 2) };
            CGContext::stroke_rect(c, sel);
            unsafe { CGContext::set_line_dash(c, 0.0, std::ptr::null(), 0) };
        }

        if st.drawing() && st.tool() == Tool::Spotlight {
            if let Some(p) = d.pointer {
                let r = st.spotlight_radius();
                let circle = rect(p.x - r, p.y - r, r * 2.0, r * 2.0);
                let path = CGMutablePath::new();
                unsafe {
                    CGMutablePath::add_rect(Some(&path), std::ptr::null(), self.bounds());
                    CGMutablePath::add_ellipse_in_rect(Some(&path), std::ptr::null(), circle);
                }
                CGContext::add_path(c, Some(&path));
                CGContext::set_fill_color_with_color(c, Some(&Rgba::BLACK.with_alpha(0.62).cg()));
                CGContext::eo_fill_path(c);
                CGContext::set_stroke_color_with_color(c, Some(&Rgba::WHITE.with_alpha(0.35).cg()));
                CGContext::set_line_width(c, 2.0);
                CGContext::stroke_ellipse_in_rect(c, circle);
            }
        }
    }

    fn invalidate_content(&self, r: CGRect) {
        let v = inset(self.content_transform().apply_rect(r), -4.0, -4.0);
        self.setNeedsDisplayInRect(v);
    }

    pub fn redraw(&self) {
        self.setNeedsDisplay(true);
    }

    // ---- ポインタ追跡 ----

    fn set_pointer(&self, p: Option<CGPoint>) {
        self.data_mut().pointer = p;
        self.pointer_did_move();
    }

    /// 現在のマウス位置を取り直す（ツール変更時など）
    pub fn refresh_pointer(&self) {
        let Some(w) = self.window() else { return };
        let sp = NSEvent::mouseLocation();
        let p = if contains(w.frame(), sp) {
            Some(self.convertPoint_fromView(w.convertPointFromScreen(sp), None))
        } else {
            None
        };
        self.set_pointer(p);
    }

    fn pointer_did_move(&self) {
        self.update_lens();
        // ズーム中にカーソルを画面の端へ寄せたら、その方向へ表示を動かす（ボタンを押していない時だけ）
        if let Some(z) = self.zoom_view().filter(|z| z.active()) {
            let idle = NSEvent::pressedMouseButtons() == 0;
            z.set_edge_pointer(self.data().pointer.filter(|_| idle && state().drawing()));
        }
        if state().tool() == Tool::Spotlight {
            self.redraw();
        }
    }

    pub fn update_lens(&self) {
        let Some(lens) = self.lens_view() else { return };
        let st = state();
        let pointer = self.data().pointer;
        match pointer {
            Some(p) if st.drawing() && st.tool() == Tool::Magnifier => {
                lens.update(p, st.lens_size(), st.magnification());
                if !lens.showing() {
                    lens.show();
                }
            }
            _ => {
                if lens.showing() {
                    lens.hide();
                }
            }
        }
    }

    // ---- カーソル ----

    fn current_cursor(&self) -> Retained<NSCursor> {
        let st = state();
        let tool = if st.tablet_eraser.get() { Tool::Eraser } else { st.tool() };
        let c = st.color();
        let zoom = self.zoom_active();
        let key = match tool {
            Tool::Pen => format!("pen-{c:?}-{}", st.width()),
            Tool::Highlighter => format!("hl-{c:?}-{}", st.width()),
            Tool::Eraser => format!("eraser-{}", st.eraser_radius()),
            Tool::Stamp => format!("stamp-{c:?}-{}", st.width()),
            Tool::Counter => format!("counter-{c:?}-{}", st.width()),
            _ => format!("{tool:?}"),
        } + if zoom { "-z" } else { "" };
        if let Some((k, cursor)) = self.ivars().cursor_cache.borrow().as_ref() {
            if *k == key {
                return cursor.clone();
            }
        }
        let cursor = match tool {
            Tool::Pen => dot_cursor(c, st.width()),
            Tool::Highlighter => dot_cursor(c.with_alpha(0.5), st.width() * 4.0),
            Tool::Eraser => dot_cursor(Rgba::WHITE.with_alpha(0.3), st.eraser_radius() * 2.0),
            Tool::Text => NSCursor::IBeamCursor(),
            Tool::Spotlight => NSCursor::arrowCursor(),
            // レーザーの光点そのものがカーソルの代わり
            Tool::Laser => blank_cursor(),
            Tool::Stamp => dot_cursor(c.with_alpha(0.5), stamp_size(st.width()) * 0.35),
            Tool::Counter => dot_cursor(c.with_alpha(0.5), counter_size(st.width()) * 0.5),
            Tool::Zoom if zoom => NSCursor::openHandCursor(),
            _ => NSCursor::crosshairCursor(),
        };
        *self.ivars().cursor_cache.borrow_mut() = Some((key, cursor.clone()));
        cursor
    }

    pub fn refresh_cursor(&self) {
        self.ivars().cursor_cache.borrow_mut().take();
        let Some(w) = self.window() else { return };
        w.invalidateCursorRectsForView(self);
        if state().drawing() && self.data().pointer.is_some() && w.isKeyWindow() {
            self.current_cursor().set();
        }
    }

    // ---- マウス／ペン入力 ----

    fn pen_width(&self, event: &NSEvent) -> f64 {
        let st = state();
        let base = st.width();
        if st.pressure_enabled() && event.subtype() == NSEventSubtype::TabletPoint {
            let p = event.pressure() as f64;
            return (base * (0.2 + 1.6 * p)).max(0.6);
        }
        base
    }

    fn on_mouse_down(&self, event: &NSEvent) {
        let st = state();
        if !st.drawing() {
            return;
        }
        overlay::canvas_did_become_active(self);
        let v = self.location(event);
        self.data_mut().pointer = Some(v);

        if self.ivars().text_field.borrow().is_some() {
            self.commit_text();
            if st.tool() != Tool::Text {
                return;
            }
        }

        let tool = if st.tablet_eraser.get() { Tool::Eraser } else { st.tool() };
        self.data_mut().drag_tool = tool;
        let s = self.zoom_scale();
        let fades = st.fade_enabled();
        match tool {
            Tool::Pen => {
                let mut a = Annotation::new(Tool::Pen, st.color(), st.width() / s, fades);
                a.points.push(StrokePoint { p: self.to_content(v), w: self.pen_width(event) / s });
                let b = a.bounds();
                self.data_mut().current = Some(a);
                self.invalidate_content(b);
            }
            Tool::Highlighter => {
                let mut a = Annotation::new(Tool::Highlighter, st.color(), st.width() * 4.0 / s, fades);
                a.points.push(StrokePoint { p: self.to_content(v), w: a.width });
                let b = a.bounds();
                self.data_mut().current = Some(a);
                self.invalidate_content(b);
            }
            Tool::Line | Tool::Arrow | Tool::Rectangle | Tool::Ellipse | Tool::Blur | Tool::Focus => {
                let mut a = Annotation::new(tool, st.color(), st.width() / s, fades);
                a.start = self.to_content(v);
                a.end = a.start;
                a.blur = st.blur_kind();
                self.data_mut().current = Some(a);
            }
            Tool::Text => self.begin_text(v),
            Tool::Stamp => {
                let mut a = Annotation::new(Tool::Stamp, st.color(), st.width() / s, fades);
                a.start = self.to_content(v);
                a.stamp = st.stamp();
                a.stamp_size = stamp_size(st.width()) / s;
                self.finish(a);
            }
            Tool::Counter => {
                let mut a = Annotation::new(Tool::Counter, st.color(), st.width() / s, fades);
                a.start = self.to_content(v);
                a.number = overlay::next_counter_number();
                a.stamp_size = counter_size(st.width()) / s;
                self.finish(a);
            }
            Tool::Eraser => {
                self.data_mut().erased.clear();
                self.erase(v);
            }
            Tool::Zoom => {
                if self.zoom_active() {
                    self.data_mut().pan_last = Some(v);
                    NSCursor::closedHandCursor().set();
                } else {
                    let mut d = self.data_mut();
                    d.zoom_selection_start = Some(v);
                    d.zoom_selection = Some(rect(v.x, v.y, 0.0, 0.0));
                }
            }
            Tool::Spotlight | Tool::Magnifier | Tool::Laser => {}
        }
    }

    fn on_mouse_dragged(&self, event: &NSEvent) {
        let st = state();
        if !st.drawing() {
            return;
        }
        let v = self.location(event);
        self.data_mut().pointer = Some(v);
        let s = self.zoom_scale();
        let tool = self.data().drag_tool;

        match tool {
            Tool::Pen | Tool::Highlighter => {
                let p = self.to_content(v);
                let pen_w = self.pen_width(event) / s;
                let dirty = {
                    let mut d = self.data_mut();
                    let Some(a) = d.current.as_mut() else { return };
                    let Some(last) = a.points.last().copied() else { return };
                    if dist(p, last.p) < 0.6 / s {
                        return;
                    }
                    let w = if a.tool == Tool::Pen {
                        last.w * 0.6 + pen_w * 0.4 // 太さの急変を抑える
                    } else {
                        a.width
                    };
                    a.points.push(StrokePoint { p, w });
                    let n = a.points.len();
                    let recent = &a.points[n.saturating_sub(4)..n];
                    let mut r = rect(recent[0].p.x, recent[0].p.y, 0.0, 0.0);
                    let mut max_w: f64 = 0.0;
                    for q in recent {
                        r = union(r, rect(q.p.x, q.p.y, 0.0, 0.0));
                        max_w = max_w.max(q.w);
                    }
                    inset(r, -max_w - 2.0, -max_w - 2.0)
                };
                self.invalidate_content(dirty);
            }
            Tool::Line | Tool::Arrow | Tool::Rectangle | Tool::Ellipse | Tool::Blur | Tool::Focus => {
                let shift = event.modifierFlags().contains(NSEventModifierFlags::Shift);
                let p = self.to_content(v);
                let dirty = {
                    let mut d = self.data_mut();
                    let Some(a) = d.current.as_mut() else { return };
                    let old = a.bounds();
                    a.end = constrained(a.start, p, a.tool, shift);
                    union(old, a.bounds())
                };
                self.invalidate_content(dirty);
            }
            Tool::Eraser => self.erase(v),
            Tool::Zoom => {
                let (pan_last, start) = {
                    let d = self.data();
                    (d.pan_last, d.zoom_selection_start)
                };
                if let Some(last) = pan_last {
                    self.data_mut().pan_last = Some(v);
                    if let Some(z) = self.zoom_view() {
                        z.pan(v.x - last.x, v.y - last.y);
                    }
                } else if let Some(start) = start {
                    let sel = rect_from(start, v);
                    let old = self.data_mut().zoom_selection.replace(sel).unwrap_or(sel);
                    self.setNeedsDisplayInRect(inset(union(old, sel), -6.0, -6.0));
                }
            }
            Tool::Spotlight => self.redraw(),
            Tool::Magnifier => self.update_lens(),
            Tool::Text | Tool::Stamp | Tool::Counter | Tool::Laser => {}
        }
    }

    fn on_mouse_up(&self, event: &NSEvent) {
        if !state().drawing() {
            return;
        }
        let v = self.location(event);
        let tool = self.data().drag_tool;

        match tool {
            Tool::Pen | Tool::Highlighter => {
                let a = self.data_mut().current.take();
                if let Some(a) = a {
                    self.finish(a);
                }
            }
            Tool::Line | Tool::Arrow | Tool::Rectangle | Tool::Ellipse | Tool::Blur | Tool::Focus => {
                let a = self.data_mut().current.take();
                if let Some(a) = a {
                    if dist(a.start, a.end) * self.zoom_scale() < 3.0 {
                        self.invalidate_content(a.bounds());
                    } else {
                        self.finish(a);
                    }
                }
            }
            Tool::Eraser => {
                let erased = std::mem::take(&mut self.data_mut().erased);
                if !erased.is_empty() {
                    self.push_undo(UndoAction::Erase(erased));
                }
            }
            Tool::Zoom => {
                if self.data_mut().pan_last.take().is_some() {
                    self.refresh_cursor();
                } else {
                    let sel = {
                        let mut d = self.data_mut();
                        d.zoom_selection_start = None;
                        d.zoom_selection.take()
                    };
                    if let Some(sel) = sel {
                        self.redraw();
                        let b = self.bounds().size;
                        let r = if sel.size.width < 12.0 || sel.size.height < 12.0 {
                            // クリックのみ：クリック位置を中心に、前回の倍率で拡大
                            let z = state().zoom_scale();
                            let (w, h) = (b.width / z, b.height / z);
                            rect(v.x - w / 2.0, v.y - h / 2.0, w, h)
                        } else {
                            sel
                        };
                        overlay::zoom_in(self, r);
                    }
                }
            }
            _ => {}
        }
    }

    fn on_scroll(&self, event: &NSEvent) {
        let st = state();
        if !st.drawing() {
            return;
        }
        let precise = event.hasPreciseScrollingDeltas();
        let dy = event.scrollingDeltaY();
        let option = event.modifierFlags().contains(NSEventModifierFlags::Option);
        let v = self.location(event);

        match st.tool() {
            Tool::Spotlight => {
                let delta = if precise { dy } else { dy * 10.0 };
                st.set_spotlight_radius((st.spotlight_radius() + delta).clamp(40.0, 800.0));
            }
            Tool::Magnifier => {
                if option {
                    let delta = if precise { dy * 2.0 } else { dy * 20.0 };
                    st.set_lens_size((st.lens_size() + delta).clamp(120.0, 900.0));
                } else {
                    let f = if precise {
                        1.01f64.powf(dy)
                    } else if dy > 0.0 {
                        1.12
                    } else {
                        1.0 / 1.12
                    };
                    st.set_magnification((st.magnification() * f).clamp(1.2, 10.0));
                }
            }
            _ => {
                let Some(z) = self.zoom_view().filter(|z| z.active()) else { return };
                if precise && !option {
                    z.pan(event.scrollingDeltaX(), -dy);
                } else {
                    let f = if precise {
                        1.01f64.powf(dy)
                    } else if dy > 0.0 {
                        1.15
                    } else {
                        1.0 / 1.15
                    };
                    z.adjust_scale(f, v);
                }
            }
        }
    }

    // ---- 注釈の確定・消去 ----

    fn finish(&self, a: Annotation) {
        a.finished_at.set(Some(CACurrentMediaTime()));
        let b = a.bounds();
        let a = Rc::new(a);
        let z = self.zoom_active();
        {
            let mut d = self.data_mut();
            d.current = None;
            if z {
                d.zoom_annotations.push(a.clone());
            } else {
                d.annotations.push(a.clone());
            }
        }
        self.push_undo(UndoAction::Add(a, z));
        self.invalidate_content(b);
        self.start_fade_timer_if_needed();
    }

    fn push_undo(&self, action: UndoAction) {
        let mut d = self.data_mut();
        d.undo_stack.push(action);
        if d.undo_stack.len() > 300 {
            d.undo_stack.remove(0);
        }
        d.redo_stack.clear();
    }

    fn erase(&self, v: CGPoint) {
        let p = self.to_content(v);
        let r = state().eraser_radius() / self.zoom_scale();
        let mut dirty = Vec::new();
        {
            let mut guard = self.data_mut();
            let d = &mut *guard;
            for zoom in [false, true] {
                let list = if zoom { &mut d.zoom_annotations } else { &mut d.annotations };
                let mut i = list.len();
                while i > 0 {
                    i -= 1;
                    if list[i].hit(p, r) {
                        let a = list.remove(i);
                        dirty.push(a.bounds());
                        d.erased.push((a, i, zoom));
                    }
                }
            }
        }
        for b in dirty {
            self.invalidate_content(b);
        }
    }

    fn remove(d: &mut CanvasData, a: &Rc<Annotation>, zoom: bool) {
        let list = if zoom { &mut d.zoom_annotations } else { &mut d.annotations };
        list.retain(|x| !Rc::ptr_eq(x, a));
    }

    fn revive(a: &Annotation) {
        if a.fades {
            a.finished_at.set(Some(CACurrentMediaTime()));
        }
    }

    pub fn undo(&self) -> bool {
        if self.ivars().text_field.borrow().is_some() {
            return false;
        }
        {
            let mut guard = self.data_mut();
            let d = &mut *guard;
            let Some(action) = d.undo_stack.pop() else { return false };
            match &action {
                UndoAction::Add(a, z) => Self::remove(d, a, *z),
                UndoAction::Erase(items) => {
                    for (a, index, zoom) in items.iter().rev() {
                        Self::revive(a);
                        let list = if *zoom { &mut d.zoom_annotations } else { &mut d.annotations };
                        list.insert((*index).min(list.len()), a.clone());
                    }
                }
                UndoAction::Clear(n, z) => {
                    n.iter().chain(z.iter()).for_each(|a| Self::revive(a));
                    d.annotations.splice(0..0, n.iter().cloned());
                    d.zoom_annotations.splice(0..0, z.iter().cloned());
                }
            }
            d.redo_stack.push(action);
        }
        self.redraw();
        self.start_fade_timer_if_needed();
        true
    }

    pub fn redo(&self) -> bool {
        if self.ivars().text_field.borrow().is_some() {
            return false;
        }
        {
            let mut guard = self.data_mut();
            let d = &mut *guard;
            let Some(action) = d.redo_stack.pop() else { return false };
            match &action {
                UndoAction::Add(a, z) => {
                    Self::revive(a);
                    if *z {
                        d.zoom_annotations.push(a.clone());
                    } else {
                        d.annotations.push(a.clone());
                    }
                }
                UndoAction::Erase(items) => {
                    for (a, _, zoom) in items {
                        Self::remove(d, a, *zoom);
                    }
                }
                UndoAction::Clear(n, z) => {
                    n.iter().for_each(|a| Self::remove(d, a, false));
                    z.iter().for_each(|a| Self::remove(d, a, true));
                }
            }
            d.undo_stack.push(action);
        }
        self.redraw();
        self.start_fade_timer_if_needed();
        true
    }

    pub fn clear_all(&self) {
        self.commit_text();
        self.data_mut().current = None;
        if !self.has_annotations() {
            return;
        }
        let (n, z) = {
            let mut d = self.data_mut();
            (std::mem::take(&mut d.annotations), std::mem::take(&mut d.zoom_annotations))
        };
        self.push_undo(UndoAction::Clear(n, z));
        self.redraw();
    }

    /// ズーム解除時：ズーム中の注釈と、その取り消し履歴を破棄
    pub fn discard_zoom_annotations(&self) {
        fn strip(list: &mut Vec<UndoAction>) {
            let old = std::mem::take(list);
            *list = old
                .into_iter()
                .filter_map(|action| match action {
                    UndoAction::Add(_, true) => None,
                    UndoAction::Add(..) => Some(action),
                    UndoAction::Erase(items) => {
                        let kept: Vec<_> = items.into_iter().filter(|(_, _, z)| !z).collect();
                        (!kept.is_empty()).then_some(UndoAction::Erase(kept))
                    }
                    UndoAction::Clear(n, _) => (!n.is_empty()).then_some(UndoAction::Clear(n, Vec::new())),
                })
                .collect();
        }
        {
            let mut d = self.data_mut();
            d.zoom_annotations.clear();
            strip(&mut d.undo_stack);
            strip(&mut d.redo_stack);
        }
        self.redraw();
    }

    /// 進行中の操作をキャンセル。何かキャンセルしたら true
    pub fn cancel_interaction(&self) -> bool {
        if self.ivars().text_field.borrow().is_some() {
            self.commit_text();
            return true;
        }
        let current = self.data_mut().current.take();
        if let Some(a) = current {
            self.invalidate_content(a.bounds());
            return true;
        }
        let had_selection = {
            let mut d = self.data_mut();
            d.zoom_selection_start = None;
            d.zoom_selection.take().is_some()
        };
        if had_selection {
            self.redraw();
            return true;
        }
        false
    }

    /// この画面にある番号付きマーカーの、いちばん大きい番号
    pub fn max_counter_number(&self) -> u32 {
        let d = self.data();
        d.annotations
            .iter()
            .chain(d.zoom_annotations.iter())
            .filter(|a| a.tool == Tool::Counter)
            .map(|a| a.number)
            .max()
            .unwrap_or(0)
    }

    // ---- フェード ----

    fn any_fades(&self) -> bool {
        let d = self.data();
        d.annotations.iter().chain(d.zoom_annotations.iter()).any(|a| a.fades)
    }

    fn start_fade_timer_if_needed(&self) {
        if self.ivars().fade_timer.borrow().is_some() || !self.any_fades() {
            return;
        }
        let weak = objc2::rc::Weak::from_retained(&self.retain());
        let block = RcBlock::new(move |_t: NonNull<NSTimer>| {
            if let Some(this) = weak.load() {
                this.fade_tick();
            }
        });
        let timer = unsafe { NSTimer::timerWithTimeInterval_repeats_block(1.0 / 30.0, true, &block) };
        unsafe { NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes) };
        *self.ivars().fade_timer.borrow_mut() = Some(timer);
    }

    fn fade_tick(&self) {
        let now = CACurrentMediaTime();
        let delay = state().fade_delay();
        let mut changed = false;
        {
            let mut guard = self.data_mut();
            let d = &mut *guard;
            for list in [&mut d.annotations, &mut d.zoom_annotations] {
                let before = list.len();
                list.retain(|a| a.opacity(now, delay) > 0.0);
                if list.len() != before || list.iter().any(|a| a.opacity(now, delay) < 1.0) {
                    changed = true;
                }
            }
        }
        if changed {
            self.redraw();
        }
        if !self.any_fades() {
            if let Some(t) = self.ivars().fade_timer.borrow_mut().take() {
                t.invalidate();
            }
        }
    }

    // ---- テキスト ----

    fn begin_text(&self, v: CGPoint) {
        self.commit_text();
        let st = state();
        let font_size = (st.width() * 5.0).max(16.0);
        let color = st.color();
        {
            let mut d = self.data_mut();
            d.text_font_size = font_size;
            d.text_color = color;
        }
        let mtm = self.mtm();
        let tf = NSTextField::textFieldWithString(&NSString::from_str(""), mtm);
        let font = bold_font(font_size);
        tf.setFont(Some(&font));
        tf.setTextColor(Some(&color.ns()));
        tf.setBezeled(false);
        tf.setBordered(false);
        tf.setDrawsBackground(false);
        tf.setFocusRingType(NSFocusRingType::None);
        tf.setEditable(true);
        tf.setUsesSingleLineMode(true);
        if let Some(cell) = tf.cell() {
            cell.setWraps(false);
            cell.setScrollable(true);
        }
        unsafe { tf.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(self))) };
        unsafe {
            let keys: [&NSAttributedStringKey; 2] = [NSFontAttributeName, NSForegroundColorAttributeName];
            let fg = color.with_alpha(0.45).ns();
            let values: [&AnyObject; 2] = [&font, &fg];
            let attrs = NSDictionary::from_slices(&keys, &values);
            let placeholder = NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str("テキストを入力"),
                Some(&attrs),
            );
            tf.setPlaceholderAttributedString(Some(&placeholder));
        }
        tf.sizeToFit();
        let size = tf.frame().size;
        tf.setFrame(rect(v.x, v.y - size.height / 2.0, size.width.max(60.0), size.height));
        self.addSubview(&tf);
        *self.ivars().text_field.borrow_mut() = Some(tf.clone());
        if let Some(w) = self.window() {
            w.makeFirstResponder(Some(&tf));
        }
    }

    fn text_did_change(&self) {
        let Some(tf) = self.ivars().text_field.borrow().clone() else { return };
        let font_size = self.data().text_font_size;
        let text = format!("{}  ", tf.stringValue());
        let size = text_size(&text, &bold_font(font_size));
        let mut frame = tf.frame();
        frame.size.width = (size.width.ceil() + 8.0).max(60.0);
        tf.setFrame(frame);
    }

    pub fn commit_text(&self) {
        let Some(tf) = self.ivars().text_field.borrow_mut().take() else { return };
        let string = tf.stringValue().to_string();
        let frame = tf.frame();
        unsafe { tf.setDelegate(None) };
        tf.removeFromSuperview();
        if let Some(w) = self.window() {
            w.makeFirstResponder(Some(self));
        }
        if string.trim().is_empty() {
            return;
        }

        let s = self.zoom_scale();
        let (font_size, color) = {
            let d = self.data();
            (d.text_font_size, d.text_color)
        };
        let st = state();
        let mut a = Annotation::new(Tool::Text, color, st.width() / s, st.fade_enabled());
        a.font_size = font_size / s;
        let o = self.to_content(frame.origin);
        let size: CGSize = text_string(&string, color, font_size).size();
        a.text_rect = rect(o.x, o.y, (size.width + 4.0) / s, frame.size.height / s);
        a.text = string;
        self.finish(a);
    }
}

fn constrained(a: CGPoint, b: CGPoint, tool: Tool, shift: bool) -> CGPoint {
    if !shift {
        return b;
    }
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    match tool {
        Tool::Line | Tool::Arrow => {
            let step = std::f64::consts::FRAC_PI_4;
            let snapped = (dy.atan2(dx) / step).round() * step;
            let len = dx.hypot(dy);
            pt(a.x + snapped.cos() * len, a.y + snapped.sin() * len)
        }
        Tool::Rectangle | Tool::Ellipse | Tool::Blur | Tool::Focus => {
            let m = dx.abs().max(dy.abs());
            pt(a.x + if dx < 0.0 { -m } else { m }, a.y + if dy < 0.0 { -m } else { m })
        }
        _ => b,
    }
}

/// スタンプの大きさ（ズームしていない画面上の大きさ）
fn stamp_size(width: f64) -> f64 {
    width * 6.0 + 24.0
}

/// 番号付きマーカーの直径（ズームしていない画面上の大きさ）
fn counter_size(width: f64) -> f64 {
    width * 3.0 + 26.0
}

/// 何も表示しないカーソル
fn blank_cursor() -> Retained<NSCursor> {
    let block = RcBlock::new(|_r: NSRect| -> Bool { Bool::YES });
    let img = NSImage::imageWithSize_flipped_drawingHandler(CGSize::new(4.0, 4.0), false, &block);
    NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &img, pt(2.0, 2.0))
}

/// 太さと色が分かる丸いカーソル
fn dot_cursor(color: Rgba, diameter: f64) -> Retained<NSCursor> {
    let d = diameter.clamp(5.0, 160.0);
    let size = (d + 6.0).ceil();
    let fill = color.with_alpha(color.a.min(0.85));
    let block = RcBlock::new(move |r: NSRect| -> Bool {
        let circle = NSBezierPath::bezierPathWithOvalInRect(inset(r, 3.0, 3.0));
        fill.ns().setFill();
        circle.fill();
        Rgba::BLACK.with_alpha(0.55).ns().setStroke();
        circle.setLineWidth(2.5);
        circle.stroke();
        Rgba::WHITE.ns().setStroke();
        circle.setLineWidth(1.2);
        circle.stroke();
        Bool::YES
    });
    let img = NSImage::imageWithSize_flipped_drawingHandler(CGSize::new(size, size), false, &block);
    NSCursor::initWithImage_hotSpot(NSCursor::alloc(), &img, pt(size / 2.0, size / 2.0))
}

/// NSView を CanvasView として扱う（同一性の比較用）
pub fn same(a: &CanvasView, b: &CanvasView) -> bool {
    std::ptr::eq(a, b)
}
