use std::ffi::c_void;
use std::ptr::{self, NonNull};

use anyhow::{Result, bail};
use async_channel::Sender;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_foundation::{
    NSDictionary, NSError, NSKeyValueChangeKey, NSKeyValueObservingOptions, NSNumber, NSObject,
    NSObjectNSKeyValueCoding, NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSRect,
    NSString, NSURL, NSURLErrorDomain, NSURLRequest, ns_string,
};
use objc2_web_kit::{
    WKContentWorld, WKNavigation, WKNavigationAction, WKNavigationDelegate, WKScriptMessage,
    WKScriptMessageHandler, WKUIDelegate, WKUserContentController, WKUserScript,
    WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
    WKWindowFeatures,
};

use crate::page::{BrowserEvent, Page, parse_css_color};

const OBSERVED: &[&str] = &["URL", "title", "loading", "canGoBack", "canGoForward"];
const BACKGROUND_HANDLER: &str = "background";
const CANCELLED: isize = -999;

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
            let body = unsafe { message.body() };
            if let Ok(text) = body.downcast::<NSString>()
                && let Some(color) = parse_css_color(&text.to_string())
            {
                self.send(BrowserEvent::Background(color));
            }
        }
    }
);

impl Delegate {
    fn new(mtm: MainThreadMarker, events: Sender<BrowserEvent>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateIvars { events });
        unsafe { msg_send![super(this), init] }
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

            let view = WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::ZERO,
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
