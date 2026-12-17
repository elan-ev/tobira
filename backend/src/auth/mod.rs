use std::{borrow::Cow, collections::HashSet, fmt, time::Duration};

use base64::Engine;
use cookie::Cookie;
use deadpool_postgres::{Client, Pool};
use hyper::{http::HeaderValue, HeaderMap, Request, StatusCode};
use once_cell::sync::Lazy;
use regex::Regex;
use secrecy::ExposeSecret;
use serde::Deserialize;
use tokio_postgres::Error as PgError;

use crate::{
    Never,
    config::Config,
    db::{self, util::select},
    http::{self, Context, Response, response},
    prelude::*,
    util::{ByteBody, download_body},
};


mod cache;
mod config;
mod enrich;
mod handlers;
pub mod lti;
mod mapping;
pub mod oidc;
mod opencast;
mod session_id;
mod jwt;
mod token;
mod user;

use self::{
    config::CallbackCacheDuration,
    enrich::Enrich,
    mapping::{Mapping, Variables},
};
pub(crate) use self::{
    cache::Caches,
    config::{AuthConfig, AuthSource, CallbackUri},
    session_id::SessionId,
    jwt::{JwtConfig, JwtContext},
    user::{User, UserData},
    handlers::{handle_post_session, handle_delete_session, handle_post_login, handle_logout},
};


/// Users with this role can do anything as they are the global Opencast
/// administrator.
pub(crate) const ROLE_ADMIN: &str = "ROLE_ADMIN";

/// (**ETH SPECIAL FEATURE**)
/// Role used to define username and password for series (used in events).
/// In Tobira, these are stored separately during sync and the role isn't used
/// afterwards. Therefore it should be filtered out.
pub(crate) static ETH_ROLE_CREDENTIALS_RE: Lazy<Regex> = Lazy::new(|| Regex::new(
    r"^ROLE_GROUP_([a-fA-F0-9]{40})_([a-fA-F0-9]{40})$"
).unwrap());

/// (**ETH SPECIAL FEATURE**)
/// Role used in Admin UI to show the above credentials for some series.
/// This is not used in Tobira and should be filtered out.
pub(crate) static ETH_ROLE_PASSWORD_RE: Lazy<Regex> = Lazy::new(|| Regex::new(
    r"^ROLE_PWD_[a-zA-Z0-9+/]*={0,2}$"
).unwrap());

pub(crate) fn is_special_eth_role(role: &String, config: &Config) -> bool {
    config.sync.interpret_eth_passwords && (
        ETH_ROLE_CREDENTIALS_RE.is_match(role) || ETH_ROLE_PASSWORD_RE.is_match(role)
    )
}

pub(crate) const ROLE_ANONYMOUS: &str = "ROLE_ANONYMOUS";
pub(crate) const ROLE_USER: &str = "ROLE_USER";

const SESSION_COOKIE: &str = "tobira-session";


/// Information about whether or not, and if so how
/// someone or something talking to Tobira is authenticated
#[derive(PartialEq, Eq)]
pub(crate) enum AuthState {
    Anonymous,
    TrustedExternal,
    User(User),
}

impl AuthState {
    pub(crate) async fn new(
        headers: &HeaderMap,
        db: &Client,
        ctx: &Context,
    ) -> Result<Self, Response> {
        if let Some(given_key) = headers.get("x-tobira-trusted-external-key") {
            if let Some(trusted_key) = &ctx.config.auth.trusted_external_key {
                if trusted_key.expose_secret() == given_key {
                    return Ok(Self::TrustedExternal);
                }
            }
        }

        User::new(headers, db, ctx)
            .await?
            .map_or(Self::Anonymous, Self::User)
            .pipe(Ok)
    }

    /// Returns `true` if this is a normally authenticated user. Note that
    /// usually, roles should be checked instead.
    pub(crate) fn is_user(&self) -> bool {
        matches!(self, Self::User(_))
    }

    pub(crate) fn username(&self) -> Option<&str> {
        match self {
            AuthState::User(user) => Some(&user.username),
            _ => None,
        }
    }

