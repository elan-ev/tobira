//! Function to talk directly to the IdP.

use std::{sync::{Arc, Mutex, Once}, time::{Duration, Instant}};

use hyper::{Method, Request, Uri, body::Incoming, header, http::HeaderValue};
use jwtea::{Jwks, RawJwt};
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};

use crate::{
    http::Context,
    prelude::*,
    util::{ByteBody, FullBodyExt, HttpUrl, download_body},
};
use super::{
    OidcConfig, callback_url, config::LogoutMode, post_logout_redirect_url, query_params,
};


type JsonMap = serde_json::Map<String, serde_json::Value>;

/// Everything the IdP told us about the user.
#[derive(Debug)]
pub(super) struct Claims {
    /// All claims of the verified ID token.
    pub(super) id_token: JsonMap,

    /// The response of the userinfo endpoint. Empty if the IdP does not have
    /// such an endpoint.
    pub(super) userinfo: JsonMap,
}

impl Claims {
    /// Returns the claims of ID token and userinfo combined. If a claim exists
    /// in both, the one from the ID token is used.
    pub(super) fn merged(&self) -> JsonMap {
        let mut out = self.userinfo.clone();
        out.extend(self.id_token.clone());
        out
    }
}

/// What the token endpoint returned.
pub(super) struct Tokens {
    /// All claims of the verified ID token.
    id_token: JsonMap,

    /// The verified ID token exactly as the IdP sent it. It is needed later
    /// for logging the user out of the IdP.
    pub(super) raw_id_token: String,

    access_token: String,
}


/// Exchange the `code` for tokens. `code_verifier` (PKCE) and `nonce` are the
/// values generated when the login was started.
pub(super) async fn fetch_token(
    code: &str,
    code_verifier: &str,
    nonce: &str,
    discover_info: &DiscoveryInfo,
    ctx: &Context,
) -> Result<Tokens> {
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
        |_header, payload| payload,
    ).await?;

    // Convert all claims back into a JSON object, as that's what we need
    // later. Serializing this always results in an object.
    let serde_json::Value::Object(id_token) = serde_json::to_value(&payload)? else {
        unreachable!("ID token payload did not serialize as object");
    };

    Ok(Tokens {
        id_token,
        raw_id_token: body.id_token.into_inner(),
        access_token: body.access_token,
    })
}

/// Requests more information about the user from the userinfo endpoint and
/// combines it with the claims of the ID token.
///
/// See OIDC spec section 5.3.
/// https://openid.net/specs/openid-connect-core-1_0-final.html#UserInfo
pub(super) async fn fetch_userinfo(
    tokens: Tokens,
    discover_info: &DiscoveryInfo,
    ctx: &Context,
) -> Result<Claims> {
    let Some(endpoint) = &discover_info.userinfo_endpoint else {
        trace!("IdP has no userinfo endpoint -> only using claims from ID token");
        return Ok(Claims { id_token: tokens.id_token, userinfo: JsonMap::new() });
    };

    // The access token is controlled by the IdP, so it could be anything.
    let mut auth_header = HeaderValue::try_from(format!("Bearer {}", tokens.access_token))
        .context("access token cannot be used as header value")?;
    auth_header.set_sensitive(true);
    let req = Request::builder()
        .uri(endpoint.as_str())
        .header(header::AUTHORIZATION, auth_header)
        .body(ByteBody::empty())
        .unwrap();

    trace!(url = %endpoint.as_str(), "fetching OIDC userinfo");
    let response = ctx.http_client.request(req).await?;
    let (_parts, userinfo) = download_json::<JsonMap>(response).await
        .context("failed to fetch userinfo")?;

    // The spec demands that the userinfo must not be used if this is not the
    // case, as it could be about a different user.
    if userinfo.get("sub") != tokens.id_token.get("sub") {
        bail!("'sub' of userinfo is missing or does not match 'sub' of ID token");
    }

    Ok(Claims { id_token: tokens.id_token, userinfo })
}

/// The claims of the ID token. The ones we need for validation are explicit
/// fields, all others end up in `rest`. Serializing this results in the
/// original set of claims again.
///
/// See OIDC spec section 2.
/// https://openid.net/specs/openid-connect-core-1_0-final.html#IDToken
#[derive(Debug, Deserialize, Serialize)]
struct IdTokenPayload {
    iss: String,
    sub: String,
    aud: MaybeArray<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    azp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nonce: Option<String>,

    #[serde(flatten)]
    rest: JsonMap,
}

#[derive(Debug, Deserialize, Serialize)]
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
    issuer: &'a str,

    /// The nonce we sent to the IdP when starting the login.
    nonce: &'a str,
}

