// TODOs:
// - Cache discovery info?
// - Cache JWKS?

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use hyper::Uri;

use crate::{
    http::Context,
};

mod config;
mod handlers;
mod idp;

pub(crate) use self::{
    config::OidcConfig,
    handlers::{handle_callback, handle_login},
};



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
