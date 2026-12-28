//! P4inter — 動画収録向けの、Mac 用の画面注釈ツール

#[cfg(not(target_os = "macos"))]
compile_error!("P4inter は macOS 専用です");

mod annotation;
mod app;
mod blur;
mod canvas;
mod capture;
mod geom;
mod hotkeys;
mod keycodes;
mod overlay;
mod palette;
mod pointer;
mod state;
mod timer;
mod zoom;

use objc2::MainThreadMarker;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

fn main() {
    let mtm = MainThreadMarker::new().expect("P4inter はメインスレッドで起動してください");
    let app = NSApplication::sharedApplication(mtm);
    let delegate = app::AppDelegate::new(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.run();
}
