//! Configurable mapping from data provided by an auth source (e.g. OIDC
//! claims) to a Tobira user. Every field of the user is defined by one CEL
//! expression.
//!
//! This module knows nothing about specific auth sources: which variables the
//! expressions can use is up to the caller.

use std::{collections::HashSet, fmt, sync::{Arc, LazyLock}};

use cel::{extensions, objects::OptionalValue, Context, Env, Program, Value};
use serde::{Deserialize, Serialize};

use crate::prelude::*;
use super::UserData;


/// Name of the variable holding the result of the `username` expression. It is
/// available to all other expressions.
const USERNAME_VAR: &str = "username";

/// The CEL environment all expressions are compiled and evaluated with.
///
/// Everything enabled here is public API of Tobira, as admins use it in their
/// configuration. So only ever add things!
static ENV: LazyLock<Arc<Env>> = LazyLock::new(|| {
    // This already includes the syntax and functions for optional values,
    // e.g. `claims.?email`.
    let mut env = Env::stdlib();

    let extensions = [
        extensions::bindings,
        extensions::encoders,
        extensions::lists,
        extensions::math,
        extensions::sets,
        extensions::strings,
    ];
    for extension in extensions {
        env.add_extension(extension).expect("failed to add CEL extension");
    }

    Arc::new(env)
});


/// A compiled CEL expression.
#[derive(Clone)]
pub(crate) struct CelExpr(Arc<CelExprInner>);

struct CelExprInner {
    source: String,
    program: Program,
}

impl CelExpr {
    pub(crate) fn compile(source: &str) -> Result<Self> {
        let program = ENV.compile(source)
            .map_err(|e| anyhow!("invalid CEL expression:\n{e}"))?;

        Ok(Self(Arc::new(CelExprInner { source: source.to_owned(), program })))
    }

    fn eval(&self, variables: &Variables) -> Result<Value> {
        self.0.program.execute(&variables.0).map_err(|e| anyhow!("{e}"))
    }
}

impl fmt::Debug for CelExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CelExpr({:?})", self.0.source)
    }
}

impl<'de> Deserialize<'de> for CelExpr {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let source = String::deserialize(deserializer)?;
        Self::compile(&source).map_err(|e| serde::de::Error::custom(format!("{e:#}")))
    }
}


/// Variables that expressions can use.
pub(crate) struct Variables(Context<'static, 'static>);

impl Variables {
    pub(crate) fn new() -> Self {
        Self(Context::with_env(ENV.clone()))
    }

    pub(crate) fn add(&mut self, name: &str, value: impl Serialize) -> Result<()> {
        self.0.add_variable(name, value)
            .map_err(|e| anyhow!("failed to convert variable '{name}' to CEL value: {e}"))
    }
}


/// Defines how to build a user from the data an auth source provides. One
/// expression per field of the user.
///
/// This is part of the configuration: it's deserialized as is.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Mapping {
    pub(crate) username: CelExpr,
    pub(crate) display_name: CelExpr,
    pub(crate) email: Option<CelExpr>,
    pub(crate) user_role: CelExpr,
    pub(crate) roles: CelExpr,
    pub(crate) user_realm_handle: Option<CelExpr>,
}

impl Mapping {
    /// Evaluates only the `username` expression. Has to be called before
    /// `eval_rest`. Between the two calls, more variables can be added, e.g.
    /// ones that depend on the username.
    pub(crate) fn eval_username(&self, variables: &Variables) -> Result<String> {
        eval_field("username", || required_string(self.username.eval(variables)?))
    }

