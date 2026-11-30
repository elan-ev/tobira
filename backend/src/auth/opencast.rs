use crate::{http::Context, prelude::*, sync::client::AuthMode};
use super::{User, UserData};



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
