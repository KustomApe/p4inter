//! モザイク・ぼかし。
//! 画面のライブ映像（自アプリは除外）を範囲ごとに切り抜き、Core Image のフィルタをかけて重ねる。
//! 下のアプリの表示が変わっても、範囲の中は常に隠れたままになる。

use std::cell::{Cell, RefCell};
use std::ptr;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::NSView;
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSArray, NSNumber, NSObjectProtocol, NSPoint, NSRect, NSString};
use objc2_quartz_core::{CALayer, kCAGravityResize};

use crate::capture::Capturer;
use crate::geom::*;
use crate::state::{BlurKind, Rgba};
use crate::zoom::without_animation;

// CIFilter を使うため Core Image を読み込む
#[link(name = "CoreImage", kind = "framework")]
unsafe extern "C" {}

/// モザイクの 1 マスの大きさ（ズームしていない画面上のポイント）
const MOSAIC_BLOCK: f64 = 14.0;
/// ぼかしの半径（同上）
const BLUR_RADIUS: f64 = 16.0;

/// 隠す範囲 1 つ分
pub struct BlurItem {
    /// コンテンツ座標の範囲
    pub rect: CGRect,
    pub kind: BlurKind,
    pub opacity: f64,
}

struct Region {
    /// 範囲で切り抜くレイヤー
    clip: Retained<CALayer>,
    /// 画面全体の映像を表示し、フィルタをかけるレイヤー
    image: Retained<CALayer>,
    /// 今かけているフィルタ（種類と強さ）
    filter: Cell<Option<(BlurKind, i64)>>,
}

pub struct BlurIvars {
    capturer: Rc<Capturer>,
    regions: RefCell<Vec<Region>>,
    subscribed: Cell<bool>,
    /// 映像の取得に失敗した（範囲がすべて消えるまで取得し直さない）
    failed: Cell<bool>,
    surface: RefCell<Option<Retained<AnyObject>>>,
}

define_class!(
    /// モザイク・ぼかしを表示するビュー（ズームの上、注釈の下に配置）
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interBlurView"]
    #[ivars = BlurIvars]
    pub struct BlurView;

    unsafe impl NSObjectProtocol for BlurView {}

    impl BlurView {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            ptr::null_mut()
        }
    }
);

impl BlurView {
    pub fn new(mtm: MainThreadMarker, frame: NSRect, capturer: Rc<Capturer>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(BlurIvars {
            capturer,
            regions: RefCell::new(Vec::new()),
            subscribed: Cell::new(false),
            failed: Cell::new(false),
            surface: RefCell::new(None),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setWantsLayer(true);
        // レイヤーの filters を使うために必要
        this.setLayerUsesCoreImageFilters(true);
        this
    }

    /// 隠す範囲を反映する。`t` は今のズームの変換
    pub fn sync(&self, items: &[BlurItem], t: ZoomTransform) {
        let Some(root) = self.layer() else { return };
        let iv = self.ivars();
        let size = self.bounds().size;
        let backing = self.window().map_or(2.0, |w| w.backingScaleFactor());
        without_animation(|| {
            let mut regions = iv.regions.borrow_mut();
            while regions.len() > items.len() {
                if let Some(r) = regions.pop() {
                    r.clip.removeFromSuperlayer();
                }
            }
            while regions.len() < items.len() {
                let r = new_region(iv.surface.borrow().as_deref());
                root.addSublayer(&r.clip);
                regions.push(r);
            }
            for (r, item) in regions.iter().zip(items) {
                let v = t.apply_rect(item.rect);
                r.clip.setFrame(v);
                r.clip.setOpacity(item.opacity as f32);
                // 画面全体の映像を、範囲の位置が合うようにずらして置く
                r.image.setFrame(rect(
                    -t.origin.x * t.scale - min_x(v),
                    -t.origin.y * t.scale - min_y(v),
                    size.width * t.scale,
                    size.height * t.scale,
                ));
                let strength = match item.kind {
                    BlurKind::Mosaic => MOSAIC_BLOCK,
                    BlurKind::Blur => BLUR_RADIUS,
                } * t.scale
                    * backing;
                let key = (item.kind, strength.round() as i64);
                if r.filter.get() != Some(key) {
                    r.filter.set(Some(key));
                    let filter = match item.kind {
                        BlurKind::Mosaic => ci_filter("CIPixellate", "inputScale", strength),
                        BlurKind::Blur => ci_filter("CIGaussianBlur", "inputRadius", strength),
                    };
                    let filters = filter.map(|f| NSArray::from_retained_slice(&[f]));
                    unsafe { r.image.setFilters(filters.as_deref()) };
                }
            }
        });
        if items.is_empty() {
            iv.failed.set(false);
        }
        let want = !items.is_empty() && !iv.failed.get();
        if want != iv.subscribed.get() {
            iv.subscribed.set(want);
            if want {
                let weak = objc2::rc::Weak::from_retained(&self.retain());
                iv.capturer.subscribe(self as *const Self as usize, move |surface| {
                    if let Some(this) = weak.load() {
                        this.set_surface(Some(surface));
                    }
                });
            } else {
                iv.capturer.unsubscribe(self as *const Self as usize);
                self.set_surface(None);
            }
        }
    }

    /// 映像を取得できなかったとき：購読をやめる（範囲は灰色で隠したまま）
    pub fn capture_failed(&self) {
        let iv = self.ivars();
        iv.failed.set(true);
        if iv.subscribed.replace(false) {
            iv.capturer.unsubscribe(self as *const Self as usize);
            self.set_surface(None);
        }
    }

    fn set_surface(&self, surface: Option<&AnyObject>) {
        let iv = self.ivars();
        *iv.surface.borrow_mut() = surface.map(|s| s.retain());
        without_animation(|| {
            for r in iv.regions.borrow().iter() {
                unsafe { r.image.setContents(surface) };
            }
        });
    }
}

fn new_region(surface: Option<&AnyObject>) -> Region {
    let clip = CALayer::new();
    clip.setMasksToBounds(true);
    // 映像が届くまで（画面収録の権限がない場合も）中身が見えないよう、灰色で覆っておく
    clip.setBackgroundColor(Some(&Rgba::new(0.45, 0.45, 0.47, 1.0).cg()));
    let image = CALayer::new();
    unsafe {
        image.setContentsGravity(kCAGravityResize);
        image.setContents(surface);
    }
    clip.addSublayer(&image);
    Region { clip, image, filter: Cell::new(None) }
}

/// パラメーターを 1 つ指定した CIFilter を作る
fn ci_filter(name: &str, key: &str, value: f64) -> Option<Retained<AnyObject>> {
    let cls = AnyClass::get(c"CIFilter")?;
    let filter: Option<Retained<AnyObject>> = unsafe { msg_send![cls, filterWithName: &*NSString::from_str(name)] };
    let filter = filter?;
    let n = NSNumber::new_f64(value);
    unsafe {
        let _: () = msg_send![&*filter, setDefaults];
        let _: () = msg_send![&*filter, setValue: &*n, forKey: &*NSString::from_str(key)];
    }
    Some(filter)
}
