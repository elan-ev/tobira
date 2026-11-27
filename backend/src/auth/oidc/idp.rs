//! Function to talk directly to the IdP.

use hyper::{Method, Request, Uri, body::Incoming, header};
use jwtea::{Jwks, RawJwt};
use secrecy::ExposeSecret;
use serde::Deserialize;

use crate::{
    auth::User,
    http::Context,
    prelude::*,
    util::{HttpUrl, download_body},
};
use super::{OidcConfig, query_params, callback_url};



/// Exchange the `code` for tokens. `code_verifier` (PKCE) and `nonce` are the
/// values generated when the login was started.
pub(super) async fn fetch_token(
    code: &str,
    code_verifier: &str,
    nonce: &str,
    discover_info: &DiscoveryInfo,
    ctx: &Context,
) -> Result<User> {
    let config = &ctx.config.auth.src.oidc;
    let body = query_params([
        ("grant_type", "authorization_code"),
        ("code", code),
        ("client_id", config.unwrap_client_id()),
        ("client_secret", config.unwrap_client_secret().expose_secret()),
        ("redirect_uri", &callback_url(ctx).to_string()),
        ("code_verifier", code_verifier),
    ]);
    let req = Request::builder()
        .method(Method::POST)
        .uri(discover_info.token_endpoint.as_str())
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body.into())
        .unwrap();

    #[derive(Debug, serde::Deserialize)]
    struct TokenEndpointResponse {
        /// Required by OAuth 2.0 spec.
        #[allow(dead_code)]
        access_token: String,

        /// Required by the OIDC spec (assuming we pass `openid` scope), always
        /// a JWT.
        id_token: RawJwt<String>,
    }

    // Make request to token endpoint
    let response = ctx.http_client.request(req).await?;
    let (_parts, body) = download_json::<TokenEndpointResponse>(response).await?;


    // Download JWKS and then decode & verify ID token.
    let keys = discover_info.fetch_jwks(ctx).await?;
    let payload = body.id_token.decode::<(), IdTokenPayload, _>(
        keys.as_slice(),
        &IdTokenValidator::new(config, nonce),
        |_header, payload| payload.extra_fields,
    ).await?;


    // TODO: whole bunch of TODOs!
    let user = User {
        display_name: payload.name.unwrap().into(),
        email: payload.email.map(Into::into),
        username: payload.preferred_username.unwrap().into(),
        user_role: "TODO".into(),
        roles: Default::default(),
        user_realm_handle: None,
    };

    Ok(user)
}

/// See OIDC spec section 2.
/// https://openid.net/specs/openid-connect-core-1_0-final.html#IDToken
#[derive(Debug, serde::Deserialize)]
struct IdTokenPayload {
    iss: String,
    sub: String,
    aud: MaybeArray<String>,
    azp: Option<String>,
    nonce: Option<String>,

    // User info
    name: Option<String>,
    preferred_username: Option<String>,
    email: Option<String>,

    #[serde(flatten)]
    rest: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum MaybeArray<T> {
    Single(T),
    Array(Vec<T>),
}

impl<T> MaybeArray<T> {
    fn as_slice(&self) -> &[T] {
        match self {
            Self::Single(single) => std::slice::from_ref(single),
            Self::Array(items) => items,
        }
    }
}

struct IdTokenValidator<'a> {
    basic: jwtea::BasicValidator,
    client_id: &'a str,
    issuer_url: &'a HttpUrl,

    /// The nonce we sent to the IdP when starting the login.
    nonce: &'a str,
}

impl<'a> IdTokenValidator<'a> {
    fn new(config: &'a OidcConfig, nonce: &'a str) -> Self {
        Self {
            basic: jwtea::BasicValidator { allowed_clock_skew: 10 },
            client_id: config.unwrap_client_id(),
            issuer_url: config.unwrap_issuer_url(),
            nonce,
        }
    }
}

