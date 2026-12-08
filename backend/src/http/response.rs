use bytes::Bytes;
use hyper::{StatusCode, header};

use crate::prelude::*;
use super::Response;


pub(crate) fn service_unavailable() -> Response {
    Response::builder()
        .status(StatusCode::SERVICE_UNAVAILABLE)
        .body("Server error: service unavailable. Potentially try again later.".into())
        .unwrap()
}

pub(crate) fn bad_request(msg: impl Into<Bytes>) -> Response {
    Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .body(msg.into().into())
        .unwrap()
}

pub(crate) fn internal_server_error() -> Response {
    Response::builder()
        .status(StatusCode::INTERNAL_SERVER_ERROR)
        .body("Internal server error".into())
        .unwrap()
}

pub(crate) fn not_found() -> Response {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .body("Not found".into())
        .unwrap()
}

/// Returns "401 Unauthorized", but that's a misnomer as the semantics of this
/// are "unauthenticated".
pub(crate) fn unauthorized() -> Response {
    Response::builder()
        .status(StatusCode::UNAUTHORIZED)
        .body("Not authenticated".into())
        .unwrap()
}

/// Returns "403 Forbidden".
pub(crate) fn forbidden() -> Response {
    Response::builder()
        .status(StatusCode::FORBIDDEN)
        .body("403 Forbidden".into())
        .unwrap()
}

/// Returns a tiny HTML page that immediately forwards the browser to `target`.
///
/// This is to be used instead of a 3xx redirect when replying to a form
/// submission, if `target` is on another origin or might redirect to one. The
/// reason: Chrome applies the CSP directive `form-action` to all redirects
/// following a form submission and blocks those to origins not listed.
/// Forwarding via this page is a new navigation and thus not affected.
///
/// See https://github.com/w3c/webappsec-csp/issues/8
pub(crate) fn forwarding_page(target: &str) -> Response {
    let target = escape_html(target);
    let html = format!(r#"<!doctype html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta http-equiv="refresh" content="0; url={target}">
    <meta name="robots" content="noindex">
    <title>Forwarding…</title>
</head>
<body>
    <p><a href="{target}">Continue</a> if you are not forwarded automatically.</p>
</body>
</html>
"#);

    Response::builder()
        .header(header::CONTENT_TYPE, "text/html; charset=UTF-8")
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'")
        // `target` might contain sensitive data.
        .header(header::CACHE_CONTROL, "no-store")
        .body(html.into())
        .unwrap()
}

/// Escapes the given string such that it can be used as text or as attribute
/// value in HTML.
fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}


#[cfg(test)]
mod tests {
    use super::escape_html;

    #[test]
    fn html_escaping() {
        assert_eq!(escape_html("/foo?a=1"), "/foo?a=1");
        assert_eq!(
            escape_html(r#"https://idp/logout?a=1&b="x"><script>'"#),
            "https://idp/logout?a=1&amp;b=&quot;x&quot;&gt;&lt;script&gt;&#39;",
        );
    }
}