    /// Returns a representation of the optional username useful for logging.
    pub(crate) fn debug_log_username(&self) -> Cow<'static, str> {
        match self {
            Self::Anonymous => "anonymous".into(),
            Self::TrustedExternal => "trusted external".into(),
            Self::User(user) => format!("'{}'", user.username).into(),
        }
    }
}

pub(crate) struct AuthContext {
    pub(crate) config: AuthConfig,
    pub(crate) state: AuthState,
}

impl AuthContext {
    pub(crate) fn overlaps_roles<I, T>(&self, acls: I) -> bool
    where
        I: IntoIterator<Item = T>,
        T: AsRef<str>,
    {
        HasRoles::overlaps_roles(self, acls, &self.config)
    }
}

impl User {
    /// Obtains the current user from the given request, depending on
    /// `auth.source`. The `users` table is updated if appropriate.
    pub(crate) async fn new(
        headers: &HeaderMap,
        db: &Client,
        ctx: &Context,
    ) -> Result<Option<Self>, Response> {
        let out = match &ctx.config.auth.source {
            AuthSource::None => None,
            AuthSource::TobiraSession => Self::from_session(headers, db, &ctx.config.auth).await?,
            AuthSource::Callback(uri) => {
                Self::from_auth_callback(headers, uri, ctx).await?
            }
        };

        if let Some(user) = &out {
            // TODO: consider not awaiting here. The result is not important and
            // we can finish the rest of the API in the meantime.
            let changed = ctx.auth_caches.user.upsert_user_info(user, db).await;
            if changed && ctx.config.auth.create_opencast_user_references {
                user.create_opencast_user_reference(ctx);
            }
        }


        Ok(out)
    }

    /// Handler for `auth.source = "tobira-session"`. Tries to load user data
    /// from a DB session referred to in a session cookie.
    async fn from_session(
        headers: &HeaderMap,
        db: &Client,
        auth_config: &AuthConfig,
    ) -> Result<Option<Self>, Response> {
        // Try to get a session ID from the cookie.
        let session_id = match SessionId::from_headers(headers) {
            None => return Ok(None),
            Some(id) => id,
        };

        // Check if such a session exists in the DB.
        let (selection, mapping) = select!(
            username, display_name, roles, email, user_role, user_realm_handle,
        );
        let query = format!(
            "select {selection} from user_sessions \
                where id = $1 \
                and extract(epoch from now() - created) < $2::double precision"
        );
        let session_duration = auth_config.session.duration.as_secs_f64();
        let row = match db.query_opt(&query, &[&session_id, &session_duration]).await {
            Ok(None) => return Ok(None),
            Ok(Some(row)) => row,
            Err(e) => {
                error!("DB error when checking user session: {}", e);
                return Err(response::internal_server_error());
            }
        };

        let username: String = mapping.username.of(&row);
        let roles = mapping.roles.of::<Vec<String>>(&row);
        let user_realm_handle = mapping.user_realm_handle.of(&row);
        let user_role = mapping.user_role.of::<Option<String>>(&row).unwrap_or_else(|| {
            auth_config
                .find_user_role(&username, roles.iter().map(|s| s.as_str()))
                .expect("user session without user role")
                .to_owned()
        });

        // The data was checked when the session was created.
        Ok(Some(Self::from_data_unchecked(UserData {
            username,
            display_name: mapping.display_name.of(&row),
            email: mapping.email.of(&row),
            roles: roles.into_iter().collect(),
            user_role,
            user_realm_handle,
        })))
    }

