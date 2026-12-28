//! 画面上の1つの注釈（ストローク・図形・テキスト・スタンプ）。
//! 座標は「コンテンツ座標」（ズームしていない状態の画面座標, 左下原点）で保持する。

use std::cell::Cell;
use std::ptr;

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{
    NSFont, NSFontAttributeName, NSFontWeightBold, NSForegroundColorAttributeName, NSShadow,
    NSShadowAttributeName, NSStringDrawingOptions, NSAttributedStringNSExtendedStringDrawing,
    NSAttributedStringNSStringDrawing,
};
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGContext, CGLineCap, CGLineJoin, CGMutablePath, CGPath, CGPathDrawingMode,
};
use objc2_foundation::{NSAttributedString, NSAttributedStringKey, NSDictionary, NSString};

use crate::geom::*;
use crate::state::{BlurKind, Rgba, StampKind, Tool};

#[derive(Clone, Copy, Debug)]
pub struct StrokePoint {
    pub p: CGPoint,
    pub w: f64,
}

pub const FADE_DURATION: f64 = 0.6;

pub struct Annotation {
    pub tool: Tool,
    pub color: Rgba,
    pub width: f64,
    pub fades: bool,

    pub points: Vec<StrokePoint>,
    pub start: CGPoint,
    pub end: CGPoint,

    pub text: String,
    pub font_size: f64,
    pub text_rect: CGRect,

    /// スタンプの種類（位置は `start`、大きさは `stamp_size`）
    pub stamp: StampKind,
    pub stamp_size: f64,

    /// 番号付きマーカーの番号（位置は `start`、直径は `stamp_size`）
    pub number: u32,
    /// モザイク・ぼかしの種類（範囲は `start`〜`end`）
    pub blur: BlurKind,

    pub finished_at: Cell<Option<f64>>,
}

impl Annotation {
    pub fn new(tool: Tool, color: Rgba, width: f64, fades: bool) -> Self {
        Self {
            tool,
            color,
            width,
            fades,
            points: Vec::new(),
            start: pt(0.0, 0.0),
            end: pt(0.0, 0.0),
            text: String::new(),
            font_size: 24.0,
            text_rect: rect(0.0, 0.0, 0.0, 0.0),
            stamp: StampKind::Check,
            stamp_size: 48.0,
            number: 1,
            blur: BlurKind::Mosaic,
            finished_at: Cell::new(None),
        }
    }

    // ---- フェード ----

    pub fn opacity(&self, now: f64, delay: f64) -> f64 {
        let Some(f) = self.finished_at.get().filter(|_| self.fades) else {
            return 1.0;
        };
        let t = now - f - delay;
        if t <= 0.0 {
            return 1.0;
        }
        (1.0 - t / FADE_DURATION).max(0.0)
    }

    // ---- ジオメトリ ----

    fn max_width(&self) -> f64 {
        if self.tool == Tool::Pen && !self.points.is_empty() {
            return self.points.iter().map(|p| p.w).fold(f64::MIN, f64::max);
        }
        self.width
    }

    fn arrow_head_length(&self) -> f64 {
        (self.width * 4.5).max(14.0)
    }

    fn stamp_rect(&self) -> CGRect {
        let h = self.stamp_size / 2.0;
        rect(self.start.x - h, self.start.y - h, self.stamp_size, self.stamp_size)
    }

    /// 四角・楕円・モザイク・強調の範囲
    pub fn shape_rect(&self) -> CGRect {
        rect_from(self.start, self.end)
    }

    /// 点列を中点＋二次ベジェで滑らかにしたパス
    fn smooth_path(&self) -> CFRetained<CGMutablePath> {
        let path = CGMutablePath::new();
        let pts = &self.points;
        let Some(first) = pts.first() else { return path };
        unsafe {
            CGMutablePath::move_to_point(Some(&path), ptr::null(), first.p.x, first.p.y);
            match pts.len() {
                1 => CGMutablePath::add_line_to_point(Some(&path), ptr::null(), first.p.x, first.p.y),
                2 => CGMutablePath::add_line_to_point(Some(&path), ptr::null(), pts[1].p.x, pts[1].p.y),
                n => {
                    for i in 1..n - 1 {
                        let m = mid(pts[i].p, pts[i + 1].p);
                        CGMutablePath::add_quad_curve_to_point(
                            Some(&path),
                            ptr::null(),
                            pts[i].p.x,
                            pts[i].p.y,
                            m.x,
                            m.y,
                        );
                    }
                    let last = pts[n - 1].p;
                    CGMutablePath::add_line_to_point(Some(&path), ptr::null(), last.x, last.y);
                }
            }
        }
        path
    }