    /// Evaluates all fields except `username`. The given username (which
    /// should be the result of `eval_username`) is available to the
    /// expressions as variable `username`.
    ///
    /// This only makes sure all values have the correct type and that values
    /// exist for required fields: the returned data still has to be validated
    /// via `User::from_data`.
    pub(crate) fn eval_rest(&self, username: String, mut variables: Variables) -> Result<UserData> {
        variables.add(USERNAME_VAR, &username)?;

        let eval_optional = |field, expr: &Option<CelExpr>| {
            let Some(expr) = expr else { return Ok(None) };
            eval_field(field, || optional_string(expr.eval(&variables)?))
        };

        Ok(UserData {
            username,
            display_name: eval_field("display_name", || {
                required_string(self.display_name.eval(&variables)?)
            })?,
            email: eval_optional("email", &self.email)?,
            user_role: eval_field("user_role", || {
                required_string(self.user_role.eval(&variables)?)
            })?,
            roles: eval_field("roles", || string_set(self.roles.eval(&variables)?))?,
            user_realm_handle: eval_optional("user_realm_handle", &self.user_realm_handle)?,
        })
    }
}


/// Runs `f` and adds the field name to its error.
fn eval_field<T>(field: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    f().with_context(|| format!("failed to evaluate mapping for '{field}'"))
}

/// Converts a CEL value into an `Option`: `None` for `null` and for an empty
/// CEL `optional`, `Some` for everything else.
fn cel_to_option(mut value: Value) -> Option<Value> {
    loop {
        match value {
            Value::Null => return None,
            Value::Opaque(_) => match <&OptionalValue>::try_from(&value) {
                Ok(optional) => value = optional.value()?.clone(),
                Err(_) => return Some(value),
            },
            other => return Some(other),
        }
    }
}

/// For optional fields: no value and empty strings are treated as `None`.
fn optional_string(value: Value) -> Result<Option<String>> {
    match cel_to_option(value) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(Arc::unwrap_or_clone(s)).filter(|s| !s.is_empty())),
        Some(other) => bail!("expected string, but got {}", other.type_of()),
    }
}

/// For required fields: no value and empty strings are errors.
fn required_string(value: Value) -> Result<String> {
    match cel_to_option(value) {
        None => bail!("expected string, but got no value"),
        Some(Value::String(s)) if s.is_empty() => bail!("got empty string"),
        Some(Value::String(s)) => Ok(Arc::unwrap_or_clone(s)),
        Some(other) => bail!("expected string, but got {}", other.type_of()),
    }
}

fn string_set(value: Value) -> Result<HashSet<String>> {
    let list = match cel_to_option(value) {
        None => bail!("expected list of strings, but got no value"),
        Some(Value::List(list)) => list,
        Some(other) => bail!("expected list of strings, but got {}", other.type_of()),
    };

    list.iter()
        .map(|item| match item {
            Value::String(s) if s.is_empty() => bail!("list contains empty string"),
            Value::String(s) => Ok(String::clone(s)),
            other => bail!("expected list of strings, but list contains {}", other.type_of()),
        })
        .collect()
}


