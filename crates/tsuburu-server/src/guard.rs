//! Keeping other people's web pages out of this one's server.
//!
//! The program serves an HTTP API on a port of this machine with no password
//! on it, because everything it answers already belongs to whoever is sitting
//! here. That reasoning holds only as long as the thing asking is this
//! program's own interface, and a browser will happily let any page on the
//! internet ask instead. Two ways in, and both are closed here.
//!
//! **A name that resolves here.** A page at `evil.example` can have its name
//! answer `127.0.0.1` a minute after it was loaded; the browser then treats
//! this server's replies as that site's own and hands them over. What the
//! attack cannot do is fake an address - rebinding is a DNS trick, and
//! `127.0.0.1` is not a DNS name. So a request whose `Host` is anything but
//! `localhost` or a loopback address is not from anyone who could have meant
//! this server.
//!
//! **A form on another page.** A `POST` with no unusual headers is sent
//! without asking permission first, and the reply being unreadable does not
//! undo it: the update would have been applied, the model switched on, the
//! corpus fetched. Browsers say where such a request came from, so anything
//! that changes something has to come from here.
//!
//! On loopback only loopback addresses and `localhost` are taken. Somebody
//! who started it with `--host 0.0.0.0` has put it on a network on purpose,
//! and it is opened there by its LAN address; any address is taken then,
//! since none can be rebound. A name still can, so one is taken only when
//! whoever started the server listed it ([`AllowedHosts`]), usually the name
//! a reverse proxy in front of it forwards. [`Reach`] is how the server says
//! which of the two it is.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::sync::Arc;

/// Who can open this server, as the person who started it decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Bound to a loopback address: the only thing that can reach it is a
    /// program on this machine, and a name pointed here is a trick.
    ThisMachine,
    /// Bound wider, so it is meant to be opened from somewhere else. Any IP
    /// address but `0.0.0.0` and `[::]` is taken as a `Host`, and so are
    /// `localhost` and the [`AllowedHosts`]; see [`Area`] for what stays open.
    Network,
}

/// The names besides an address and `localhost` that a server under
/// [`Reach::Network`] answers to, as whoever started it listed them.
///
/// Compared without case and without the port. A trailing dot is not
/// removed, as it is not for `localhost`: `tsuburu.lan.` is allowed only if
/// it is listed that way. Under [`Reach::ThisMachine`] these change nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllowedHosts(Arc<[String]>);

impl AllowedHosts {
    /// Takes the names trimmed and lower-cased, with any `:port` dropped the
    /// way a request's `Host` is read; empty entries are skipped.
    ///
    /// # Errors
    ///
    /// [`InvalidHostName`] for the first entry no `Host` could ever equal:
    /// one with a scheme, a path, a wildcard, a space inside, or a character
    /// other than an ASCII letter, digit, `-`, `.` or `_` (a browser sends a
    /// non-ASCII name in its `xn--` form); one ending in a colon with no port
    /// after it; one with an empty label, such as
    /// the `.tsuburu.lan` other tools read as "and its subdomains" (a single
    /// trailing dot is kept); one whose last label is all digits, which a
    /// browser reads as an address. An IP address, with or without brackets
    /// or a port, is refused too: every address is answered already.
    pub fn parse<I, S>(entries: I) -> Result<Self, InvalidHostName>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.as_ref().trim();
            if entry.is_empty() {
                continue;
            }
            let name = host_of(entry).to_ascii_lowercase();
            if let Some(reason) = why_never_matched(entry, &name) {
                return Err(InvalidHostName { entry: entry.to_string(), reason });
            }
            names.push(name);
        }
        Ok(Self(names.into()))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The names in the order they were given.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    /// Whether the host of `authority`, already lower-cased, is listed.
    fn admits(&self, authority: &str) -> bool {
        let host = host_of(authority);
        self.0.iter().any(|name| name == host)
    }
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')
}

/// Why no `Host` would ever equal `name`, the port-less `entry`, if so.
fn why_never_matched(entry: &str, name: &str) -> Option<NeverMatched> {
    if let Some(fault) = fault_before_the_colon(entry, name) {
        return Some(fault);
    }
    let bare = entry.trim_end_matches(':');
    if bare.len() == entry.len() {
        return fault_in_the_name(name);
    }
    // The colon is named only when it is the one fault: removing it from
    // `http://tsuburu.lan:` would still leave an entry that never matches.
    // An address ends in at most two colons (`fe80::`), so of the shorter
    // forms only those can be one; the rest are not tried, however many
    // colons the operator typed.
    for kept in [2, 1, 0] {
        let Some(form) = entry.get(..bare.len() + kept).filter(|form| form.len() < entry.len())
        else {
            continue;
        };
        if let Some(fault) = fault_before_the_colon(form, &host_of(form).to_ascii_lowercase()) {
            return Some(fault);
        }
    }
    let name = host_of(bare).to_ascii_lowercase();
    Some(fault_in_the_name(&name).unwrap_or(NeverMatched::EmptyPort))
}

/// What makes `entry` never match whatever follows it.
fn fault_before_the_colon(entry: &str, name: &str) -> Option<NeverMatched> {
    // `fe80::1` loses its last group to port stripping, so it is tried whole.
    if entry.parse::<std::net::IpAddr>().is_ok() || name.parse::<std::net::IpAddr>().is_ok() {
        return Some(NeverMatched::IpAddress);
    }
    if entry.starts_with('[') {
        return Some(NeverMatched::NotAName);
    }
    None
}

