//! What every outgoing client of the program shares.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

use reqwest::redirect::{Attempt, Policy};
use url::{Host, Url};

/// reqwest's own default (`Policy::limited(10)`), kept so a redirect loop
/// still ends.
const MAX_REDIRECTS: usize = 10;

/// The redirect policy for every client that reaches outside the machine.
///
/// Follows a redirect only to `https`, and only when the host as written in
/// the `Location` is not `localhost` or a loopback, private, shared, link-local,
/// multicast or broadcast address literal. Upstream answers for hitomi, GitHub
/// and model hosts, and a redirect from any of them onto `localhost` or a LAN
/// address would turn a fetch into a request to this program's own server or a
/// device next to it; one onto `http` would drop the transport security the
/// first hop had. Release-asset and CDN redirects stay on public `https` hosts
/// and pass.
///
/// It judges the literal host only, not what a name resolves to: a public
/// name that points at a private address passes. What protects those is TLS
/// certificate validation, which such a device cannot satisfy for the name.
pub fn redirect_policy() -> Policy {
    Policy::custom(decide)
}

fn decide(attempt: Attempt<'_>) -> reqwest::redirect::Action {
    match judge(attempt.previous().len(), attempt.url()) {
        Some(why) => attempt.error(why),
        None => attempt.follow(),
    }
}

fn judge(previous: usize, url: &Url) -> Option<Refused> {
    // `previous` includes the first URL; reqwest's own limit compares the
    // same way, so this follows exactly `MAX_REDIRECTS` hops.
    if previous > MAX_REDIRECTS {
        return Some(Refused::TooMany);
    }
    refusal(url)
}

/// Why a redirect was not followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refused {
    TooMany,
    NotHttps,
    LocalHost,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooMany => "too many redirects",
            Self::NotHttps => "redirect to a scheme other than https",
            Self::LocalHost => "redirect to this machine or its local network",
        })
    }
}

impl std::error::Error for Refused {}

fn refusal(url: &Url) -> Option<Refused> {
    if url.scheme() != "https" {
        return Some(Refused::NotHttps);
    }
    let local = match url.host()? {
        Host::Domain(name) => is_local_name(name),
        Host::Ipv4(ip) => is_local_v4(ip),
        Host::Ipv6(ip) => is_local_v6(ip),
    };
    local.then_some(Refused::LocalHost)
}

fn is_local_name(name: &str) -> bool {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    name == "localhost" || name.ends_with(".localhost")
}

fn is_local_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || is_shared(ip)
        || ip.is_multicast()
        || ip.is_broadcast()
}

/// 100.64.0.0/10, the carrier-grade NAT range that Tailscale also uses.
fn is_shared(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    first == 100 && second & 0b1100_0000 == 0b0100_0000
}

fn is_local_v6(ip: Ipv6Addr) -> bool {
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_unicast_link_local()
        || ip.is_unique_local()
        || ip.is_multicast()
        || embedded_v4(ip).is_some_and(is_local_v4)
}

/// The IPv4 address an IPv6 literal spells out, for the forms that reach it:
/// IPv4-mapped (`::ffff:a.b.c.d`), IPv4-compatible (`::a.b.c.d`) and the
/// NAT64 well-known prefix (`64:ff9b::a.b.c.d`).
fn embedded_v4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    const MAPPED: [u16; 6] = [0, 0, 0, 0, 0, 0xffff];
    const COMPATIBLE: [u16; 6] = [0; 6];
    const NAT64: [u16; 6] = [0x64, 0xff9b, 0, 0, 0, 0];
    let segments = ip.segments();
    let prefix = &segments[..6];
    let embeds = prefix == MAPPED || prefix == COMPATIBLE || prefix == NAT64;
    let [.., high, low] = segments;
    embeds.then(|| Ipv4Addr::from((u32::from(high) << 16) | u32::from(low)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::any;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client() -> reqwest::Client {
        reqwest::Client::builder().redirect(redirect_policy()).build().unwrap()
    }

    // The mock answers on plain http, so the scheme rule is what refuses
    // this; it proves the client carries the redirect policy (the default
    // one would follow). The host rules are covered by the table tests below.
    #[tokio::test]
    async fn the_client_refuses_a_redirect_onto_plain_http() {
        let inside = MockServer::start().await;
        Mock::given(any()).respond_with(ResponseTemplate::new(200)).mount(&inside).await;
        let upstream = MockServer::start().await;
        Mock::given(any())
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", format!("{}/api/gallery/1", inside.uri())),
            )
            .mount(&upstream)
            .await;

        let answer = client().get(format!("{}/gg.js", upstream.uri())).send().await;

        assert!(answer.is_err(), "followed: {answer:?}");
        assert!(inside.received_requests().await.unwrap().is_empty());
    }

    #[test]
    fn ten_redirects_are_followed_like_reqwest_and_the_eleventh_is_not() {
        let public: Url = "https://github.com/o/r".parse().unwrap();
        // `previous` holds the first URL too, so ten entries means the tenth
        // redirect, which reqwest's `Policy::limited(10)` still follows.
        assert_eq!(judge(10, &public), None);
        assert_eq!(judge(11, &public), Some(Refused::TooMany));
    }

    #[test]
    fn public_https_targets_are_followed() {
        for url in [
            "https://github.com/o/r/releases/download/v1/a.zip",
            "https://objects.githubusercontent.com/x",
            "https://93.184.216.34/x",
            "https://[2606:4700::1111]/x",
            "https://100.63.255.255/x",
            "https://100.128.0.1/x",
            "https://[::93.184.216.34]/x",
            "https://[64:ff9b::93.184.216.34]/x",
        ] {
            assert_eq!(refusal(&url.parse().unwrap()), None, "{url}");
        }
    }

    #[test]
    fn plain_http_and_local_hosts_are_refused() {
        for url in [
            "http://ltn.gold-usergeneratedcontent.net/gg.js",
            "https://localhost/x",
            "https://LOCALHOST./x",
            "https://api.localhost/x",
            "https://127.0.0.1/x",
            "https://2130706433/x",
            "https://10.0.0.1/x",
            "https://172.16.5.4/x",
            "https://192.168.1.1/x",
            "https://169.254.169.254/x",
            "https://0.0.0.0/x",
            "https://[::1]/x",
            "https://[::]/x",
            "https://[fe80::1]/x",
            "https://[fd00::1]/x",
            "https://[::ffff:127.0.0.1]/x",
            "https://[::ffff:192.168.0.1]/x",
            "https://100.64.0.1/x",
            "https://100.127.255.255/x",
            "https://224.0.0.1/x",
            "https://239.255.255.250/x",
            "https://255.255.255.255/x",
            "https://[::127.0.0.1]/x",
            "https://[::192.168.0.1]/x",
            "https://[64:ff9b::127.0.0.1]/x",
            "https://[64:ff9b::10.0.0.1]/x",
            "https://[64:ff9b::100.64.0.1]/x",
            "https://[ff02::1]/x",
            "file:///etc/passwd",
        ] {
            assert!(refusal(&url.parse().unwrap()).is_some(), "{url}");
        }
    }
}
