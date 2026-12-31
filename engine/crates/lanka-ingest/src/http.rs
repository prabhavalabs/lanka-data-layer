//! HTTP clients of connector runs.
//!
//! Every fetch goes through rustls, except to hosts the country profile
//! lists under `fetch.legacy_tls_hosts`: those get the platform TLS stack
//! (OpenSSL on Linux, Security.framework on macOS), chosen per request by
//! the URL's host.
//!
//! Hosts named in `LANKA_FETCH_IPV6_HOSTS` (comma-separated, exact names) are
//! fetched over IPv6 only: their client binds the unspecified IPv6 address
//! as its local address, which restricts DNS results to AAAA records. Why:
//! CBSL's web application firewall (www.cbsl.gov.lk, behind AWS CloudFront)
//! answers HTTP 403 to the production server's IPv4 address and 200 to its
//! IPv6 address, with the same user agent and headers. Docker's default
//! network is IPv4-only and glibc prefers IPv4 over a ULA-sourced IPv6 path,
//! so the worker also joins the IPv6-only `egress6` network
//! (`infra/v2/docker-compose.yml`) and this list forces the choice. A host in
//! both lists gets the platform TLS stack over IPv6.
//!
//! Why: some government servers (www.statistics.gov.lk, IIS 8.5 / SChannel)
//! offer only TLS 1.2 CBC suites (`ECDHE-RSA-AES256-SHA384`) that rustls
//! deliberately does not implement. Such a server answers a ClientHello
//! without a suite it knows by resetting the TCP connection instead of
//! sending a `handshake_failure` alert, so the failure surfaces as
//! "Connection reset by peer" during connect, not as a TLS error. Headers
//! and the HTTP version play no part: the reset happens before any request
//! bytes are sent, and `curl --ciphers ECDHE-RSA-AES128-GCM-SHA256` is reset
//! the same way.

use std::net::{IpAddr, Ipv6Addr};
use std::time::Duration;

use anyhow::Result;
use lanka_core::Profile;

use crate::registry::SourceSpec;

/// User agent of every fetch: the crawler convention `Mozilla/5.0
/// (compatible; <bot>/<version>; +<url>)`. It identifies the project; some
/// government web application firewalls (CBSL) refuse agents without the
/// `Mozilla/5.0 (compatible; …)` prefix.
pub const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (compatible; lanka-data-layer-ingest/",
    env!("CARGO_PKG_VERSION"),
    "; +https://github.com/prabhavalabs/lanka-data-layer)"
);

/// TLS stack of a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tls {
    /// rustls (TLS 1.2 AEAD suites and TLS 1.3 only).
    #[default]
    Modern,
    /// The platform stack (OpenSSL / Security.framework): also TLS 1.2 CBC suites.
    Legacy,
}

/// A connector client: identifies the project, follows redirects,
/// decompresses, and times out.
pub fn client(tls: Tls) -> Result<reqwest::Client> {
    client_with(tls, false)
}

/// Like [`client`]; with `ipv6_only` the client connects over IPv6 only.
pub fn client_with(tls: Tls, ipv6_only: bool) -> Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300));
    if ipv6_only {
        b = b.local_address(IpAddr::V6(Ipv6Addr::UNSPECIFIED));
    }
    let b = match tls {
        Tls::Modern => b.tls_backend_rustls(),
        Tls::Legacy => b.tls_backend_native(),
    };
    Ok(b.build()?)
}

/// The host of `url`, lowercased (`None` when it does not parse).
fn host_of(url: &str) -> Option<String> {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
}

/// Environment variable listing the hosts fetched over IPv6 only.
pub const IPV6_HOSTS_ENV: &str = "LANKA_FETCH_IPV6_HOSTS";

/// Parses a comma-separated host list: trimmed, lowercased, empty entries dropped.
#[must_use]
pub fn parse_host_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty())
        .collect()
}

/// The IPv6-only hosts from `LANKA_FETCH_IPV6_HOSTS` (empty when unset).
#[must_use]
pub fn ipv6_hosts_from_env() -> Vec<String> {
    std::env::var(IPV6_HOSTS_ENV)
        .map(|v| parse_host_list(&v))
        .unwrap_or_default()
}

/// The clients of one run: rustls, plus the platform stack for the legacy
/// hosts, plus IPv6-only variants of either for the IPv6 hosts.
#[derive(Debug, Clone)]
pub struct Http {
    modern: reqwest::Client,
    legacy: Option<reqwest::Client>,
    modern6: Option<reqwest::Client>,
    legacy6: Option<reqwest::Client>,
    legacy_hosts: Vec<String>,
    ipv6_hosts: Vec<String>,
}

impl Http {
    /// rustls for every host.
    pub fn modern() -> Result<Self> {
        Self::with_legacy_hosts(&[])
    }

