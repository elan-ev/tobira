use std::{collections::HashSet, fmt};

use super::{AuthConfig, ROLE_ANONYMOUS, ROLE_USER};


/// Data about a user (validated/normalized)
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct User {
    pub(crate) username: String,
    pub(crate) display_name: String,
    pub(crate) email: Option<String>,
    pub(crate) roles: HashSet<String>,
    pub(crate) user_role: String,
    pub(crate) user_realm_handle: Option<String>,

    /// Prevents creating a `User` via struct literal outside of this module.
    _priv: (),
}

/// Raw user data that was not validated yet.
#[derive(Debug, Clone)]
pub(crate) struct UserData {
    pub(crate) username: String,
    pub(crate) display_name: String,
    pub(crate) email: Option<String>,
    pub(crate) roles: HashSet<String>,
    pub(crate) user_role: String,
    pub(crate) user_realm_handle: Option<String>,
}

/// Reason why `User::from_data` rejected the user data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InvalidUser {
    EmptyString,
    UserRolePrefix,
}

impl fmt::Display for InvalidUser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyString => f.write_str("at least one value is an empty string"),
            Self::UserRolePrefix => f.write_str(
                "user role does not start with a configured user role prefix",
            ),
        }
    }
}

impl User {
    /// Validates and normalizes raw user data.
    ///
    /// This makes sure `roles` also contains the user role, `ROLE_ANONYMOUS`
    /// and `ROLE_USER`.
    pub(crate) fn from_data(data: UserData, config: &AuthConfig) -> Result<Self, InvalidUser> {
        let any_empty = data.username.is_empty() || data.display_name.is_empty()
            || data.user_role.is_empty() || data.roles.contains("")
            || data.user_realm_handle.as_ref().is_some_and(|s| s.is_empty());
        if any_empty {
            return Err(InvalidUser::EmptyString);
        }
        if !config.is_user_role(&data.user_role) {
            return Err(InvalidUser::UserRolePrefix);
        }

        let mut out = Self::from_data_unchecked(data);
        out.roles.insert(out.user_role.clone());
        Ok(out)
    }

    /// Creates a user without checking anything. Only use this for data that
    /// was validated before, e.g. data loaded from Tobira's own DB.
    ///
    /// The only thing this does is making sure that `roles` contains
    /// `ROLE_ANONYMOUS` and `ROLE_USER`.
    pub(crate) fn from_data_unchecked(data: UserData) -> Self {
        let UserData { username, display_name, email, roles, user_role, user_realm_handle } = data;
        let mut out = Self {
            username, display_name, email, roles, user_role, user_realm_handle, _priv: (),
        };
        out.add_default_roles();
        out
    }

    /// Makes sure this user has the roles `ROLE_ANONYMOUS` and `ROLE_USER`.
    fn add_default_roles(&mut self) {
        // The conditionals are to prevent heap allocations when unnecessary.
        if !self.roles.contains(ROLE_ANONYMOUS) {
            self.roles.insert(ROLE_ANONYMOUS.into());
        }
        if !self.roles.contains(ROLE_USER) {
            self.roles.insert(ROLE_USER.into());
        }
    }
}
