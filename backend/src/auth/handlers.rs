use std::unreachable;

use hyper::{body::Incoming, HeaderMap, StatusCode, Request, http::HeaderValue};

use crate::{
    auth::config::LoginCredentialsHandler,
    db,
    http::{self, response::bad_request, Context, Response},
    prelude::*,
    util::{download_body, ByteBody},
};
use super::{
    config::SessionEndpointHandler, session_id::RemovedSession, AuthSource, SessionId, User,
};


/// Handles POST requests to `/~session`.
pub(crate) async fn handle_post_session(
    req: Request<Incoming>,
    ctx: &Context,
) -> Result<Response, Response> {
    let user = match &ctx.config.auth.session.from_session_endpoint {
        SessionEndpointHandler::None => {
            warn!("Got POST /~session request, but this route is disabled via \
                'auth.session.from_session_endpoint'");
            return Ok(http::response::not_found());
        }
        SessionEndpointHandler::Callback(callback_url) => {
            User::from_auth_callback(&req.headers(), &callback_url, ctx).await?
        }
    };

    trace!("POST /~session with handler {:?} resulted in user: {:?}",
        ctx.config.auth.session.from_session_endpoint,
        user,
    );

    match user {
        // User is authenticated -> create session for it and set `Set-Cookie` header.
        Some(user) => create_session(user, ctx).await,

        // No authentication -> we can't create a session. This should normally
        // not happen as the auth integration should only send a request here
        // when the request can be authenticated. But users can always manually
        // call this for example.
        None => Err(http::response::unauthorized()),
    }
}

/// Handles DELETE requests to `/~session`.
///
/// This removes the session from the DB (see `remove_session`) and then
/// removes the session cookie by responding with a fitting `set-cookie` header.
///
/// Tobira's logout button uses `POST /~logout` instead. This route is kept for
/// external scripts.
pub(crate) async fn handle_delete_session(req: Request<Incoming>, ctx: &Context) -> Response {
    if ctx.config.auth.source != AuthSource::TobiraSession {
        warn!("Got DELETE /~session request, but due to 'auth.source', this endpoint is disabled");
        return http::response::not_found();
    }

    remove_session(req.headers(), ctx).await;

    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header("set-cookie", SessionId::unset_cookie().to_string())
        .body(ByteBody::empty())
        .unwrap()
}

/// Handles POST requests to `/~logout`, which is what Tobira's logout button
/// sends (as form submission, so the browser navigates here).
///
/// If Tobira's session management is used, the session is removed from the DB
/// (see `remove_session`) and the session cookie is removed. The user is then
/// sent to one of these, in that order:
/// - `auth.logout_link`, if set.
/// - The IdP's logout page, if the session was created via OIDC login and
///   the user should also be logged out there.
/// - The home page.
///
/// Other sites must not be able to log out users by sending them here:
/// - This must not be reachable via GET: the session cookie is `SameSite=Lax`
///   and thus sent for GET requests triggered by other sites.
/// - For POST requests triggered by other sites, the session cookie is not
///   sent. But browsers still apply `set-cookie` headers of the response, so
///   the cookie is only removed if the request contained it.
pub(crate) async fn handle_logout(req: Request<Incoming>, ctx: &Context) -> Response {
    let uses_sessions = ctx.config.auth.source == AuthSource::TobiraSession;
    let has_session_cookie = super::all_cookies_of(req.headers())
        .any(|cookie| cookie.name() == super::SESSION_COOKIE);

    // The session is removed first. So if anything goes wrong afterwards
    // (e.g. with the IdP), the user is at least logged out of Tobira.
    let removed_session = if uses_sessions {
        remove_session(req.headers(), ctx).await
    } else {
        None
    };

    // Figure out where to send the user, with `None` meaning the home page.
    // Only sessions created via OIDC login have an ID token.
    let oidc_id_token = removed_session.and_then(|session| session.oidc_id_token);
    let target = match (&ctx.config.auth.logout_link, oidc_id_token) {
        (Some(link), _) => Some(link.clone()),
        (None, Some(id_token)) => super::oidc::provider_logout_url(&id_token, ctx).await,
        (None, None) => None,
    };

    let mut response = match target {
        // The home page is always the same origin, so a normal redirect works.
        None => Response::builder()
            .status(StatusCode::SEE_OTHER)
            .header(hyper::header::LOCATION, "/")
            .body(ByteBody::empty())
            .unwrap(),

        // The target might point (or redirect) to a different origin, for
        // which a normal redirect does not work: see `forwarding_page`.
        Some(target) => http::response::forwarding_page(&target),
    };

    if uses_sessions && has_session_cookie {
        let cookie = SessionId::unset_cookie().to_string();
        response.headers_mut().insert(
            hyper::header::SET_COOKIE,
            HeaderValue::try_from(cookie).expect("session cookie is not a valid header value"),
        );
    }

    response
}