    /// rustls, except for `hosts` (exact host names, case-insensitive).
    pub fn with_legacy_hosts(hosts: &[String]) -> Result<Self> {
        Self::with_hosts(hosts, &[])
    }

    /// rustls, except for `legacy` hosts (platform stack); `ipv6` hosts are
    /// fetched over IPv6 only. Exact host names, case-insensitive. Only the
    /// clients some host needs are built.
    pub fn with_hosts(legacy: &[String], ipv6: &[String]) -> Result<Self> {
        let legacy_hosts: Vec<String> = legacy.iter().map(|h| h.to_ascii_lowercase()).collect();
        let ipv6_hosts: Vec<String> = ipv6.iter().map(|h| h.to_ascii_lowercase()).collect();
        let want_legacy6 = ipv6_hosts.iter().any(|h| legacy_hosts.contains(h));
        let want_modern6 = ipv6_hosts.iter().any(|h| !legacy_hosts.contains(h));
        Ok(Self {
            modern: client(Tls::Modern)?,
            legacy: if legacy_hosts.is_empty() {
                None
            } else {
                Some(client(Tls::Legacy)?)
            },
            modern6: if want_modern6 {
                Some(client_with(Tls::Modern, true)?)
            } else {
                None
            },
            legacy6: if want_legacy6 {
                Some(client_with(Tls::Legacy, true)?)
            } else {
                None
            },
            legacy_hosts,
            ipv6_hosts,
        })
    }

    /// The clients for one source: the profile's legacy hosts, plus every
    /// host of the source when its `access.tls` is `legacy`; the IPv6-only
    /// hosts come from `LANKA_FETCH_IPV6_HOSTS`.
    pub fn for_source(profile: &Profile, source: Option<&SourceSpec>) -> Result<Self> {
        let mut hosts = profile.spec.fetch.legacy_tls_hosts.clone();
        if let Some(s) = source
            && s.access.tls == Some(Tls::Legacy.as_str().to_owned())
        {
            hosts.extend(
                [s.homepage.as_str(), s.access.endpoint.as_str()]
                    .into_iter()
                    .filter_map(host_of),
            );
        }
        Self::with_hosts(&hosts, &ipv6_hosts_from_env())
    }

    /// Which stack a request to `url` uses.
    #[must_use]
    pub fn tls_for(&self, url: &str) -> Tls {
        match host_of(url) {
            Some(h) if self.legacy.is_some() && self.legacy_hosts.contains(&h) => Tls::Legacy,
            _ => Tls::Modern,
        }
    }

    /// Whether a request to `url` is restricted to IPv6.
    #[must_use]
    pub fn ipv6_for(&self, url: &str) -> bool {
        matches!(host_of(url), Some(h) if self.ipv6_hosts.contains(&h))
    }

    /// The client for `url`.
    #[must_use]
    pub fn client_for(&self, url: &str) -> &reqwest::Client {
        let picked = match (self.tls_for(url), self.ipv6_for(url)) {
            (Tls::Legacy, true) => self.legacy6.as_ref(),
            (Tls::Modern, true) => self.modern6.as_ref(),
            (Tls::Legacy, false) => self.legacy.as_ref(),
            (Tls::Modern, false) => None,
        };
        picked.unwrap_or(&self.modern)
    }

    pub fn get(&self, url: &str) -> reqwest::RequestBuilder {
        self.client_for(url).get(url)
    }

    pub fn post(&self, url: &str) -> reqwest::RequestBuilder {
        self.client_for(url).post(url)
    }

    pub fn head(&self, url: &str) -> reqwest::RequestBuilder {
        self.client_for(url).head(url)
    }
}

impl Tls {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Modern => "modern",
            Self::Legacy => "legacy",
        }
    }
}

/// Recognises an upstream error document returned inside an HTTP 200 answer
/// (for example ArcGIS REST `{"error":{"code":429,"message":"...","details":[...]}}`).
///
/// Returns `Some((code, message))` only when `body` is a JSON object whose sole
/// top-level member is `"error"`, and that value is an object with an integer
/// `code` and a string `message` (extra members inside `error` are allowed).
#[must_use]
pub fn error_envelope(body: &[u8]) -> Option<(i64, String)> {
    let serde_json::Value::Object(root) = serde_json::from_slice(body).ok()? else {
        return None;
    };
    if root.len() != 1 {
        return None;
    }
    let err = root.get("error")?.as_object()?;
    let code = err.get("code")?.as_i64()?;
    let message = err.get("message")?.as_str()?.to_owned();
    Some((code, message))
}

/// Extensions of files that are never a web page (`.xls` is left out: some
/// offices publish an HTML table under that name).
const DATA_EXTENSIONS: [&str; 12] = [
    "csv", "geojson", "gz", "json", "nc", "parquet", "pbf", "pdf", "tif", "tiff", "xlsx", "zip",
];

