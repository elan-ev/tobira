//! Handling OIDC related incoming HTTP requests.

use std::{collections::BTreeMap, sync::Arc};

use aws_lc_rs::digest;
use cookie::Cookie;
use hyper::{Request, StatusCode, body::Incoming, header, http::HeaderValue};
use secrecy::ExposeSecret;

use crate::{
    auth::{
        ResolveUserError, User, all_cookies_of, resolve_user, create_session_with_cookies,
        mapping::Variables, redirect_to_login_error_page,
    },
    http::{Context, Response},
    prelude::*,
    util::{ByteBody, FullBodyExt, ResponseExt, gen_random_bytes_crypto},
};
use super::{base64url, callback_url, idp::{self, Claims, DiscoveryInfo}};


/// Obtains the discovery info, returning a redirect to the error page on failure.
async fn discover(ctx: &Context) -> Result<Arc<DiscoveryInfo>, Response> {
    DiscoveryInfo::get(ctx).await.map_err(|e| {
        warn!("Failed to fetch OpenID configuration: {e:?}");
        redirect_to_error_page_custom("unavailable")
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

    let login_state = LoginState::generate();
    let target = discover_info.authorization_endpoint(&[
        ("response_type", "code"),
        ("client_id", config.unwrap_client_id()),
        ("redirect_uri", &callback_url(ctx).to_string()),
        ("scope", &config.scope),
        ("state", &login_state.state),
        ("nonce", &login_state.nonce),
        ("code_challenge", &login_state.code_challenge()),
        ("code_challenge_method", "S256"),
    ]);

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

        // We decide what message is shown; what the IdP sent is only passed
        // on as additional information.
        let code = match error.as_ref() {
            "access_denied" => "access_denied",
            "temporarily_unavailable" => "unavailable",
            _ => "provider_error",
        };
        let idp_params = ["error", "error_description", "error_uri"]
            .into_iter()
            .filter_map(|name| params.get(name).map(|value| (name, value)));
        return Err(redirect_to_error_page(code, idp_params));
    }

    // Make sure the `state` is the same as the one in the cookie. If any error
    // occurs, we also redirect to the frontend error route.
    let state_param = params.get("state")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let login_state = all_cookies_of(req.headers())
        .find(|c| c.name() == STATE_COOKIE)
        .and_then(|c| LoginState::from_cookie_value(c.value()));
    let login_state = match (state_param, login_state) {
        (None, _) => {
            debug!("OIDC error in '/~oidc/callback': state parameter not set");
            return Err(redirect_to_error_page_custom("state_missing"));
        }
        (_, None) => {
            debug!("OIDC error in '/~oidc/callback': state cookie not set or malformed");
            return Err(redirect_to_error_page_custom("state_missing"));
        }
        (Some(param), Some(login_state)) if param != login_state.state => {
            debug!("OIDC error in '/~oidc/callback': state mismatch between cookie and param");
            return Err(redirect_to_error_page_custom("state_mismatch"));
        }
        (Some(_), Some(login_state)) => login_state, // All good
    };

    // Get code from request
    let Some(code) = params.get("code").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        debug!("OIDC error in '/~oidc/callback': code missing");
        return Err(redirect_to_error_page_custom("code_missing"));
    };



    // ----- Talk to IdP directly ---------------------------------------------------------------
    let discover_info = discover(ctx).await?;
    let tokens = idp::fetch_token(
        code,
        &login_state.code_verifier,
        &login_state.nonce,
        &discover_info,
        ctx,
    ).await.map_err(|e| {
        debug!("failed to do fetch OIDC token: {e:?}");
        redirect_to_error_page_custom("token_exchange_failed")
    })?;
    let raw_id_token = tokens.raw_id_token.clone();
    let claims = idp::fetch_userinfo(tokens, &discover_info, ctx).await.map_err(|e| {
        debug!("failed to fetch OIDC userinfo: {e:?}");
        redirect_to_error_page_custom("userinfo_failed")
    })?;
    trace!("OIDC claims: {claims:#?}");


    // ----- Build user from claims -------------------------------------------------------------
    let user = user_from_claims(&claims, ctx).await.map_err(|e| {
        let code = match &e {
            ResolveUserError::Mapping(_) => {
                warn!("OIDC login failed: {e}");
                "mapping_failed"
            }
            ResolveUserError::UnknownToEnricher => {
                debug!("OIDC login failed: {e}");
                "unknown_user"
            }
            ResolveUserError::EnricherFailed(_) => {
                error!("OIDC login failed: {e}");
                "enrich_failed"
            }
        };
        redirect_to_error_page_custom(code)
    })?;

    // All worked -> create user session. The ID token is stored with it as it's
    // needed when the user logs out.
    let cookie = create_session_with_cookies(user, Some(&raw_id_token), ctx).await?;

    Response::builder()
        .status(StatusCode::FOUND)
        .header(header::LOCATION, "/~post-login")
        .header(header::SET_COOKIE, state_cookie_unset().to_string())
        .header(header::SET_COOKIE, cookie.to_string())
        .body(ByteBody::empty())
        .unwrap()
        .pipe(Ok)
}