    /// 矢印の軸の終点と、矢じりのパス
    fn arrow_geometry(&self) -> (CGPoint, CFRetained<CGMutablePath>) {
        let (s, e) = (self.start, self.end);
        let (dx, dy) = (e.x - s.x, e.y - s.y);
        let len = dx.hypot(dy).max(0.001);
        let (ux, uy) = (dx / len, dy / len);
        let head_len = self.arrow_head_length().min(len * 0.6);
        let head_half = head_len * 0.55;
        let base = pt(e.x - ux * head_len, e.y - uy * head_len);
        let head = CGMutablePath::new();
        unsafe {
            CGMutablePath::move_to_point(Some(&head), ptr::null(), e.x, e.y);
            CGMutablePath::add_line_to_point(
                Some(&head),
                ptr::null(),
                base.x - uy * head_half,
                base.y + ux * head_half,
            );
            CGMutablePath::add_line_to_point(
                Some(&head),
                ptr::null(),
                base.x + uy * head_half,
                base.y - ux * head_half,
            );
        }
        CGMutablePath::close_subpath(Some(&head));
        // 線の端が三角形からはみ出さないよう、少し内側で止める
        let shaft_end = pt(e.x - ux * head_len * 0.6, e.y - uy * head_len * 0.6);
        (shaft_end, head)
    }

    fn geometry_path(&self) -> CFRetained<CGMutablePath> {
        let path = CGMutablePath::new();
        unsafe {
            match self.tool {
                Tool::Pen | Tool::Highlighter => return self.smooth_path(),
                Tool::Line | Tool::Arrow => {
                    CGMutablePath::move_to_point(Some(&path), ptr::null(), self.start.x, self.start.y);
                    CGMutablePath::add_line_to_point(Some(&path), ptr::null(), self.end.x, self.end.y);
                }
                Tool::Rectangle | Tool::Blur | Tool::Focus => {
                    CGMutablePath::add_rect(Some(&path), ptr::null(), self.shape_rect())
                }
                Tool::Ellipse => {
                    CGMutablePath::add_ellipse_in_rect(Some(&path), ptr::null(), self.shape_rect())
                }
                Tool::Text => CGMutablePath::add_rect(Some(&path), ptr::null(), self.text_rect),
                _ => {}
            }
        }
        path
    }

    /// 再描画範囲（コンテンツ座標）
    pub fn bounds(&self) -> CGRect {
        if self.tool == Tool::Text {
            return inset(self.text_rect, -8.0, -8.0);
        }
        if matches!(self.tool, Tool::Stamp | Tool::Counter) {
            return inset(self.stamp_rect(), -self.stamp_size * 0.15 - 4.0, -self.stamp_size * 0.15 - 4.0);
        }
        if self.tool == Tool::Blur {
            return inset(self.shape_rect(), -4.0, -4.0);
        }
        if self.tool == Tool::Focus {
            // 範囲の外側の画面全体を暗くするので、どこを描き直すときにも関わる
            return rect(-1.0e6, -1.0e6, 2.0e6, 2.0e6);
        }
        let mut pad = self.max_width() / 2.0 + 3.0;
        if self.tool == Tool::Arrow {
            pad += self.arrow_head_length();
        }
        let path = self.geometry_path();
        let bx = CGPath::path_bounding_box(Some(&path));
        inset(bx, -pad, -pad)
    }

    /// 消しゴムの当たり判定
    pub fn hit(&self, p: CGPoint, radius: f64) -> bool {
        if self.tool == Tool::Text {
            return contains(inset(self.text_rect, -radius, -radius), p);
        }
        if self.tool == Tool::Stamp {
            return contains(inset(self.stamp_rect(), -radius, -radius), p);
        }
        if self.tool == Tool::Counter {
            return dist(self.start, p) <= self.stamp_size / 2.0 + radius;
        }
        if self.tool == Tool::Blur {
            return contains(inset(self.shape_rect(), -radius, -radius), p);
        }
        // 強調範囲は枠の線で判定する（範囲の中に書いた線を消すときに巻き込まないように）
        if matches!(self.tool, Tool::Pen | Tool::Highlighter) && self.points.len() == 1 {
            return dist(self.points[0].p, p) <= radius + self.max_width() / 2.0;
        }
        let path = self.geometry_path();
        if self.tool == Tool::Arrow {
            let (_, head) = self.arrow_geometry();
            unsafe { CGMutablePath::add_path(Some(&path), ptr::null(), Some(&head)) };
        }
        unsafe {
            let Some(area) = CGPath::new_copy_by_stroking_path(
                Some(&path),
                ptr::null(),
                self.max_width() + radius * 2.0,
                CGLineCap::Round,
                CGLineJoin::Round,
                10.0,
            ) else {
                return false;
            };
            CGPath::contains_point(Some(&area), ptr::null(), p, false)
        }
    }

