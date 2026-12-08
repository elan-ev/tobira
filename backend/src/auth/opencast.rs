use crate::{http::Context, prelude::*, sync::client::{AuthMode, InfoMeResponse}};
use super::{User, UserData};


/// Asks Opencast what it knows about the user with the given username. No
/// credentials of that user are needed for that: the configured Opencast user
/// is used. Returns `Ok(None)` if Opencast does not know the user.
pub(super) async fn lookup_user(username: &str, ctx: &Context) -> Result<Option<InfoMeResponse>> {
    trace!(username, "Looking up user in Opencast...");

    let mode = AuthMode::Sudo { as_user: username };
    let Some(info) = ctx.oc_client.info_me(mode).await? else {
        return Ok(None);
    };

    // Opencast should never answer with a different user, but if it does, we
    // must not use that data.
    if info.user.username != username {
        bail!(
            "asked Opencast about user '{username}', but it answered with data about '{}'",
            info.user.username,
        );
    }

    Ok(Some(info))
}


/// Checks the given credentials against Opencast by requesting
/// `/info/me.json` with them. Returns `Ok(None)` if Opencast does not accept
/// them.
pub(super) async fn try_login(
    userid: &str,
    password: &str,
    ctx: &Context,
) -> Result<Option<User>> {
    trace!("Checking Opencast login...");

    let mode = AuthMode::User { username: userid, password };
    let Some(mut info) = ctx.oc_client.info_me(mode).await? else {
        return Ok(None);
    };

    // Make sure the roles list always contains the user role. This is very
    // likely always the case, but better be sure.
    if !info.roles.contains(&info.user_role) {
        info.roles.push(info.user_role.clone());
    }

    // Otherwise the login was correct!
    // TODO: use `User::from_data` to validate the data.
    Ok(Some(User::from_data_unchecked(UserData {
        username: info.user.username,
        display_name: info.user.name,
        email: info.user.email,
        roles: info.roles.into_iter().collect(),
        user_role: info.user_role,
        user_realm_handle: None,
    })))
}