/// What keeps the host name of an entry with no trailing colon from ever
/// matching.
fn fault_in_the_name(name: &str) -> Option<NeverMatched> {
    if name.is_empty() || !name.chars().all(is_name_char) {
        return Some(NeverMatched::NotAName);
    }
    let labels = name.strip_suffix('.').unwrap_or(name);
    if labels.split('.').any(str::is_empty) {
        return Some(NeverMatched::EmptyLabel);
    }
    if labels.rsplit('.').next().is_some_and(|last| last.bytes().all(|b| b.is_ascii_digit())) {
        return Some(NeverMatched::NumericLastLabel);
    }
    None
}

/// An entry given to [`AllowedHosts::parse`] that is not a bare host name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidHostName {
    entry: String,
    reason: NeverMatched,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NeverMatched {
    NotAName,
    EmptyPort,
    EmptyLabel,
    NumericLastLabel,
    IpAddress,
}

impl InvalidHostName {
    /// The entry as it was given, trimmed.
    pub fn entry(&self) -> &str {
        &self.entry
    }
}

impl std::fmt::Display for InvalidHostName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let entry = &self.entry;
        match self.reason {
            NeverMatched::NotAName => write!(
                f,
                "`{entry}` can never match a request's host; give a bare host name such as \
                 tsuburu.example.lan, without a scheme, path, wildcard or brackets \
                 (a non-ASCII name in its xn-- form)"
            ),
            NeverMatched::EmptyPort => write!(
                f,
                "`{entry}` ends in a colon with no port after it, so it can never match a \
                 request's host; give the name alone, such as tsuburu.example.lan, or with \
                 its port, such as tsuburu.example.lan:8443"
            ),
            NeverMatched::EmptyLabel => write!(
                f,
                "`{entry}` has an empty label, so it can never match a request's host; \
                 subdomains are not matched, so list each name on its own, such as \
                 tsuburu.example.lan"
            ),
            NeverMatched::NumericLastLabel => write!(
                f,
                "`{entry}` ends in a number, so a browser never sends it as a name; give a \
                 host name such as tsuburu.example.lan, not a port"
            ),
            NeverMatched::IpAddress => write!(
                f,
                "`{entry}` is an IP address, which needs no entry: every address is already \
                 answered"
            ),
        }
    }
}

impl std::error::Error for InvalidHostName {}

/// What [`only_this_machine`] judges a `Host` by.
#[derive(Debug, Clone)]
pub(crate) struct Admission {
    pub(crate) reach: Reach,
    pub(crate) allowed_hosts: AllowedHosts,
}

pub(crate) async fn only_this_machine(
    State(admission): State<Admission>,
    request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let host = match requested_host(&request) {
        Ok(host) => host,
        Err(why) => return refuse(why).into_response(),
    };
    if let Some(host) = &host
        && let Some(why) = host_refusal(&admission, host)
    {
        return refuse(&why).into_response();
    }

    let is_read = matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    let accepted = match Area::of(request.uri().path()) {
        Area::Api => Some(ITS_OWN_PAGES),
        Area::Images => Some(ITS_OWN_PAGES_OR_THE_READER),
        Area::Pages if !is_read => Some(ITS_OWN_PAGES_OR_THE_READER),
        Area::Pages => None,
    };
    if let Some(accepted) = accepted
        && !came_from_here(headers, host.as_deref(), accepted)
    {
        return refuse("this only takes requests from its own pages").into_response();
    }

    next.run(request).await
}

/// The lower-cased `host:port` a request was sent to, or why it is refused.
///
/// A `Host` header that is there but empty or not readable text is refused
/// like a host that is not allowed: a browser always writes the host it is
/// opening. So is more than one `Host`, since a browser writes exactly one
/// and a proxy in front may route by a different one than is judged here.
/// `null` means nobody only in an `Origin`; as a `Host` it is a name like any
/// other and judged as one, and a scheme in a `Host` is kept, so it names
/// no host.
///
/// The request line's authority (HTTP/2 `:authority`, or an absolute URI)
/// has to name the same host and port as a `Host` beside it, since a proxy
/// in front may route by either. With no `Host` that authority is used, and
/// with neither nothing is judged: every browser
/// names the host it opens, so a request naming none was not sent by one,
/// and a browser is the only thing these guards are about. That holds only
/// while a browser's `Host` reaches this server, so a proxy in front must
/// forward it.
fn requested_host(request: &Request) -> Result<Option<String>, &'static str> {
    let mut hosts = request.headers().get_all(header::HOST).iter();
    let Some(value) = hosts.next() else {
        return Ok(request.uri().authority().map(|a| a.as_str().to_ascii_lowercase()));
    };
    if hosts.next().is_some() {
        return Err(REPEATED_HOST);
    }
    let value = value.to_str().map(str::trim).unwrap_or_default();
    if value.is_empty() {
        return Err(UNREADABLE_HOST);
    }
    let host = value.to_ascii_lowercase();
    if let Some(target) = request.uri().authority()
        && !same_host_and_port(&host, &target.as_str().to_ascii_lowercase())
    {
        return Err(HOST_DIFFERS_FROM_TARGET);
    }
    Ok(Some(host))
}

const UNREADABLE_HOST: &str = "refused a request whose Host header is empty or not readable; \
     this server answers only to the host a browser names";

const REPEATED_HOST: &str = "refused a request with more than one Host header; \
     a browser names exactly one host";