    /// Handler for value `auth.source = "callback:..."`. Forwards the relevant
    /// request headers to the callback, which returns user info.
    pub(crate) async fn from_auth_callback(
        headers: &HeaderMap,
        callback_url: &CallbackUri,
        ctx: &Context,
    ) -> Result<Option<Self>, Response> {
        // TODO: instead of creating a new header map, we could take the old one
        // and just remove the headers we are not interested in. This is kind
        // of blocked by this: https://github.com/hyperium/http/issues/541

        let mut req = Request::new(ByteBody::empty());
        for h in ctx.config.auth.callback.relevant_headers.iter().flatten() {
            for value in headers.get_all(h) {
                req.headers_mut().append(h.clone(), value.clone());
            }
        }

        if let Some(relevant_cookies) = &ctx.config.auth.callback.relevant_cookies {
            all_cookies_of(headers)
                .filter(|cookie| relevant_cookies.iter().any(|rc| cookie.name() == rc))
                .for_each(|cookie| {
                    // Unwrap is fine: this value was a `HeaderValue` before.
                    let value = HeaderValue::from_bytes(cookie.to_string().as_bytes()).unwrap();
                    req.headers_mut().append(hyper::header::COOKIE, value);
                });
        }

        // If the incoming request contains none of the specified headers, we
        // treat it as unauthenticated.
        if req.headers().is_empty() {
            trace!("None of the relevant headers or cookies are in the incoming requests \
                -> treating as unauthenticated");
            return Ok(None);
        }

        // Check cache.
        let mut header_copy = None;
        if let CallbackCacheDuration::Enabled(duration) = ctx.config.auth.callback.cache_duration {
            header_copy = Some(req.headers().clone());
            if let Some(user) = ctx.auth_caches.callback.get(req.headers(), duration).await {
                return Ok(user);
            }
        }

        // Cache miss or disabled cache: ask the callback.
        let out = Self::from_callback_impl(req, callback_url, ctx).await?;

        // Insert into cache
        if let CallbackCacheDuration::Enabled(_) = ctx.config.auth.callback.cache_duration {
            ctx.auth_caches.callback.insert(header_copy.unwrap(), out.clone()).await;
        }

        Ok(out)
    }

    /// Impl for `callback:...` and `login-callback:...`.
    pub async fn from_callback_impl(
        mut req: Request<ByteBody>,
        callback_url: &CallbackUri,
        ctx: &Context,
    ) -> Result<Option<Self>, Response> {
        trace!("Sending request to callback '{}'", req.uri());

        *req.uri_mut() = callback_url.uri().clone();
        let res = match callback_url {
            CallbackUri::Tcp(_) => ctx.http_client.request(req),
            CallbackUri::Uds(_) => ctx.uds_http_client.request(req),
        };

        // Send request and download response.
        let response = res.await.map_err(|e| {
            // TODO: maybe limit how quickly that can be logged?
            let e = anyhow::Error::from(e);
            error!("Error contacting auth callback: {e:#}");
            callback_bad_gateway()
        })?;
        let (parts, body) = response.into_parts();
        let body = download_body(body).await.map_err(|e| {
            let e = anyhow::Error::from(e);
            error!("Error downloading body from auth callback: {e:#}");
            callback_bad_gateway()
        })?;


        if parts.status != StatusCode::OK {
            error!("Auth callback replied with {} (which is unexpected)", parts.status);
            return Err(callback_bad_gateway())
        }

        #[derive(Debug, Deserialize)]
        #[serde(tag = "outcome", rename_all = "kebab-case")]
        enum CallbackResponse {
            // Duplicating `User` fields here as this defines a public API, that
            // has to stay stable.
            #[serde(rename_all = "camelCase")]
            User {
                username: String,
                display_name: String,
                email: Option<String>,
                user_role: String,
                roles: HashSet<String>,
                user_realm_handle: Option<String>,
            },
            NoUser,
            // TODO: maybe add "redirect"?
        }

        // Note: this will also fail if `body` is not valid UTF-8.
        let deserialized = serde_json::from_slice::<CallbackResponse>(&body);
        if let Ok(v) = &deserialized {
            trace!("Auth callback returned {v:?}");
        }
        match deserialized {
            Ok(CallbackResponse::User {
                username, display_name, email, user_role, roles, user_realm_handle,
            }) => {
                let data = UserData {
                    username, display_name, email, roles, user_role, user_realm_handle,
                };
                Self::from_data(data, &ctx.config.auth).map(Some).map_err(|e| {
                    error!("Auth callback returned invalid user info: {e}");
                    callback_bad_gateway()
                })
            },
            Ok(CallbackResponse::NoUser) => Ok(None),
            Err(e) => {
                error!("Could not deserialize body from auth callback: {e}");
                Err(callback_bad_gateway())
            },
        }
    }

