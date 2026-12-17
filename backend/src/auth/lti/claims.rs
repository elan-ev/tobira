//! Dealing with the claims of ID tokens sent by the LMS.

use jwtea::RawJwt;
use serde::{Deserialize, Serialize};

use crate::{auth::{mapping::Variables, token::MaybeArray}, prelude::*};
use super::config::LtiPlatform;


pub(super) type JsonMap = serde_json::Map<String, serde_json::Value>;

/// Prefix of the names of all claims defined by the LTI core specification.
const LTI_CLAIM_PREFIX: &str = "https://purl.imsglobal.org/spec/lti/claim/";

/// Name of the claim telling us where the user wants to go.
pub(super) const TARGET_LINK_URI: &str
    = "https://purl.imsglobal.org/spec/lti/claim/target_link_uri";


/// Returns the variables that are available to the mapping of a platform,
/// given all claims of a verified ID token sent by that platform:
///
/// - `claims`: all claims as they are.
/// - `lti`: only the LTI specific claims, with `LTI_CLAIM_PREFIX` removed from
///   their names.
///
/// These are public API of Tobira, as admins use them in their configuration.
pub(super) fn mapping_variables(claims: &JsonMap) -> Result<Variables> {
    let mut variables = Variables::new();
    variables.add("claims", claims)?;
    variables.add("lti", lti_claims(claims))?;
    Ok(variables)
}

/// Returns all claims whose name starts with `LTI_CLAIM_PREFIX`, with that
/// prefix removed. Only top level names are changed.
fn lti_claims(claims: &JsonMap) -> JsonMap {
    claims.iter()
        .filter_map(|(name, value)| {
            let short = name.strip_prefix(LTI_CLAIM_PREFIX)?;
            Some((short.to_owned(), value.clone()))
        })
        .collect()
}


/// The claims of an ID token that are not verified yet and thus cannot be
/// trusted. Only used to find out which platform claims to have sent a token,
/// in order to then verify the token with the keys of that platform.
#[derive(Debug, Deserialize)]
pub(super) struct UnverifiedClaims {
    pub(super) iss: String,
    pub(super) aud: MaybeArray<String>,
}

impl UnverifiedClaims {
    pub(super) fn of(token: &RawJwt<&str>) -> Result<Self> {
        let payload = token.dangerously_unchecked_decode_payload()?;
        serde_json::from_str(&payload).context("'iss' or 'aud' missing or invalid")
    }
}

/// Verifies the given ID token: its signature with `keys` and that it is a
/// valid LTI message from `platform` that answers the login we initiated with
/// `nonce`. Returns all claims of the token.
pub(super) async fn verify(
    token: &RawJwt<&str>,
    keys: &[jwtea::VerifyingKey],
    platform: &LtiPlatform,
    nonce: &str,
) -> Result<JsonMap> {
    let validator = IdTokenValidator {
        basic: jwtea::BasicValidator::default(),
        platform,
        nonce,
    };
    let payload = token.decode::<(), IdTokenPayload, _>(
        keys,
        &validator,
        |_header, payload| payload,
    ).await?;

    // Convert all claims back into a JSON object, as that's what we need
    // later. Serializing this always results in an object.
    let serde_json::Value::Object(claims) = serde_json::to_value(&payload)? else {
        unreachable!("ID token payload did not serialize as object");
    };
    Ok(claims)
}

/// The claims of the ID token. The ones we need for validation are explicit
/// fields, all others end up in `rest`. Serializing this results in the
/// original set of claims again.
///
/// See https://www.imsglobal.org/spec/security/v1p0/#id-token and
/// https://www.imsglobal.org/spec/lti/v1p3/#required-message-claims
#[derive(Debug, Deserialize, Serialize)]
struct IdTokenPayload {
    iss: String,
    aud: MaybeArray<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    azp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nonce: Option<String>,

    #[serde(
        rename = "https://purl.imsglobal.org/spec/lti/claim/deployment_id",
        skip_serializing_if = "Option::is_none",
    )]
    deployment_id: Option<String>,
    #[serde(
        rename = "https://purl.imsglobal.org/spec/lti/claim/message_type",
        skip_serializing_if = "Option::is_none",
    )]
    message_type: Option<String>,
    #[serde(
        rename = "https://purl.imsglobal.org/spec/lti/claim/version",
        skip_serializing_if = "Option::is_none",
    )]
    version: Option<String>,

    #[serde(flatten)]
    rest: JsonMap,
}

/// The only kind of LTI message we understand so far: a user following a link
/// to Tobira inside the LMS.
const MESSAGE_TYPE: &str = "LtiResourceLinkRequest";

