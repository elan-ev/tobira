use secrecy::SecretString;

use crate::{auth::{enrich::Enrich, mapping::Mapping}, prelude::*, util::HttpUrl};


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

    // TODO: the description below should mainly move into the general docs, and
    // not repeated for every mapping section then.
    /// Defines how to build a Tobira user from the data the IdP provides
    /// (claims). Each value is a CEL expression (see https://cel.dev) that is
    /// evaluated on every login. If evaluating any expression fails (e.g. due
    /// to accessing a claim that does not exist), the login fails.
    ///
    /// Variables available to all expressions:
    /// - `claims`: claims from the ID token and from the userinfo endpoint
    ///   combined. If a claim exists in both, the one from the ID token is used.
    /// - `id_token`: only the claims from the ID token.
    /// - `userinfo`: only the claims from the userinfo endpoint.
    /// - `username`: the result of the `username` expression (not available
    ///   in the `username` expression itself).
    /// - `opencast`: only if `enrich.opencast` is set, see `enrich`.
    ///
    /// Fields: `username`, `display_name`, `user_role` and `roles` (list of
    /// strings) are required, `email` and `user_realm_handle` are optional.
    /// `username` and `user_role` have to be identical to the ones the user
    /// has in Opencast. Required if OIDC is enabled.
    ///
    /// Use `claims.?foo` to access a claim that might not exist. As CEL
    /// expressions often contain `"`, it's best to use TOML's single quoted
    /// strings. Example:
    ///
    ///     [auth.src.oidc.mapping]
    ///     username = 'claims.preferred_username'
    ///     display_name = 'claims.name'
    ///     email = 'claims.?email'
    ///     user_role = '"ROLE_USER_" + username'
    ///     roles = 'claims.?groups.orValue([]).map(g, "ROLE_GROUP_" + g)'
    pub(crate) mapping: Option<Mapping>,

    /// Additional data sources that are queried on every login, after the
    /// `username` expression of the mapping was evaluated. Their data is
    /// available as variables to all other expressions of the mapping.
    ///
    /// `opencast`: asks Opencast what it knows about the user with that
    /// username. Not set by default, meaning Opencast is not asked. Possible
    /// values:
    /// - "required": the login fails if Opencast does not know the user.
    /// - "optional": users unknown to Opencast can still log in.
    ///
    /// With either value, the login fails if Opencast cannot be reached. The
    /// data is available as variable `opencast` with these fields: `roles`
    /// (list of strings), `user_role`, `name` and `email`. For users unknown
    /// to Opencast, `roles` is empty and all other fields do not exist: use
    /// `opencast.?name` or `has(opencast.user_role)` to deal with that.
    /// `email` might also not exist for known users. Example:
    ///
    ///     [auth.src.oidc.enrich]
    ///     opencast = "required"
    ///
    ///     [auth.src.oidc.mapping]
    ///     username = 'claims.preferred_username'
    ///     display_name = 'claims.name'
    ///     user_role = 'opencast.user_role'
    ///     roles = 'opencast.roles'
    #[config(default = {})]
    pub(crate) enrich: Enrich,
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
            anyhow::ensure!(self.mapping.is_some(),
                "oidc.enabled = true, but 'mapping' is not set");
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
    pub(super) fn unwrap_mapping(&self) -> &Mapping {
        self.mapping.as_ref().expect("oidc.mapping not set")
    }
}