/// Builds the user from the given claims as defined by `oidc.mapping` and
/// `oidc.enrich`.
async fn user_from_claims(claims: &Claims, ctx: &Context) -> Result<User, ResolveUserError> {
    let config = &ctx.config.auth.src.oidc;

    let mut variables = Variables::new();
    variables.add("claims", claims.merged()).map_err(ResolveUserError::Mapping)?;
    variables.add("id_token", &claims.id_token).map_err(ResolveUserError::Mapping)?;
    variables.add("userinfo", &claims.userinfo).map_err(ResolveUserError::Mapping)?;

    resolve_user(config.unwrap_mapping(), &config.enrich, variables, ctx).await
}


/// Random values generated when a login is started. They are stored in a cookie
/// and checked when the user comes back to the callback route.
struct LoginState {
    /// Sent to the IdP, which passes it back as query parameter to the callback.
    state: String,

    /// Sent to the IdP, which passes it back inside the ID token.
    nonce: String,

    /// PKCE: at first, only its hash (the "code challenge") is sent to the IdP.
    /// The value itself is sent later, when exchanging the code for tokens.
    code_verifier: String,
}

impl LoginState {
    fn generate() -> Self {
        fn random<const N: usize>() -> String {
            base64url(gen_random_bytes_crypto::<N>().expose_secret())
        }

        Self {
            state: random::<16>(),
            nonce: random::<16>(),
            // RFC 7636 demands 43 to 128 characters: 32 bytes are 43 in base64.
            code_verifier: random::<32>(),
        }
    }

    /// The PKCE code challenge for the method `S256`.
    fn code_challenge(&self) -> String {
        let hash = digest::digest(&digest::SHA256, self.code_verifier.as_bytes());
        base64url(hash)
    }

    /// All values are base64url encoded, so `.` is a safe separator.
    fn to_cookie_value(&self) -> String {
        format!("{}.{}.{}", self.state, self.nonce, self.code_verifier)
    }

    fn from_cookie_value(value: &str) -> Option<Self> {
        let mut parts = value.split('.').map(|s| s.to_owned());
        let out = Self {
            state: parts.next()?,
            nonce: parts.next()?,
            code_verifier: parts.next()?,
        };

        let valid = parts.next().is_none()
            && !out.state.is_empty()
            && !out.nonce.is_empty()
            && !out.code_verifier.is_empty();
        valid.then_some(out)
    }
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


/// Redirects the user to the login error page (a frontend route) and removes
/// the state cookie. See `redirect_to_login_error_page` for the parameters.
fn redirect_to_error_page(
    error: &str,
    idp_params: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>,
) -> Response {
    let mut response = redirect_to_login_error_page(error, idp_params);
    // Unwrap is fine: a cookie is always a valid header value.
    let cookie = HeaderValue::from_str(&state_cookie_unset().to_string()).unwrap();
    response.headers_mut().append(header::SET_COOKIE, cookie);
    response
}

/// Like `redirect_to_error_page`, but without any parameters from the IdP. Used
/// for errors that we detected ourselves.
fn redirect_to_error_page_custom(error: &str) -> Response {
    redirect_to_error_page(error, [] as [(&str, &str); 0])
}
