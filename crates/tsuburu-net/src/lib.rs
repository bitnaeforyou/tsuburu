//! What every outgoing client of the program shares.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use reqwest::redirect::{Attempt, Policy};
use url::{Host, Url};

/// reqwest's own default, kept so a redirect loop still ends.
const MAX_REDIRECTS: usize = 10;

/// The redirect policy for every client that reaches outside the machine.
///
/// Follows a redirect only to `https` on a host that is not this machine or
/// its network. Upstream answers for hitomi, GitHub and model hosts, and a
/// redirect from any of them onto `localhost` or a LAN address would turn a
/// fetch into a request to this program's own server or a device next to it;
/// one onto `http` would drop the transport security the first hop had.
/// Release-asset and CDN redirects stay on public `https` hosts and pass.
pub fn redirect_policy() -> Policy {
    Policy::custom(decide)
}

fn decide(attempt: Attempt<'_>) -> reqwest::redirect::Action {
    if attempt.previous().len() >= MAX_REDIRECTS {
        return attempt.error(Refused::TooMany);
    }
    match refusal(attempt.url()) {
        Some(why) => attempt.error(why),
        None => attempt.follow(),
    }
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
        Host::Ipv6(ip) => is_local_ip(IpAddr::V6(ip)),
    };
    local.then_some(Refused::LocalHost)
}

fn is_local_name(name: &str) -> bool {
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    name == "localhost" || name.ends_with(".localhost")
}

fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_local_v4(v4),
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or_else(|| is_local_v6(v6), is_local_v4),
    }
}

fn is_local_v4(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || ip.is_unspecified()
}

fn is_local_v6(ip: Ipv6Addr) -> bool {
    ip.is_loopback() || ip.is_unspecified() || ip.is_unicast_link_local() || ip.is_unique_local()
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::any;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client() -> reqwest::Client {
        reqwest::Client::builder().redirect(redirect_policy()).build().unwrap()
    }

    #[tokio::test]
    async fn a_redirect_onto_a_loopback_address_is_refused() {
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
    fn public_https_targets_are_followed() {
        for url in [
            "https://github.com/o/r/releases/download/v1/a.zip",
            "https://objects.githubusercontent.com/x",
            "https://93.184.216.34/x",
            "https://[2606:4700::1111]/x",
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
            "file:///etc/passwd",
        ] {
            assert!(refusal(&url.parse().unwrap()).is_some(), "{url}");
        }
    }
}