    // ---- 描画 ----

    pub fn draw(&self, ctx: &CGContext, opacity: f64) {
        let alpha = opacity * if self.tool == Tool::Highlighter { 0.38 } else { 1.0 };
        if alpha <= 0.001 {
            return;
        }
        let c = Some(ctx);
        CGContext::save_g_state(c);
        // 半透明時に線の重なりが濃くならないよう、透明レイヤーにまとめて合成する
        let layered = alpha < 0.999 && self.tool != Tool::Highlighter;
        CGContext::set_alpha(c, alpha);
        if layered {
            unsafe { CGContext::begin_transparency_layer(c, None) };
        }
        self.draw_opaque(ctx);
        if layered {
            CGContext::end_transparency_layer(c);
        }
        CGContext::restore_g_state(c);
    }

    fn draw_opaque(&self, ctx: &CGContext) {
        let c = Some(ctx);
        let cg = self.color.cg();
        CGContext::set_stroke_color_with_color(c, Some(&cg));
        CGContext::set_fill_color_with_color(c, Some(&cg));
        CGContext::set_line_cap(c, CGLineCap::Round);
        CGContext::set_line_join(c, CGLineJoin::Round);

        match self.tool {
            Tool::Pen => self.draw_pen(ctx),
            Tool::Highlighter => {
                CGContext::set_line_width(c, self.width);
                if self.points.len() == 1 {
                    let p = self.points[0].p;
                    let w = self.width;
                    CGContext::fill_ellipse_in_rect(c, rect(p.x - w / 2.0, p.y - w / 2.0, w, w));
                } else {
                    CGContext::add_path(c, Some(&self.smooth_path()));
                    CGContext::stroke_path(c);
                }
            }
            Tool::Line => {
                CGContext::set_line_width(c, self.width);
                CGContext::move_to_point(c, self.start.x, self.start.y);
                CGContext::add_line_to_point(c, self.end.x, self.end.y);
                CGContext::stroke_path(c);
            }
            Tool::Arrow => {
                let (shaft_end, head) = self.arrow_geometry();
                CGContext::set_line_width(c, self.width);
                CGContext::move_to_point(c, self.start.x, self.start.y);
                CGContext::add_line_to_point(c, shaft_end.x, shaft_end.y);
                CGContext::stroke_path(c);
                CGContext::add_path(c, Some(&head));
                CGContext::set_line_width(c, (self.width * 0.5).max(1.0));
                CGContext::draw_path(c, CGPathDrawingMode::FillStroke);
            }
            Tool::Rectangle => {
                CGContext::set_line_width(c, self.width);
                CGContext::stroke_rect(c, self.shape_rect());
            }
            Tool::Ellipse => {
                CGContext::set_line_width(c, self.width);
                CGContext::stroke_ellipse_in_rect(c, self.shape_rect());
            }
            Tool::Text => self.draw_text(),
            Tool::Stamp => self.draw_stamp(ctx),
            Tool::Counter => self.draw_counter(ctx),
            // モザイクと強調はキャンバスがまとめて描く
            _ => {}
        }
    }

