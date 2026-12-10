fn main() -> std::io::Result<()> {
    println!("cargo::rustc-check-cfg=cfg(dev_build)");
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        // Listing a non-existent path makes Cargo rerun this script on every
        // build, so the build info is never stale in release builds.
        println!("cargo::rerun-if-changed=always-rerun");
    } else {
        // In dev builds, rerunning this script (and thus recompiling parts of
        // Tobira) on every change would be costly. So we only run it once and
        // don't expose the then-outdated git & time info (see `version.rs`).
        println!("cargo::rerun-if-changed=build.rs");
        println!("cargo::rustc-cfg=dev_build");
    }

    built::write_built_file()
}
