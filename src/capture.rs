//! 1つのディスプレイの映像を ScreenCaptureKit でライブ取得する。
//! 自アプリのウィンドウ（注釈・拡大鏡・ズーム）は除外する。
//! 購読者がいる間だけストリームを動かす。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
use objc2_core_video::CVPixelBufferGetIOSurface;
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCFrameStatus, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamDelegate, SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType,
};

/// スレッドをまたいで値を運ぶための包み（中身はメインスレッドでしか触らない）
struct SendBox<T>(T);
unsafe impl<T> Send for SendBox<T> {}
impl<T> SendBox<T> {
    fn take(self) -> T {
        self.0
    }
}

pub type ErrorHandler = Rc<dyn Fn(String)>;
type Subscriber = Rc<dyn Fn(&AnyObject)>;

pub struct Capturer {
    token: usize,
    display_id: u32,
    scale_factor: f64,
    output: Retained<StreamOutput>,
    queue: DispatchRetained<DispatchQueue>,
    stream: RefCell<Option<Retained<SCStream>>>,
    subscribers: RefCell<Vec<(usize, Subscriber)>>,
    generation: Cell<u64>,
    last_surface: RefCell<Option<Retained<AnyObject>>>,
    on_error: RefCell<Option<ErrorHandler>>,
}

thread_local! {
    static REGISTRY: RefCell<HashMap<usize, Weak<Capturer>>> = RefCell::new(HashMap::new());
    static NEXT_TOKEN: Cell<usize> = const { Cell::new(1) };
}

fn lookup(token: usize) -> Option<Rc<Capturer>> {
    REGISTRY.with(|r| r.borrow().get(&token).and_then(Weak::upgrade))
}

impl Drop for Capturer {
    fn drop(&mut self) {
        REGISTRY.with(|r| r.borrow_mut().remove(&self.token));
        if let Some(s) = self.stream.borrow_mut().take() {
            unsafe { s.stopCaptureWithCompletionHandler(None) };
        }
    }
}

impl Capturer {
    pub fn new(display_id: u32, scale_factor: f64) -> Rc<Self> {
        let token = NEXT_TOKEN.with(|t| {
            let v = t.get();
            t.set(v + 1);
            v
        });
        let c = Rc::new(Self {
            token,
            display_id,
            scale_factor,
            output: StreamOutput::new(token),
            queue: DispatchQueue::new("p4inter.capture", None),
            stream: RefCell::new(None),
            subscribers: RefCell::new(Vec::new()),
            generation: Cell::new(0),
            last_surface: RefCell::new(None),
            on_error: RefCell::new(None),
        });
        REGISTRY.with(|r| r.borrow_mut().insert(token, Rc::downgrade(&c)));
        c
    }

    pub fn set_on_error(&self, handler: ErrorHandler) {
        *self.on_error.borrow_mut() = Some(handler);
    }

    /// 映像の購読を始める。`owner` は購読者を区別するための値
    pub fn subscribe(&self, owner: usize, handler: impl Fn(&AnyObject) + 'static) {
        let handler: Subscriber = Rc::new(handler);
        let was_empty = {
            let mut subs = self.subscribers.borrow_mut();
            let was_empty = subs.is_empty();
            subs.retain(|(o, _)| *o != owner);
            subs.push((owner, handler.clone()));
            was_empty
        };
        if was_empty {
            self.start();
        } else {
            let last = self.last_surface.borrow().clone();
            if let Some(s) = last {
                handler(&s);
            }
        }
    }

    pub fn unsubscribe(&self, owner: usize) {
        let now_empty = {
            let mut subs = self.subscribers.borrow_mut();
            let before = subs.len();
            subs.retain(|(o, _)| *o != owner);
            before != subs.len() && subs.is_empty()
        };
        if now_empty {
            self.stop();
        }
    }

    fn has_subscribers(&self) -> bool {
        !self.subscribers.borrow().is_empty()
    }

    fn start(&self) {
        let gen_id = self.generation.get() + 1;
        self.generation.set(gen_id);
        *self.last_surface.borrow_mut() = None;

        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess();
            self.fail("画面収録の権限がありません。".into(), gen_id);
            return;
        }

