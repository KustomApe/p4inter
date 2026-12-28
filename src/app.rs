//! 起動処理、メニューバー、ホットキーの登録、状態変更の通知

use std::cell::{Cell, OnceCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSApplication, NSApplicationDelegate, NSColorPanel, NSControlStateValueOff,
    NSControlStateValueOn, NSEvent, NSEventModifierFlags, NSImage, NSMenu, NSMenuDelegate,
    NSMenuItem, NSStatusBar, NSStatusItem, NSSquareStatusItemLength,
};
use objc2_foundation::{NSNotification, NSObject, NSObjectProtocol, NSString, ns_string};

use crate::hotkeys::{self, CONTROL_KEY, OPTION_KEY};
use crate::keycodes as kc;
use crate::overlay::{self, ALERT_LEVEL};
use crate::palette;
use crate::timer;
use crate::state::{Change, State, Tool};

thread_local! {
    static STATE: &'static State = Box::leak(Box::new(State::load()));
    static STATUS_ITEM: OnceCell<Retained<NSStatusItem>> = const { OnceCell::new() };
    static STARTED: Cell<bool> = const { Cell::new(false) };
}

/// アプリ全体で共有する状態（メインスレッド専用）
pub fn state() -> &'static State {
    STATE.with(|s| *s)
}

/// 状態が変わったら、関係する画面要素に反映する
pub fn notify(change: Change) {
    if !STARTED.with(Cell::get) {
        return;
    }
    overlay::state_changed(change);
    match change {
        Change::Drawing => update_status_icon(),
        Change::PaletteVisible => palette::apply_visibility(),
        Change::HidePaletteFromCapture => palette::apply_sharing(),
        _ => {}
    }
    palette::refresh();
}

pub fn toggle_palette() {
    palette::toggle();
}

fn update_status_icon() {
    let name = if state().drawing() { "pencil.tip.crop.circle.fill" } else { "pencil.tip.crop.circle" };
    let Some(mtm) = MainThreadMarker::new() else { return };
    STATUS_ITEM.with(|s| {
        let Some(item) = s.get() else { return };
        let Some(button) = item.button(mtm) else { return };
        let img = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            Some(ns_string!("P4inter")),
        );
        if let Some(img) = &img {
            img.setTemplate(true);
        }
        button.setImage(img.as_deref());
    });
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "P4interAppDelegate"]
    pub struct AppDelegate;

    unsafe impl NSObjectProtocol for AppDelegate {}

    unsafe impl NSApplicationDelegate for AppDelegate {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _n: &NSNotification) {
            self.launch();
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _app: &NSApplication, _has_visible: bool) -> bool {
            state().set_palette_visible(true);
            true
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _n: &NSNotification) {
            overlay::shutdown();
        }

        #[unsafe(method(applicationDidChangeScreenParameters:))]
        fn did_change_screen_parameters(&self, _n: &NSNotification) {
            overlay::rebuild();
        }
    }

    unsafe impl NSMenuDelegate for AppDelegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            self.build_status_menu(menu);
        }
    }

    impl AppDelegate {
        #[unsafe(method(toggleDrawing:))]
        fn toggle_drawing(&self, _sender: Option<&AnyObject>) {
            overlay::toggle_drawing();
        }

        #[unsafe(method(zoomTool:))]
        fn zoom_tool(&self, _sender: Option<&AnyObject>) {
            overlay::toggle_zoom_tool();
        }

        #[unsafe(method(liveZoom:))]
        fn live_zoom(&self, _sender: Option<&AnyObject>) {
            overlay::toggle_live_zoom();
        }

        #[unsafe(method(laser:))]
        fn laser(&self, _sender: Option<&AnyObject>) {
            toggle_tool(Tool::Laser);
        }

        #[unsafe(method(breakTimer:))]
        fn break_timer(&self, _sender: Option<&AnyObject>) {
            timer::toggle();
        }

        #[unsafe(method(cursorHighlight:))]
        fn cursor_highlight(&self, _sender: Option<&AnyObject>) {
            toggle_cursor_highlight();
        }

        #[unsafe(method(showClicks:))]
        fn show_clicks(&self, _sender: Option<&AnyObject>) {
            let st = state();
            st.set_show_clicks(!st.show_clicks());
        }

        #[unsafe(method(magnifier:))]
        fn magnifier(&self, _sender: Option<&AnyObject>) {
            overlay::select(Tool::Magnifier);
        }

        #[unsafe(method(spotlight:))]
        fn spotlight(&self, _sender: Option<&AnyObject>) {
            overlay::select(Tool::Spotlight);
        }

        #[unsafe(method(clearAll:))]
        fn clear_all(&self, _sender: Option<&AnyObject>) {
            overlay::clear_all();
        }

        #[unsafe(method(togglePalette:))]
        fn toggle_palette_action(&self, _sender: Option<&AnyObject>) {
            palette::toggle();
        }

        #[unsafe(method(showHelp:))]
        fn show_help(&self, _sender: Option<&AnyObject>) {
            show_help(self.mtm());
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }
    }
);

