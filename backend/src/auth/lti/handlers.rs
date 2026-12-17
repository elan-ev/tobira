//! Handling LTI related incoming HTTP requests.

use std::{borrow::Cow, collections::BTreeMap};

use cookie::Cookie;
use hyper::{Method, Request, StatusCode, body::Incoming, header, http::HeaderValue};
use jwtea::RawJwt;

use crate::{
    auth::{
        ResolveUserError, all_cookies_of, create_session_with_cookies,
        redirect_to_login_error_page, resolve_user, token,
    },
    http::{self, Context, Response},
    prelude::*,
    util::{ByteBody, HttpHost, HttpUrl, download_body, random_token},
};
use super::{
    claims::{self, UnverifiedClaims},
    launch_url,
};


/// Handles GET and POST requests to `/~lti/login`: the "third party initiated
/// login" that starts every LTI message.
///
/// The LMS sends the user's browser here, telling us who it is (`iss`, and
/// optionally `client_id`). We send the user right back to the LMS, asking it
/// to authenticate the user. The LMS then sends the user (with a signed ID
/// token) to `/~lti/launch`.
///
/// See https://www.imsglobal.org/spec/security/v1p0/#step-1-third-party-initiated-login
pub(crate) async fn handle_login(
    req: Request<Incoming>,
    ctx: &Context,
) -> Result<Response, Response> {
    let config = &ctx.config.auth.src.lti;
    if !config.is_enabled() {
        return Err(http::response::not_found());
    }

    // The LMS is free to use either GET or POST.
    let raw_params = if req.method() == Method::POST {
        download_body(req.into_body()).await.map_err(|e| {
            debug!("LTI login: failed to download request body: {e}");
            http::response::bad_request("could not read request body")
        })?
    } else {
        req.uri().query().unwrap_or_default().as_bytes().to_vec().into()
    };
    let params = LoginParams::parse(&raw_params).map_err(|missing| {
        debug!("LTI login: parameter '{missing}' is missing");
        redirect_to_login_error_page("lti_invalid_request", NO_PARAMS)
    })?;

    let Some(platform) = config.find_platform(&params.iss, params.client_id.as_deref()) else {
        warn!(
            iss = %params.iss,
            client_id = ?params.client_id,
            "LTI login from a platform that is unknown (or ambiguous without client ID)",
        );
        return Err(redirect_to_login_error_page("lti_unknown_platform", NO_PARAMS));
    };

    let login_state = LoginState::generate();

    // Send the user to the LMS to be authenticated there.
    // See https://www.imsglobal.org/spec/security/v1p0/#step-2-authentication-request
    let mut target = platform.auth_login_url.clone();
    {
        let mut query = target.query_pairs_mut();
        query.extend_pairs([
            ("scope", "openid"),
            ("response_type", "id_token"),
            ("response_mode", "form_post"),
            ("prompt", "none"),
            ("client_id", &platform.client_id),
            ("redirect_uri", &launch_url(ctx).to_string()),
            ("login_hint", &params.login_hint),
            ("state", &login_state.state),
            ("nonce", &login_state.nonce),
        ]);
        if let Some(hint) = &params.lti_message_hint {
            query.append_pair("lti_message_hint", hint);
        }
    }

    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, target.to_string())
        .header(
            header::SET_COOKIE,
            state_cookie_set(&login_state.to_cookie_value()).to_string(),
        )
        .body(ByteBody::empty())
        .unwrap()
        .pipe(Ok)
}

/// The parameters of a login initiation request that we care about.
#[derive(Debug, PartialEq, Eq)]
struct LoginParams<'a> {
    /// Issuer: identifies the LMS.
    iss: Cow<'a, str>,

    /// Opaque value for the LMS, that we have to pass back.
    login_hint: Cow<'a, str>,

    /// Optional: the ID the LMS assigned to Tobira.
    client_id: Option<Cow<'a, str>>,

    /// Optional: opaque value for the LMS, that we have to pass back.
    lti_message_hint: Option<Cow<'a, str>>,
}

