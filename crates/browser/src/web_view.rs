use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::{self, NonNull};

use anyhow::{Result, anyhow, bail};
use async_channel::Sender;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
use objc2_foundation::{
    NSDictionary, NSError, NSKeyValueChangeKey, NSKeyValueObservingOptions, NSNumber, NSObject,
    NSObjectNSKeyValueCoding, NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSPoint,
    NSRect, NSSize, NSString, NSURL, NSURLErrorDomain, NSURLRequest, ns_string,
};
use objc2_web_kit::{
    WKContentWorld, WKNavigation, WKNavigationAction, WKNavigationDelegate, WKScriptMessage,
    WKScriptMessageHandler, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    WKWindowFeatures,
};

use crate::agent::{Action, function_body};
use crate::page::{BrowserEvent, Page, parse_css_color};

const OBSERVED: &[&str] = &["URL", "title", "loading", "canGoBack", "canGoForward"];
const BACKGROUND_HANDLER: &str = "background";
const CONSOLE_HANDLER: &str = "console";
const CONSOLE_LINES: usize = 200;
const CONSOLE_LINE_LENGTH: usize = 500;
const EXCEPTION_MESSAGE: &str = "WKJavaScriptExceptionMessage";

const CAPTURE_CONSOLE: &str = r#"(function () {
  const post = (level, args) => {
    try {
      const text = args
        .map((arg) => {
          if (typeof arg === "string") return arg;
          try {
            return JSON.stringify(arg);
          } catch {
            return String(arg);
          }
        })
        .join(" ");
      window.webkit.messageHandlers.console.postMessage(level + ": " + text);
    } catch {}
  };
  for (const level of ["log", "info", "warn", "error", "debug"]) {
    const original = console[level];
    console[level] = function (...args) {
      post(level, args);
      return original.apply(this, args);
    };
  }
  addEventListener("error", (event) =>
    post("error", [event.message + " (" + event.filename + ":" + event.lineno + ")"]),
  );
  addEventListener("unhandledrejection", (event) =>
    post("error", ["Unhandled rejection: " + (event.reason?.stack ?? event.reason)]),
  );
})();"#;
const CANCELLED: isize = -999;
const DEFAULT_WIDTH: f64 = 1024.;
const DEFAULT_HEIGHT: f64 = 768.;

const REPORT_BACKGROUND: &str = r#"(function () {
  let reported = null;
  let scheduled = false;
  function report() {
    scheduled = false;
    const transparent = "rgba(0, 0, 0, 0)";
    let color = document.body ? getComputedStyle(document.body).backgroundColor : transparent;
    if (color === transparent) {
      color = getComputedStyle(document.documentElement).backgroundColor;
    }
    if (color === transparent) {
      color = "rgb(255, 255, 255)";
    }
    if (color !== reported) {
      reported = color;
      window.webkit.messageHandlers.background.postMessage(color);
    }
  }
  function schedule() {
    if (!scheduled) {
      scheduled = true;
      requestAnimationFrame(report);
    }
  }
  report();
  window.addEventListener("load", schedule);
  const observer = new MutationObserver(schedule);
  observer.observe(document.documentElement, { attributes: true });
  if (document.body) {
    observer.observe(document.body, { attributes: true });
  }
  if (document.head) {
    observer.observe(document.head, { attributes: true, childList: true, subtree: true });
  }
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", schedule);
})();"#;

struct DelegateIvars {
    events: Sender<BrowserEvent>,
    console: RefCell<VecDeque<String>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    struct Delegate;