impl AppDelegate {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        unsafe { msg_send![super(Self::alloc(mtm).set_ivars(())), init] }
    }

    fn launch(&self) {
        let mtm = self.mtm();
        // ペンの入力をなめらかにするため、イベントの間引きを無効化
        NSEvent::setMouseCoalescingEnabled(false);

        setup_main_menu(mtm);
        overlay::start();
        palette::create(mtm);
        NSColorPanel::sharedColorPanel(mtm).setLevel(ALERT_LEVEL);

        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
        let menu = NSMenu::new(mtm);
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        item.setMenu(Some(&menu));
        STATUS_ITEM.with(|s| {
            let _ = s.set(item);
        });
        STARTED.with(|s| s.set(true));
        update_status_icon();
        register_hot_keys();
    }

    fn build_status_menu(&self, menu: &NSMenu) {
        let mtm = self.mtm();
        menu.removeAllItems();
        let target: &AnyObject = self;
        let ctrl_opt = NSEventModifierFlags::Control | NSEventModifierFlags::Option;
        let add = |title: &str, action: Sel, key: &str, mods: NSEventModifierFlags| -> Retained<NSMenuItem> {
            let item = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(title),
                    Some(action),
                    &NSString::from_str(key),
                )
            };
            item.setKeyEquivalentModifierMask(mods);
            unsafe { item.setTarget(Some(target)) };
            menu.addItem(&item);
            item
        };
        let drawing = state().drawing();
        add(if drawing { "描画モードを終了" } else { "描画モードを開始" }, sel!(toggleDrawing:), "d", ctrl_opt);
        add("範囲ズーム", sel!(zoomTool:), "z", ctrl_opt);
        add("ライブズーム", sel!(liveZoom:), "l", ctrl_opt);
        add("拡大鏡", sel!(magnifier:), "m", ctrl_opt);
        add("スポットライト", sel!(spotlight:), "s", ctrl_opt);
        add("レーザーポインター", sel!(laser:), "v", ctrl_opt);
        add(if timer::active() { "ブレイクタイマーを終了" } else { "ブレイクタイマー" }, sel!(breakTimer:), "t", ctrl_opt);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let st = state();
        let on_off = |b: bool| if b { NSControlStateValueOn } else { NSControlStateValueOff };
        add("カーソルを強調", sel!(cursorHighlight:), "c", ctrl_opt).setState(on_off(st.cursor_highlight()));
        add("クリックを表示", sel!(showClicks:), "", ctrl_opt).setState(on_off(st.show_clicks()));
        add("すべて消去", sel!(clearAll:), "x", ctrl_opt);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        let p = add("パレットを表示", sel!(togglePalette:), "p", ctrl_opt);
        p.setState(if palette::is_visible() { NSControlStateValueOn } else { NSControlStateValueOff });
        add("ショートカット一覧…", sel!(showHelp:), "", ctrl_opt);
        let failures = hotkeys::failures();
        if !failures.is_empty() {
            let warn = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(&format!("登録できなかったホットキー: {}", failures.join(" "))),
                    None,
                    ns_string!(""),
                )
            };
            warn.setEnabled(false);
            menu.addItem(&warn);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        add("P4inter を終了", sel!(quit:), "q", NSEventModifierFlags::Command);
    }
}

fn register_hot_keys() {
    let mods = CONTROL_KEY | OPTION_KEY;
    hotkeys::register(kc::D, mods, "⌃⌥D", overlay::toggle_drawing);
    hotkeys::register(kc::Z, mods, "⌃⌥Z", overlay::toggle_zoom_tool);
    hotkeys::register(kc::L, mods, "⌃⌥L", overlay::toggle_live_zoom);
    hotkeys::register(kc::UP_ARROW, mods, "⌃⌥↑", || overlay::zoom_by(1.25));
    hotkeys::register(kc::DOWN_ARROW, mods, "⌃⌥↓", || overlay::zoom_by(0.8));
    hotkeys::register(kc::V, mods, "⌃⌥V", || toggle_tool(Tool::Laser));
    hotkeys::register(kc::C, mods, "⌃⌥C", toggle_cursor_highlight);
    hotkeys::register(kc::M, mods, "⌃⌥M", || toggle_tool(Tool::Magnifier));
    hotkeys::register(kc::S, mods, "⌃⌥S", || toggle_tool(Tool::Spotlight));
    hotkeys::register(kc::X, mods, "⌃⌥X", overlay::clear_all);
    hotkeys::register(kc::P, mods, "⌃⌥P", palette::toggle);
    hotkeys::register(kc::T, mods, "⌃⌥T", timer::toggle);
}