        let token = self.token;
        let block = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
            let content = unsafe { Retained::retain(content) };
            let error = unsafe { Retained::retain(error) }.map(|e| e.localizedDescription().to_string());
            let payload = SendBox((content, error));
            DispatchQueue::main().exec_async(move || {
                let (content, error) = payload.take();
                let Some(this) = lookup(token) else { return };
                match content {
                    Some(content) => this.did_get_content(&content, gen_id),
                    None => this.fail(error.unwrap_or_else(|| "画面の情報を取得できませんでした。".into()), gen_id),
                }
            });
        });
        unsafe {
            SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
                false, true, &block,
            );
        }
    }

    fn did_get_content(&self, content: &SCShareableContent, gen_id: u64) {
        if gen_id != self.generation.get() || !self.has_subscribers() {
            return;
        }
        let displays = unsafe { content.displays() };
        let Some(display) = displays.iter().find(|d| unsafe { d.displayID() } == self.display_id) else {
            self.fail("対象のディスプレイが見つかりませんでした。".into(), gen_id);
            return;
        };

        let pid = std::process::id() as i32;
        let filter = unsafe {
            let apps = content.applications();
            let mine: Vec<_> = apps.iter().filter(|a| a.processID() == pid).collect();
            if mine.is_empty() {
                let windows = content.windows();
                let my_windows: Vec<_> = windows
                    .iter()
                    .filter(|w| w.owningApplication().is_some_and(|a| a.processID() == pid))
                    .collect();
                SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &NSArray::from_retained_slice(&my_windows),
                )
            } else {
                SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &NSArray::from_retained_slice(&mine),
                    &NSArray::new(),
                )
            }
        };

        let config = unsafe { SCStreamConfiguration::new() };
        unsafe {
            config.setWidth((display.width() as f64 * self.scale_factor).round() as usize);
            config.setHeight((display.height() as f64 * self.scale_factor).round() as usize);
            config.setMinimumFrameInterval(CMTime {
                value: 1,
                timescale: 60,
                flags: CMTimeFlags::Valid,
                epoch: 0,
            });
            config.setPixelFormat(u32::from_be_bytes(*b"BGRA"));
            config.setShowsCursor(false);
            config.setQueueDepth(5);
        }

        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                Some(ProtocolObject::from_ref(&*self.output)),
            )
        };
        if let Err(e) = unsafe {
            stream.addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*self.output),
                SCStreamOutputType::Screen,
                Some(&self.queue),
            )
        } {
            self.fail(e.localizedDescription().to_string(), gen_id);
            return;
        }

        let token = self.token;
        let stream_box = SendBox(stream.clone());
        let block = RcBlock::new(move |error: *mut NSError| {
            let error = unsafe { Retained::retain(error) }.map(|e| e.localizedDescription().to_string());
            let stream = SendBox(stream_box.0.clone());
            DispatchQueue::main().exec_async(move || {
                let stream = stream.take();
                let Some(this) = lookup(token) else {
                    unsafe { stream.stopCaptureWithCompletionHandler(None) };
                    return;
                };
                if let Some(msg) = error {
                    this.fail(msg, gen_id);
                } else if gen_id == this.generation.get() && this.has_subscribers() {
                    *this.stream.borrow_mut() = Some(stream);
                } else {
                    unsafe { stream.stopCaptureWithCompletionHandler(None) };
                }
            });
        });
        unsafe { stream.startCaptureWithCompletionHandler(Some(&block)) };
    }

    fn fail(&self, message: String, gen_id: u64) {
        if gen_id != self.generation.get() {
            return;
        }
        let handler = self.on_error.borrow().clone();
        if let Some(h) = handler {
            // 呼び出し元の処理が終わってから通知する
            let token = self.token;
            let msg = SendBox((h, message));
            DispatchQueue::main().exec_async(move || {
                let (h, message) = msg.take();
                if lookup(token).is_some_and(|c| c.generation.get() == gen_id) {
                    h(message);
                }
            });
        }
    }

    fn stop(&self) {
        self.generation.set(self.generation.get() + 1);
        *self.last_surface.borrow_mut() = None;
        if let Some(s) = self.stream.borrow_mut().take() {
            unsafe { s.stopCaptureWithCompletionHandler(None) };
        }
    }

    fn is_current(&self, stream_ptr: usize) -> bool {
        self.stream
            .borrow()
            .as_ref()
            .is_some_and(|s| Retained::as_ptr(s) as usize == stream_ptr)
    }

    fn deliver(&self, stream_ptr: usize, surface: Retained<AnyObject>) {
        if !self.is_current(stream_ptr) {
            return;
        }
        *self.last_surface.borrow_mut() = Some(surface.clone());
        let subs: Vec<Subscriber> = self.subscribers.borrow().iter().map(|(_, h)| h.clone()).collect();
        for h in subs {
            h(&surface);
        }
    }

    fn stream_stopped(&self, stream_ptr: usize, message: String) {
        if !self.is_current(stream_ptr) {
            return;
        }
        *self.stream.borrow_mut() = None;
        let handler = self.on_error.borrow().clone();
        if let Some(h) = handler {
            h(message);
        }
    }
}