impl<'a> IdTokenValidator<'a> {
    fn new(config: &'a OidcConfig, nonce: &'a str) -> Self {
        Self {
            basic: jwtea::BasicValidator { allowed_clock_skew: 10 },
            client_id: config.unwrap_client_id(),
            issuer: config.unwrap_issuer_url().as_str(),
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
        if payload.extra_fields.iss != self.issuer {
            return Err(jwtea::Error::ValidationError("'iss' does not match issuer URL".into()));
        }
        if payload.extra_fields.nonce.as_deref() != Some(self.nonce) {
            return Err(jwtea::Error::ValidationError("'nonce' is missing or does not match".into()));
        }
        if payload.extra_fields.sub.is_empty() {
            return Err(jwtea::Error::ValidationError("'sub' is empty".into()));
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
    /// > REQUIRED. URL using the https scheme with no query or fragment
    /// > components that the OP asserts as its Issuer Identifier. [...] This
    /// > also MUST be identical to the iss Claim value in ID Tokens issued
    /// > from this Issuer.
    issuer: String,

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

    /// > RECOMMENDED. URL of the OP's UserInfo Endpoint. This URL MUST use the
    /// > https scheme and MAY contain port, path, and query parameter
    /// > components.
    userinfo_endpoint: Option<HttpUrl>,

    /// URL the user can be sent to in order to log them out of the IdP. Only
    /// exists if the IdP supports "RP-Initiated Logout".
    ///
    /// See https://openid.net/specs/openid-connect-rpinitiated-1_0.html#OPMetadata
    end_session_endpoint: Option<HttpUrl>,
}

/// How long the discovery info is cached. It basically only changes when the
/// IdP is reconfigured or updated, so there is no need to be super up to date.
const DISCOVERY_CACHE_DURATION: Duration = Duration::from_mins(60);

/// Cache for the discovery info, as otherwise we would request it from the IdP
/// multiple times per login.
pub(crate) struct DiscoveryCache(Mutex<Option<(Instant, Arc<DiscoveryInfo>)>>);

impl DiscoveryCache {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(None))
    }
}

impl DiscoveryInfo {
    /// Returns the discovery info, either from the cache or, if there is no
    /// recent enough data cached, by asking the IdP. Errors are not cached.
    pub(super) async fn get(ctx: &Context) -> Result<Arc<Self>> {
        // The lock is never held across an `await`. That means multiple
        // requests can ask the IdP at the same time when the cached data is
        // outdated, but that's harmless.
        let cache = &ctx.auth_caches.oidc_discovery.0;
        let cached = cache.lock().unwrap().clone();
        if let Some((fetched_at, info)) = cached {
            if fetched_at.elapsed() < DISCOVERY_CACHE_DURATION {
                return Ok(info);
            }
        }

        let info = Arc::new(Self::fetch(ctx).await?);
        *cache.lock().unwrap() = Some((Instant::now(), info.clone()));
        Ok(info)
    }

    async fn fetch(ctx: &Context) -> Result<Self> {
        let config = &ctx.config.auth.src.oidc;
        let issuer = config.unwrap_issuer_url();
        let url = issuer.discovery_url();

        trace!(%url, "fetching OIDC discovery info");
        let response = ctx.http_client.get(url.parse()?).await?;
        let (_parts, out) = download_json::<Self>(response).await
            .context("failed to fetch OpenID configuration (discover)")?;

        // The spec demands that these two are identical. This makes sure we
        // are talking to the IdP that the admin intended.
        // https://openid.net/specs/openid-connect-discovery-1_0.html#ProviderConfigurationValidation
        if out.issuer != issuer.as_str() {
            bail!(
                "'issuer' in OpenID configuration ('{}') is not identical to the \
                    configured 'issuer_url' ('{}')",
                out.issuer,
                issuer.as_str(),
            );
        }

        // Tell the admin (once) that the configured logout cannot work.
        if config.logout == LogoutMode::Provider && out.end_session_endpoint.is_none() {
            static WARNED: Once = Once::new();
            WARNED.call_once(|| warn!(
                "'auth.src.oidc.logout' is \"provider\", but the IdP does not support that \
                    (no 'end_session_endpoint' in its OpenID configuration). Users are \
                    only logged out of Tobira.",
            ));
        }

        // We do not verify the other things demanded by the spec (e.g. https,
        // no query) since we need to trust the IdP anyway.
        Ok(out)
    }

    /// Authorization endpoint with the given extra query parameters.
    pub(super) fn authorization_endpoint(&self, params: &[(&str, &str)]) -> HttpUrl {
        let mut out = self.authorization_endpoint.clone();
        out.query_pairs_mut().extend_pairs(params);
        out
    }

    /// URL the user has to be sent to in order to be logged out of the IdP.
    /// `id_token` is the raw ID token from when the user logged in. Returns
    /// `None` if the IdP does not support this.
    ///
    /// See https://openid.net/specs/openid-connect-rpinitiated-1_0.html#RPLogout
    pub(super) fn logout_url(&self, id_token: &str, ctx: &Context) -> Option<HttpUrl> {
        let mut out = self.end_session_endpoint.clone()?;
        out.query_pairs_mut().extend_pairs([
            ("id_token_hint", id_token),
            ("client_id", ctx.config.auth.src.oidc.unwrap_client_id()),
            ("post_logout_redirect_uri", &post_logout_redirect_url(ctx).to_string()),
        ]);
        Some(out)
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


#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Claims, IdTokenPayload, JsonMap};

    fn map(v: serde_json::Value) -> JsonMap {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn merged_claims() {
        let claims = Claims {
            id_token: map(json!({ "sub": "abc", "iss": "https://idp", "name": "From Token" })),
            userinfo: map(json!({ "sub": "abc", "name": "From Userinfo", "email": "a@b.c" })),
        };

        assert_eq!(claims.merged(), map(json!({
            "sub": "abc",
            "iss": "https://idp",
            "name": "From Token",
            "email": "a@b.c",
        })));
    }

    #[test]
    fn id_token_payload_roundtrip() {
        let check = |json: serde_json::Value| {
            let payload: jwtea::Payload<IdTokenPayload>
                = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(serde_json::to_value(&payload).unwrap(), json);
        };

        check(json!({ "iss": "https://idp", "sub": "abc", "aud": "tobira" }));
        check(json!({
            "iss": "https://idp",
            "sub": "abc",
            "aud": ["tobira", "other"],
            "azp": "tobira",
            "nonce": "xyz",
            "exp": 1761837241,
            "iat": 1761830000,
            "name": "Peter",
            "groups": ["a", "b"],
        }));
    }
}