const HOST_DIFFERS_FROM_TARGET: &str = "refused a request whose Host header names another host \
     or port than its request line; a browser names one host";

/// Why a request for the lower-cased `host` is refused, if it is.
fn host_refusal(admission: &Admission, host: &str) -> Option<String> {
    match admission.reach {
        Reach::ThisMachine if !reachable_by_name(host) => Some(
            "this server answers only to this machine's own loopback address or localhost; \
             a forwarded or LAN address is refused"
                .to_string(),
        ),
        Reach::ThisMachine => None,
        Reach::Network if is_unspecified(host) => Some(open_instead_of_unspecified(host)),
        Reach::Network if is_address_or_localhost(host) => None,
        Reach::Network if admission.allowed_hosts.admits(host) => None,
        Reach::Network => Some(match host.parse::<std::net::Ipv6Addr>() {
            Ok(ip) => unbracketed_ipv6_refusal(host, ip),
            Err(_) => match shown_name(host) {
                Some(name) => format!("refused the name {name}: {NAME_NOT_ALLOWED}"),
                None => NAME_NOT_ALLOWED.to_string(),
            },
        }),
    }
}

/// The refusal for an IPv6 address written without brackets, which is no
/// address in a `Host` and no name either. `host` parsed as `ip`, so it is
/// printable and short enough to show whole.
fn unbracketed_ipv6_refusal(host: &str, ip: std::net::Ipv6Addr) -> String {
    let refusal = format!(
        "refused {host}: an IPv6 address in a Host is read only in brackets, such as [::1]:8420"
    );
    if ip.to_canonical().is_unspecified() {
        format!("{refusal}; {}", open_instead_of_unspecified(""))
    } else {
        refusal
    }
}

/// Why a name is refused under [`Reach::Network`]. The README quotes it.
const NAME_NOT_ALLOWED: &str = "this server answers to an IP address or localhost, and to a name \
     only if it was started with --allow-host <name> or with the name in TSUBURU_ALLOW_HOSTS \
     (comma-separated)";

/// How much of a refused name is repeated back; a `Host` can be as long as
/// the client likes.
const SHOWN_NAME_LIMIT: usize = 64;

/// The host of `authority` as it can be shown in a refusal: cut to
/// [`SHOWN_NAME_LIMIT`], and only if it is printable ASCII.
fn shown_name(authority: &str) -> Option<String> {
    let host = host_of(authority);
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_graphic()) {
        return None;
    }
    Some(match host.get(..SHOWN_NAME_LIMIT) {
        Some(cut) if cut.len() < host.len() => format!("{cut}..."),
        _ => host.to_string(),
    })
}

/// Keeps every answer out of other pages' frames and out of content sniffing.
///
/// A framed copy of the interface would make the reader's clicks this
/// program's own requests, which [`only_this_machine`] has to let through.
/// Only `frame-ancestors` for now: a full policy for scripts and styles would
/// have to be checked against everything the interface loads.
///
/// The interface is served from this one origin and asks nothing of any
/// other, so every answer is also kept from other pages' `<img>` and
/// `<script>` loads, and no request it makes names the page it came from.
pub async fn forbid_framing(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("frame-ancestors 'none'"),
    );
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

/// Which part of the server a path asks for, as far as who may ask.
///
/// Held by prefix, not route by route, so a new handler is guarded the day it
/// is added. A page elsewhere cannot read what the API answers, but an
/// `<img>` pointed at it still sets the work going: a fetch from hitomi, a
/// write to the library, a scan of the snapshot. The interface asks for all of
/// it from its own origin, so holding it costs the interface nothing.
///
/// This rests on Fetch Metadata. Where the browser sends none, a read from
/// another site carries neither `Sec-Fetch-Site` nor `Origin` and cannot be
/// told from a client that is not a browser. Under [`Reach::ThisMachine`]
/// only loopback and `localhost` get this far, and one case stays open:
/// WebKit before 16.4, which sends no Fetch Metadata to any address. Under
/// [`Reach::Network`] `0.0.0.0`, `[::]` and names nobody listed are refused
/// before this, and that case stays open together with a plain-HTTP address
/// or listed name that is not loopback, which is how the container is
/// usually opened on a local network. Such reads stay open until the server
/// hands its pages a per-run token; changes are still held to the `Origin`
/// comparison there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Area {
    Api,
    Images,
    /// The interface itself: `/` and its files, which a link from anywhere
    /// may open.
    Pages,
}

impl Area {
    fn of(path: &str) -> Self {
        if path.starts_with("/api/") {
            Self::Api
        } else if path.starts_with("/img/") || path.starts_with("/tn/") {
            Self::Images
        } else {
            Self::Pages
        }
    }
}

/// The interface reaches its API only by `fetch` and by links on its own
/// pages, both `same-origin`. `none` is left out: it also marks a navigation
/// the browser started from outside, a link in a mail for one, and it stays
/// `none` across the redirects that follow, so another site can cause it.
const ITS_OWN_PAGES: &[&str] = &["same-origin"];

/// `none` added: a typed address or a bookmark, and an image opened in a tab
/// of its own. `same-site` is never here: for an address the site ignores the
/// port, so every other program serving pages on this machine would count as
/// this one.
const ITS_OWN_PAGES_OR_THE_READER: &[&str] = &["same-origin", "none"];

