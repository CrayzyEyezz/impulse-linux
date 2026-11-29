use std::fmt;

use anyhow::{Context, Result, anyhow, bail};
use model::{Failure, FailureKind};
use serde::de::DeserializeOwned;

use crate::transport::{Request, Transport};

const BASE: &str = "https://api.wemod.com";

pub(super) async fn call<T: DeserializeOwned>(
    t: &Transport,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    form: Option<&[(&str, &str)]>,
    expect: u16,
) -> Result<T> {
    t.fetch(request(method, path, bearer, form))
        .await
        .and_then(|res| parse(res.status, &res.body, expect))
        .with_context(|| target(method, path))
}

fn target(method: &str, path: &str) -> String {
    format!("{method} {BASE}{}", path.split(['?', '#']).next().unwrap_or_default())
}

fn request(method: &str, path: &str, bearer: Option<&str>, form: Option<&[(&str, &str)]>) -> Request {
    let mut headers =
        vec![("Accept".to_owned(), "application/json".to_owned()), ("Accept-Language".to_owned(), "en-US,en;q=0.9".to_owned())];
    if path.starts_with("/v3/games/") && path.contains("/trainer?") {
        headers.push(("X-Super-Properties".to_owned(), "e30=".to_owned()));
    }
    #[cfg(not(windows))]
    if path == "/auth/token" {
        headers.push(("User-Agent".to_owned(), format!("Impulse/{} Wand/0.0.0", env!("CARGO_PKG_VERSION"))));
    }
    if let Some(token) = bearer {
        headers.push(("Authorization".to_owned(), format!("Bearer {token}")));
    }
    let body = form.map(|pairs| {
        headers.push(("Content-Type".to_owned(), "application/x-www-form-urlencoded".to_owned()));
        form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish()
    });
    Request { method: method.to_owned(), url: format!("{BASE}{path}"), headers, body }
}

#[derive(Debug)]
struct HttpError(u16);

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HTTP {}", self.0)
    }
}

impl std::error::Error for HttpError {}

/// The server refused the credentials (OAuth `invalid_grant` is 400), as opposed to a network or server failure.
pub(super) fn is_rejected(e: &anyhow::Error) -> bool {
    e.downcast_ref::<HttpError>().is_some_and(|h| matches!(h.0, 400 | 401))
}

/// A resource refused the access token.
pub(super) fn is_unauthorized(e: &anyhow::Error) -> bool {
    e.downcast_ref::<HttpError>().is_some_and(|h| h.0 == 401)
}

fn challenged(body: &str) -> bool {
    body.contains("Just a moment") || body.contains("cf-challenge") || body.contains("challenges.cloudflare.com")
}

fn parse<T: DeserializeOwned>(status: u16, body: &str, expect: u16) -> Result<T> {
    if !(200..300).contains(&status) {
        let kind = match status {
            401 | 403 if !challenged(body) => FailureKind::SignedOut,
            403 => FailureKind::Internal,
            404 => FailureKind::NotFound,
            _ => FailureKind::Internal,
        };
        return Err(anyhow::Error::new(HttpError(status)).context(Failure::new(kind)));
    }
    if status != expect {
        bail!("unexpected HTTP status {status}");
    }
    serde_json::from_str(body).map_err(|_| anyhow!("HTTP {status}: unexpected response format"))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn diagnostics_keep_the_status_and_endpoint_but_not_the_query_or_body() {
        let err = parse::<Value>(401, r#"{"error":"S3CRET","access_token":"S3CRET"}"#, 200)
            .with_context(|| target("POST", "/auth/token?secret=query#fragment"))
            .unwrap_err();
        assert_eq!(format!("{err:#}"), "POST https://api.wemod.com/auth/token: SignedOut: HTTP 401");
        assert!(is_rejected(&err) && is_unauthorized(&err));
        let err = parse::<Value>(502, "<html>S3CRET</html>", 200).unwrap_err();
        assert_eq!(err.root_cause().to_string(), "HTTP 502");
        assert!(!is_rejected(&err));
    }

    #[test]
    fn unexpected_status_and_bad_json_never_include_the_body() {
        let err = parse::<Value>(200, r#"{"code":"S3CRET"}"#, 201).unwrap_err();
        assert_eq!(err.to_string(), "unexpected HTTP status 200");
        let err = parse::<Value>(200, "S3CRET", 200).unwrap_err();
        assert_eq!(err.to_string(), "HTTP 200: unexpected response format");
    }

    #[test]
    fn request_has_accept_bearer_and_form() {
        let req = request("POST", "/auth/token", Some("tok"), Some(&[("code", "a b")]));
        assert_eq!(req.url, "https://api.wemod.com/auth/token");
        assert_eq!(req.body.as_deref(), Some("code=a+b"));
        let has = |k: &str, v: &str| req.headers.iter().any(|(hk, hv)| hk == k && hv == v);
        assert!(has("Accept", "application/json"));
        assert!(has("Authorization", "Bearer tok"));
        assert!(has("Content-Type", "application/x-www-form-urlencoded"));
    }

    #[test]
    fn trainer_requests_identify_the_desktop_client() {
        let req = request("GET", "/v3/games/143/trainer?locale=en-US&v=3", Some("tok"), None);
        let has = |k: &str, v: &str| req.headers.iter().any(|(hk, hv)| hk == k && hv == v);
        assert!(has("Accept-Language", "en-US,en;q=0.9"));
        assert!(has("X-Super-Properties", "e30="));
    }

    #[test]
    fn a_browser_challenge_is_not_a_sign_in_failure() {
        let err = parse::<Value>(403, "<html><title>Just a moment...</title></html>", 200).unwrap_err();
        assert_eq!(format!("{err:#}"), "Internal: HTTP 403");
        assert!(!is_rejected(&err));
    }
}
