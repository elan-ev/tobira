//! LTI 1.3 support, with Tobira acting as "tool" and the LMS as "platform".

use hyper::Uri;

use crate::http::Context;

mod claims;
mod config;
mod handlers;

pub(crate) use self::{
    config::LtiConfig,
    handlers::{handle_launch, handle_login},
};


/// Returns the URL the LMS has to send the user to (with an ID token) after
/// authenticating them.
fn launch_url(ctx: &Context) -> Uri {
    ctx.config.general.tobira_url.clone()
        .with_path_and_query("/~lti/launch")
}