impl<'a> LoginParams<'a> {
    /// Parses the parameters from a query string or a form body (both use the
    /// same encoding). Returns the name of the first missing required
    /// parameter as error.
    fn parse(raw: &'a [u8]) -> Result<Self, &'static str> {
        let mut params = form_urlencoded::parse(raw)
            .filter(|(_, value)| !value.trim().is_empty())
            .collect::<BTreeMap<_, _>>();

        // The spec also requires `target_link_uri`, but we don't use that: we
        // only trust the one inside the signed ID token.
        Ok(Self {
            iss: params.remove("iss").ok_or("iss")?,
            login_hint: params.remove("login_hint").ok_or("login_hint")?,
            client_id: params.remove("client_id"),
            lti_message_hint: params.remove("lti_message_hint"),
        })
    }
}

/// Handles POST requests to `/~lti/launch`: the LMS sends the user here after
/// authenticating them, with an ID token that is the actual LTI message.
///
/// See https://www.imsglobal.org/spec/security/v1p0/#step-3-authentication-response
pub(crate) async fn handle_launch(
    req: Request<Incoming>,
    ctx: &Context,
) -> Result<Response, Response> {
    let config = &ctx.config.auth.src.lti;
    if !config.is_enabled() {
        return Err(http::response::not_found());
    }

    // ----- Read and verify request ----------------------------------------------------------
    let login_state = all_cookies_of(req.headers())
        .find(|c| c.name() == STATE_COOKIE)
        .and_then(|c| LoginState::from_cookie_value(c.value()));
    let body = download_body(req.into_body()).await.map_err(|e| {
        debug!("LTI launch: failed to download request body: {e}");
        http::response::bad_request("could not read request body")
    })?;
    let params = form_urlencoded::parse(&body).collect::<BTreeMap<_, _>>();

    // If the LMS reported an error, we log it and forward the user to a
    // frontend route that shows a nice error message.
    if let Some(error) = params.get("error") {
        debug!(
            %error,
            error_description = ?params.get("error_description"),
            error_uri = ?params.get("error_uri"),
            "LTI launch: LMS replied with error",
        );

        let lms_params = ["error", "error_description", "error_uri"]
            .into_iter()
            .filter_map(|name| params.get(name).map(|value| (name, value)));
        return Err(redirect_to_error_page("provider_error", lms_params));
    }

    // Make sure the `state` is the same as the one in the cookie.
    let state_param = params.get("state").map(|s| s.trim()).filter(|s| !s.is_empty());
    let login_state = match (state_param, login_state) {
        (None, _) => {
            debug!("LTI launch: state parameter not set");
            return Err(redirect_to_error_page("state_missing", NO_PARAMS));
        }
        (_, None) => {
            debug!("LTI launch: state cookie not set or malformed");
            return Err(redirect_to_error_page("state_missing", NO_PARAMS));
        }
        (Some(param), Some(login_state)) if param != login_state.state => {
            debug!("LTI launch: state mismatch between cookie and param");
            return Err(redirect_to_error_page("state_mismatch", NO_PARAMS));
        }
        (Some(_), Some(login_state)) => login_state, // All good
    };

    let id_token = params.get("id_token")
        .and_then(|raw| RawJwt::new(raw.trim()).ok())
        .ok_or_else(|| {
            debug!("LTI launch: ID token missing or malformed");
            redirect_to_error_page("lti_invalid_request", NO_PARAMS)
        })?;


    // ----- Verify ID token --------------------------------------------------------------------
    // To verify the token, we need to know which platform sent it. So we have
    // to look at the still untrusted claims. That's fine: if they are a lie,
    // the verification with the keys of that platform fails.
    let unverified = UnverifiedClaims::of(&id_token).map_err(|e| {
        debug!("LTI launch: could not read claims of ID token: {e:#}");
        redirect_to_error_page("lti_invalid_token", NO_PARAMS)
    })?;
    let platform = unverified.aud.as_slice().iter()
        .find_map(|aud| config.find_platform(&unverified.iss, Some(aud)))
        .ok_or_else(|| {
            warn!(
                iss = %unverified.iss,
                aud = ?unverified.aud,
                "LTI launch: ID token claims to be from an unknown platform",
            );
            redirect_to_error_page("lti_unknown_platform", NO_PARAMS)
        })?;

    let keys = token::fetch_jwks(&platform.keyset_url, ctx).await.map_err(|e| {
        warn!("LTI launch: failed to fetch keys of platform '{}': {e:?}", platform.issuer);
        redirect_to_error_page("unavailable", NO_PARAMS)
    })?;
    let claims = claims::verify(&id_token, &keys, platform, &login_state.nonce).await
        .map_err(|e| {
            debug!("LTI launch: invalid ID token: {e:#}");
            redirect_to_error_page("lti_invalid_token", NO_PARAMS)
        })?;
    trace!("LTI claims: {claims:#?}");


    // ----- Build user from claims and create session ------------------------------------------
    let user = async {
        let variables = claims::mapping_variables(&claims).map_err(ResolveUserError::Mapping)?;
        resolve_user(&platform.mapping, &platform.enrich, variables, ctx).await
    };
    let user = user.await
        .map_err(|e| redirect_to_error_page(e.log("LTI launch"), NO_PARAMS))?;
    let session_cookie = create_session_with_cookies(user, None, ctx).await?;

    let target = landing_url(
        claims.get(claims::TARGET_LINK_URI).and_then(|v| v.as_str()),
        &ctx.config.general.tobira_url,
    );
    // Unwrap is fine: URLs only contain characters that are valid in headers.
    let target = HeaderValue::from_str(&target).unwrap();

    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, target)
        .header(header::SET_COOKIE, state_cookie_unset().to_string())
        .header(header::SET_COOKIE, session_cookie.to_string())
        .body(ByteBody::empty())
        .unwrap()
        .pipe(Ok)
}

