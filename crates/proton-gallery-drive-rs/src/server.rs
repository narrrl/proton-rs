//! Self-hosted servers that speak Proton's Drive API, such as Axion
//! (proton-drive-selfhosted). Proton stays the default: an empty address,
//! `proton` and Proton's own API address all mean `None`.

use proton_sdk::config::DEFAULT_BASE_URL;

use crate::auth::{AuthError, Result};

/// Read a server address as a person types it, as the base URL the SDK
/// joins paths onto: `http` or `https`, a host, an optional path and one
/// trailing slash. `None` is Proton.
pub fn parse(input: &str) -> Result<Option<String>> {
    let input = input.trim();
    if input.is_empty() || input.eq_ignore_ascii_case("proton") {
        return Ok(None);
    }
    let lower = input.to_ascii_lowercase();
    let rest_at = if lower.starts_with("https://") {
        "https://".len()
    } else if lower.starts_with("http://") {
        "http://".len()
    } else {
        return Err(AuthError(
            "A server address starts with https:// or http://.",
        ));
    };
    let rest = &input[rest_at..];
    let host = rest.split('/').next().unwrap_or_default();
    if rest.chars().any(|c| c.is_whitespace() || c.is_control())
        || rest.contains(['?', '#'])
        || host.contains('@')
        || host.is_empty()
        || host.starts_with(':')
    {
        return Err(AuthError("That isn’t a server address."));
    }
    let url = format!(
        "{}{}/",
        &lower[..rest_at],
        rest.trim_end_matches('/').to_ascii_lowercase()
    );
    if url.eq_ignore_ascii_case(DEFAULT_BASE_URL) {
        return Ok(None);
    }
    Ok(Some(url))
}

/// The host and port of a base URL, to show where an account lives.
pub fn host(base_url: &str) -> &str {
    let rest = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or_default()
}

/// Whether requests go unencrypted over the network: plain `http://` to
/// anything but this machine. Photos stay end-to-end encrypted either way,
/// but a session's tokens do not.
pub fn is_plaintext(base_url: &str) -> bool {
    if !base_url.starts_with("http://") {
        return false;
    }
    let authority = host(base_url);
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    !loopback
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(input: &str) -> Option<String> {
        parse(input).unwrap()
    }

    #[test]
    fn empty_and_proton_mean_the_default() {
        assert_eq!(parsed(""), None);
        assert_eq!(parsed(" Proton "), None);
        assert_eq!(parsed(DEFAULT_BASE_URL), None);
        assert_eq!(parsed("https://drive-api.proton.me"), None);
    }

    #[test]
    fn addresses_get_one_trailing_slash_and_lowercase() {
        assert_eq!(
            parsed("HTTPS://Drive.Example.org").as_deref(),
            Some("https://drive.example.org/")
        );
        assert_eq!(
            parsed("http://127.0.0.1:8080//").as_deref(),
            Some("http://127.0.0.1:8080/")
        );
    }

    #[test]
    fn malformed_addresses_are_refused() {
        for bad in [
            "drive.example.org",
            "ftp://example.org",
            "https://",
            "https://:8080",
            "https://user:pw@example.org",
            "https://example.org/?x=1",
            "https://example.org/#top",
            "https://exa mple.org",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn hosts_and_plaintext() {
        assert_eq!(
            host("https://drive.example.org:8443/"),
            "drive.example.org:8443"
        );
        assert!(is_plaintext("http://192.168.1.5:8080/"));
        assert!(!is_plaintext("http://localhost:8080/"));
        assert!(!is_plaintext("http://[::1]:8080/"));
        assert!(!is_plaintext("https://nas.local/"));
    }
}