/// SCStream の出力とエラーを受け取るオブジェクト（キャプチャ用キューで呼ばれる）
pub struct StreamOutputIvars {
    token: usize,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "P4interStreamOutput"]
    #[ivars = StreamOutputIvars]
    pub struct StreamOutput;

    unsafe impl NSObjectProtocol for StreamOutput {}

    unsafe impl SCStreamOutput for StreamOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        unsafe fn stream_did_output(
            &self,
            stream: &SCStream,
            sample_buffer: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind != SCStreamOutputType::Screen {
                return;
            }
            let Some(surface) = (unsafe { complete_frame_surface(sample_buffer) }) else {
                return;
            };
            let token = self.ivars().token;
            let stream_ptr = stream as *const SCStream as usize;
            let payload = SendBox(surface);
            DispatchQueue::main().exec_async(move || {
                let surface = payload.take();
                if let Some(c) = lookup(token) {
                    c.deliver(stream_ptr, surface);
                }
            });
        }
    }

    unsafe impl SCStreamDelegate for StreamOutput {
        #[unsafe(method(stream:didStopWithError:))]
        unsafe fn stream_did_stop(&self, stream: &SCStream, error: &NSError) {
            let token = self.ivars().token;
            let stream_ptr = stream as *const SCStream as usize;
            let message = error.localizedDescription().to_string();
            DispatchQueue::main().exec_async(move || {
                if let Some(c) = lookup(token) {
                    c.stream_stopped(stream_ptr, message);
                }
            });
        }
    }
);

impl StreamOutput {
    fn new(token: usize) -> Retained<Self> {
        let this = Self::alloc().set_ivars(StreamOutputIvars { token });
        unsafe { msg_send![super(this), init] }
    }
}

/// 完成したフレームなら、その IOSurface を（CALayer の contents に渡せる形で）返す
unsafe fn complete_frame_surface(sample_buffer: &CMSampleBuffer) -> Option<Retained<AnyObject>> {
    unsafe {
        if !sample_buffer.is_valid() {
            return None;
        }
        let attachments = sample_buffer.sample_attachments_array(false)?;
        // CFArray<CFDictionary> は NSArray<NSDictionary> と相互に変換できる
        let attachments: &NSArray<NSDictionary<NSString, AnyObject>> =
            &*(&*attachments as *const _ as *const NSArray<NSDictionary<NSString, AnyObject>>);
        let info = attachments.firstObject()?;
        let status = info.objectForKey(SCStreamFrameInfoStatus)?;
        let status = status.downcast::<NSNumber>().ok()?;
        if status.integerValue() != SCFrameStatus::Complete.0 {
            return None;
        }
        let image = sample_buffer.image_buffer()?;
        let surface = CVPixelBufferGetIOSurface(Some(&image))?;
        // IOSurfaceRef は IOSurface（Objective-C オブジェクト）と相互に変換できる
        let ptr: *mut AnyObject = (&*surface as *const objc2_io_surface::IOSurfaceRef).cast_mut().cast();
        Retained::retain(ptr)
    }
}
