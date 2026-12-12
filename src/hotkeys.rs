//! Carbon の RegisterEventHotKey を使ったグローバルホットキー
//! （アクセシビリティ権限なしで動作する）

use std::cell::RefCell;
use std::ffi::c_void;
use std::ptr;

use dispatch2::DispatchQueue;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

#[repr(C)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

type EventHandlerProc =
    extern "C" fn(call_ref: *mut c_void, event: *mut c_void, user_data: *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn RegisterEventHotKey(
        key_code: u32,
        modifiers: u32,
        id: EventHotKeyID,
        target: *mut c_void,
        options: u32,
        out_ref: *mut *mut c_void,
    ) -> i32;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: EventHandlerProc,
        num_types: u32,
        list: *const EventTypeSpec,
        user_data: *mut c_void,
        out_ref: *mut *mut c_void,
    ) -> i32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        desired_type: u32,
        actual_type: *mut u32,
        buffer_size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

const fn four_cc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}

const SIGNATURE: u32 = four_cc(b"P4NT");
const K_EVENT_CLASS_KEYBOARD: u32 = four_cc(b"keyb");
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
const K_EVENT_PARAM_DIRECT_OBJECT: u32 = four_cc(b"----");
const TYPE_EVENT_HOT_KEY_ID: u32 = four_cc(b"hkid");

pub const CONTROL_KEY: u32 = 1 << 12;
pub const OPTION_KEY: u32 = 1 << 11;

#[derive(Default)]
struct Center {
    handlers: Vec<Box<dyn Fn()>>,
    installed: bool,
    failures: Vec<String>,
}

thread_local! {
    static CENTER: RefCell<Center> = RefCell::new(Center::default());
}

extern "C" fn on_hot_key(_call: *mut c_void, event: *mut c_void, _user: *mut c_void) -> i32 {
    let mut hk = EventHotKeyID::default();
    let status = unsafe {
        GetEventParameter(
            event,
            K_EVENT_PARAM_DIRECT_OBJECT,
            TYPE_EVENT_HOT_KEY_ID,
            ptr::null_mut(),
            size_of::<EventHotKeyID>(),
            ptr::null_mut(),
            (&mut hk as *mut EventHotKeyID).cast(),
        )
    };
    if status != 0 || hk.signature != SIGNATURE {
        return status;
    }
    // ハンドラの中でモーダル表示などをしても安全なように、次のランループで呼ぶ
    let id = hk.id as usize;
    DispatchQueue::main().exec_async(move || fire(id));
    0
}

fn fire(id: usize) {
    // ハンドラ実行中に借用を持たないよう、一時的に取り出して呼ぶ
    let handler = CENTER.with(|c| {
        let mut c = c.borrow_mut();
        c.handlers.get_mut(id).map(|h| std::mem::replace(h, Box::new(|| {})))
    });
    if let Some(h) = handler {
        h();
        CENTER.with(|c| c.borrow_mut().handlers[id] = h);
    }
}

fn install_if_needed() {
    let installed = CENTER.with(|c| std::mem::replace(&mut c.borrow_mut().installed, true));
    if installed {
        return;
    }
    let spec = EventTypeSpec {
        event_class: K_EVENT_CLASS_KEYBOARD,
        event_kind: K_EVENT_HOT_KEY_PRESSED,
    };
    unsafe {
        InstallEventHandler(
            GetApplicationEventTarget(),
            on_hot_key,
            1,
            &spec,
            ptr::null_mut(),
            ptr::null_mut(),
        );
    }
}

/// ホットキーを登録する。失敗したら false
pub fn register(key_code: u16, modifiers: u32, label: &str, handler: impl Fn() + 'static) -> bool {
    install_if_needed();
    let id = CENTER.with(|c| c.borrow().handlers.len());
    let mut out: *mut c_void = ptr::null_mut();
    let status = unsafe {
        RegisterEventHotKey(
            key_code as u32,
            modifiers,
            EventHotKeyID { signature: SIGNATURE, id: id as u32 },
            GetApplicationEventTarget(),
            0,
            &mut out,
        )
    };
    CENTER.with(|c| {
        let mut c = c.borrow_mut();
        // id と添字を一致させるため、失敗時も空のハンドラを積む
        if status == 0 && !out.is_null() {
            c.handlers.push(Box::new(handler));
            true
        } else {
            eprintln!("P4inter: ホットキー登録失敗 {label} ({status})");
            c.handlers.push(Box::new(|| {}));
            c.failures.push(label.to_string());
            false
        }
    })
}

/// 登録できなかったホットキーの表記
pub fn failures() -> Vec<String> {
    CENTER.with(|c| c.borrow().failures.clone())
}