/// The LTI version we support.
const VERSION: &str = "1.3.0";

struct IdTokenValidator<'a> {
    basic: jwtea::BasicValidator,
    platform: &'a LtiPlatform,

    /// The nonce we sent to the LMS when the login was initiated.
    nonce: &'a str,
}

impl<H> jwtea::Validator<H, IdTokenPayload> for IdTokenValidator<'_> {
    /// Checks the claims as demanded by the specifications. For the ones of
    /// the ID token itself (`iss`, `aud`, `azp`, `nonce`, expiration), see:
    /// https://www.imsglobal.org/spec/security/v1p0/#authentication-response-validation
    ///
    /// For the LTI specific ones (deployment ID, message type, version), see:
    /// https://www.imsglobal.org/spec/lti/v1p3/#required-message-claims
    fn validate(
        &self,
        header: &jwtea::Header<H>,
        payload: &jwtea::Payload<IdTokenPayload>,
    ) -> Result<(), jwtea::Error> {
        let err = |msg: &str| Err(jwtea::Error::ValidationError(msg.into()));

        self.basic.validate(header, payload)?;
        let claims = &payload.extra_fields;
        let client_id = &self.platform.client_id;
        if claims.iss != self.platform.issuer {
            return err("'iss' does not match issuer of platform");
        }
        if !claims.aud.as_slice().iter().any(|aud| aud == client_id) {
            return err("'aud' does not match client ID");
        }
        if claims.azp.as_ref().is_some_and(|azp| azp != client_id) {
            return err("'azp' does not match client ID");
        }
        if claims.nonce.as_deref() != Some(self.nonce) {
            return err("'nonce' is missing or does not match");
        }
        // The LMS always has to send it. But the spec does not demand checking
        // its value, so that's optional.
        let Some(deployment_id) = &claims.deployment_id else {
            return err("deployment ID is missing");
        };
        let allowed = self.platform.deployment_ids.as_ref()
            .is_none_or(|allowed| allowed.contains(deployment_id));
        if !allowed {
            return err("deployment ID is not one of the configured ones");
        }
        if claims.message_type.as_deref() != Some(MESSAGE_TYPE) {
            return err("message type is missing or not supported");
        }
        if claims.version.as_deref() != Some(VERSION) {
            return err("LTI version is missing or not supported");
        }
        Ok(())
    }
}


