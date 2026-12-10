mod build_info {
    include!(concat!(env!("OUT_DIR"), "/built.rs"));
}

/// Whether this is a dev build, in which case git and build time info are not
/// recorded (see `build.rs`).
const IS_DEV_BUILD: bool = cfg!(dev_build);

/// Returns the main version identifier as used for releases, e.g. `v3.8`.
pub(crate) fn identifier() -> String {
    let digits = build_info::PKG_VERSION.strip_suffix(".0")
        .expect("Cargo package version does not end in '.0'");

    format!("v{digits}")
}

/// Returns an RFC 2822 formatted date of the build time in UTC. `None` for dev
/// builds.
pub(crate) fn build_time_utc() -> Option<&'static str> {
    (!IS_DEV_BUILD).then_some(build_info::BUILT_TIME_UTC)
}

/// Returns the commit hash this was build from. `None` for dev builds.
pub(crate) fn git_commit_hash() -> Option<&'static str> {
    if IS_DEV_BUILD {
        return None;
    }

    let hash = build_info::GIT_COMMIT_HASH
        .or(option_env!("GIT_COMMIT_HASH"))
        .expect("missing git version info");
    Some(hash)
}

/// Returns whether the git working directory was dirty when this was built.
/// `None` for dev builds.
pub(crate) fn git_was_dirty() -> Option<bool> {
    // We count `None` as `false` as this occurs in GH action runners.
    (!IS_DEV_BUILD).then_some(build_info::GIT_DIRTY == Some(true))
}

pub(crate) fn target() -> &'static str {
    build_info::TARGET
}

/// Returns a string containing all version-related information.
pub(crate) fn full() -> String {
    match (git_commit_hash(), build_time_utc()) {
        (Some(hash), Some(time)) => format!(
            "{} ({}{}), built {} ({})",
            identifier(),
            hash,
            if git_was_dirty() == Some(true) { ", dirty" } else { "" },
            time,
            target(),
        ),
        _ => format!("{} (dev build, no git/time info) ({})", identifier(), target()),
    }
}
