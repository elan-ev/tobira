# Vendored dependencies

For the backend, we mainly use crates.io dependencies, which can be considered immutable.
Sometimes, we send patches to some of those libraries, which we want to use in Tobira before they are merged/published.
We could use Cargo git-dependencies, but this is problematic for reproducible builds, especially when a fork might be deleted in the future.
In those cases, we vendor these dependencies.
But this is always just temporary and we always want to switch to upstream versions of these dependencies ASAP.

We also document the exact version used in vendored dependencies in this document:

## `meilisearch-sdk`

Base is `40f94024cda09a90b2784121d3237585c7eb8513` with these two PRs applied on top:
- https://github.com/meilisearch/meilisearch-rust/pull/625 (head `40518902db64436778dee233125ebccc9b442bad`)
- https://github.com/meilisearch/meilisearch-rust/pull/632 (head `737b519ddc10561bb4905c706f7b1a8d6d509857`)

I removed `examples/`, `.git`, `Cargo.lock` (not used anyway if used as library) and a bunch of Rust-unrelated files to shrink the size of this.

## `juniper` & `juniper_codegen`

Base is the `juniper-v0.18.0` tag (`4990654ab760ded34bf0b55681535dc2b41a88cb`) with these PRs applied on top:
- https://github.com/graphql-rust/juniper/pull/1430 (head `43f9fa644a51c7e9f8f68eb145bbbd3183a32dc8`)
- https://github.com/graphql-rust/juniper/pull/1432 (head `896d2c3e1ce3f8b5f29f569b30c7bb5c80e992d0`)

And these patches of our own, to improve compile times:
- Type-erase async selection set & list resolution (`juniper/src/{executor/mod.rs,types/async_await.rs,types/containers.rs}`).
  Similar idea as https://github.com/graphql-rust/juniper/pull/1431, which targets `master`.
- Move per-field async glue of generated resolvers into runtime helpers `juniper::macros::helper::resolve_value(_async)` (`juniper/src/macros/helper/mod.rs`, `juniper_codegen/src/{common/generate.rs,graphql_interface/mod.rs,graphql_object/mod.rs,graphql_union/mod.rs}`).

Apart from that, both crate directories are copied unchanged, except that I removed `CHANGELOG.md`, `release.toml` and (only `juniper`) `Makefile` and `package.json`.
