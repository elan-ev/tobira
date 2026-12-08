use serde::{Deserialize, Deserializer, de::Error as _};

use crate::{auth::{enrich::Enrich, mapping::Mapping}, prelude::*, util::HttpUrl};


#[derive(Debug, Clone, confique::Config)]
#[config(validate = Self::validate)]
pub(crate) struct LtiConfig {
    /// LMS platforms (e.g. Moodle) that can use Tobira as a tool via LTI 1.3:
    /// one entry per registration of Tobira in an LMS. LTI is disabled if
    /// this list is empty. Requires `auth.source = "tobira-session"`.
    ///
    /// Fields of each entry. Except for `enrich`, all are required. The first
    /// five are shown by your LMS after registering Tobira there as a tool
    /// (given here: how Moodle calls them).
    /// - `issuer`: "Platform ID". Identifies the LMS, has to match exactly.
    /// - `client_id`: "Client ID".
    /// - `deployment_id`: "Deployment ID".
    /// - `auth_login_url`: "Authentication request URL".
    /// - `keyset_url`: "Public keyset URL".
    /// - `mapping`: defines how to build a Tobira user from the data the LMS
    ///   sends. Works exactly like `auth.src.oidc.mapping` (see there), but
    ///   with these variables instead of `claims`, `id_token` and `userinfo`:
    ///     - `claims`: all claims of the ID token sent by the LMS.
    ///     - `lti`: only the LTI specific claims, with the prefix
    ///       `https://purl.imsglobal.org/spec/lti/claim/` removed from their
    ///       names. E.g. `lti.roles`, `lti.context.id` or `lti.custom.foo`.
    /// - `enrich`: works exactly like `auth.src.oidc.enrich`, see there.
    ///
    /// There must not be two entries with the same `issuer` and `client_id`.
    /// Example:
    ///
    ///     [[auth.src.lti.platforms]]
    ///     issuer = "https://moodle.my-uni.edu"
    ///     client_id = "AbCd1234"
    ///     auth_login_url = "https://moodle.my-uni.edu/mod/lti/auth.php"
    ///     keyset_url = "https://moodle.my-uni.edu/mod/lti/certs.php"
    ///     enrich.opencast = "required"
    ///     mapping.username = 'lti.custom.username'
    ///     mapping.display_name = 'claims.name'
    ///     mapping.email = 'claims.?email'
    ///     mapping.user_role = 'opencast.user_role'
    ///     mapping.roles = 'opencast.roles'
    #[config(default = [])]
    pub(crate) platforms: Vec<LtiPlatform>,
}

impl LtiConfig {
    fn validate(&self) -> Result<()> {
        for (i, platform) in self.platforms.iter().enumerate() {
            let fields = [
                ("issuer", &platform.issuer),
                ("client_id", &platform.client_id),
            ];
            for (name, value) in fields {
                anyhow::ensure!(!value.is_empty(), "'{name}' of LTI platform {i} is empty");
            }
            if let Some(ids) = &platform.deployment_ids {
                anyhow::ensure!(
                    !ids.is_empty(),
                    "'deployment_ids' of LTI platform {i} is empty, which would reject all \
                        launches: remove it to allow all deployments",
                );
                anyhow::ensure!(
                    ids.iter().all(|id| !id.is_empty()),
                    "'deployment_ids' of LTI platform {i} contains an empty string",
                );
            }

            let is_duplicate = self.platforms[..i].iter().any(|other| {
                other.issuer == platform.issuer && other.client_id == platform.client_id
            });
            anyhow::ensure!(
                !is_duplicate,
                "multiple LTI platforms with issuer '{}' and client ID '{}'",
                platform.issuer,
                platform.client_id,
            );
        }

        Ok(())
    }

    /// Returns whether LTI is enabled, i.e. whether any platform is configured.
    pub(crate) fn is_enabled(&self) -> bool {
        !self.platforms.is_empty()
    }

