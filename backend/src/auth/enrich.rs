//! "Enrichers": additional data sources that are queried during login. Their
//! data is made available to the mapping as variables.
//!
//! Enrichers only ever get the username as input. That's why the `username`
//! expression of the mapping has to be evaluated before running them.
//!
//! This module knows nothing about specific auth sources or the mapping.

use serde::{Deserialize, Serialize};

use crate::{http::Context, prelude::*, sync::client::InfoMeResponse};
use super::{mapping::Variables, opencast, ResolveUserError};


/// Name of the variable holding the data from Opencast.
const OPENCAST_VAR: &str = "opencast";


/// Defines which enrichers are used. By default: none.
///
/// This is part of the configuration: it's deserialized as is.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Enrich {
    /// Whether to ask Opencast about the user.
    pub(crate) opencast: Option<Lookup>,
}

/// What happens if an enricher does not know the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Lookup {
    /// The login is rejected.
    Required,

    /// The login continues: the enricher's variable then contains no data.
    Optional,
}

impl Enrich {
    /// Runs all configured enrichers for the user with the given username.
    /// Each one adds its data as one variable to `variables`.
    ///
    /// Never returns `ResolveUserError::Mapping`.
    pub(crate) async fn run(
        &self,
        username: &str,
        variables: &mut Variables,
        ctx: &Context,
    ) -> Result<(), ResolveUserError> {
        if let Some(lookup) = self.opencast {
            let info = opencast::lookup_user(username, ctx).await
                .context("could not look up user in Opencast")
                .map_err(ResolveUserError::EnricherFailed)?;
            if info.is_none() && lookup == Lookup::Required {
                debug!(username, "User is not known to Opencast, but 'enrich.opencast' is required");
                return Err(ResolveUserError::UnknownToEnricher);
            }
            variables.add(OPENCAST_VAR, OpencastVar::from(info))
                .map_err(ResolveUserError::EnricherFailed)?;
        }

        Ok(())
    }
}


/// The value of the `opencast` variable. This is public API of Tobira, as
/// admins use it in their configuration. So only ever add fields!
///
/// For users unknown to Opencast, `roles` is empty and all other fields do not
/// exist.
#[derive(Debug, Serialize)]
struct OpencastVar {
    roles: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
}

impl From<Option<InfoMeResponse>> for OpencastVar {
    fn from(info: Option<InfoMeResponse>) -> Self {
        match info {
            None => Self { roles: vec![], user_role: None, name: None, email: None },
            Some(info) => Self {
                roles: info.roles,
                user_role: Some(info.user_role),
                name: Some(info.user.name),
                email: info.user.email,
            },
        }
    }
}


#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::auth::{mapping::Mapping, UserData};
    use super::*;


    fn info() -> InfoMeResponse {
        serde_json::from_value(json!({
            "roles": ["ROLE_USER_PETER", "ROLE_STAFF"],
            "userRole": "ROLE_USER_PETER",
            "user": { "name": "Peter Lustig", "username": "peter", "email": "peter@example.org" },
        })).unwrap()
    }

    /// Evaluates the mapping like `resolve_user` does, but with the given
    /// answer from Opencast.
    fn eval(mapping: serde_json::Value, info: Option<InfoMeResponse>) -> Result<UserData> {
        let mapping: Mapping = serde_json::from_value(mapping).unwrap();
        let mut variables = Variables::new();
        variables.add("claims", json!({ "sub": "peter" }))?;
        let username = mapping.eval_username(&variables)?;
        variables.add(OPENCAST_VAR, OpencastVar::from(info))?;
        mapping.eval_rest(username, variables)
    }

    #[test]
    fn known_user() {
        let user = eval(json!({
            "username": "claims.sub",
            "display_name": "opencast.name",
            "email": "opencast.?email",
            "user_role": "opencast.user_role",
            "roles": "opencast.roles",
        }), Some(info())).unwrap();
        assert_eq!(user.display_name, "Peter Lustig");
        assert_eq!(user.email.as_deref(), Some("peter@example.org"));
        assert_eq!(user.user_role, "ROLE_USER_PETER");
        assert_eq!(user.roles.len(), 2);

        // Opencast might not know the email address.
        let mut no_email = info();
        no_email.user.email = None;
        let user = eval(json!({
            "username": "claims.sub",
            "display_name": "opencast.name",
            "email": "opencast.?email",
            "user_role": "opencast.user_role",
            "roles": "opencast.roles",
        }), Some(no_email)).unwrap();
        assert_eq!(user.email, None);
    }

    #[test]
    fn unknown_user() {
        let user = eval(json!({
            "username": "claims.sub",
            "display_name": "opencast.?name.orValue(username)",
            "email": "opencast.?email",
            "user_role": r#"has(opencast.user_role) ? opencast.user_role : "ROLE_USER_X""#,
            "roles": r#"opencast.roles + ["ROLE_FOO"]"#,
        }), None).unwrap();
        assert_eq!(user.display_name, "peter");
        assert_eq!(user.email, None);
        assert_eq!(user.user_role, "ROLE_USER_X");
        assert_eq!(user.roles.into_iter().collect::<Vec<_>>(), ["ROLE_FOO"]);

        // Without handling the missing fields, the mapping fails.
        let err = eval(json!({
            "username": "claims.sub",
            "display_name": "opencast.name",
            "user_role": "opencast.user_role",
            "roles": "opencast.roles",
        }), None).unwrap_err();
        assert!(format!("{err:#}").contains("'display_name'"), "{err:#}");
    }

    #[test]
    fn deserialize() {
        let enrich = |v| serde_json::from_value::<Enrich>(v);

        assert_eq!(enrich(json!({})).unwrap().opencast, None);
        assert_eq!(enrich(json!({ "opencast": "required" })).unwrap().opencast, Some(Lookup::Required));
        assert_eq!(enrich(json!({ "opencast": "optional" })).unwrap().opencast, Some(Lookup::Optional));
        assert!(enrich(json!({ "opencast": true })).is_err());
        assert!(enrich(json!({ "opencast": "required", "ldap": "required" })).is_err());
    }
}