/// Checks for the session cookie. If it exists, tries to remove that session
/// from the DB. If it does not exist in the DB, this is ignored. DB errors are
/// also ignored. So callers can remove the session cookie in any case. Returns
/// the removed session, if any.
///
/// Consider someone on a public computer: they want to delete the local session
/// cookie when they leave it. That's the important thing, not whether the
/// session is still in the DB. Also, if someone already has your session ID,
/// you have bigger problems. Further, there should be a function to delete all
/// active sessions for a user that the user can find somewhere in the
/// settings. That's the proper tool to remove sessions. Still:
///
/// TODO: maybe notify the user about these failures?
async fn remove_session(headers: &HeaderMap, ctx: &Context) -> Option<RemovedSession> {
    let Some(session_id) = SessionId::from_headers(headers) else {
        warn!("Request to delete session without session cookie");
        return None;
    };

    let db = db::get_conn_or_service_unavailable(&ctx.db_pool).await.ok()?;
    match session_id.remove_from_db(&db).await {
        Ok(Some(session)) => {
            debug!("Removed session for '{}' from DB", session.username);
            Some(session)
        }
        Ok(None) => {
            warn!("Session not found in DB during logout");
            None
        }
        Err(e) => {
            error!("DB error when removing session from DB: {}", e);
            None
        }
    }
}

const USERID_FIELD: &str = "userid";
const PASSWORD_FIELD: &str = "password";

/// Handles `POST /~login` request.
pub(crate) async fn handle_post_login(req: Request<Incoming>, ctx: &Context) -> Response {
    if ctx.config.auth.session.from_login_credentials == LoginCredentialsHandler::None {
        warn!("Got POST /~login request, but due to 'auth.mode', this endpoint is disabled.");
        return http::response::not_found();
    }

    trace!("Handling POST /~login...");

    // Make sure the request has the right content type.
    let correct_content_type = req.headers()
        .get(hyper::header::CONTENT_TYPE)
        .map_or(false, |v| v.as_bytes().starts_with(b"application/x-www-form-urlencoded"));
    if !correct_content_type {
        return bad_request("incorrect content type");
    }

    // Download whole body.
    let body = match download_body(req.into_body()).await {
        Ok(v) => v,
        Err(e) => {
            error!("Failed to download login request body: {e}");
            return bad_request("");
        },
    };

    // Extract form data.
    let mut userid = None;
    let mut password = None;
    for (key, value) in form_urlencoded::parse(&body) {
        match key.as_ref() {
            USERID_FIELD if userid.is_some() => return bad_request("duplicate field userid"),
            USERID_FIELD => userid = Some(value),
            PASSWORD_FIELD if password.is_some() => return bad_request("duplicate field password"),
            PASSWORD_FIELD => password = Some(value),
            _ => return bad_request("unknown field"),
        }
    }

    let Some(userid) = userid else {
        return bad_request("missing field userid");
    };
    let Some(password) = password else {
        return bad_request("missing field password");
    };


    // Check the login data.
    let user = match &ctx.config.auth.session.from_login_credentials {
        LoginCredentialsHandler::Opencast => {
            match super::opencast::try_login(&userid, &password, ctx).await {
                Err(e) => {
                    error!("Error occured while checking Opencast login data: {e:#}");
                    return http::response::internal_server_error();
                }
                Ok(user) => user,
            }
        }
        LoginCredentialsHandler::Callback(callback_url) => {
            let body = serde_json::json!({
                "userid": userid,
                "password": password,
            });
            let mut req = Request::new(body.to_string().into());
            *req.method_mut() = hyper::Method::POST;
            req.headers_mut()
                .insert(hyper::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));

            match User::from_callback_impl(req, callback_url, ctx).await {
                Err(e) => return e,
                Ok(user) => user,
            }
        }
        _ => unreachable!(),
    };

    match user {
        None => Response::builder()
            .status(StatusCode::FORBIDDEN)
            .body(ByteBody::empty())
            .unwrap(),
        Some(user) => create_session(user, ctx).await.unwrap_or_else(|e| e),
    }
}

/// Creates a session for the given user and persists it in the DB.
async fn create_session(user: User, ctx: &Context) -> Result<Response, Response> {
    let cookie = super::create_session_with_cookies(user, None, ctx).await?;

    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header("set-cookie", cookie.to_string())
        .body(ByteBody::empty())
        .unwrap()
        .pipe(Ok)
}