    /// Returns the platform with the given issuer and client ID.
    ///
    /// The LMS is not required to send the client ID when initiating a login.
    /// In that case (`None`), the platform is looked up by issuer only, which
    /// only succeeds if exactly one platform with that issuer is configured.
    pub(crate) fn find_platform(
        &self,
        issuer: &str,
        client_id: Option<&str>,
    ) -> Option<&LtiPlatform> {
        let mut candidates = self.platforms.iter()
            .filter(|p| p.issuer == issuer)
            .filter(|p| client_id.is_none_or(|id| p.client_id == id));

        // With a client ID, there is at most one candidate (ensured by
        // `validate`). Without one, the issuer must not be ambiguous.
        let platform = candidates.next()?;
        candidates.next().is_none().then_some(platform)
    }
}

/// An LMS in which Tobira is registered as a tool.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LtiPlatform {
    /// Identifies the LMS. Compared as exact string to the `iss` claim.
    pub(crate) issuer: String,

    /// The ID the LMS assigned to Tobira.
    pub(crate) client_id: String,

    /// If set, only launches from these deployments of Tobira inside the LMS
    /// are accepted. If not set, all deployments of this registration (client
    /// ID) are.
    #[serde(default)]
    pub(crate) deployment_ids: Option<Vec<String>>,

    /// URL of the LMS the user is sent to when a login is initiated.
    #[serde(deserialize_with = "deserialize_secure_url")]
    pub(crate) auth_login_url: HttpUrl,

    /// URL of the JWKS of the LMS, used to verify tokens signed by the LMS.
    #[serde(deserialize_with = "deserialize_secure_url")]
    pub(crate) keyset_url: HttpUrl,

    pub(crate) mapping: Mapping,

    #[serde(default)]
    pub(crate) enrich: Enrich,
}

/// Deserializes a URL and makes sure it's secure (see
/// `HttpUrl::ensure_secure_no_fragment`). The fragment explicitly allowing
/// insecure URLs is not part of the returned URL.
fn deserialize_secure_url<'de, D>(deserializer: D) -> Result<HttpUrl, D::Error>
where
    D: Deserializer<'de>,
{
    let src = String::deserialize(deserializer)?;
    let url = HttpUrl::parse(&src).map_err(D::Error::custom)?;
    url.ensure_secure_no_fragment().map_err(D::Error::custom)?;

    let without_fragment = src.split_once('#').map_or(&*src, |(before, _)| before);
    HttpUrl::parse(without_fragment).map_err(D::Error::custom)
}


