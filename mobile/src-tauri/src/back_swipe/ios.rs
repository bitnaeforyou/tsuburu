use std::ffi::c_void;
use std::ptr;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{define_class, msg_send, AllocAnyThread};
use objc2_foundation::{
    NSDictionary, NSKeyValueChangeKey, NSKeyValueObservingOptions,
    NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSString, NSURL,
};

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and this class
    // overrides nothing NSObject relies on.
    #[unsafe(super(NSObject))]
    struct AddressObserver;

    impl AddressObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            _key_path: Option<&NSString>,
            webview: Option<&AnyObject>,
            _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
            _context: *mut c_void,
        ) {
            if let Some(webview) = webview {
                apply(webview);
            }
        }
    }

    unsafe impl NSObjectProtocol for AddressObserver {}
);

/// Keeps the back swipe of the WKWebView at `webview` in step with the screen
/// it shows, from now on: off in the reader and while the address is not
/// known, on everywhere else.
///
/// It must be called on the main thread, which is where Tauri runs
/// `with_webview`, with the pointer its `inner()` returns. The observer is
/// never removed: the window it watches is the app's only one and lasts as
/// long as the app does.
pub fn follow_reader(webview: *mut c_void) {
    // SAFETY: `inner()` is a live WKWebView, and a WKWebView is an NSObject.
    let webview = unsafe { &*webview.cast::<NSObject>() };
    let observer: Retained<AddressObserver> =
        unsafe { msg_send![super(AddressObserver::alloc().set_ivars(())), init] };
    // SAFETY: `URL` is a key path WKWebView documents as observable. The
    // observer is leaked below, so it outlives the webview it is registered
    // with, and a null context is fine for a class nothing else observes from.
    // `Initial` reports the address the webview has now as well.
    unsafe {
        webview.addObserver_forKeyPath_options_context(
            &observer,
            &NSString::from_str("URL"),
            NSKeyValueObservingOptions::Initial | NSKeyValueObservingOptions::New,
            ptr::null_mut(),
        );
    }
    std::mem::forget(observer);
}

fn apply(webview: &AnyObject) {
    // SAFETY: KVO calls back with the object it was registered on, the
    // WKWebView, whose `URL` is an optional NSURL.
    let url: Option<Retained<NSURL>> = unsafe { msg_send![webview, URL] };
    let address = url.and_then(|url| url.absoluteString()).map(|address| address.to_string());
    let allowed = super::allows_back_swipe(address.as_deref());
    // SAFETY: a WKWebView property setter taking a BOOL, called on the main
    // thread, where KVO reports the webview's own changes.
    unsafe {
        let () = msg_send![webview, setAllowsBackForwardNavigationGestures: allowed];
    }
}