/// Returns where to send the user after a successful launch. That's what
/// `target_link_uri` of the ID token says, if it is a page of this Tobira: then
/// the full URL is returned. In all other cases: the home page, as `/`.
fn landing_url(target_link_uri: Option<&str>, tobira_url: &HttpHost) -> String {
    const HOME: &str = "/";

    let Some(target) = target_link_uri.and_then(|raw| HttpUrl::parse(raw).ok()) else {
        debug!(?target_link_uri, "LTI launch: 'target_link_uri' missing or invalid -> home page");
        return HOME.into();
    };
    if target.origin() != tobira_url.clone().url_with_path(HOME).origin() {
        debug!(?target_link_uri, "LTI launch: 'target_link_uri' is not this Tobira -> home page");
        return HOME.into();
    }

    // Our LTI routes are no pages. Many LMS suggest using the launch URL here.
    let path = target.path();
    if path == LTI_PATH.trim_end_matches('/') || path.starts_with(LTI_PATH) {
        return HOME.into();
    }

    target.to_string()
}

/// Random values generated when a login is initiated. They are stored in a
/// cookie and checked when the LMS sends the user to the launch route.
struct LoginState {
    /// Sent to the LMS, which passes it back as form parameter.
    state: String,

    /// Sent to the LMS, which passes it back inside the ID token.
    nonce: String,
}

impl LoginState {
    fn generate() -> Self {
        Self {
            state: random_token::<16>(),
            nonce: random_token::<16>(),
        }
    }

    /// Both values are base64url encoded, so `.` is a safe separator.
    fn to_cookie_value(&self) -> String {
        format!("{}.{}", self.state, self.nonce)
    }

    fn from_cookie_value(value: &str) -> Option<Self> {
        let (state, nonce) = value.split_once('.')?;
        let valid = !state.is_empty() && !nonce.is_empty() && !nonce.contains('.');
        valid.then(|| Self { state: state.to_owned(), nonce: nonce.to_owned() })
    }
}


const STATE_COOKIE: &str = "tobira-lti-state";

/// Path that all LTI routes live under. The state cookie is only sent there.
const LTI_PATH: &str = "/~lti/";

/// How long the user has to get from the login initiation to the launch. As
/// that involves no user interaction, this can be short.
const STATE_COOKIE_LIFETIME: time::Duration = time::Duration::minutes(5);

fn state_cookie_set(value: &str) -> Cookie<'_> {
    Cookie::build((STATE_COOKIE, value))
        .http_only(true)
        .secure(true)
        .path(LTI_PATH)
        .max_age(STATE_COOKIE_LIFETIME)
        // The LMS sends the user to the launch route via a cross-site POST
        // request. With any other value, browsers would not include this
        // cookie in that request.
        .same_site(cookie::SameSite::None)
        .build()
}

fn state_cookie_unset() -> Cookie<'static> {
    Cookie::build((STATE_COOKIE, ""))
        .http_only(true)
        .secure(true)
        .path(LTI_PATH)
        .max_age(time::Duration::ZERO)
        .same_site(cookie::SameSite::None)
        .build()
}


/// For errors that we detected ourselves: no parameters from the LMS.
const NO_PARAMS: [(&str, &str); 0] = [];

/// Redirects the user to the login error page (a frontend route) and removes
/// the state cookie. See `redirect_to_login_error_page` for the parameters.
fn redirect_to_error_page(
    error: &str,
    lms_params: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>,
) -> Response {
    let mut response = redirect_to_login_error_page(error, lms_params);
    // Unwrap is fine: a cookie is always a valid header value.
    let cookie = HeaderValue::from_str(&state_cookie_unset().to_string()).unwrap();
    response.headers_mut().append(header::SET_COOKIE, cookie);
    response
}


