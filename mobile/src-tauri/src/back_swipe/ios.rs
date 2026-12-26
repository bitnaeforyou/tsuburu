use std::ffi::c_void;
use std::ptr;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{define_class, msg_send};
use objc2_foundation::{
    NSDictionary, NSKeyValueChangeKey, NSKeyValueObservingOptions,
    NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSString, NSURL,
};
// On a line of its own: the root's and the shell's rustfmt styles sort a
// capitalised name among the lowercase `objc2` paths above differently.
use objc2::AnyThread;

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
/// known, on everywhere else. A null `webview` is left alone.
///
/// The observer is never removed: the window it watches is the app's only one
/// and lasts as long as the app does.
///
/// # Safety
///
/// `webview` must be null or point to a live WKWebView, such as the one
/// Tauri's `PlatformWebview::inner()` returns, and the call must be made on
/// the main thread, where WebKit expects its properties to be set and where
/// Tauri runs `with_webview`.
pub unsafe fn follow_reader(webview: *mut c_void) {
    // SAFETY: the caller promises a live WKWebView or null, and a WKWebView
    // is an NSObject.
    let Some(webview) = (unsafe { webview.cast::<NSObject>().as_ref() }) else { return };
    let allocated = AddressObserver::alloc().set_ivars(());
    // SAFETY: NSObject's designated initializer, on a freshly allocated
    // instance whose (empty) ivars are set.
    let observer: Retained<AddressObserver> = unsafe { msg_send![super(allocated), init] };
    // SAFETY: `URL` is a key path WKWebView documents as observable. The
    // observer is leaked below, so it outlives the webview it is registered
    // with, and a null context is fine for a class nothing else observes from.
    // `Initial` reports the address the webview has now as well. The callback
    // reads `URL` itself, so the change it is sent carries nothing it needs.
    unsafe {
        webview.addObserver_forKeyPath_options_context(
            &observer,
            &NSString::from_str("URL"),
            NSKeyValueObservingOptions::Initial,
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
