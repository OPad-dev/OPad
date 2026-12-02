//! The one HTTP client the updaters share (§U-0.6).
//!
//! Conditional GETs with `If-None-Match` keep the daily check nearly free: a
//! 304 is cheap and, on the GitHub API, does not spend rate-limit budget.
//! Everything is HTTPS-only, with a size ceiling so a hostile or broken server
//! cannot make the daemon allocate without bound — the signature check comes
//! after the download, so the download itself has to be survivable.
//!
//! The one exception is plain HTTP to this machine's loopback address, which
//! `make feed-local` serves from (docs/specs/release-and-updates.md §11). The
//! feed's signature and every file's hash are checked exactly the same way;
//! a server on loopback is already code running on this machine. It is
//! allowed only while `$OPAD_MANIFEST_URL` points the app at such a feed, and
//! never as a redirect target, so a remote server cannot point the daemon at
//! local services (D3-12).

use crate::UpdateError;
use std::time::Duration;

const USER_AGENT: &str = concat!("opad/", env!("CARGO_PKG_VERSION"));
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// 1 MiB is generous for a manifest and small enough that a bad one is
/// harmless; artifacts have their own, larger ceiling.
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
/// 512 MiB: larger than any artifact we ship, small enough to bound the damage
pub const MAX_ARTIFACT_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug)]
pub enum Fetched {
    /// The server confirmed our cached copy is current
    NotModified,
    Body {
        bytes: Vec<u8>,
        etag: Option<String>,
    },
}

#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
}

impl Http {
    pub fn new() -> Result<Self, UpdateError> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            // Redirects are followed only to HTTPS (or loopback), so one cannot
            // downgrade the transport; the client-wide https_only would also
            // refuse loopback HTTP, hence the policy instead
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() >= 10 {
                    attempt.error("too many redirects")
                } else if require_https_with(attempt.url().as_str(), false).is_ok() {
                    attempt.follow()
                } else {
                    attempt.error("redirect to a non-HTTPS URL")
                }
            }))
            .build()
            .map_err(|e| UpdateError::Http(e.to_string()))?;
        Ok(Self { client })
    }

    /// A conditional GET. `etag` is the value from the last successful fetch.
    pub async fn get(
        &self,
        url: &str,
        etag: Option<&str>,
        max_bytes: u64,
    ) -> Result<Fetched, UpdateError> {
        require_https(url)?;
        let mut req = self.client.get(url);
        if let Some(tag) = etag {
            req = req.header(reqwest::header::IF_NONE_MATCH, tag);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| UpdateError::Http(format!("GET {url}: {e}")))?;

        // Verify the final URL (after redirects) is HTTPS, or loopback
        require_https(resp.url().as_str())?;

        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(Fetched::NotModified);
        }
        if !resp.status().is_success() {
            return Err(UpdateError::Http(format!(
                "GET {url}: server returned {}",
                resp.status()
            )));
        }

        // Refuse before reading a byte when the server declares an oversized body
        if let Some(len) = resp.content_length() {
            if len > max_bytes {
                return Err(UpdateError::Http(format!(
                    "GET {url}: {len} bytes exceeds the {max_bytes} byte limit"
                )));
            }
        }

        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        // A server can lie about or omit Content-Length, so cap the read too.
        let bytes = read_capped(resp, max_bytes, url).await?;
        Ok(Fetched::Body { bytes, etag })
    }
}

async fn read_capped(
    resp: reqwest::Response,
    max_bytes: u64,
    url: &str,
) -> Result<Vec<u8>, UpdateError> {
    use futures_util::StreamExt;
    let mut out: Vec<u8> = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| UpdateError::Http(format!("GET {url}: {e}")))?;
        if out.len() as u64 + chunk.len() as u64 > max_bytes {
            return Err(UpdateError::Http(format!(
                "GET {url}: body exceeds the {max_bytes} byte limit"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Checked on every URL before a request and after redirects; it also
/// catches a feed that names a plain-HTTP file.
pub fn require_https(url: &str) -> Result<(), UpdateError> {
    require_https_with(url, std::env::var_os("OPAD_MANIFEST_URL").is_some())
}

/// [`require_https`] with the loopback exception on or off
fn require_https_with(url: &str, allow_loopback: bool) -> Result<(), UpdateError> {
    if url.starts_with("https://") || (allow_loopback && is_loopback_http(url)) {
        return Ok(());
    }
    Err(UpdateError::Http(format!(
        "{url} is not https; refusing to download over an unauthenticated transport"
    )))
}

/// `http://127.0.0.1…`, `http://localhost…` or `http://[::1]…`, matched on the
/// whole host so `http://localhost.example.com` is not loopback
fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host_port.contains('@') {
        return false;
    }
    let host = if let Some(v6) = host_port.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_is_refused() {
        assert!(require_https_with("http://example.com/manifest.json", true).is_err());
        assert!(require_https("ftp://example.com/x").is_err());
        assert!(require_https("https://example.com/manifest.json").is_ok());
    }

    #[test]
    fn plain_http_to_loopback_needs_a_local_feed() {
        // D3-12: without $OPAD_MANIFEST_URL (and on every redirect) it is refused
        assert!(require_https_with("http://127.0.0.1:8000/updates/beta.json", false).is_err());
        assert!(require_https_with("https://example.com/x", false).is_ok());
    }

    #[test]
    fn plain_http_to_loopback_is_allowed_for_local_feeds() {
        assert!(require_https_with("http://127.0.0.1:8000/updates/beta.json", true).is_ok());
        assert!(require_https_with("http://localhost:8000/x", true).is_ok());
        assert!(require_https_with("http://[::1]:8000/x", true).is_ok());
        assert!(require_https_with("http://localhost.example.com/x", true).is_err());
        assert!(require_https_with("http://127.0.0.1.example.com/x", true).is_err());
        assert!(require_https_with("http://user@127.0.0.1/x", true).is_err());
    }
}
