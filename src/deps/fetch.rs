//! Downloads with a strict policy: https only (or loopback http for tests),
//! no credentials in URLs, bounded size, time and redirects.
use crate::manifest::Source;
use std::time::Duration;

pub struct Limits {
    pub max_bytes: u64,
    pub max_redirects: u32,
    pub timeout: Duration,
}

pub const LIMITS: Limits = Limits { max_bytes: 256 << 20, max_redirects: 5, timeout: Duration::from_secs(60) };

/// The archive to download for a dependency source.
pub fn archive_url(source: &Source) -> Result<String, String> {
    match source {
        Source::Url { url, .. } => Ok(url.clone()),
        Source::Git { url, tag, rev } => {
            let repo = url.trim_end_matches('/').trim_end_matches(".git");
            match (tag, rev) {
                (Some(t), None) => Ok(format!("{repo}/archive/refs/tags/{t}.tar.gz")),
                (None, Some(r)) => Ok(format!("{repo}/archive/{r}.tar.gz")),
                _ => Err("a git dependency needs a tag or a rev".into()),
            }
        }
        Source::Index { .. } => Err("a library from the index has to be resolved to a version first".into()),
        Source::System => Err("a system library has nothing to download".into()),
    }
}

/// https, or http to this machine only; never credentials.
pub fn check_url(url: &str) -> Result<(), String> {
    crate::manifest::check_transport(url).map_err(|e| format!("{} {e}", display_url(url)))
}

/// Whether a redirect from `from` to `to` may be followed. Redirects never
/// downgrade to http, and a public URL can never send us to this machine or a
/// private network (that would let a server probe internal services).
pub fn redirect_allowed(from: &str, to: &str) -> Result<(), String> {
    let (_, from_host) = crate::manifest::url_parts(from)?;
    let (scheme, to_host) = crate::manifest::url_parts(to).map_err(|e| format!("redirect target {e}"))?;
    let from_internal = crate::manifest::is_internal_host(&from_host);
    let to_internal = crate::manifest::is_internal_host(&to_host);
    if scheme != "https" && !(from_internal && to_internal) {
        return Err(format!("{} redirects to a non-https address; refusing", display_url(from)));
    }
    if !from_internal && to_internal {
        return Err(format!("{} redirects to an internal address; refusing", display_url(from)));
    }
    Ok(())
}

/// The URL a `Location` header points to, if following it is allowed.
pub fn next_url(current: &str, location: &str) -> Result<String, String> {
    let next = if let Some(path) = location.strip_prefix('/') {
        let (scheme, rest) = current.split_once("://").unwrap_or(("https", ""));
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        format!("{scheme}://{authority}/{path}")
    } else {
        location.to_string()
    };
    redirect_allowed(current, &next)?;
    Ok(next)
}

/// A URL for messages: no credentials, query string or fragment, which may carry tokens.
pub fn display_url(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let rest = rest.split_once('@').map_or(rest, |(_, after)| after);
    if scheme.is_empty() {
        rest.to_string()
    } else {
        format!("{scheme}://{rest}")
    }
}

/// `direct` is true only for a dependency the project's own manifest names:
/// then an internal address written out in the URL (an IP literal or
/// `localhost`) is allowed. A dependency named by another dependency, or any
/// host name, is always vetted at resolution time.
pub fn download(url: &str, direct: bool) -> Result<Vec<u8>, String> {
    download_inner(url, &LIMITS, direct && names_internal_address(url))
}

#[cfg(test)]
pub fn download_with(url: &str, limits: &Limits) -> Result<Vec<u8>, String> {
    download_inner(url, limits, names_internal_address(url))
}

/// The URL itself spells out this machine or a private address.
fn names_internal_address(url: &str) -> bool {
    crate::manifest::url_parts(url).is_ok_and(|(_, host)| {
        let h = host.trim_start_matches('[').trim_end_matches(']');
        h.eq_ignore_ascii_case("localhost") || h.parse::<std::net::IpAddr>().is_ok_and(crate::manifest::is_internal_ip)
    })
}