#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;


    fn platform_json(issuer: &str, client_id: &str) -> serde_json::Value {
        json!({
            "issuer": issuer,
            "client_id": client_id,
            "auth_login_url": "https://lms.example.org/auth",
            "keyset_url": "https://lms.example.org/jwks",
            "mapping": {
                "username": "lti.custom.username",
                "display_name": "claims.name",
                "user_role": "opencast.user_role",
                "roles": "opencast.roles",
            },
        })
    }

    fn config(platforms: &[(&str, &str)]) -> LtiConfig {
        let platforms = platforms.iter()
            .map(|(issuer, client_id)| {
                serde_json::from_value(platform_json(issuer, client_id)).unwrap()
            })
            .collect();
        LtiConfig { platforms }
    }

    #[test]
    fn enabled_iff_any_platform() {
        assert!(!config(&[]).is_enabled());
        assert!(config(&[("https://moodle.example.org", "a")]).is_enabled());
    }

    #[test]
    fn find_platform_with_client_id() {
        let config = config(&[
            ("https://moodle.example.org", "a"),
            ("https://moodle.example.org", "b"),
            ("https://canvas.example.org", "c"),
        ]);
        let find = |issuer, client_id| config.find_platform(issuer, Some(client_id))
            .map(|p| (&*p.issuer, &*p.client_id));

        assert_eq!(
            find("https://moodle.example.org", "b"),
            Some(("https://moodle.example.org", "b")),
        );
        assert_eq!(
            find("https://canvas.example.org", "c"),
            Some(("https://canvas.example.org", "c")),
        );
        assert_eq!(find("https://canvas.example.org", "a"), None);
        assert_eq!(find("https://unknown.example.org", "a"), None);

        // Issuers are compared exactly.
        assert_eq!(find("https://canvas.example.org/", "c"), None);
    }

    #[test]
    fn find_platform_without_client_id() {
        let config = config(&[
            ("https://moodle.example.org", "a"),
            ("https://moodle.example.org", "b"),
            ("https://canvas.example.org", "c"),
        ]);
        let find = |issuer| config.find_platform(issuer, None).map(|p| &*p.client_id);

        assert_eq!(find("https://canvas.example.org"), Some("c"));
        assert_eq!(find("https://unknown.example.org"), None);

        // Ambiguous: two platforms with that issuer.
        assert_eq!(find("https://moodle.example.org"), None);
    }

    #[test]
    fn validate() {
        assert!(config(&[]).validate().is_ok());
        assert!(config(&[
            ("https://moodle.example.org", "a"),
            ("https://moodle.example.org", "b"),
            ("https://canvas.example.org", "a"),
        ]).validate().is_ok());

        assert!(config(&[
            ("https://moodle.example.org", "a"),
            ("https://canvas.example.org", "c"),
            ("https://moodle.example.org", "a"),
        ]).validate().is_err());
        assert!(config(&[("", "a")]).validate().is_err());
        assert!(config(&[("https://moodle.example.org", "")]).validate().is_err());

        // `deployment_ids` is optional, but must not be empty if set.
        let with_deployments = |ids: &[&str]| {
            let mut config = config(&[("https://moodle.example.org", "a")]);
            config.platforms[0].deployment_ids
                = Some(ids.iter().map(|s| s.to_string()).collect());
            config
        };
        assert!(with_deployments(&["1", "2"]).validate().is_ok());
        assert!(with_deployments(&[]).validate().is_err());
        assert!(with_deployments(&["1", ""]).validate().is_err());
    }

    #[test]
    fn deserialize_platform() {
        let parse = |v| serde_json::from_value::<LtiPlatform>(v);
        let base = || platform_json("https://moodle.example.org", "a");

        let platform = parse(base()).unwrap();
        assert_eq!(platform.auth_login_url.as_str(), "https://lms.example.org/auth");
        assert!(platform.enrich.opencast.is_none());

        // `enrich` is optional, `mapping` is not.
        let mut v = base();
        v["enrich"] = json!({ "opencast": "required" });
        assert!(parse(v).unwrap().enrich.opencast.is_some());
        let mut v = base();
        v.as_object_mut().unwrap().remove("mapping");
        assert!(parse(v).is_err());

        // Unknown fields are rejected.
        let mut v = base();
        v["username_source"] = json!("custom");
        assert!(parse(v).is_err());
    }

    #[test]
    fn urls_have_to_be_secure() {
        let parse = |field: &str, url: &str| {
            let mut v = platform_json("https://moodle.example.org", "a");
            v[field] = json!(url);
            serde_json::from_value::<LtiPlatform>(v)
        };

        for field in ["auth_login_url", "keyset_url"] {
            assert!(parse(field, "http://localhost:8080/auth").is_ok());
            assert!(parse(field, "http://lms.example.org/auth").is_err());
            assert!(parse(field, "https://lms.example.org/auth#foo").is_err());
            assert!(parse(field, "lms.example.org/auth").is_err());
        }

        // The marker allowing insecure URLs is removed.
        let platform = parse("keyset_url", "http://lms.internal/jwks#allow-insecure").unwrap();
        assert_eq!(platform.keyset_url.as_str(), "http://lms.internal/jwks");
    }
}
