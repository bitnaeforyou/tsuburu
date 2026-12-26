//! Swiping in from the left edge to go back, everywhere but the reader.
//!
//! WKWebView only does this when asked, and the shell never asked. The reader
//! turns pages by swiping sideways, and the system's edge swipe would win over
//! a page turn that starts near the edge, so it is asked for only while the
//! window shows something else.
//!
//! The shell does not wait to be told which screen is showing: it watches the
//! address the webview itself reports, which changes with every screen,
//! Back included. There is no message that could be lost, and while the
//! address is not known the swipe stays off.

// Named by path because the root workspace's test loads this file through
// `#[path]`, which would look for `ios.rs` beside it instead.
#[cfg(target_os = "ios")]
#[path = "back_swipe/ios.rs"]
mod ios;
#[cfg(target_os = "ios")]
pub use ios::follow_reader;

/// Whether the edge swipe may go back while the window shows `address`.
///
/// The reader is a work's address with a page in it, `#/g/<id>?p=<page>`, as
/// `web/src/lib/router.ts` reads it. Any page that is not empty counts here,
/// even one the router would not take as a number: keeping the swipe off on
/// a page that is not the reader costs a gesture, and leaving it on in the
/// reader costs a page turn.
///
/// The router reads the query with `URLSearchParams`, which decodes the keys,
/// so `%70` is a `p` there and here alike.
pub fn allows_back_swipe(address: Option<&str>) -> bool {
    let Some(address) = address else { return false };
    let fragment = address.split_once('#').map_or("", |(_, fragment)| fragment);
    !shows_reader(fragment)
}

fn shows_reader(fragment: &str) -> bool {
    let (path, query) = fragment.split_once('?').unwrap_or((fragment, ""));
    let Some(id) = path.strip_prefix("/g/") else { return false };
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    query.split('&').any(|pair| {
        let (key, page) = pair.split_once('=').unwrap_or((pair, ""));
        is_page_key(key) && !page.is_empty()
    })
}

/// A key that decodes to `p` is written either as `p` or as `%70`, with the
/// hex digits in either case.
fn is_page_key(key: &str) -> bool {
    key == "p" || key.eq_ignore_ascii_case("%70")
}

/// The shell is outside the root workspace, so these run from there:
/// `crates/tsuburu-server/tests/ios_back_swipe.rs` builds this file.
#[cfg(test)]
mod tests {
    use super::*;

    /// The addresses the interface's router is tested against too, so the two
    /// cannot come to disagree about which one is the reader.
    const READER_ADDRESSES: &str = include_str!("../../../web/src/lib/readerAddresses.txt");

    #[test]
    fn agrees_with_the_router_on_every_listed_address() {
        let mut checked = 0;
        for line in READER_ADDRESSES.lines().filter(|line| !line.trim().is_empty()) {
            let (kind, fragment) = line.split_once(' ').expect("a kind, a space and an address");
            let reading = match kind {
                "reader" => true,
                "elsewhere" => false,
                other => panic!("unknown kind {other}"),
            };
            let address = format!("http://127.0.0.1:8420/#{fragment}");
            assert_eq!(allows_back_swipe(Some(&address)), !reading, "{line}");
            checked += 1;
        }
        assert!(checked > 0, "the list is empty");
    }

    #[test]
    fn stays_off_while_the_address_is_unknown() {
        assert!(!allows_back_swipe(None));
    }

    #[test]
    fn is_on_before_the_interface_has_picked_a_screen() {
        assert!(allows_back_swipe(Some("http://127.0.0.1:8420/")));
        assert!(allows_back_swipe(Some("http://127.0.0.1:8420/#")));
    }

    #[test]
    fn stays_off_on_any_page_the_router_might_read() {
        assert!(!allows_back_swipe(Some("http://127.0.0.1:8420/#/g/123?p=abc")));
        assert!(!allows_back_swipe(Some("http://127.0.0.1:8420/#/g/123?p=&p=4")));
        assert!(!allows_back_swipe(Some("http://127.0.0.1:8420/#/g/123?%70=3")));
    }
}
