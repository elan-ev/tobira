//! Helpers for dealing with tokens (JWTs) issued by external parties, e.g. an
//! OIDC IdP.

use hyper::Uri;
use jwtea::Jwks;
use serde::{Deserialize, Serialize};

use crate::{
    http::Context,
    prelude::*,
    util::{HttpUrl, download_json},
};


/// Downloads the JWKS from the given URL and returns all keys in it that can
/// be used to verify tokens.
pub(super) async fn fetch_jwks(url: &HttpUrl, ctx: &Context) -> Result<Vec<jwtea::VerifyingKey>> {
    let uri = url.as_str().parse::<Uri>().context("invalid JWKS url")?;
    let response = ctx.http_client.get(uri).await?;
    let (_, jwks) = download_json::<Jwks>(response).await?;

    // We ignore keys that we do not understand or that are buggy.
    let keys = jwks.to_verifying_keys().filter_map(|res| res.ok()).collect::<Vec<_>>();
    Ok(keys)
}

/// A claim that is either a single value or an array of values, e.g. `aud`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub(super) enum MaybeArray<T> {
    Single(T),
    Array(Vec<T>),
}

impl<T> MaybeArray<T> {
    pub(super) fn as_slice(&self) -> &[T] {
        match self {
            Self::Single(single) => std::slice::from_ref(single),
            Self::Array(items) => items,
        }
    }
}