    fn draw_stamp(&self, ctx: &CGContext) {
        let c = Some(ctx);
        let size = self.stamp_size;
        let center = self.start;
        let h = size / 2.0;
        // 単位正方形 [-1, 1] の座標を実際の位置へ
        let at = |x: f64, y: f64| pt(center.x + x * h, center.y + y * h);
        // 影は全体にまとめて付ける（重なった部分が濃くならないように）
        CGContext::set_shadow_with_color(
            c,
            CGSize::new(0.0, -1.5),
            size * 0.08,
            Some(&Rgba::BLACK.with_alpha(0.4).cg()),
        );
        unsafe { CGContext::begin_transparency_layer(c, None) };
        match self.stamp {
            StampKind::Check => {
                CGContext::set_line_width(c, size * 0.17);
                let (a, b, e) = (at(-0.72, 0.02), at(-0.22, -0.52), at(0.78, 0.62));
                CGContext::move_to_point(c, a.x, a.y);
                CGContext::add_line_to_point(c, b.x, b.y);
                CGContext::add_line_to_point(c, e.x, e.y);
                CGContext::stroke_path(c);
            }
            StampKind::Cross => {
                CGContext::set_line_width(c, size * 0.17);
                for (a, b) in [(at(-0.6, -0.6), at(0.6, 0.6)), (at(-0.6, 0.6), at(0.6, -0.6))] {
                    CGContext::move_to_point(c, a.x, a.y);
                    CGContext::add_line_to_point(c, b.x, b.y);
                }
                CGContext::stroke_path(c);
            }
            StampKind::Star => {
                for i in 0..10 {
                    let r = if i % 2 == 0 { 1.0 } else { 0.42 };
                    let angle = std::f64::consts::FRAC_PI_2 + i as f64 * std::f64::consts::PI / 5.0;
                    let p = at(angle.cos() * r, angle.sin() * r - 0.08);
                    if i == 0 {
                        CGContext::move_to_point(c, p.x, p.y);
                    } else {
                        CGContext::add_line_to_point(c, p.x, p.y);
                    }
                }
                CGContext::close_path(c);
                CGContext::fill_path(c);
            }
            StampKind::Heart => {
                // 2 つの円と、その接線で結んだ下向きの三角形
                let (lobe_r, lobe_y, lobe_x) = (0.5, 0.32, 0.46);
                let tip = (0.0, -0.9);
                let tangent = |cx: f64, outer_sign: f64| -> (f64, f64) {
                    let (dx, dy) = (tip.0 - cx, tip.1 - lobe_y);
                    let d = dx.hypot(dy);
                    let base = dy.atan2(dx);
                    let a = base + outer_sign * (lobe_r / d).acos();
                    (cx + lobe_r * a.cos(), lobe_y + lobe_r * a.sin())
                };
                for cx in [-lobe_x, lobe_x] {
                    let o = at(cx - lobe_r, lobe_y - lobe_r);
                    CGContext::fill_ellipse_in_rect(c, rect(o.x, o.y, lobe_r * size, lobe_r * size));
                }
                let l = tangent(-lobe_x, -1.0);
                let r = tangent(lobe_x, 1.0);
                let pts = [at(l.0, l.1), at(tip.0, tip.1), at(r.0, r.1), at(lobe_x, lobe_y), at(-lobe_x, lobe_y)];
                CGContext::move_to_point(c, pts[0].x, pts[0].y);
                for p in &pts[1..] {
                    CGContext::add_line_to_point(c, p.x, p.y);
                }
                CGContext::close_path(c);
                CGContext::fill_path(c);
            }
            StampKind::Question => {
                let s = plain_text_string("?", self.color, size * 1.15);
                let ts = s.size();
                s.drawAtPoint(pt(center.x - ts.width / 2.0, center.y - ts.height / 2.0));
            }
        }
        CGContext::end_transparency_layer(c);
    }

    fn draw_counter(&self, ctx: &CGContext) {
        let c = Some(ctx);
        let d = self.stamp_size;
        let circle = rect(self.start.x - d / 2.0, self.start.y - d / 2.0, d, d);
        let col = self.color;
        // 明るい色の上では文字を黒にする
        let light = 0.299 * col.r + 0.587 * col.g + 0.114 * col.b > 0.72;
        let ink = if light { Rgba::new(0.1, 0.1, 0.1, 1.0) } else { Rgba::WHITE };
        CGContext::set_shadow_with_color(c, CGSize::new(0.0, -1.5), d * 0.08, Some(&Rgba::BLACK.with_alpha(0.4).cg()));
        unsafe { CGContext::begin_transparency_layer(c, None) };
        CGContext::fill_ellipse_in_rect(c, circle);
        let border = (d * 0.07).max(1.5);
        CGContext::set_stroke_color_with_color(c, Some(&if light { Rgba::BLACK.with_alpha(0.55) } else { Rgba::WHITE }.cg()));
        CGContext::set_line_width(c, border);
        CGContext::stroke_ellipse_in_rect(c, inset(circle, border / 2.0, border / 2.0));
        let text = self.number.to_string();
        let ratio = match text.chars().count() {
            1 => 0.6,
            2 => 0.48,
            _ => 0.36,
        };
        let s = plain_text_string(&text, ink, d * ratio);
        let ts = s.size();
        s.drawAtPoint(pt(self.start.x - ts.width / 2.0, self.start.y - ts.height / 2.0));
        CGContext::end_transparency_layer(c);
    }

