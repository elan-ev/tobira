//! Handling OIDC related incoming HTTP requests.

use std::collections::BTreeMap;

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use cookie::Cookie;
use hyper::{Request, StatusCode, body::Incoming, header};
use secrecy::ExposeSecret;

use crate::{
    auth::{all_cookies_of, create_session_with_cookies},
    http::{Context, Response},
    prelude::*,
    util::{ByteBody, FullBodyExt, ResponseExt, gen_random_bytes_crypto},
};
use super::{callback_url, query_params, idp::{self, DiscoveryInfo}};


/// Fetches the discovery info, returning a redirect to the error page on failure.
async fn discover(ctx: &Context) -> Result<DiscoveryInfo, Response> {
    DiscoveryInfo::fetch(ctx).await.map_err(|e| {
        warn!("Failed to fetch OpenID configuration: {e:?}");
        redirect_to_error_page_custom("tobira:unreachable")
    })
}

/// Handles GET requests to `/~oidc/login`.
pub(crate) async fn handle_login(
    _req: Request<Incoming>,
    ctx: &Context,
) -> Result<Response, Response> {
    let config = &ctx.config.auth.src.oidc;
    if !config.enabled {
        return Err(crate::http::response::not_found());
    }

    let discover_info = discover(ctx).await?;

    let state = BASE64_URL_SAFE_NO_PAD.encode(gen_random_bytes_crypto::<16>().expose_secret());
    let target = discover_info.authorization_endpoint(&[
        ("response_type", "code"),
        ("client_id", config.unwrap_client_id()),
        ("redirect_uri", &callback_url(ctx).to_string()),
        ("scope", &config.scope),
        ("state", &state),
    ]);

    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, target.to_string())
        .header(header::SET_COOKIE, state_cookie_set(&state).to_string())
        .body(ByteBody::empty())
        .unwrap()
        .pipe(Ok)
}

/// Handles GET requests to `/~oidc/callback`.
pub(crate) async fn handle_callback(
    req: Request<Incoming>,
    ctx: &Context,
) -> Result<Response, Response> {
    let config = &ctx.config.auth.src.oidc;
    if !config.enabled {
        return Err(crate::http::response::not_found());
    }

    // ----- Read and verify request ----------------------------------------------------------
    let params = form_urlencoded::parse(req.uri().query().unwrap_or_default().as_bytes())
        .collect::<BTreeMap<_, _>>();

    // If the IdP reported an error, we log it and forward the user to a
    // frontend route that shows a nice error message.
    if let Some(error) = params.get("error") {
        debug!(
            %error,
            error_description = ?params.get("error_description"),
            error_uri = ?params.get("error_uri"),
            "OIDC error in '/~oidc/callback'",
        );

        let target_params = query_params(params.iter().filter(|(key, _)| key.as_ref() != "state"));
        return Err(redirect_to_error_page(target_params));
    }

    // Make sure the `state` is the same as the one in the cookie. If any error
    // occurs, we also redirect to the frontend error route.
    let state_param = params.get("state")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let state_cookie = all_cookies_of(req.headers())
        .find(|c| c.name() == STATE_COOKIE)
        .map(|c| c.value().to_owned());
    match (state_param, state_cookie) {
        (None, _) => {
            debug!("OIDC error in '/~oidc/callback': state parameter not set");
            return Err(redirect_to_error_page_custom("tobira:state_missing"));
        }
        (_, None) => {
            debug!("OIDC error in '/~oidc/callback': state cookie not set");
            return Err(redirect_to_error_page_custom("tobira:state_missing"));
        }
        (Some(param), Some(cookie)) if param != cookie => {
            debug!("OIDC error in '/~oidc/callback': state mismatch between cookie and param");
            return Err(redirect_to_error_page_custom("tobira:state_mismatch"));
        }
        (Some(_), Some(_)) => {} // All good
    }

    // Get code from request
    let Some(code) = params.get("code").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        debug!("OIDC error in '/~oidc/callback': code missing");
        return Err(redirect_to_error_page_custom("tobira:code_missing"));
    };



    // ----- Talk to IdP directly ---------------------------------------------------------------
    let discover_info = discover(ctx).await?;
    let user = idp::fetch_token(code, &discover_info, ctx).await.map_err(|e| {
        debug!("failed to do fetch OIDC token: {e:?}");
        redirect_to_error_page_custom("tobira:token_exchange_failed")
    })?;

    // All worked -> create user session
    let cookie = create_session_with_cookies(user, ctx).await?;

    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, "/~post-login")
        .header(header::SET_COOKIE, state_cookie_unset().to_string())
        .header(header::SET_COOKIE, cookie.to_string())
        .body(ByteBody::empty())
        .unwrap()
        .pipe(Ok)
}



const STATE_COOKIE: &str = "tobira-oidc-state";

fn state_cookie_set(value: &str) -> Cookie<'_> {
    Cookie::build((STATE_COOKIE, value))
        .http_only(true)
        .secure(true)
        .path("/")
        .same_site(cookie::SameSite::Lax)
        .build()
}

fn state_cookie_unset() -> Cookie<'static> {
    Cookie::build((STATE_COOKIE, ""))
        .max_age(time::Duration::ZERO)
        .secure(true)
        .path("/")
        .http_only(true)
        .same_site(cookie::SameSite::Lax)
        .build()
}


/// Redirects the user to `/~oidc/error`, which is a frontend route, showing
/// an error message to the user, depending on the parameters.
fn redirect_to_error_page(params: String) -> Response {
    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, format!("/~oidc/error?{params}"))
        .header(header::SET_COOKIE, state_cookie_unset().to_string())
        .body(ByteBody::empty())
        .unwrap()
}

/// Like `redirect_to_error_page`, but only setting the `error` parameter to the
/// given string. Used for our own error cases (not part of the OIDC standard).
fn redirect_to_error_page_custom(error_code: &str) -> Response {
    redirect_to_error_page(query_params([("error", error_code)]))
}