fn toggle_cursor_highlight() {
    let st = state();
    st.set_cursor_highlight(!st.cursor_highlight());
}

/// そのツールを使用中なら描画モードを終了し、そうでなければ選ぶ
fn toggle_tool(tool: Tool) {
    let st = state();
    if st.drawing() && st.tool() == tool {
        overlay::set_drawing(false);
    } else {
        overlay::select(tool);
    }
}

const HELP: &str = "【どこでも使えるホットキー】
⌃⌥D  描画モード 開始／終了
⌃⌥Z  範囲ズーム（ズーム中は解除）
⌃⌥L  ライブズーム（ズームしたまま下のアプリを操作できる）
⌃⌥↑ / ⌃⌥↓  ズームの倍率を上げる／下げる
⌃⌥M  拡大鏡
⌃⌥S  スポットライト
⌃⌥V  レーザーポインター
⌃⌥C  カーソルを強調 オン／オフ
⌃⌥T  ブレイクタイマー（↑↓ で1分ずつ調整、Space 一時停止、R 最初から、Esc 終了）
⌃⌥X  すべて消去
⌃⌥P  パレット表示／非表示

【描画モード中のキー】
P ペン　H 蛍光ペン　L 直線　A 矢印
R 四角　O 楕円　T テキスト　E 消しゴム
G スタンプ（もう一度押すと ✓ ✕ ★ ♥ ? を切替）
N 番号付きマーカー（①②③… の順に置く）
U モザイク（もう一度押すと ぼかし に切替）
D 範囲の強調（ドラッグした範囲の外を暗くする）
V レーザーポインター
S スポットライト　M 拡大鏡　Z 範囲ズーム
1〜8 色　[ ] または - = または ↑↓ 太さ
F 自動消去 切替　W 白板　B 黒板
（白板・黒板は描画モード終了で自動的に解除）
⌘Z 元に戻す　⇧⌘Z やり直し
Delete / X すべて消去　Tab パレット
Esc 操作キャンセル → ズーム解除 → 描画モード終了

【マウス・ペン】
Shift＋ドラッグ：直線/矢印は45°刻み、四角/楕円/モザイク/強調は正方形/正円
ペンの消しゴム側：自動で消しゴム
拡大鏡：スクロールで倍率、⌥＋スクロールでサイズ
スポットライト：スクロールで半径
範囲ズーム：ドラッグで範囲指定（クリックで前回の倍率）
  ズーム中はスクロール/ピンチで倍率、2本指スクロール/右ドラッグで移動
  カーソルを画面の端に寄せると、その方向へ移動
ライブズーム：カーソルに追従。⌃⌥D で、その表示のまま書き込み";

#[allow(deprecated)]
fn show_help(mtm: MainThreadMarker) {
    overlay::set_drawing(false);
    let alert = NSAlert::new(mtm);
    alert.setMessageText(ns_string!("P4inter ショートカット"));
    alert.setInformativeText(&NSString::from_str(HELP));
    alert.window().setLevel(ALERT_LEVEL);
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    alert.runModal();
}

/// メインメニュー（テキスト入力のコピー＆ペースト用）
fn setup_main_menu(mtm: MainThreadMarker) {
    let item = |title: &str, action: Sel, key: &str| -> Retained<NSMenuItem> {
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        }
    };
    let main = NSMenu::new(mtm);

    let app_item = NSMenuItem::new(mtm);
    let app_menu = NSMenu::new(mtm);
    app_menu.addItem(&item("P4inter を終了", sel!(terminate:), "q"));
    app_item.setSubmenu(Some(&app_menu));
    main.addItem(&app_item);

    let edit_item = NSMenuItem::new(mtm);
    let edit = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("編集"));
    edit.addItem(&item("カット", sel!(cut:), "x"));
    edit.addItem(&item("コピー", sel!(copy:), "c"));
    edit.addItem(&item("ペースト", sel!(paste:), "v"));
    edit.addItem(&item("すべてを選択", sel!(selectAll:), "a"));
    edit_item.setSubmenu(Some(&edit));
    main.addItem(&edit_item);

    NSApplication::sharedApplication(mtm).setMainMenu(Some(&main));
}
