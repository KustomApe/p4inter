//! 座標計算の小さなヘルパー

use objc2_core_foundation::{CGAffineTransform, CGPoint, CGRect, CGSize};

pub fn pt(x: f64, y: f64) -> CGPoint {
    CGPoint::new(x, y)
}

pub fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
}

pub fn mid(a: CGPoint, b: CGPoint) -> CGPoint {
    pt((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)
}

pub fn dist(a: CGPoint, b: CGPoint) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

pub fn min_x(r: CGRect) -> f64 {
    r.origin.x.min(r.origin.x + r.size.width)
}
pub fn min_y(r: CGRect) -> f64 {
    r.origin.y.min(r.origin.y + r.size.height)
}
pub fn max_x(r: CGRect) -> f64 {
    r.origin.x.max(r.origin.x + r.size.width)
}
pub fn max_y(r: CGRect) -> f64 {
    r.origin.y.max(r.origin.y + r.size.height)
}
pub fn mid_x(r: CGRect) -> f64 {
    r.origin.x + r.size.width / 2.0
}
pub fn mid_y(r: CGRect) -> f64 {
    r.origin.y + r.size.height / 2.0
}

pub fn inset(r: CGRect, dx: f64, dy: f64) -> CGRect {
    rect(
        min_x(r) + dx,
        min_y(r) + dy,
        (r.size.width.abs() - dx * 2.0).max(0.0),
        (r.size.height.abs() - dy * 2.0).max(0.0),
    )
}

/// 2 点を囲む矩形
pub fn rect_from(a: CGPoint, b: CGPoint) -> CGRect {
    rect(a.x.min(b.x), a.y.min(b.y), (b.x - a.x).abs(), (b.y - a.y).abs())
}

pub fn union(a: CGRect, b: CGRect) -> CGRect {
    let x0 = min_x(a).min(min_x(b));
    let y0 = min_y(a).min(min_y(b));
    let x1 = max_x(a).max(max_x(b));
    let y1 = max_y(a).max(max_y(b));
    rect(x0, y0, x1 - x0, y1 - y0)
}

pub fn intersects(a: CGRect, b: CGRect) -> bool {
    min_x(a) < max_x(b) && min_x(b) < max_x(a) && min_y(a) < max_y(b) && min_y(b) < max_y(a)
}

pub fn contains(r: CGRect, p: CGPoint) -> bool {
    p.x >= min_x(r) && p.x < max_x(r) && p.y >= min_y(r) && p.y < max_y(r)
}

/// 範囲ズームの変換（コンテンツ座標 → ビュー座標）。
/// 拡大率 `scale` と、表示範囲の左下 `origin`（コンテンツ座標）で決まる。
#[derive(Clone, Copy, Debug)]
pub struct ZoomTransform {
    pub scale: f64,
    pub origin: CGPoint,
}

impl ZoomTransform {
    pub const IDENTITY: Self = Self {
        scale: 1.0,
        origin: CGPoint { x: 0.0, y: 0.0 },
    };

    pub fn affine(self) -> CGAffineTransform {
        CGAffineTransform {
            a: self.scale,
            b: 0.0,
            c: 0.0,
            d: self.scale,
            tx: -self.origin.x * self.scale,
            ty: -self.origin.y * self.scale,
        }
    }

    pub fn apply_rect(self, r: CGRect) -> CGRect {
        rect(
            (min_x(r) - self.origin.x) * self.scale,
            (min_y(r) - self.origin.y) * self.scale,
            r.size.width.abs() * self.scale,
            r.size.height.abs() * self.scale,
        )
    }

    /// ビュー座標 → コンテンツ座標
    pub fn to_content(self, v: CGPoint) -> CGPoint {
        pt(self.origin.x + v.x / self.scale, self.origin.y + v.y / self.scale)
    }
}