/// The host being resolved is the configured proxy itself.
fn is_the_proxy(host: Option<&str>, proxy: Option<&str>) -> bool {
    matches!((host, proxy), (Some(h), Some(p)) if h.eq_ignore_ascii_case(p))
}

/// Refuses an answer that contains any internal address, unless the person
/// asked for an internal host themselves.
fn vet_addrs(addrs: &[std::net::SocketAddr], allow_internal: bool) -> Result<(), String> {
    match addrs.iter().find(|a| !allow_internal && crate::manifest::is_internal_ip(a.ip())) {
        Some(a) => Err(format!("the host resolves to an internal address ({}); refusing to connect", a.ip())),
        None => Ok(()),
    }
}

/// Resolves like the default resolver, then vets every address; ureq connects
/// to exactly the addresses returned here, so the check cannot be raced.
#[derive(Debug)]
struct GuardedResolver {
    allow_internal: bool,
}

impl ureq::unversioned::resolver::Resolver for GuardedResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let addrs = ureq::unversioned::resolver::DefaultResolver::default().resolve(uri, config, timeout)?;
        // The proxy the person configured (HTTPS_PROXY) may well be on a private address.
        let proxy = config.proxy().map(|p| p.host());
        vet_addrs(&addrs, self.allow_internal || is_the_proxy(uri.host(), proxy))
            .map_err(|e| ureq::Error::Io(std::io::Error::other(e)))?;
        Ok(addrs)
    }
}