impl<H> jwtea::Validator<H, IdTokenPayload> for IdTokenValidator<'_> {
    fn validate(
        &self,
        header: &jwtea::Header<H>,
        payload: &jwtea::Payload<IdTokenPayload>,
    ) -> Result<(), jwtea::Error> {
        self.basic.validate(header, payload)?;
        if !payload.extra_fields.aud.as_slice().iter().any(|aud| aud == self.client_id) {
            return Err(jwtea::Error::ValidationError("'aud' does not match client ID".into()));
        }
        if payload.extra_fields.azp.as_ref().is_some_and(|azp| azp != self.client_id) {
            return Err(jwtea::Error::ValidationError("'azp' does not match client ID".into()));
        }
        if payload.extra_fields.iss != self.issuer_url.as_str() {
            return Err(jwtea::Error::ValidationError("'iss' does not match issuer URL".into()));
        }
        if payload.extra_fields.nonce.as_deref() != Some(self.nonce) {
            return Err(jwtea::Error::ValidationError("'nonce' is missing or does not match".into()));
        }
        Ok(())
    }
}

/// Info returned by `/.well-known/openid-configuration`.
///
/// See https://openid.net/specs/openid-connect-discovery-1_0.html
/// I assume that all URLs are always absolute (contain scheme and authority),
/// though I couldn't find any part of the spec saying this.
#[derive(Deserialize)]
pub(super) struct DiscoveryInfo {
    /// > REQUIRED. URL of the OP's OAuth 2.0 Authorization Endpoint. This URL
    /// > MUST use the https scheme and MAY contain port, path, and query
    /// > parameter components.
    authorization_endpoint: HttpUrl,

    /// > URL of the OP's OAuth 2.0 Token Endpoint. This is REQUIRED unless only
    /// > the Implicit Flow is used. This URL MUST use the https scheme and MAY
    /// > contain port, path, and query parameter components.
    ///
    /// Since we require the authorization code flow, we can also require this.
    token_endpoint: HttpUrl,

    /// > REQUIRED. URL of the OP's JWK Set document, which MUST use the https
    /// > scheme.
    jwks_uri: HttpUrl,
}

impl DiscoveryInfo {
    pub(super) async fn fetch(ctx: &Context) -> Result<Self> {
        // According to the specification, simply concatting to the issuer URL
        // is fine, with no regard for trailing slashes.
        // https://openid.net/specs/openid-connect-discovery-1_0.html#ProviderConfig
        let issuer = ctx.config.auth.src.oidc.unwrap_issuer_url();
        let url = format!("{issuer}/.well-known/openid-configuration");

        trace!(%url, "fetching OIDC discovery info");
        let response = ctx.http_client.get(url.parse()?).await?;
        let (_parts, out) = download_json(response).await
            .context("failed to fetch OpenID configuration (discover)")?;

        // We do not verify the things demanded by the spec (e.g. https, no
        // query) since we need to trust the IdP anyway.
        Ok(out)
    }

    /// Authorization endpoint with the given extra query parameters.
    pub(super) fn authorization_endpoint(&self, params: &[(&str, &str)]) -> HttpUrl {
        let mut out = self.authorization_endpoint.clone();
        out.query_pairs_mut().extend_pairs(params);
        out
    }

    async fn fetch_jwks(&self, ctx: &Context) -> Result<Vec<jwtea::VerifyingKey>> {
        let uri = self.jwks_uri.as_str().parse::<Uri>().context("invalid JWKS url")?;
        let response = ctx.http_client.get(uri).await?;
        let (_, jwks) = download_json::<Jwks>(response).await?;

        // We ignore keys that we do not understand or that are buggy.
        let keys = jwks.to_verifying_keys().filter_map(|res| res.ok()).collect::<Vec<_>>();
        Ok(keys)
    }
}

/// Downloads and deserializes a JSON body from the `response`.
async fn download_json<T: for<'a> Deserialize<'a>>(
    response: hyper::Response<Incoming>,
) -> Result<(hyper::http::response::Parts, T)> {
    // The header can contain parameters, e.g. `application/json; charset=UTF-8`.
    let is_json = response.headers().get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"));
    if !is_json {
        bail!("response Content-Type is not 'application/json'");
    }

    let (parts, body) = response.into_parts();
    let body = download_body(body).await?;

    let log_body = || {
        if tracing::event_enabled!(tracing::Level::TRACE) {
            match serde_json::from_slice::<serde_json::Value>(&body) {
                Ok(json) => trace!("Body: {json:#?}"),
                Err(_) => trace!("Body: {:?}", String::from_utf8_lossy(&body)),
            }
        }
    };

    if !parts.status.is_success() {
        log_body();
        bail!("non 2xx status returned: {}", parts.status);
    }

    let body = serde_json::from_slice::<T>(&body)
        .context("failed to deserialize JSON")
        .inspect_err(|_| log_body())?;

    Ok((parts, body))
}
