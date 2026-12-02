// TODOs:
// - Cache discovery info?
// - Cache JWKS?

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use hyper::Uri;

use crate::{
    http::Context,
    prelude::*,
};

mod config;
mod handlers;
mod idp;

pub(crate) use self::{
    config::OidcConfig,
    handlers::{handle_callback, handle_login},
};
use self::{config::LogoutMode, idp::DiscoveryInfo};


/// Returns the URL the user has to be sent to in order to be logged out of the
/// IdP as well. To be called when a session that was created via OIDC login is
/// deleted, with `id_token` being the raw ID token stored in that session.
///
/// Returns `None` if the user should not or cannot be logged out of the IdP,
/// i.e. if deleting the Tobira session is all there is to do.
pub(crate) async fn provider_logout_url(id_token: &str, ctx: &Context) -> Option<String> {
    let config = &ctx.config.auth.src.oidc;
    if !config.enabled || config.logout != LogoutMode::Provider {
        return None;
    }

    let discover_info = match DiscoveryInfo::fetch(ctx).await {
        Ok(v) => v,
        Err(e) => {
            warn!("Failed to fetch OpenID configuration on logout -> user is only \
                logged out of Tobira, not the IdP: {e:?}");
            return None;
        }
    };

    discover_info.logout_url(id_token, ctx).map(|url| url.to_string())
}


// ===== Utilities ==================================================================

/// Builds a query string.
fn query_params(iter: impl IntoIterator<Item = (impl AsRef<str>, impl AsRef<str>)>) -> String {
    let mut params = form_urlencoded::Serializer::new(String::new());
    params.extend_pairs(iter);
    params.finish()
}

/// Encodes the input as base64url without padding.
fn base64url(input: impl AsRef<[u8]>) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(input)
}

/// Returns our own callback URL.
fn callback_url(ctx: &Context) -> Uri {
    ctx.config.general.tobira_url.clone()
        .with_path_and_query("/~oidc/callback")
}

/// Returns the URL the IdP should send the user back to after logging them
/// out: Tobira's home page.
fn post_logout_redirect_url(ctx: &Context) -> Uri {
    ctx.config.general.tobira_url.clone()
        .with_path_and_query("/")
}