    fn draw_pen(&self, ctx: &CGContext) {
        let c = Some(ctx);
        let pts = &self.points;
        let Some(first) = pts.first() else { return };
        if pts.len() == 1 {
            let w = first.w;
            CGContext::fill_ellipse_in_rect(c, rect(first.p.x - w / 2.0, first.p.y - w / 2.0, w, w));
            return;
        }
        let (lo, hi) = pts
            .iter()
            .fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.w), hi.max(p.w)));
        if hi - lo < 0.01 {
            CGContext::set_line_width(c, first.w);
            CGContext::add_path(c, Some(&self.smooth_path()));
            CGContext::stroke_path(c);
            return;
        }
        // 筆圧で太さが変わる場合は区間ごとに描く
        let mut prev_end = first.p;
        let mut prev_w = first.w;
        for i in 1..pts.len() {
            let cur = pts[i];
            let is_last = i == pts.len() - 1;
            let seg_end = if is_last { cur.p } else { mid(cur.p, pts[i + 1].p) };
            CGContext::begin_path(c);
            CGContext::move_to_point(c, prev_end.x, prev_end.y);
            if is_last {
                CGContext::add_line_to_point(c, seg_end.x, seg_end.y);
            } else {
                CGContext::add_quad_curve_to_point(c, cur.p.x, cur.p.y, seg_end.x, seg_end.y);
            }
            CGContext::set_line_width(c, (prev_w + cur.w) / 2.0);
            CGContext::stroke_path(c);
            prev_end = seg_end;
            prev_w = cur.w;
        }
    }

    fn draw_text(&self) {
        let s = text_string(&self.text, self.color, self.font_size);
        let r = self.text_rect;
        // NSTextField（枠なし）の文字位置に合わせる
        let target = rect(min_x(r) + 2.0, min_y(r), r.size.width + 1000.0, r.size.height);
        s.drawWithRect_options_context(target, NSStringDrawingOptions::UsesLineFragmentOrigin, None);
    }
}

pub fn bold_font(size: f64) -> Retained<NSFont> {
    unsafe { NSFont::systemFontOfSize_weight(size, NSFontWeightBold) }
}

/// テキスト注釈の文字属性（太字・影付き）
pub fn text_string(text: &str, color: Rgba, font_size: f64) -> Retained<NSAttributedString> {
    let shadow = NSShadow::new();
    shadow.setShadowColor(Some(&Rgba::BLACK.with_alpha(0.35).ns()));
    shadow.setShadowBlurRadius(3.0);
    shadow.setShadowOffset(CGSize::new(0.0, -1.0));
    let font = bold_font(font_size);
    let fg = color.ns();
    unsafe {
        let keys: [&NSAttributedStringKey; 3] =
            [NSFontAttributeName, NSForegroundColorAttributeName, NSShadowAttributeName];
        let values: [&AnyObject; 3] = [&font, &fg, &shadow];
        let attrs = NSDictionary::from_slices(&keys, &values);
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&attrs),
        )
    }
}

/// 影なしの太字の文字列（影は呼び出し側で付ける）
fn plain_text_string(text: &str, color: Rgba, font_size: f64) -> Retained<NSAttributedString> {
    let font = bold_font(font_size);
    let fg = color.ns();
    unsafe {
        let keys: [&NSAttributedStringKey; 2] = [NSFontAttributeName, NSForegroundColorAttributeName];
        let values: [&AnyObject; 2] = [&font, &fg];
        let attrs = NSDictionary::from_slices(&keys, &values);
        NSAttributedString::initWithString_attributes(NSAttributedString::alloc(), &NSString::from_str(text), Some(&attrs))
    }
}

/// 文字列を指定フォントで描いたときの大きさ
pub fn text_size(text: &str, font: &NSFont) -> CGSize {
    unsafe {
        let keys: [&NSAttributedStringKey; 1] = [NSFontAttributeName];
        let values: [&AnyObject; 1] = [font];
        let attrs = NSDictionary::from_slices(&keys, &values);
        let s = NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&attrs),
        );
        s.size()
    }
}