#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;


    #[test]
    fn parse_login_params() {
        let parsed = LoginParams::parse(
            b"iss=https%3A%2F%2Fmoodle.example.org&login_hint=17&client_id=AbCd1234\
                &lti_message_hint=%7B%22a%22%3A1%7D&target_link_uri=https%3A%2F%2Ffoo&bar=baz",
        ).unwrap();
        assert_eq!(parsed, LoginParams {
            iss: "https://moodle.example.org".into(),
            login_hint: "17".into(),
            client_id: Some("AbCd1234".into()),
            lti_message_hint: Some(r#"{"a":1}"#.into()),
        });

        // Only `iss` and `login_hint` are required.
        let parsed = LoginParams::parse(b"iss=foo&login_hint=17").unwrap();
        assert_eq!(parsed.client_id, None);
        assert_eq!(parsed.lti_message_hint, None);

        assert_eq!(LoginParams::parse(b"login_hint=17"), Err("iss"));
        assert_eq!(LoginParams::parse(b"iss=foo"), Err("login_hint"));
        assert_eq!(LoginParams::parse(b""), Err("iss"));

        // Empty values are treated like missing ones.
        assert_eq!(LoginParams::parse(b"iss=&login_hint=17"), Err("iss"));
        assert_eq!(LoginParams::parse(b"iss=foo&login_hint=17&client_id=").unwrap().client_id, None);
    }

    #[test]
    fn state_cookie() {
        let login_state = LoginState::generate();
        assert_ne!(login_state.state, login_state.nonce);
        let value = login_state.to_cookie_value();
        assert_eq!(value, format!("{}.{}", login_state.state, login_state.nonce));

        let parsed = LoginState::from_cookie_value(&value).unwrap();
        assert_eq!(parsed.state, login_state.state);
        assert_eq!(parsed.nonce, login_state.nonce);
        for invalid in ["", "abc", ".abc", "abc.", "a.b.c"] {
            assert!(LoginState::from_cookie_value(invalid).is_none(), "{invalid}");
        }

        // The cookie has to be sent with cross-site POST requests, but only to
        // our LTI routes.
        let cookie = state_cookie_set(&value).to_string();
        assert!(cookie.starts_with(&format!("tobira-lti-state={value};")));
        for attribute in ["HttpOnly", "SameSite=None", "Secure", "Path=/~lti/", "Max-Age=300"] {
            assert!(cookie.contains(attribute), "'{attribute}' missing in '{cookie}'");
        }
    }

    #[test]
    fn state_cookie_removal() {
        // Has to have the same path as the one setting it.
        let cookie = state_cookie_unset().to_string();
        assert!(cookie.starts_with("tobira-lti-state=;"));
        for attribute in ["SameSite=None", "Secure", "Path=/~lti/", "Max-Age=0"] {
            assert!(cookie.contains(attribute), "'{attribute}' missing in '{cookie}'");
        }
    }

    #[test]
    fn landing() {
        let tobira: HttpHost = serde_json::from_value(json!("https://tobira.example.org")).unwrap();
        let landing = |target| landing_url(target, &tobira);

        // Pages of this Tobira are kept, including query and fragment.
        let kept = [
            "https://tobira.example.org/!s/:abc-123",
            "https://tobira.example.org/lectures/math",
            "https://tobira.example.org/~search?q=cat",
            "https://tobira.example.org/a?b=c#frag",
            "https://tobira.example.org/~ltifoo",
        ];
        for url in kept {
            assert_eq!(landing(Some(url)), url);
        }
        assert_eq!(landing(Some("https://tobira.example.org:443/a")), "https://tobira.example.org/a");
        assert_eq!(landing(Some("https://tobira.example.org")), "https://tobira.example.org/");

        // Our LTI routes are no pages.
        assert_eq!(landing(Some("https://tobira.example.org/~lti/launch")), "/");
        assert_eq!(landing(Some("https://tobira.example.org/~lti/login?a=b")), "/");
        assert_eq!(landing(Some("https://tobira.example.org/~lti")), "/");

        // Everything that is not this Tobira leads to the home page.
        assert_eq!(landing(None), "/");
        assert_eq!(landing(Some("")), "/");
        assert_eq!(landing(Some("/lectures/math")), "/");
        assert_eq!(landing(Some("https://evil.example.org/phish")), "/");
        assert_eq!(landing(Some("https://tobira.example.org.evil.com/phish")), "/");
        assert_eq!(landing(Some("https://tobira.example.org@evil.com/phish")), "/");
        assert_eq!(landing(Some("http://tobira.example.org/lectures")), "/");
        assert_eq!(landing(Some("https://tobira.example.org:8443/lectures")), "/");
        assert_eq!(landing(Some("javascript:alert(1)")), "/");

        // Paths that would be dangerous on their own stay behind our origin.
        assert_eq!(
            landing(Some("https://tobira.example.org//evil.com/x")),
            "https://tobira.example.org//evil.com/x",
        );
        assert_eq!(
            landing(Some("https://tobira.example.org/\\evil.com/x")),
            "https://tobira.example.org//evil.com/x",
        );
    }
}