#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn platform() -> LtiPlatform {
        serde_json::from_value(json!({
            "issuer": "https://moodle.example.org",
            "client_id": "AbCd1234",
            "deployment_ids": ["1", "2"],
            "auth_login_url": "https://moodle.example.org/mod/lti/auth.php",
            "keyset_url": "https://moodle.example.org/mod/lti/certs.php",
            "mapping": {
                "username": "lti.ext.user_username",
                "display_name": "claims.name",
                "user_role": "opencast.user_role",
                "roles": "opencast.roles",
            },
        })).unwrap()
    }

    /// Validates the claims from `claims()`, with an expiration date added and
    /// then modified by `change`.
    fn validate(change: impl FnOnce(&mut JsonMap)) -> Result<(), jwtea::Error> {
        validate_for(&platform(), change)
    }

    fn validate_for(
        platform: &LtiPlatform,
        change: impl FnOnce(&mut JsonMap),
    ) -> Result<(), jwtea::Error> {
        use jwtea::Validator as _;

        let mut claims = claims();
        claims.insert("exp".into(), json!(jwtea::NumericDate::now().0 + 60));
        change(&mut claims);
        let payload: jwtea::Payload<IdTokenPayload>
            = serde_json::from_value(claims.into()).expect("required claims missing");
        let header = jwtea::Header {
            typ: None,
            alg: jwtea::Alg::RS256,
            kid: None,
            extra_fields: (),
        };

        let validator = IdTokenValidator {
            basic: jwtea::BasicValidator::default(),
            platform,
            nonce: "abc",
        };
        validator.validate(&header, &payload)
    }

    const PREFIX: &str = LTI_CLAIM_PREFIX;

    #[test]
    fn validate_id_token() {
        assert!(validate(|_| {}).is_ok());

        // `aud` can be an array, `azp` is optional but checked if present.
        assert!(validate(|c| { c.insert("aud".into(), json!(["other", "AbCd1234"])); }).is_ok());
        assert!(validate(|c| { c.insert("azp".into(), json!("AbCd1234")); }).is_ok());
        assert!(validate(|c| { c.insert("azp".into(), json!("other")); }).is_err());

        // All configured deployments are accepted.
        let deployment = format!("{PREFIX}deployment_id");
        assert!(validate(|c| { c.insert(deployment.clone(), json!("2")); }).is_ok());
        assert!(validate(|c| { c.insert(deployment.clone(), json!("3")); }).is_err());

        // Without configured deployments, any deployment ID is accepted. But it
        // still has to exist.
        let mut any_deployment = platform();
        any_deployment.deployment_ids = None;
        let validate_any = |change: fn(&mut JsonMap)| validate_for(&any_deployment, change);
        assert!(validate_any(|c| { c.insert(format!("{PREFIX}deployment_id"), json!("3")); }).is_ok());
        assert!(validate_any(|c| { c.remove(&format!("{PREFIX}deployment_id")); }).is_err());

        // Anonymous launches have no `sub`. That's fine for us.
        assert!(validate(|c| { c.remove("sub"); }).is_ok());

        // Changing or removing any of these makes the token invalid.
        let checked = [
            "iss".to_owned(),
            "aud".to_owned(),
            "nonce".to_owned(),
            format!("{PREFIX}deployment_id"),
            format!("{PREFIX}message_type"),
            format!("{PREFIX}version"),
        ];
        for name in checked {
            assert!(validate(|c| { c.insert(name.clone(), json!("wrong")); }).is_err(), "{name}");
            if name != "iss" && name != "aud" {
                assert!(validate(|c| { c.remove(&name); }).is_err(), "{name} removed");
            }
        }

        // Expired or without expiration date.
        assert!(validate(|c| { c.insert("exp".into(), json!(1_000_000_000)); }).is_err());
        assert!(validate(|c| { c.remove("exp"); }).is_err());
    }

    #[test]
    fn id_token_payload_roundtrip() {
        let mut claims = claims();
        claims.insert("exp".into(), json!(1761837241));
        claims.insert("iat".into(), json!(1761830000));
        let json = serde_json::Value::from(claims);

        let payload: jwtea::Payload<IdTokenPayload> = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(&payload).unwrap(), json);
    }

    #[test]
    fn unverified_claims() {
        // Header and signature are irrelevant here.
        let token = |payload: serde_json::Value| {
            format!("e30.{}.sig", crate::util::base64url(payload.to_string()))
        };

        let raw = token(claims().into());
        let claims = UnverifiedClaims::of(&RawJwt::new(&*raw).unwrap()).unwrap();
        assert_eq!(claims.iss, "https://moodle.example.org");
        assert_eq!(claims.aud.as_slice(), ["AbCd1234"]);

        let raw = token(json!({ "iss": "foo" }));
        assert!(UnverifiedClaims::of(&RawJwt::new(&*raw).unwrap()).is_err());
    }


    /// Roughly what Moodle sends, shortened.
    fn claims() -> JsonMap {
        let json = json!({
            "iss": "https://moodle.example.org",
            "aud": "AbCd1234",
            "sub": "17",
            "nonce": "abc",
            "name": "Peter Lustig",
            "email": "peter@example.org",
            "https://purl.imsglobal.org/spec/lti/claim/message_type": "LtiResourceLinkRequest",
            "https://purl.imsglobal.org/spec/lti/claim/version": "1.3.0",
            "https://purl.imsglobal.org/spec/lti/claim/deployment_id": "1",
            "https://purl.imsglobal.org/spec/lti/claim/roles": [
                "http://purl.imsglobal.org/vocab/lis/v2/membership#Learner",
            ],
            "https://purl.imsglobal.org/spec/lti/claim/context": {
                "id": "42",
                "label": "CS101",
                "type": ["CourseSection"],
            },
            "https://purl.imsglobal.org/spec/lti/claim/custom": { "foo": "bar" },
            "https://purl.imsglobal.org/spec/lti/claim/ext": { "user_username": "peter" },
            "https://purl.imsglobal.org/spec/lti-ags/claim/endpoint": {
                "scope": ["https://purl.imsglobal.org/spec/lti-ags/scope/score"],
            },
        });
        let serde_json::Value::Object(map) = json else { unreachable!() };
        map
    }

    #[test]
    fn lti_claims_prefix_removed() {
        let lti = lti_claims(&claims());

        let mut names = lti.keys().map(|s| s.as_str()).collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, [
            "context", "custom", "deployment_id", "ext", "message_type", "roles", "version",
        ]);

        // Values are untouched, including nested names.
        assert_eq!(lti["deployment_id"], json!("1"));
        assert_eq!(lti["context"], json!({ "id": "42", "label": "CS101", "type": ["CourseSection"] }));
        assert_eq!(lti["roles"], json!(["http://purl.imsglobal.org/vocab/lis/v2/membership#Learner"]));
    }
}