    impl Delegate {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            self.send(BrowserEvent::Changed);
        }
    }

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl WKNavigationDelegate for Delegate {
        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn did_start(&self, _web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.ivars().console.borrow_mut().clear();
            self.send(BrowserEvent::Started);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_to_start(
            &self,
            _web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.failed(error);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(
            &self,
            _web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.failed(error);
        }
    }

    unsafe impl WKUIDelegate for Delegate {
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn open_in_place(
            &self,
            web_view: &WKWebView,
            _configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            _features: &WKWindowFeatures,
        ) -> *mut WKWebView {
            unsafe { web_view.loadRequest(&action.request()) };
            ptr::null_mut()
        }
    }

    unsafe impl WKScriptMessageHandler for Delegate {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            let name = unsafe { message.name() }.to_string();
            let body = unsafe { message.body() };
            let Ok(text) = body.downcast::<NSString>() else {
                return;
            };
            let text = text.to_string();
            match name.as_str() {
                BACKGROUND_HANDLER => {
                    if let Some(color) = parse_css_color(&text) {
                        self.send(BrowserEvent::Background(color));
                    }
                }
                CONSOLE_HANDLER => self.note_console(text),
                _ => {}
            }
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker, events: Sender<BrowserEvent>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateIvars {
            events,
            console: RefCell::new(VecDeque::new()),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn note_console(&self, mut text: String) {
        if let Some((cut, _)) = text.char_indices().nth(CONSOLE_LINE_LENGTH) {
            text.truncate(cut);
            text.push('…');
        }
        let mut console = self.ivars().console.borrow_mut();
        if console.len() == CONSOLE_LINES {
            console.pop_front();
        }
        console.push_back(text);
    }

    fn send(&self, event: BrowserEvent) {
        self.ivars().events.try_send(event).ok();
    }

    fn failed(&self, error: &NSError) {
        let cancelled =
            error.code() == CANCELLED && *error.domain() == *unsafe { NSURLErrorDomain };
        if !cancelled {
            self.send(BrowserEvent::Failed(
                error.localizedDescription().to_string(),
            ));
        }
    }
}

pub struct WebView {
    view: Retained<WKWebView>,
    delegate: Retained<Delegate>,
}

impl WebView {
    pub fn new(events: Sender<BrowserEvent>) -> Result<Self> {
        let Some(mtm) = MainThreadMarker::new() else {
            bail!("the browser can only start on the main thread");
        };
        let delegate = Delegate::new(mtm, events);
        let view = unsafe {
            let configuration = WKWebViewConfiguration::new(mtm);
            configuration.setWebsiteDataStore(&WKWebsiteDataStore::defaultDataStore(mtm));
            let world = WKContentWorld::defaultClientWorld(mtm);
            let controller = configuration.userContentController();
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                WKUserScript::alloc(mtm),
                &NSString::from_str(REPORT_BACKGROUND),
                WKUserScriptInjectionTime::AtDocumentEnd,
                true,
                &world,
            );
            controller.addUserScript(&script);
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*delegate),
                &world,
                &NSString::from_str(BACKGROUND_HANDLER),
            );
            let page_world = WKContentWorld::pageWorld(mtm);
            let console =
                WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                    WKUserScript::alloc(mtm),
                    &NSString::from_str(CAPTURE_CONSOLE),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                    &page_world,
                );
            controller.addUserScript(&console);
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*delegate),
                &page_world,
                &NSString::from_str(CONSOLE_HANDLER),
            );

            let view = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::new(
                    NSPoint::new(0., 0.),
                    NSSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT),
                ),
                &configuration,
            );
            view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            view.setValue_forKey(
                Some(&NSNumber::new_bool(false)),
                ns_string!("drawsBackground"),
            );
            if view.respondsToSelector(sel!(setInspectable:)) {
                view.setInspectable(true);
            }
            for key in OBSERVED {
                view.addObserver_forKeyPath_options_context(
                    &delegate,
                    &NSString::from_str(key),
                    NSKeyValueObservingOptions::New,
                    ptr::null_mut(),
                );
            }
            view
        };
        Ok(Self { view, delegate })
    }

    pub fn ns_view(&self) -> NonNull<c_void> {
        NonNull::from(&*self.view).cast()
    }

    pub fn page(&self) -> Page {
        unsafe {
            Page {
                url: self
                    .view
                    .URL()
                    .and_then(|url| url.absoluteString())
                    .map(|url| url.to_string()),
                title: self
                    .view
                    .title()
                    .map(|title| title.to_string())
                    .filter(|title| !title.trim().is_empty()),
                loading: self.view.isLoading(),
                can_go_back: self.view.canGoBack(),
                can_go_forward: self.view.canGoForward(),
            }
        }
    }

    pub fn load(&self, address: &str) -> Result<()> {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(address)) else {
            bail!("{address} is not an address a browser can open");
        };
        unsafe { self.view.loadRequest(&NSURLRequest::requestWithURL(&url)) };
        Ok(())
    }

    pub fn act(&self, action: &Action, done: impl FnOnce(Result<String>) + 'static) {
        let (script, input) = action.script();
        let body = NSString::from_str(&function_body(script));
        let raw = NSString::from_str(&input.to_string());
        let arguments = NSDictionary::<NSString, AnyObject>::from_slices(
            &[ns_string!("raw")],
            &[&*raw as &AnyObject],
        );
        let done = RefCell::new(Some(done));
        let block = RcBlock::new(move |result: *mut AnyObject, error: *mut NSError| {
            let Some(done) = done.borrow_mut().take() else {
                return;
            };
            if let Some(error) = unsafe { error.as_ref() } {
                done(Err(anyhow!(script_error(error))));
                return;
            }
            let text = unsafe { result.as_ref() }
                .and_then(|result| result.downcast_ref::<NSString>())
                .map(|text| text.to_string())
                .unwrap_or_default();
            done(Ok(text));
        });
        let world = unsafe { WKContentWorld::defaultClientWorld(self.view.mtm()) };
        unsafe {
            self.view
                .callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
                    &body,
                    Some(&arguments),
                    None,
                    &world,
                    Some(&block),
                );
        }
    }

    pub fn screenshot(&self, done: impl FnOnce(Result<Vec<u8>>) + 'static) {
        let done = RefCell::new(Some(done));
        let block =
            RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
                let Some(done) = done.borrow_mut().take() else {
                    return;
                };
                if let Some(error) = unsafe { error.as_ref() } {
                    done(Err(anyhow!(error.localizedDescription().to_string())));
                    return;
                }
                done(unsafe { image.as_ref() }.and_then(png).ok_or_else(|| {
                    anyhow!("the page could not be captured; it may not be on screen")
                }));
            });
        unsafe {
            self.view
                .takeSnapshotWithConfiguration_completionHandler(None, &block);
        }
    }

    pub fn console(&self) -> Vec<String> {
        self.delegate
            .ivars()
            .console
            .borrow()
            .iter()
            .cloned()
            .collect()
    }

    pub fn back(&self) {
        unsafe { self.view.goBack() };
    }

    pub fn forward(&self) {
        unsafe { self.view.goForward() };
    }

    pub fn reload(&self) {
        unsafe { self.view.reload() };
    }

    pub fn stop(&self) {
        unsafe { self.view.stopLoading() };
    }
}

fn png(image: &NSImage) -> Option<Vec<u8>> {
    let tiff = image.TIFFRepresentation()?;
    let bitmap = NSBitmapImageRep::imageRepWithData(&tiff)?;
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(png.to_vec())
}

fn script_error(error: &NSError) -> String {
    let details = error.userInfo();
    let message = details
        .objectForKey(&NSString::from_str(EXCEPTION_MESSAGE))
        .and_then(|message| message.downcast::<NSString>().ok())
        .map(|message| message.to_string());
    message.unwrap_or_else(|| error.localizedDescription().to_string())
}

impl Drop for WebView {
    fn drop(&mut self) {
        unsafe {
            for key in OBSERVED {
                self.view
                    .removeObserver_forKeyPath(&self.delegate, &NSString::from_str(key));
            }
            self.view.stopLoading();
            self.view.setNavigationDelegate(None);
            self.view.setUIDelegate(None);
            self.view
                .configuration()
                .userContentController()
                .removeAllScriptMessageHandlers();
        }
    }
}