    /// Creates a new session for this user and persists it in the database.
    /// Should only be called if the auth mode is `LoginProxy`.
    ///
    /// `oidc_id_token` is the raw ID token if the user logged in via OIDC.
    pub(crate) async fn persist_new_session(
        &self,
        oidc_id_token: Option<&str>,
        db: &Client,
    ) -> Result<SessionId, PgError> {
        let session_id = SessionId::new();

        // A collision is so unfathomably unlikely that we don't check for it
        // here. We just pass the error up and respond with 500. Note that
        // Postgres will always error in case of collision, so security is
        // never compromised.
        let roles = self.roles.iter().collect::<Vec<_>>();
        db.execute_raw(
            "insert into \
                user_sessions (id, username, display_name, roles, user_role, \
                    email, user_realm_handle, oidc_id_token) \
                values ($1, $2, $3, $4, $5, $6, $7, $8)",
            dbargs![
                &session_id, &self.username, &self.display_name,
                &roles, &self.user_role, &self.email, &self.user_realm_handle,
                &oidc_id_token,
            ],
        ).await?;

        Ok(session_id)
    }

    /// Makes Opencast create or update a user reference for this user. The request is sent
    /// in the background and errors are only logged.
    fn create_opencast_user_reference(&self, ctx: &Context) {
        let jwt = ctx.jwt.user_reference_token(self);
        let oc_client = ctx.oc_client.clone();
        let username = self.username.clone();
        let user_role = self.user_role.clone();
        tokio::spawn(async move {
            match oc_client.create_user_reference(&username, &user_role, &jwt).await {
                Ok(()) => debug!("Created or updated Opencast user reference for '{username}'"),
                Err(e) => warn!("Failed to create Opencast user reference for '{username}': {e:#}"),
            }
        });
    }
}

fn base64encode(input: impl AsRef<[u8]>) -> String {
    base64::engine::general_purpose::URL_SAFE.encode(input)
}

pub(crate) trait HasRoles {
    /// Returns the role of the user.
    fn roles(&self) -> &HashSet<String>;

    /// Returns the role as `Vec` instead of `HashSet`, purely for convenience
    /// of passing it as SQL parameter.
    fn roles_vec(&self) -> Vec<&str> {
        self.roles().iter().map(|s| &**s).collect()
    }

    fn is_tobira_admin(&self, auth_config: &AuthConfig) -> bool {
        self.is_admin(auth_config) || self.roles().contains(&auth_config.roles.tobira_admin)
    }

    fn can_upload(&self, auth_config: &AuthConfig) -> bool {
        self.is_tobira_admin(auth_config) || self.roles().contains(&auth_config.roles.upload)
    }

    fn can_create_series(&self, auth_config: &AuthConfig) -> bool {
        self.is_tobira_admin(auth_config)
            || self.roles().contains(&auth_config.roles.can_create_series)
    }

    fn can_create_playlists(&self, auth_config: &AuthConfig) -> bool {
        self.is_tobira_admin(auth_config)
            || self.roles().contains(&auth_config.roles.can_create_playlists)
    }

    fn can_use_studio(&self, auth_config: &AuthConfig) -> bool {
        self.is_tobira_admin(auth_config) || self.roles().contains(&auth_config.roles.studio)
    }

    fn can_use_editor(&self, auth_config: &AuthConfig) -> bool {
        self.is_tobira_admin(auth_config) || self.roles().contains(&auth_config.roles.editor)
    }

    fn can_create_user_realm(&self, auth_config: &AuthConfig) -> bool {
        self.roles().contains(&auth_config.roles.user_realm)
    }