/// Whether a request was made by this program's own interface rather than by
/// a page somewhere else, given the `Sec-Fetch-Site` values `accepted` here.
///
/// `Sec-Fetch-Site` is the browser's own answer and is asked first: behind a
/// proxy the `Host` is whatever the proxy decided to forward, so comparing
/// `Origin` against it refuses the very setup it was meant to allow. A value
/// that is there but cannot be read is refused rather than taken as absent.
/// Anything that does not send it is held to the older comparison, and
/// something that sends neither is not a browser and cannot be a page on
/// another site.
///
/// An `Origin` that names nobody (`null`) is a browser hiding where the page
/// is: a sandboxed frame, or a form or `no-cors` request under `no-referrer`.
/// A page on another site can ask for that, so it is taken only for a body no
/// page can send to another origin without a preflight. The interface's own
/// `fetch` runs in `cors` mode, which sends the real origin even under
/// `no-referrer` (Fetch, "append a request `Origin` header"); the exception
/// stays as a fallback for older WebKit.
fn came_from_here(headers: &HeaderMap, host: Option<&str>, accepted: &[&str]) -> bool {
    if let Some(site) = headers.get("sec-fetch-site") {
        return site.to_str().is_ok_and(|site| accepted.contains(&site.trim()));
    }
    if !headers.contains_key(header::ORIGIN) {
        return true;
    }
    match origin_authority(headers) {
        Some(origin) => Some(origin.as_str()) == host,
        None => needs_preflight(headers),
    }
}

/// Whether the body is of a kind a browser sends to another origin only after
/// asking it first. This server answers no such question, so a request that
/// carries one was sent by a page of its own.
///
/// That holds only while no preflight is ever approved: one
/// `Access-Control-Allow-*` header in this server would let another site send
/// these bodies with a `null` origin.
fn needs_preflight(headers: &HeaderMap) -> bool {
    let Some(kind) = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let essence = kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    // The three a form, `<img>` or `no-cors` fetch may send unasked (Fetch,
    // "CORS-safelisted request-header").
    !essence.is_empty()
        && !matches!(
            essence.as_str(),
            "application/x-www-form-urlencoded" | "multipart/form-data" | "text/plain"
        )
}

fn refuse(why: &str) -> (StatusCode, String) {
    (StatusCode::FORBIDDEN, why.to_string())
}

/// The `host:port` of the `Origin` header, lower-cased, or `None` when it is
/// absent, unreadable, empty or `null`.
fn origin_authority(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(header::ORIGIN)?.to_str().ok()?.trim();
    // `null` is what a sandboxed page sends, and it is nobody's address; the
    // caller decides what that means.
    if value.is_empty() || value == "null" {
        return None;
    }
    Some(without_scheme(value).to_ascii_lowercase())
}

/// Drops the scheme an `Origin` carries: it is the name that decides this,
/// not http or https.
fn without_scheme(value: &str) -> &str {
    value.split_once("://").map_or(value, |(_, rest)| rest)
}

/// Whether `authority` is one only this machine can be reached by.
///
/// A loopback address is safe because it cannot be rebound; `localhost` is
/// safe because it is not resolved on the network. Every other name is
/// somebody else's, however it currently resolves. Other addresses are
/// refused too: `0.0.0.0` and `[::]` also reach a loopback listener, but
/// browsers send no Fetch Metadata there, and an IPv4-mapped spelling is not
/// one every browser counts as loopback.
fn reachable_by_name(authority: &str) -> bool {
    host_of(authority) == "localhost" || address_of(authority).is_some_and(|ip| ip.is_loopback())
}

/// Whether `authority` is an IP address, which no page can rebind, or
/// `localhost`, which is not resolved on the network.
fn is_address_or_localhost(authority: &str) -> bool {
    host_of(authority) == "localhost" || address_of(authority).is_some()
}

/// Whether `authority` is `0.0.0.0` or `[::]`, which a connection can be made
/// to but no page can sensibly be opened at, so nobody types it on purpose.
/// The IPv4-mapped spelling of `0.0.0.0` counts too.
fn is_unspecified(authority: &str) -> bool {
    address_of(authority).is_some_and(|ip| ip.to_canonical().is_unspecified())
}

/// The refusal for an unspecified `authority`, naming what to open instead on
/// the port it was asked on.
fn open_instead_of_unspecified(authority: &str) -> String {
    let port = port_of(authority).map(|port| format!(":{port}")).unwrap_or_default();
    format!(
        "this server is not opened at 0.0.0.0 or [::]; open http://localhost{port}/ on this \
         machine, or 127.0.0.1 or this machine's LAN address on that port"
    )
}

/// The port of a `host:port`, if it names one that fits in a `u16`.
fn port_of(authority: &str) -> Option<u16> {
    port_text(authority).and_then(|port| port.parse().ok())
}

/// The digits after a `host:`, as written, if [`is_port`] takes them.
fn port_text(authority: &str) -> Option<&str> {
    let after_host = match authority.rfind(']') {
        Some(end) => &authority[end + 1..],
        None => authority,
    };
    after_host.rsplit_once(':').map(|(_, port)| port).filter(|port| is_port(port))
}

/// Whether two lower-cased authorities name the same host and the same port
/// as written, a missing port being different from any given one, and an
/// IPv6 address in brackets being different from one without.
fn same_host_and_port(one: &str, other: &str) -> bool {
    one == other
}

/// The IP address `authority` names. An IPv6 address counts only in
/// brackets, as it is written in a host; text outside them is read as IPv4
/// only, so an unbracketed one with or without a trailing `:` is no address.
fn address_of(authority: &str) -> Option<std::net::IpAddr> {
    let host = host_of(authority);
    if authority.starts_with('[') {
        host.parse::<std::net::Ipv6Addr>().ok().map(std::net::IpAddr::V6)
    } else {
        host.parse::<std::net::Ipv4Addr>().ok().map(std::net::IpAddr::V4)
    }
}