fn download_inner(url: &str, limits: &Limits, allow_internal: bool) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let config = ureq::Agent::config_builder()
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(None)
        .timeout_connect(Some(limits.timeout))
        .timeout_recv_response(Some(limits.timeout))
        .timeout_per_read(Some(limits.timeout))
        .build();
    let agent = ureq::Agent::with_parts(
        config,
        ureq::unversioned::transport::DefaultConnector::default(),
        GuardedResolver { allow_internal },
    );
    let mut current = url.to_string();
    for hop in 0..=limits.max_redirects {
        check_url(&current)?;
        let shown = display_url(&current);
        let response = agent.get(&current).call().map_err(|e| {
            format!("could not download {shown}: {e}. Check the connection; libraries already in the cache work offline (run `cforge sync` while online)")
        })?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == limits.max_redirects {
                return Err(format!("{shown}: too many redirects"));
            }
            let to = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("{shown}: redirect without a location"))?
                .to_string();
            let next = next_url(&current, &to)?;
            current = next;
            continue;
        }
        if status != 200 {
            return Err(format!("{shown}: the server answered {status}"));
        }
        let mut body = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(limits.max_bytes + 1)
            .read_to_end(&mut body)
            .map_err(|e| format!("{shown}: the download was cut off ({e})"))?;
        if body.len() as u64 > limits.max_bytes {
            return Err(format!("{shown}: the download is larger than {} bytes", limits.max_bytes));
        }
        return Ok(body);
    }
    Err(format!("{}: too many redirects", display_url(url)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deps::testserver::{Reply, Server};

    fn small() -> Limits {
        Limits { max_bytes: 10_000, max_redirects: 2, timeout: Duration::from_millis(400) }
    }

    fn git(url: &str, tag: Option<&str>, rev: Option<&str>) -> Source {
        Source::Git { url: url.into(), tag: tag.map(String::from), rev: rev.map(String::from) }
    }

    #[test]
    fn archive_url_for_github_tag_rev_and_dot_git() {
        let rev = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            archive_url(&git("https://github.com/fmtlib/fmt", Some("10.2.1"), None)).unwrap(),
            "https://github.com/fmtlib/fmt/archive/refs/tags/10.2.1.tar.gz"
        );
        assert_eq!(
            archive_url(&git("https://github.com/o/r.git", None, Some(rev))).unwrap(),
            format!("https://github.com/o/r/archive/{rev}.tar.gz")
        );
        assert_eq!(
            archive_url(&git("https://github.com/o/r/", Some("v1"), None)).unwrap(),
            "https://github.com/o/r/archive/refs/tags/v1.tar.gz"
        );
        let u = Source::Url { url: "https://x.test/a.tgz".into(), sha256: "0".repeat(64) };
        assert_eq!(archive_url(&u).unwrap(), "https://x.test/a.tgz");
        assert!(archive_url(&Source::System).is_err());
    }

    #[test]
    fn check_url_allows_https_and_loopback_http_only() {
        for ok in ["https://example.com/a", "http://127.0.0.1:8080/a", "http://localhost/a", "http://[::1]:9/a"] {
            assert!(check_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://example.com/a",
            "ftp://example.com/a",
            "file:///etc/passwd",
            "https://u:p@example.com/a",
            "example.com/a",
            "http://127.0.0.1.evil.test/a",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_public_url_can_never_redirect_to_http_loopback_or_private_addresses() {
        let from = "https://example.com/a.tgz";
        for to in [
            "http://example.com/a",
            "https://127.0.0.1/a",
            "https://localhost/a",
            "https://169.254.169.254/latest",
            "https://10.0.0.5/a",
            "https://[::1]/a",
            "https://u:p@example.com/a",
            "ftp://example.com/a",
        ] {
            assert!(redirect_allowed(from, to).is_err(), "{to}");
        }
        assert!(redirect_allowed(from, "https://objects.githubusercontent.com/a").is_ok());
        // a test server on this machine may redirect within this machine
        assert!(redirect_allowed("http://127.0.0.1:9/a", "http://127.0.0.1:10/b").is_ok());
        // but a loopback start never redirects to the open internet over http
        assert!(redirect_allowed("http://127.0.0.1:9/a", "http://example.com/b").is_err());
    }

    #[test]
    fn next_url_resolves_paths_and_applies_the_redirect_rules() {
        assert_eq!(next_url("https://example.com/a?x=1", "/b").unwrap(), "https://example.com/b");
        assert_eq!(
            next_url("https://example.com/a", "https://cdn.example.org/c").unwrap(),
            "https://cdn.example.org/c"
        );
        assert!(next_url("https://example.com/a", "http://127.0.0.1:9200/_search").is_err());
        assert!(next_url("https://example.com/a", "https://169.254.169.254/latest/meta-data").is_err());
    }

    #[test]
    fn a_name_that_resolves_to_an_internal_address_is_refused_unless_the_url_itself_was_internal() {
        let s = Server::start();
        s.route("/a", Reply::Body(b"hi".to_vec()));
        // the same loopback server, as if a public name had resolved to it
        let e = download_inner(&s.url("/a"), &small(), false).unwrap_err();
        assert!(e.contains("internal"), "{e}");
        assert_eq!(download_inner(&s.url("/a"), &small(), true).unwrap(), b"hi");
    }

    #[test]
    fn vet_addrs_rejects_any_internal_address_in_the_answer() {
        let a = |s: &str| -> std::net::SocketAddr { s.parse().unwrap() };
        assert!(vet_addrs(&[a("1.1.1.1:443"), a("[2606:4700::1111]:443")], false).is_ok());
        assert!(vet_addrs(&[a("1.1.1.1:443"), a("127.0.0.1:443")], false).is_err());
        assert!(vet_addrs(&[a("[::ffff:10.0.0.1]:443")], false).is_err());
        assert!(vet_addrs(&[a("127.0.0.1:443")], true).is_ok());
    }

    #[test]
    fn display_url_drops_query_and_fragment() {
        assert_eq!(display_url("https://x.test/a.tgz?token=secret#frag"), "https://x.test/a.tgz");
    }

    #[test]
    fn download_returns_the_body() {
        let s = Server::start();
        s.route("/a", Reply::Body(b"hello".to_vec()));
        assert_eq!(download_with(&s.url("/a"), &small()).unwrap(), b"hello");
    }

    #[test]
    fn download_follows_a_redirect_to_loopback_and_stops_after_the_limit() {
        let s = Server::start();
        s.route("/a", Reply::Redirect("/b".into()));
        s.route("/b", Reply::Body(b"there".to_vec()));
        assert_eq!(download_with(&s.url("/a"), &small()).unwrap(), b"there");
        s.route("/l1", Reply::Redirect("/l2".into()));
        s.route("/l2", Reply::Redirect("/l3".into()));
        s.route("/l3", Reply::Redirect("/l4".into()));
        s.route("/l4", Reply::Body(b"x".to_vec()));
        assert!(download_with(&s.url("/l1"), &small()).unwrap_err().contains("redirect"));
    }

    #[test]
    fn download_refuses_a_redirect_to_plain_http_elsewhere() {
        let s = Server::start();
        s.route("/a", Reply::Redirect("http://example.com/evil".into()));
        let e = download_with(&s.url("/a"), &small()).unwrap_err();
        assert!(e.contains("https"), "{e}");
    }

    #[test]
    fn download_stops_at_the_size_limit_even_for_an_endless_body() {
        let s = Server::start();
        s.route("/big", Reply::Endless);
        let e = download_with(&s.url("/big"), &small()).unwrap_err();
        assert!(e.contains("larger than"), "{e}");
    }

    #[test]
    fn download_times_out_on_a_silent_server_and_fails_on_truncation_and_http_errors() {
        let s = Server::start();
        s.route("/quiet", Reply::Silent);
        assert!(download_with(&s.url("/quiet"), &small()).is_err());
        s.route("/cut", Reply::Truncated(b"half".to_vec()));
        assert!(download_with(&s.url("/cut"), &small()).is_err());
        s.route("/gone", Reply::Status(404));
        assert!(download_with(&s.url("/gone"), &small()).unwrap_err().contains("404"));
    }

    #[test]
    fn credentials_are_refused_and_errors_show_no_query_string() {
        let e = download_with("https://user:pass@example.com/a.tgz?token=secret", &small()).unwrap_err();
        assert!(!e.contains("pass") && !e.contains("secret"), "{e}");
        let s = Server::start();
        s.route("/gone", Reply::Status(404));
        let e = download_with(&format!("{}?token=secret", s.url("/gone")), &small()).unwrap_err();
        assert!(!e.contains("secret"), "{e}");
    }

    #[test]
    fn unreachable_host_error_names_the_url_and_mentions_the_offline_cache() {
        let s = Server::start();
        let url = s.url("/a");
        s.stop();
        std::thread::sleep(Duration::from_millis(100));
        let e = download_with(&url, &small()).unwrap_err();
        assert!(e.contains("127.0.0.1") && e.contains("cache"), "{e}");
    }

    #[test]
    fn internal_addresses_are_allowed_only_when_written_out_and_direct() {
        for yes in ["https://127.0.0.1/a", "https://localhost/a", "https://[::1]/a", "https://10.1.2.3/a"] {
            assert!(names_internal_address(yes), "{yes}");
        }
        // a host name is never trusted by its look: it is vetted when it resolves
        for no in ["https://intranet.corp/a", "https://x.internal/a", "https://example.com/a", "https://8.8.8.8/a"] {
            assert!(!names_internal_address(no), "{no}");
        }
        let s = Server::start();
        let url = s.url("/a");
        s.route("/a", Reply::Body(b"hi".to_vec()));
        assert_eq!(download(&url, true).unwrap(), b"hi");
        let e = download(&url, false).unwrap_err();
        assert!(e.contains("internal address"), "{e}");
        assert_eq!(s.hits(), 1, "a dependency of a dependency never reaches the server");
    }

    #[test]
    fn only_the_configured_proxy_host_skips_the_internal_address_check() {
        assert!(is_the_proxy(Some("proxy.corp"), Some("PROXY.corp")));
        assert!(!is_the_proxy(Some("evil.example"), Some("proxy.corp")));
        assert!(!is_the_proxy(Some("127.0.0.1"), None));
        assert!(!is_the_proxy(None, Some("proxy.corp")));
    }
}