    fn can_find_unlisted_items(&self, auth_config: &AuthConfig) -> bool {
        self.is_tobira_admin(auth_config)
            || self.roles().contains(&auth_config.roles.can_find_unlisted)
    }

    fn is_global_page_admin(&self, auth_config: &AuthConfig) -> bool {
        self.is_tobira_admin(auth_config)
            || self.roles().contains(&auth_config.roles.global_page_admin)
    }

    fn is_global_page_moderator(&self, auth_config: &AuthConfig) -> bool {
        self.is_global_page_admin(auth_config)
            || self.roles().contains(&auth_config.roles.global_page_moderator)
    }

    /// Returns `true` if the user is a global Opencast administrator and can do
    /// anything.
    fn is_admin(&self, auth_config: &AuthConfig) -> bool {
        self.roles().contains(ROLE_ADMIN) || self.is_tenant_admin(auth_config)
    }

    fn is_tenant_admin(&self, auth_config: &AuthConfig) -> bool {
        auth_config.roles.tenant_admin
            .as_ref()
            .is_some_and(|tenant_admin_role| self.roles().contains(tenant_admin_role))
    }

    fn overlaps_roles<I, T>(&self, acls: I, auth_config: &AuthConfig) -> bool
    where
        I: IntoIterator<Item = T>,
        T: AsRef<str>,
    {
        self.is_admin(auth_config) || acls.into_iter().any(|role| self.roles().contains(role.as_ref()))
    }
}

impl HasRoles for User {
    fn roles(&self) -> &HashSet<String> {
        &self.roles
    }
}

impl HasRoles for AuthContext {
    fn roles(&self) -> &HashSet<String> {
        self.state.roles()
    }
}
impl HasRoles for AuthState {
    fn roles(&self) -> &HashSet<String> {
        static TRUSTED_ROLES: Lazy<HashSet<String>>
            = Lazy::new(|| HashSet::from([ROLE_ADMIN.into()]));
        static ANONYMOUS_ROLES: Lazy<HashSet<String>>
            = Lazy::new(|| HashSet::from([ROLE_ANONYMOUS.into()]));

        match self {
            AuthState::Anonymous => &*ANONYMOUS_ROLES,
            AuthState::User(user) => user.roles(),
            // Note: We would like the trusted user to be rather restricted,
            // but as it's currently implemented, it needs at least moderator rights
            // to be able to use the `mount`-API.
            // For simplicity's sake we just make them admin here, but this will
            // likely change in the future. There are no guarantees being made, here!
            AuthState::TrustedExternal => &*TRUSTED_ROLES,
        }
    }
}

/// Long running task to perform various DB maintenance.
pub(crate) async fn db_maintenance(pool: &Pool, config: &AuthConfig) -> Result<Never> {
    /// Delete outdated user sessions every hour. Note that the session
    /// expiration time is still checked whenever the session is validated. So
    /// this duration is not about correctness, just about how often to clean
    /// up.
    const RUN_PERIOD: Duration = Duration::from_secs(60 * 60);

    loop {
        // Remove outdated user sessions.
        let db = pool.get().await?;
        let sql = "delete from user_sessions \
            where extract(epoch from now() - created) > $1::double precision";
        match db.execute(sql, &[&config.session.duration.as_secs_f64()]).await {
            Err(e) => error!("Error deleting outdated user sessions: {}", e),
            Ok(0) => debug!("No outdated user sessions found in DB"),
            Ok(num) => info!("Deleted {num} outdated user sessions from DB"),
        }
        drop(db);

        tokio::time::sleep(RUN_PERIOD).await;
    }
}

pub(crate) fn callback_bad_gateway() -> Response {
    Response::builder()
        .status(StatusCode::BAD_GATEWAY)
        .body("Bad gateway: broken auth callback".into())
        .unwrap()
}