/// The host of a `host:port`, without its port and without the brackets an
/// IPv6 address is written in.
///
/// Brackets may hold only an IPv6 address, and a bracketed address may be
/// followed only by nothing or by a port. A port is `:` and one or more
/// digits, with or without brackets. Anything else is handed back whole;
/// [`address_of`] reads no address from it and no [`AllowedHosts`] entry
/// equals it, so it is refused.
fn host_of(authority: &str) -> &str {
    if let Some(bracketed) = authority.strip_prefix('[') {
        return match bracketed.split_once(']') {
            Some((host, rest))
                if host.parse::<std::net::Ipv6Addr>().is_ok()
                    && (rest.is_empty() || rest.strip_prefix(':').is_some_and(is_port)) =>
            {
                host
            }
            _ => authority,
        };
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if is_port(port) => host,
        _ => authority,
    }
}

/// Whether `text` is a port as written after a host's `:`.
fn is_port(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_this_machine_however_it_is_written() {
        assert!(reachable_by_name("127.0.0.1:8420"));
        assert!(reachable_by_name("127.0.0.1"));
        assert!(reachable_by_name("localhost:8420"));
        assert!(reachable_by_name("localhost"));
        assert!(reachable_by_name("[::1]:8420"));
        assert!(reachable_by_name("[::1]"));
        assert!(reachable_by_name("127.1.2.3:8420"));
    }

    /// `0.0.0.0` reaches a server bound to `127.0.0.1` on macOS and Linux,
    /// yet browsers do not treat it as trustworthy and send it no Fetch
    /// Metadata, so a page elsewhere would slip past the read guard.
    #[test]
    fn an_address_that_is_not_loopback_is_not_this_machine() {
        assert!(!reachable_by_name("0.0.0.0:8420"));
        assert!(!reachable_by_name("0.0.0.0"));
        assert!(!reachable_by_name("[::]:8420"));
        assert!(!reachable_by_name("[::ffff:127.0.0.1]:8420"));
        assert!(!reachable_by_name("192.168.1.5:8420"));
        assert!(!reachable_by_name("[fe80::1]"));
    }

    #[test]
    fn a_bracketed_address_is_followed_by_nothing_or_a_port() {
        assert_eq!(host_of("[::1]"), "::1");
        assert_eq!(host_of("[::1]:8420"), "::1");
        for authority in
            ["[::1]evil.example", "[::1]:8420x", "[::1]]", "[::1", "[::1]:", "[::1]:+80"]
        {
            assert_eq!(host_of(authority), authority);
            assert!(!reachable_by_name(authority), "{authority}");
            assert!(!is_address_or_localhost(authority), "{authority}");
            assert!(!is_unspecified(authority), "{authority}");
        }
        assert!(!is_unspecified("[::]evil.example"));
    }

    #[test]
    fn brackets_hold_only_an_ipv6_address() {
        for authority in ["[localhost]", "[127.0.0.1]:8420", "[tsuburu.lan]", "[]", "[]:8420"] {
            assert_eq!(host_of(authority), authority);
            assert!(!reachable_by_name(authority), "{authority}");
            assert!(!is_address_or_localhost(authority), "{authority}");
        }
        assert_eq!(host_of("[fe80::1]:8420"), "fe80::1");
        assert_eq!(host_of("[::ffff:127.0.0.1]"), "::ffff:127.0.0.1");
    }

    #[test]
    fn a_colon_is_followed_by_a_port_with_or_without_brackets() {
        for authority in ["127.0.0.1:", "localhost:", "tsuburu.lan:", "[::1]:"] {
            assert_eq!(host_of(authority), authority);
        }
        assert_eq!(host_of("127.0.0.1:8420"), "127.0.0.1");
        assert_eq!(host_of("localhost"), "localhost");
    }

    /// IPv6 is written in brackets in a host, so text outside them reads as
    /// an IPv4 address or a name, however many colons it has or where it ends.
    #[test]
    fn an_address_outside_brackets_is_ipv4_only() {
        for authority in ["fe80::", "fe80::a", "fe80::1", "::", "::1", "::1:8420", "127.0.0.1::"] {
            assert!(!reachable_by_name(authority), "{authority}");
            assert!(!is_address_or_localhost(authority), "{authority}");
            assert!(!is_unspecified(authority), "{authority}");
        }
        assert!(is_address_or_localhost("192.168.1.5"));
        assert!(is_address_or_localhost("[fe80::1]"));
    }

    #[test]
    fn a_request_line_and_a_host_name_the_same_host_and_port() {
        assert!(same_host_and_port("127.0.0.1:8420", "127.0.0.1:8420"));
        assert!(same_host_and_port("[::1]:8420", "[::1]:8420"));
        assert!(same_host_and_port("localhost", "localhost"));
        for (one, other) in [
            ("127.0.0.1:8420", "rebind.example"),
            ("127.0.0.1:8420", "127.0.0.1:9000"),
            ("127.0.0.1:8420", "127.0.0.1"),
            ("[::1]:8420", "127.0.0.1:8420"),
            ("127.0.0.1:8420", "127.0.0.1:08420"),
            ("tsuburu.lan", "tsuburu.lan:80"),
            ("127.0.0.1:8420", "user@127.0.0.1:8420"),
            ("[::1]:8420", "::1:8420"),
            ("[fe80::a]", "fe80::a"),
        ] {
            assert!(!same_host_and_port(one, other), "{one} {other}");
            assert!(!same_host_and_port(other, one), "{other} {one}");
        }
    }

    #[test]
    fn an_unspecified_address_is_recognised_however_it_is_written() {
        for authority in ["0.0.0.0", "0.0.0.0:8420", "[::]", "[::]:8420", "[::ffff:0.0.0.0]:8420"] {
            assert!(is_unspecified(authority), "{authority}");
        }
        for authority in ["127.0.0.1:8420", "[::1]", "localhost", "0.0.0.0.example", "10.0.0.1"] {
            assert!(!is_unspecified(authority), "{authority}");
        }
    }

    #[test]
    fn only_a_real_port_is_taken_from_the_host() {
        assert_eq!(port_of("0.0.0.0:8420"), Some(8420));
        assert_eq!(port_of("[::]:9000"), Some(9000));
        assert_eq!(port_of("0.0.0.0"), None);
        assert_eq!(port_of("[::]"), None);
        assert_eq!(port_of("0.0.0.0:"), None);
        assert_eq!(port_of("0.0.0.0:65536"), None);
        assert_eq!(port_of("0.0.0.0:99999999999999999999"), None);
        assert_eq!(port_of("0.0.0.0:+80"), None);
    }

    #[test]
    fn a_name_that_merely_resolves_here_is_not() {
        assert!(!reachable_by_name("evil.example"));
        assert!(!reachable_by_name("evil.example:8420"));
        assert!(!reachable_by_name("tsuburu.local"));
        // A name that looks like an address until it is read.
        assert!(!reachable_by_name("127.0.0.1.evil.example"));
    }

    fn admission(reach: Reach, names: &[&str]) -> Admission {
        Admission { reach, allowed_hosts: AllowedHosts::parse(names).unwrap() }
    }

    /// A copy behind a reverse proxy is reached by the name the proxy
    /// answers to; that name is taken once it is listed, and only on a
    /// network.
    #[test]
    fn a_server_on_a_network_answers_to_the_name_it_was_given() {
        let listed = admission(Reach::Network, &["tsuburu.example.com"]);
        assert!(host_refusal(&listed, "tsuburu.example.com").is_none());
        assert!(host_refusal(&listed, "tsuburu.example.com:443").is_none());
        assert!(host_refusal(&admission(Reach::Network, &[]), "tsuburu.example.com").is_some());
        let on_loopback = admission(Reach::ThisMachine, &["tsuburu.example.com"]);
        assert!(host_refusal(&on_loopback, "tsuburu.example.com").is_some());
    }

    #[test]
    fn a_listed_name_is_kept_trimmed_and_lower_cased() {
        let allowed = AllowedHosts::parse([" Tsuburu.LAN ", "", "  "]).unwrap();
        assert_eq!(allowed, AllowedHosts::parse(["tsuburu.lan"]).unwrap());
        assert!(allowed.admits("tsuburu.lan:8420"));
        assert!(!allowed.admits("tsuburu.lan."));
        assert!(!allowed.admits("x.tsuburu.lan"));
    }

    /// What the address bar shows carries the port; the port is no part of
    /// the name, as it is not in a request's `Host`.
    #[test]
    fn a_port_in_a_listed_name_is_dropped() {
        let allowed = AllowedHosts::parse(["tsuburu.lan:8443"]).unwrap();
        assert_eq!(allowed.iter().collect::<Vec<_>>(), ["tsuburu.lan"]);
        assert!(allowed.admits("tsuburu.lan"));
        assert!(allowed.admits("tsuburu.lan:1234"));
    }

    /// An entry no `Host` can ever equal would start a server that refuses
    /// the very name it was given, so it is turned down when it is given.
    #[test]
    fn an_entry_that_can_never_match_is_refused() {
        for entry in [
            "https://tsuburu.lan",
            "tsuburu.lan/",
            "*.lan",
            "\u{3064}\u{3076}\u{308b}.lan",
            "tsu buru.lan",
            "[tsuburu.lan]",
            "[tsuburu.lan]:",
        ] {
            let err = AllowedHosts::parse(["ok.lan", entry]).unwrap_err();
            let text = err.to_string();
            assert!(text.contains(entry), "{entry}: {text}");
            assert!(text.contains("tsuburu.example.lan"), "{entry}: {text}");
        }
        assert!(AllowedHosts::parse(["xn--l8j5f.lan", "my_app", "tsuburu.lan."]).is_ok());
    }

    /// What the address bar shows never ends in a bare colon, so an entry that
    /// does was cut short and is named as such.
    #[test]
    fn an_entry_with_a_colon_and_no_port_is_refused() {
        for entry in ["tsuburu.lan:", "localhost:", "tsuburu.lan::"] {
            let err = AllowedHosts::parse(["ok.lan", entry]).unwrap_err();
            let text = err.to_string();
            assert!(text.contains(entry), "{entry}: {text}");
            assert!(text.contains("no port after it"), "{entry}: {text}");
        }
    }

    /// An entry with a colon and another fault is told about the other one:
    /// removing the colon alone would still leave an entry that never matches.
    #[test]
    fn an_entry_with_a_colon_and_another_fault_is_told_about_the_other() {
        for (entry, said) in [
            ("http://tsuburu.lan:", "without a scheme"),
            ("*.lan:", "without a scheme"),
            (".tsuburu.lan:", "subdomains are not matched"),
            ("tsuburu.1:", "ends in a number"),
            ("fe80::1:", "is an IP address"),
        ] {
            let err = AllowedHosts::parse([entry]).unwrap_err();
            let text = err.to_string();
            assert!(text.contains(entry), "{entry}: {text}");
            assert!(text.contains(said), "{entry}: {text}");
            assert!(!text.contains("no port after it"), "{entry}: {text}");
        }
    }

    /// The entry comes from the operator, who may type any number of
    /// colons; a long run is judged in one pass, not one call per colon.
    #[test]
    fn an_entry_ending_in_a_long_run_of_colons_is_judged_without_running_out_of_stack() {
        let entry = format!("tsuburu.lan{}", ":".repeat(1_000_000));
        let text = AllowedHosts::parse([entry.as_str()]).unwrap_err().to_string();
        assert!(text.contains("no port after it"), "{}", &text[..80]);
        let text = AllowedHosts::parse(["fe80:::"]).unwrap_err().to_string();
        assert!(text.contains("is an IP address"), "{text}");
    }

    /// `.tsuburu.lan` is how other tools say "and its subdomains"; here no
    /// name with an empty label is ever sent, so it would match nothing.
    #[test]
    fn an_entry_with_an_empty_label_is_refused() {
        for entry in [".tsuburu.lan", "a..lan", ".", "tsuburu.lan.."] {
            let err = AllowedHosts::parse([entry]).unwrap_err();
            let text = err.to_string();
            assert!(text.contains(entry), "{entry}: {text}");
            assert!(text.contains("subdomains are not matched"), "{entry}: {text}");
        }
        let trailing_dot = AllowedHosts::parse(["tsuburu.lan."]).unwrap();
        assert!(trailing_dot.admits("tsuburu.lan."));
        assert!(!trailing_dot.admits("tsuburu.lan"));
    }

    /// A browser reads a host ending in a number as an IPv4 address, or
    /// refuses it, so it never sends one as a name.
    #[test]
    fn an_entry_ending_in_a_number_is_refused() {
        for entry in ["8443", "tsuburu.1", "tsuburu.1."] {
            let err = AllowedHosts::parse([entry]).unwrap_err();
            let text = err.to_string();
            assert!(text.contains(entry), "{entry}: {text}");
            assert!(text.contains("not a port"), "{entry}: {text}");
        }
        assert!(AllowedHosts::parse(["tsuburu.lan1", "1tsuburu.lan"]).is_ok());
    }

    #[test]
    fn an_ip_address_entry_is_refused_as_needless() {
        for entry in ["fe80::1", "[fe80::1]", "[fe80::1]:8420", "192.168.1.5", "192.168.1.5:8420"] {
            let err = AllowedHosts::parse([entry]).unwrap_err();
            let text = err.to_string();
            assert!(text.contains(entry), "{entry}: {text}");
            assert!(text.contains("every address is already answered"), "{entry}: {text}");
        }
    }

    #[test]
    fn a_refusal_says_which_name_was_refused() {
        let why = host_refusal(&admission(Reach::Network, &[]), "tsuburu:8420").unwrap();
        assert_eq!(why, format!("refused the name tsuburu: {NAME_NOT_ALLOWED}"));

        let long = "a".repeat(200);
        let why = host_refusal(&admission(Reach::Network, &[]), &long).unwrap();
        assert!(why.starts_with(&format!("refused the name {}...: ", "a".repeat(64))), "{why}");

        let why = host_refusal(&admission(Reach::Network, &[]), "bad\u{7}name").unwrap();
        assert_eq!(why, NAME_NOT_ALLOWED);
    }

    /// An IPv6 address without brackets is no name, so it is not refused as
    /// one; it is shown whole, with how to write it.
    #[test]
    fn a_refused_ipv6_address_without_brackets_is_shown_whole_with_the_brackets_hint() {
        for host in ["fe80::1", "fe80::", "fe80::a", "::1", "::", "fe80::1:8420"] {
            let why = host_refusal(&admission(Reach::Network, &[]), host).unwrap();
            assert!(why.starts_with(&format!("refused {host}: ")), "{host}: {why}");
            assert!(why.contains("in brackets, such as [::1]:8420"), "{host}: {why}");
            assert!(!why.contains("name"), "{host}: {why}");
        }
    }

    /// `::` is the unspecified address as well, and was told what to open
    /// instead before brackets were required.
    #[test]
    fn an_unspecified_ipv6_address_without_brackets_keeps_the_open_instead_hint() {
        let why = host_refusal(&admission(Reach::Network, &[]), "::").unwrap();
        assert!(why.contains("in brackets"), "{why}");
        assert!(why.contains("not opened at 0.0.0.0 or [::]"), "{why}");
        assert!(why.contains("http://localhost/"), "{why}");
    }

    #[test]
    fn any_address_is_one_no_page_can_rebind() {
        for host in ["192.168.1.5:8420", "[fe80::1]:8420", "[fe80::1]", "10.0.0.2", "localhost"] {
            assert!(is_address_or_localhost(host), "{host}");
        }
        for host in ["rebind.example", "localhost.", "127.0.0.1.rebind.example", "[fe80::1%en0]"] {
            assert!(!is_address_or_localhost(host), "{host}");
        }
    }

    /// A proxy forwards its own `Host`, so `Origin` and `Host` disagree for
    /// a request the reader plainly made from this program's own page. The
    /// browser says so itself and that is asked first.
    #[test]
    fn the_browser_is_asked_before_the_headers_are_compared() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, "https://tsuburu.example.com".parse().unwrap());
        // Host rewritten to the container by the proxy: the old comparison
        // fails, and used to refuse.
        assert!(!came_from_here(&headers, Some("172.18.0.3:8420"), ITS_OWN_PAGES));

        headers.insert("sec-fetch-site", "same-origin".parse().unwrap());
        assert!(came_from_here(&headers, Some("172.18.0.3:8420"), ITS_OWN_PAGES));
    }

    #[test]
    fn a_page_on_another_site_is_still_refused() {
        let mut headers = HeaderMap::new();
        headers.insert("sec-fetch-site", "cross-site".parse().unwrap());
        assert!(!came_from_here(&headers, Some("127.0.0.1:8420"), ITS_OWN_PAGES));

        // And with no help from the browser, the old comparison still holds.
        let mut older = HeaderMap::new();
        older.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!came_from_here(&older, Some("127.0.0.1:8420"), ITS_OWN_PAGES));
    }

    #[test]
    fn the_api_and_the_images_are_held_by_prefix() {
        for path in ["/api/history", "/api/meta/search", "/api/update", "/api/x/y/z"] {
            assert_eq!(Area::of(path), Area::Api, "{path}");
        }
        for path in ["/img/a.avif", "/tn/a.avif", "/tn/wide/a.avif"] {
            assert_eq!(Area::of(path), Area::Images, "{path}");
        }
        for path in ["/", "/index.html", "/assets/index.js", "/api", "/apix/y"] {
            assert_eq!(Area::of(path), Area::Pages, "{path}");
        }
    }

    /// A present value the browser did not write is refused, not ignored.
    #[test]
    fn an_unreadable_fetch_site_is_not_taken_as_none_given() {
        let mut headers = HeaderMap::new();
        headers.insert("sec-fetch-site", HeaderValue::from_bytes(b"same-origin\xff").unwrap());
        assert!(!came_from_here(&headers, Some("127.0.0.1:8420"), ITS_OWN_PAGES_OR_THE_READER));
        headers.insert("sec-fetch-site", "cross-site, same-origin".parse().unwrap());
        assert!(!came_from_here(&headers, Some("127.0.0.1:8420"), ITS_OWN_PAGES_OR_THE_READER));
    }

    /// Another port on the same address is the same site to a browser, and
    /// it is a different program: a dev server, a notebook, anything else
    /// that happens to be running.
    #[test]
    fn a_page_on_another_port_is_not_this_one() {
        let mut headers = HeaderMap::new();
        headers.insert("sec-fetch-site", "same-site".parse().unwrap());
        headers.insert(header::ORIGIN, "http://127.0.0.1:5173".parse().unwrap());
        assert!(!came_from_here(&headers, Some("127.0.0.1:8420"), ITS_OWN_PAGES));
    }

    /// Typing the address, or opening a bookmark. No page caused it, but a
    /// navigation from outside the browser is `none` as well, so the API does
    /// not take it.
    #[test]
    fn something_the_reader_did_themselves_opens_images_but_not_the_api() {
        let mut headers = HeaderMap::new();
        headers.insert("sec-fetch-site", "none".parse().unwrap());
        assert!(came_from_here(&headers, Some("tsuburu.example.com"), ITS_OWN_PAGES_OR_THE_READER));
        assert!(!came_from_here(&headers, Some("tsuburu.example.com"), ITS_OWN_PAGES));
    }

    #[test]
    fn an_origin_is_compared_without_its_scheme() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, "http://127.0.0.1:8420".parse().unwrap());
        assert_eq!(origin_authority(&headers).as_deref(), Some("127.0.0.1:8420"));
    }

    /// A sandboxed frame, a `data:` page, or a form told to send no
    /// referrer: a browser says `null`, and with no `Sec-Fetch-Site` that is
    /// all there is to go on.
    #[test]
    fn a_page_with_no_origin_of_its_own_is_not_treated_as_this_one() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(!came_from_here(&headers, Some("127.0.0.1:8420"), ITS_OWN_PAGES));

        headers.insert(header::CONTENT_TYPE, "text/plain;charset=UTF-8".parse().unwrap());
        assert!(!came_from_here(&headers, Some("127.0.0.1:8420"), ITS_OWN_PAGES));
        headers.insert(header::CONTENT_TYPE, "application/x-www-form-urlencoded".parse().unwrap());
        assert!(!came_from_here(&headers, Some("127.0.0.1:8420"), ITS_OWN_PAGES));
    }

    /// A browser that sends neither Fetch Metadata nor a real origin for a
    /// JSON or raw-bytes body: no other page can send those without asking
    /// first, and this server never says yes to that question.
    #[test]
    fn a_request_no_other_page_could_send_is_taken_without_an_origin() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ORIGIN, "null".parse().unwrap());
        headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        assert!(came_from_here(&headers, Some("127.0.0.1:8420"), ITS_OWN_PAGES));
        headers.insert(header::CONTENT_TYPE, "application/octet-stream".parse().unwrap());
        assert!(came_from_here(&headers, Some("127.0.0.1:8420"), ITS_OWN_PAGES));
    }

    #[test]
    fn something_that_names_no_origin_at_all_is_not_a_browser() {
        assert!(came_from_here(&HeaderMap::new(), Some("127.0.0.1:8420"), ITS_OWN_PAGES));
    }
}
