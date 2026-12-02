use secrecy::SecretString;

use crate::{prelude::*, util::HttpUrl};


#[derive(Debug, Clone, confique::Config)]
#[config(validate = Self::validate)]
pub(crate) struct OidcConfig {
    /// Whether OIDC is enabled. Note: in the future, the auth config will change
    /// and OIDC will be enabled differently.
    #[config(default = false)]
    pub(crate) enabled: bool,

    /// Base URL to the issuer/IdP, e.g. `https://foo.com/realms/bar`. Note
    /// that these URLs basically never have a trailing `/`.
    #[config(validate = HttpUrl::ensure_secure_no_fragment)]
    pub(crate) issuer_url: Option<HttpUrl>,

    /// The client identifier registered with the identity provider.
    pub(crate) client_id: Option<String>,

    /// The secret to authenticate against the identity provider.
    pub(crate) client_secret: Option<SecretString>,

    /// List of scopes to request from the provider. Must include `openid`.
    #[config(
        default = "openid profile email",
        validate = OidcConfig::validate_scope,
    )]
    pub(crate) scope: String,
}

impl OidcConfig {
    fn validate_scope(scope: &String) -> Result<(), &'static str> {
        if !scope.split_whitespace().any(|scope| scope == "openid") {
            return Err("must contain 'openid'");
        }

        Ok(())
    }

    fn validate(&self) -> Result<()> {
        if self.enabled {
            anyhow::ensure!(self.issuer_url.is_some(),
                "oidc.enabled = true, but 'issuer_url' is not set");
            anyhow::ensure!(self.client_id.is_some(),
                "oidc.enabled = true, but 'client_id' is not set");
            anyhow::ensure!(self.client_secret.is_some(),
                "oidc.enabled = true, but 'client_secret' is not set");
        }

        Ok(())
    }

    pub(super) fn unwrap_client_id(&self) -> &str {
        self.client_id.as_deref().expect("oidc.client_id not set")
    }
    pub(super) fn unwrap_client_secret(&self) -> &SecretString {
        self.client_secret.as_ref().expect("oidc.client_secret not set")
    }
    pub(super) fn unwrap_issuer_url(&self) -> &HttpUrl {
        self.issuer_url.as_ref().expect("oidc.issuer_url not set")
    }
}