/// How much of a body [`web_page_for_data`] needs: the opening tag and the title.
pub const WEB_PAGE_HEAD: usize = 8192;

/// A publisher in maintenance often answers a file's URL with 200 and a web
/// page (usually after a redirect). When `url` names a data file and `head`,
/// the start of the body, is an HTML document, returns the page's title (or
/// `untitled`); the body must then not be archived as the file.
#[must_use]
pub fn web_page_for_data(url: &str, head: &[u8]) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let ext = path.rsplit('/').next()?.rsplit_once('.')?.1;
    if !DATA_EXTENSIONS.iter().any(|e| ext.eq_ignore_ascii_case(e)) {
        return None;
    }
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    // ASCII lowercase keeps byte offsets, so positions hold in `text` too
    let lower = text.to_ascii_lowercase();
    if !(lower.starts_with("<!doctype html")
        || lower
            .strip_prefix("<html")
            .is_some_and(|r| r.starts_with(['>', ' ', '\t', '\r', '\n'])))
    {
        return None;
    }
    let title = lower
        .find("<title")
        .and_then(|t| Some(t + lower[t..].find('>')? + 1))
        .and_then(|from| Some(&text[from..from + lower[from..].find("</title")?]))
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty());
    Some(title.unwrap_or_else(|| "untitled".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_pick_the_stack_by_exact_host() {
        let h = Http::with_legacy_hosts(&["WWW.Statistics.gov.lk".into()]).expect("clients");
        assert_eq!(
            h.tls_for("https://www.statistics.gov.lk/abstract2025/CHAP2/2.1a.pdf"),
            Tls::Legacy
        );
        assert_eq!(
            h.tls_for("https://WWW.STATISTICS.GOV.LK:443/x"),
            Tls::Legacy
        );
        // Sibling hosts are not covered (nada.statistics.gov.lk speaks TLS 1.3).
        assert_eq!(
            h.tls_for("https://nada.statistics.gov.lk/index.php/catalog"),
            Tls::Modern
        );
        assert_eq!(h.tls_for("https://data.humdata.org/x"), Tls::Modern);
        assert_eq!(h.tls_for("not a url"), Tls::Modern);
        let m = Http::modern().expect("clients");
        assert_eq!(m.tls_for("https://www.statistics.gov.lk/"), Tls::Modern);
    }

    #[test]
    fn host_lists_parse_trimmed_lowercase_and_empty_is_off() {
        assert!(parse_host_list("").is_empty());
        assert!(parse_host_list(" , ,").is_empty());
        assert_eq!(
            parse_host_list(" WWW.CBSL.gov.lk, a.example ,,b.example"),
            vec!["www.cbsl.gov.lk", "a.example", "b.example"]
        );
    }

    #[test]
    fn ipv6_hosts_get_their_own_clients() {
        let h = Http::with_hosts(&[], &["WWW.cbsl.gov.lk".into()]).expect("clients");
        assert!(h.ipv6_for("https://www.cbsl.gov.lk/en/x"));
        assert!(!h.ipv6_for("https://cbsl.gov.lk/"));
        assert!(!h.ipv6_for("https://api.worldbank.org/"));
        assert_eq!(h.tls_for("https://www.cbsl.gov.lk/"), Tls::Modern);
        assert!(h.modern6.is_some() && h.legacy6.is_none() && h.legacy.is_none());
        let v6 = h.client_for("https://www.cbsl.gov.lk/") as *const _;
        assert_eq!(v6, h.modern6.as_ref().expect("v6") as *const _);
        let other = h.client_for("https://api.worldbank.org/") as *const _;
        assert_eq!(other, &h.modern as *const _);
        // Off by default.
        let off = Http::modern().expect("clients");
        assert!(!off.ipv6_for("https://www.cbsl.gov.lk/"));
        assert!(off.modern6.is_none());
    }

    #[test]
    fn a_host_in_both_lists_uses_legacy_tls_over_ipv6() {
        let both: Vec<String> = vec!["www.statistics.gov.lk".into()];
        let h = Http::with_hosts(&both, &both).expect("clients");
        let url = "https://www.statistics.gov.lk/x";
        assert_eq!((h.tls_for(url), h.ipv6_for(url)), (Tls::Legacy, true));
        assert!(h.legacy6.is_some() && h.modern6.is_none());
        let c = h.client_for(url) as *const _;
        assert_eq!(c, h.legacy6.as_ref().expect("legacy6") as *const _);
        // Distinct lists: legacy-only and ipv6-only hosts keep their own clients.
        let h = Http::with_hosts(&both, &["www.cbsl.gov.lk".into()]).expect("clients");
        assert!(h.legacy6.is_none() && h.modern6.is_some() && h.legacy.is_some());
        let c = h.client_for(url) as *const _;
        assert_eq!(c, h.legacy.as_ref().expect("legacy") as *const _);
    }

    #[test]
    fn profile_hosts_and_source_override() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../registry");
        let profile = Profile::discover(&root)
            .and_then(Profile::load)
            .expect("profile");
        let reg = crate::Registry::load(&root).expect("registry");
        // The profile puts every DCS source on the platform stack.
        let dcs = Http::for_source(&profile, reg.source("dcs-agriculture")).expect("clients");
        assert_eq!(
            dcs.tls_for(
                "https://www.statistics.gov.lk/Agriculture/StaticalInformation/PaddyStatistics"
            ),
            Tls::Legacy
        );
        assert_eq!(dcs.tls_for("https://api.worldbank.org/v2/"), Tls::Modern);
        // `access.tls: legacy` adds the source's own hosts.
        let mut s = reg.source("hdx-cod-ps-lka").expect("source").clone();
        let plain = Http::for_source(&profile, Some(&s)).expect("clients");
        assert_eq!(plain.tls_for(&s.access.endpoint), Tls::Modern);
        s.access.tls = Some("legacy".into());
        let legacy = Http::for_source(&profile, Some(&s)).expect("clients");
        assert_eq!(legacy.tls_for(&s.access.endpoint), Tls::Legacy);
        assert_eq!(
            legacy.tls_for("https://www.statistics.gov.lk/"),
            Tls::Legacy
        );
    }

    #[test]
    fn error_envelope_recognises_arcgis_and_rejects_non_envelopes() {
        let arcgis_429 = br#"{"error":{"code":429,"message":"Unable to perform query. Too many requests.","details":["API calls quota exceeded (542 request units)! maximum allowed request units (500) per Minute. Retry after 60 sec."]}}"#;
        assert_eq!(
            error_envelope(arcgis_429),
            Some((
                429,
                "Unable to perform query. Too many requests.".to_owned()
            ))
        );
        assert_eq!(
            error_envelope(br#"{"error":{"code":500,"message":"internal"}}"#),
            Some((500, "internal".to_owned()))
        );

        let geojson = br#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":null,"properties":{"id":1}}]}"#;
        assert_eq!(error_envelope(geojson), None);
        assert_eq!(
            error_envelope(br#"{"error":{"code":1,"message":"m"},"features":[]}"#),
            None
        );
        assert_eq!(error_envelope(br#"{"error":"text"}"#), None);
        assert_eq!(
            error_envelope(br#"{"error":{"code":"x","message":"y"}}"#),
            None
        );
        assert_eq!(
            error_envelope(br#"{"error":{"code":429.5,"message":"y"}}"#),
            None
        );
        assert_eq!(
            error_envelope(br#"{"error":{"code":429,"message":123}}"#),
            None
        );
        assert_eq!(error_envelope(br#"{"error":{"code":429}}"#), None);
        assert_eq!(error_envelope(b""), None);
        assert_eq!(error_envelope(b"[]"), None);
        assert_eq!(error_envelope(b"{not json"), None);
    }

    #[test]
    fn a_web_page_is_not_a_data_file() {
        let page = b"\xef\xbb\xbf\n<!DOCTYPE html>\n<html lang=\"en\"><head>\n<title>Temporary\n  unavailability of services</title>";
        let tif = "https://example.org/flood/RP10/ID186_depth.tif";
        assert_eq!(
            web_page_for_data(tif, page).as_deref(),
            Some("Temporary unavailability of services")
        );
        assert_eq!(
            web_page_for_data("https://example.org/a.PDF?v=2#p", b"<HTML><body>x").as_deref(),
            Some("untitled")
        );
        // a cut-off title, and one with a letter whose lowercase is longer
        assert_eq!(
            web_page_for_data(tif, b"<html><title>Down").as_deref(),
            Some("untitled")
        );
        assert_eq!(
            web_page_for_data(tif, "<html><title>\u{130}stanbul</title>".as_bytes()).as_deref(),
            Some("\u{130}stanbul")
        );
        // the real file, a page that is meant to be one, and an API without an extension
        assert_eq!(web_page_for_data(tif, b"II*\0\x08\0\0\0"), None);
        assert_eq!(
            web_page_for_data("https://example.org/statistics", page),
            None
        );
        assert_eq!(
            web_page_for_data("https://example.org/index.html", page),
            None
        );
        assert_eq!(
            web_page_for_data("https://example.org/table.xls", page),
            None
        );
        assert_eq!(
            web_page_for_data("https://example.org/a.csv", b"<html_id,b\n1,2"),
            None
        );
        assert_eq!(web_page_for_data("https://example.org/a.json", b""), None);
    }
}