/// Redirects the user to `/~auth/error`, a frontend route showing an error
/// message. Used when a login that sent the user away from Tobira (e.g. to an
/// IdP) fails.
///
/// `error` is our own error code, deciding what message is shown: the frontend
/// only ever looks at that. `idp_params` are parameters the IdP sent us: they
/// are passed on with their names prefixed by `idp.` and are only shown as
/// details for developers.
fn redirect_to_login_error_page(
    error: &str,
    idp_params: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>,
) -> Response {
    let mut query = form_urlencoded::Serializer::new(String::new());
    query.append_pair("error", error);
    for (name, value) in idp_params {
        query.append_pair(&format!("idp.{}", name.as_ref()), value.as_ref());
    }

    Response::builder()
        .status(StatusCode::FOUND)
        .header(hyper::header::LOCATION, format!("/~auth/error?{}", query.finish()))
        .body(ByteBody::empty())
        .unwrap()
}

fn all_cookies_of(headers: &HeaderMap) -> impl Iterator<Item = Cookie<'_>> {
    headers.get_all(hyper::header::COOKIE)
        .into_iter()
        .filter_map(|value| value.to_str().ok()) // Ignore non-UTF8 cookies
        .flat_map(|value| Cookie::split_parse(value))
        .filter_map(|r| r.ok()) // Ignore unparsable cookies
}

/// Creates a session for the given user and returns the cookie to set.
/// `oidc_id_token` is the raw ID token if the user logged in via OIDC.
async fn create_session_with_cookies(
    user: User,
    oidc_id_token: Option<&str>,
    ctx: &Context,
) -> Result<Cookie<'static>, Response> {
    // TODO: check if a user is already logged in? And remove that session then?

    let db = db::get_conn_or_service_unavailable(&ctx.db_pool).await?;
    let session_id = user.persist_new_session(oidc_id_token, &db).await.map_err(|e| {
        error!("DB query failed when adding new user session: {}", e);
        http::response::internal_server_error()
    })?;
    debug!("Persisted new session for '{}'", user.username);

    Ok(session_id.set_cookie(ctx.config.auth.session.duration).into_owned())
}


/// Reason why resolving a user failed.
#[derive(Debug)]
pub(crate) enum ResolveUserError {
    /// Evaluating the mapping failed or resulted in an invalid user.
    Mapping(anyhow::Error),

    /// An enricher that is configured as required does not know the user.
    UnknownToEnricher,

    /// An enricher failed, e.g. because it could not reach its data source.
    EnricherFailed(anyhow::Error),
}

impl ResolveUserError {
    /// Logs this error with a level fitting its kind, and returns the code
    /// for the login error page. `action` says what failed, e.g. "OIDC login".
    fn log(&self, action: &str) -> &'static str {
        match self {
            Self::Mapping(_) => {
                warn!("{action} failed: {self}");
                "mapping_failed"
            }
            Self::UnknownToEnricher => {
                debug!("{action} failed: {self}");
                "unknown_user"
            }
            Self::EnricherFailed(_) => {
                error!("{action} failed: {self}");
                "enrich_failed"
            }
        }
    }
}

impl fmt::Display for ResolveUserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mapping(e) => write!(f, "could not map data to user: {e:#}"),
            Self::UnknownToEnricher => f.write_str("user is unknown to a required enricher"),
            Self::EnricherFailed(e) => write!(f, "enricher failed: {e:#}"),
        }
    }
}

/// Builds a user from the given variables (the data provided by the auth
/// source): evaluates the `username` expression, runs all enrichers and then
/// evaluates the rest of the mapping.
async fn resolve_user(
    mapping: &Mapping,
    enrich: &Enrich,
    mut variables: Variables,
    ctx: &Context,
) -> Result<User, ResolveUserError> {
    let username = mapping.eval_username(&variables).map_err(ResolveUserError::Mapping)?;
    enrich.run(&username, &mut variables, ctx).await?;
    let data = mapping.eval_rest(username, variables).map_err(ResolveUserError::Mapping)?;
    User::from_data(data, &ctx.config.auth)
        .map_err(|e| ResolveUserError::Mapping(anyhow!("mapping resulted in invalid user: {e}")))
}
