use secrecy::SecretString;

use crate::{auth::{enrich::Enrich, mapping::Mapping}, prelude::*, util::HttpUrl};


#[derive(Debug, Clone, confique::Config)]
#[config(validate = Self::validate)]
pub(crate) struct OidcConfig {
    /// Whether OIDC is enabled. Note: in the future, the auth config will change
    /// and OIDC will be enabled differently.
    #[config(default = false)]
    pub(crate) enabled: bool,

    /// Issuer URL of the IdP, e.g. `https://foo.com/realms/bar`. Has to be
    /// exactly the value the IdP uses for itself (`issuer` in its
    /// `/.well-known/openid-configuration`), including a trailing `/`, if any.
    pub(crate) issuer_url: Option<IssuerUrl>,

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

    /// What happens when a user who logged in via OIDC logs out of Tobira.
    /// - "provider": the Tobira session is deleted and the user is then sent
    ///   to the IdP to be logged out there as well. Afterwards, the IdP sends
    ///   the user back to Tobira: for that, Tobira's URL with path `/` (e.g.
    ///   `https://tobira.my-uni.edu/`) has to be registered at the IdP as
    ///   "post logout redirect URI". If the IdP does not support this kind of
    ///   logout, users are only logged out of Tobira.
    /// - "local": only the Tobira session is deleted. The user stays logged in
    ///   at the IdP, so clicking "login" again likely logs them in without
    ///   asking for a password.
    ///
    /// Ignored if `auth.logout_link` is set.
    #[config(default = "provider")]
    pub(crate) logout: LogoutMode,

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
    pub(super) fn unwrap_issuer_url(&self) -> &IssuerUrl {
        self.issuer_url.as_ref().expect("oidc.issuer_url not set")
    }
    pub(super) fn unwrap_mapping(&self) -> &Mapping {
        self.mapping.as_ref().expect("oidc.mapping not set")
    }
}


/// What a logout from Tobira does for users who logged in via OIDC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum LogoutMode {
    /// The user is also logged out of the IdP.
    Provider,

    /// Only the Tobira session is deleted.
    Local,
}


/// The issuer URL, exactly as specified in the config.
///
/// The OIDC spec demands that issuers are compared as exact strings. So we
/// cannot store this as `HttpUrl`, as that normalizes the URL, e.g. turning
/// `https://foo.com` into `https://foo.com/`.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct IssuerUrl(String);

impl IssuerUrl {
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the URL of the discovery document of this issuer.
    ///
    /// See https://openid.net/specs/openid-connect-discovery-1_0.html#ProviderConfig
    pub(super) fn discovery_url(&self) -> String {
        // The spec says that a trailing slash has to be removed first.
        let base = self.0.strip_suffix('/').unwrap_or(&self.0);
        format!("{base}/.well-known/openid-configuration")
    }
}

impl TryFrom<String> for IssuerUrl {
    type Error = anyhow::Error;

    fn try_from(src: String) -> Result<Self> {
        let url = HttpUrl::parse(&src)?;
        url.ensure_secure_no_fragment()?;
        url.ensure_no_query()?;

        // The only fragment that passes the check above is the one to allow
        // insecure URLs. That one is not part of the actual issuer URL.
        let issuer = src.split_once('#').map_or(&*src, |(before, _)| before);
        Ok(Self(issuer.trim().to_owned()))
    }
}


#[cfg(test)]
mod tests {
    use super::IssuerUrl;

    fn parse(s: &str) -> Result<IssuerUrl, anyhow::Error> {
        IssuerUrl::try_from(s.to_owned())
    }

    #[test]
    fn issuer_url_is_kept_exactly() {
        // Second value: what the discovery path is appended to.
        let cases = [
            ("https://foo.com", "https://foo.com"),
            ("https://foo.com/", "https://foo.com"),
            ("https://foo.com/realms/bar", "https://foo.com/realms/bar"),
            ("https://foo.com/realms/bar/", "https://foo.com/realms/bar"),
            ("https://FOO.com:443/a", "https://FOO.com:443/a"),
            ("http://localhost:8070/realms/main", "http://localhost:8070/realms/main"),
        ];
        for (issuer, base) in cases {
            let parsed = parse(issuer).unwrap();
            assert_eq!(parsed.as_str(), issuer);
            assert_eq!(
                parsed.discovery_url(),
                format!("{base}/.well-known/openid-configuration"),
            );
        }
    }

    #[test]
    fn issuer_url_insecure_marker_is_removed() {
        let parsed = parse("http://idp.internal/realms/bar#allow-insecure").unwrap();
        assert_eq!(parsed.as_str(), "http://idp.internal/realms/bar");
        assert_eq!(
            parsed.discovery_url(),
            "http://idp.internal/realms/bar/.well-known/openid-configuration",
        );
    }

    #[test]
    fn issuer_url_invalid() {
        assert!(parse("http://idp.internal/realms/bar").is_err());
        assert!(parse("https://foo.com/realms/bar#frag").is_err());
        assert!(parse("https://foo.com/realms/bar?a=b").is_err());
        assert!(parse("ftp://foo.com").is_err());
        assert!(parse("foo.com").is_err());
    }
}