#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Mapping similar to the defaults for OIDC.
    fn mapping() -> Mapping {
        Mapping {
            username: expr("claims.preferred_username"),
            display_name: expr("claims.name"),
            email: Some(expr("claims.?email")),
            user_role: expr(r#""ROLE_USER_" + username.upperAscii()"#),
            roles: expr("[]"),
            user_realm_handle: None,
        }
    }

    fn expr(source: &str) -> CelExpr {
        CelExpr::compile(source).unwrap()
    }

    fn eval(mapping: &Mapping, claims: serde_json::Value) -> Result<UserData> {
        let mut variables = Variables::new();
        variables.add("claims", claims)?;
        let username = mapping.eval_username(&variables)?;
        mapping.eval_rest(username, variables)
    }

    /// Evaluates the mapping and returns the full error message on failure.
    fn eval_err(mapping: &Mapping, claims: serde_json::Value) -> String {
        format!("{:#}", eval(mapping, claims).unwrap_err())
    }

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn full_claims() -> serde_json::Value {
        json!({
            "preferred_username": "peter",
            "name": "Peter Lustig",
            "email": "peter@example.org",
            "groups": ["staff", "oc-admins", "oc-editors"],
        })
    }

    #[test]
    fn simple() {
        let user = eval(&mapping(), full_claims()).unwrap();
        assert_eq!(user.username, "peter");
        assert_eq!(user.display_name, "Peter Lustig");
        assert_eq!(user.email.as_deref(), Some("peter@example.org"));
        assert_eq!(user.user_role, "ROLE_USER_PETER");
        assert_eq!(user.roles, set(&[]));
        assert_eq!(user.user_realm_handle, None);
    }

    #[test]
    fn optional_fields() {
        // Missing and `null` and empty strings are all "no value".
        for claims in [
            json!({ "preferred_username": "peter", "name": "Peter" }),
            json!({ "preferred_username": "peter", "name": "Peter", "email": null }),
            json!({ "preferred_username": "peter", "name": "Peter", "email": "" }),
        ] {
            assert_eq!(eval(&mapping(), claims).unwrap().email, None);
        }

        // Without optional access, a missing claim is an error
        let m = Mapping { email: Some(expr("claims.email")), ..mapping() };
        let err = eval_err(&m, json!({ "preferred_username": "peter", "name": "Peter" }));
        assert!(err.contains("'email'") && err.contains("No such key"), "{err}");

        let m = Mapping { email: None, user_realm_handle: Some(expr("username")), ..mapping() };
        let user = eval(&m, full_claims()).unwrap();
        assert_eq!(user.email, None);
        assert_eq!(user.user_realm_handle.as_deref(), Some("peter"));

        let m = Mapping { email: Some(expr("42")), ..mapping() };
        let err = eval_err(&m, full_claims());
        assert!(err.contains("'email'") && err.contains("expected string"), "{err}");
    }

    #[test]
    fn required_fields() {
        let err = eval_err(&mapping(), json!({ "name": "Peter" }));
        assert!(err.contains("'username'") && err.contains("No such key"), "{err}");

        let err = eval_err(&mapping(), json!({ "preferred_username": "peter" }));
        assert!(err.contains("'display_name'") && err.contains("No such key"), "{err}");

        let err = eval_err(&mapping(), json!({ "preferred_username": "", "name": "Peter" }));
        assert!(err.contains("'username'") && err.contains("empty string"), "{err}");

        let err = eval_err(&mapping(), json!({ "preferred_username": 3, "name": "Peter" }));
        assert!(err.contains("'username'") && err.contains("expected string"), "{err}");

        let err = eval_err(&mapping(), json!({ "preferred_username": "peter", "name": null }));
        assert!(err.contains("'display_name'") && err.contains("no value"), "{err}");

        // Optional values are unwrapped, but still need to contain a value.
        let m = Mapping { display_name: expr("claims.?name"), ..mapping() };
        assert_eq!(eval(&m, full_claims()).unwrap().display_name, "Peter Lustig");
        let err = eval_err(&m, json!({ "preferred_username": "peter" }));
        assert!(err.contains("'display_name'") && err.contains("no value"), "{err}");

        let m = Mapping { display_name: expr("claims.?name.orValue(username)"), ..mapping() };
        let user = eval(&m, json!({ "preferred_username": "peter" })).unwrap();
        assert_eq!(user.display_name, "peter");
    }

    #[test]
    fn roles() {
        let m = Mapping {
            roles: expr(r#"
                claims.groups
                    .filter(g, g.startsWith("oc-"))
                    .map(g, "ROLE_" + g.substring(3).upperAscii())
                + (claims.groups.exists(g, g == "staff") ? ["ROLE_STAFF"] : [])
                + (claims.groups.exists(g, g == "student") ? ["ROLE_STUDENT"] : [])
            "#),
            ..mapping()
        };
        let user = eval(&m, full_claims()).unwrap();
        assert_eq!(user.roles, set(&["ROLE_ADMINS", "ROLE_EDITORS", "ROLE_STAFF"]));

        for (source, expected_error) in [
            (r#""ROLE_FOO""#, "expected list of strings, but got string"),
            ("claims.?nope", "expected list of strings, but got no value"),
            ("[1]", "list contains int"),
            ("[claims.name, null]", "list contains null"),
            (r#"["ROLE_FOO", ""]"#, "list contains empty string"),
        ] {
            let m = Mapping { roles: expr(source), ..mapping() };
            let err = eval_err(&m, full_claims());
            assert!(err.contains("'roles'") && err.contains(expected_error), "{err}");
        }
    }

    #[test]
    fn extensions() {
        for (source, expected) in [
            // Standard library
            (r#"claims.groups.exists(g, g.matches("^oc-.*s$")) ? ["a"] : []"#, &["a"][..]),
            (r#"has(claims.name) && !has(claims.nope) ? ["a"] : []"#, &["a"]),
            // Bindings
            (r#"cel.bind(g, claims.groups, g.filter(x, x == "staff"))"#, &["staff"]),
            // Encoders
            (r#"[string(base64.decode("VG9iaXJh"))]"#, &["Tobira"]),
            // Lists
            (r#"(claims.groups + ["staff"]).distinct().slice(0, 1)"#, &["staff"]),
            (r#"[["a"], ["b"]].flatten()"#, &["a", "b"]),
            // Math
            (r#"[string(math.greatest(1, 3))]"#, &["3"]),
            // Sets
            (r#"sets.intersects(claims.groups, ["staff", "x"]) ? ["a"] : []"#, &["a"]),
            // Strings
            (r#"claims.email.split("@")"#, &["peter", "example.org"]),
            (r#"[claims.name.lowerAscii().replace(" ", "_")]"#, &["peter_lustig"]),
            (r#"["%s-%d".format([username, 3])]"#, &["peter-3"]),
            (r#"[["a", "b"].join(",")]"#, &["a,b"]),
        ] {
            let m = Mapping { roles: expr(source), ..mapping() };
            let user = eval(&m, full_claims())
                .unwrap_or_else(|e| panic!("failed to evaluate '{source}': {e:#}"));
            assert_eq!(user.roles, set(expected), "wrong result for '{source}'");
        }
    }

    #[test]
    fn additional_variables() {
        let m = Mapping {
            roles: expr("opencast.roles + [username]"),
            ..mapping()
        };

        let mut variables = Variables::new();
        variables.add("claims", full_claims()).unwrap();
        let username = m.eval_username(&variables).unwrap();
        assert_eq!(username, "peter");
        variables.add("opencast", json!({ "roles": ["ROLE_FOO"] })).unwrap();
        let user = m.eval_rest(username, variables).unwrap();
        assert_eq!(user.roles, set(&["ROLE_FOO", "peter"]));

        // Without that variable, evaluation fails.
        let err = eval_err(&m, full_claims());
        assert!(err.contains("'roles'") && err.contains("opencast"), "{err}");
    }

    #[test]
    fn compile_errors() {
        let err = |source| format!("{:#}", CelExpr::compile(source).unwrap_err());

        assert!(err("claims.").contains("invalid CEL expression:\nERROR: <input>:1:8:"));
        assert!(err("").contains("invalid CEL expression"));
    }

    /// There is no type checker, so the following is only noticed when
    /// evaluating.
    #[test]
    fn evaluation_errors() {
        for (source, expected_error) in [
            ("clams.groups", "Undeclared reference to 'clams'"),
            ("[claims.name.lowerAsci()]", "lowerAsci"),
            ("[claims.name + 1]", "Unsupported binary operator"),
            // Things we deliberately don't enable.
            (r#"[string(timestamp("2026-01-01T00:00:00Z"))]"#, "timestamp"),
            (r#"isIP("127.0.0.1") ? [] : []"#, "isIP"),
        ] {
            let m = Mapping { roles: expr(source), ..mapping() };
            let err = eval_err(&m, full_claims());
            assert!(err.contains("'roles'") && err.contains(expected_error), "{err}");
        }

        // `username` cannot be used to define itself.
        let m = Mapping { username: expr("username"), ..mapping() };
        let err = eval_err(&m, full_claims());
        assert!(err.contains("'username'") && err.contains("Undeclared reference"), "{err}");
    }

    #[test]
    fn deserialize() {
        let expr: CelExpr = serde_json::from_value(json!("claims.name")).unwrap();
        assert_eq!(format!("{expr:?}"), r#"CelExpr("claims.name")"#);

        let err = serde_json::from_value::<CelExpr>(json!("claims.")).unwrap_err();
        assert!(err.to_string().contains("invalid CEL expression"), "{err}");
    }
}
