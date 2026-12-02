//! Items that define the domain data model and logic.
//!
//! There are many types that represent "user-visible data", i.e. data that
//! directly models the application domain and not technical helpers (like a DB
//! pool). These are big high level types like `Event`, but also things like
//! `EventTrack` and `TranslatedString`. These commonly don't neatly fit into
//! either of `db`, `api` or any other submodule as they are used in multiple
//! situations (loading from DB, exposing via API, ...).

use std::{fmt, ops::Deref};
use juniper::{GraphQLObject, GraphQLScalar};
use postgres_types::{FromSql, ToSql};
use serde::{Deserialize, Serialize};

mod acl;
mod block;
mod event;
mod extra_metadata;
mod key;
mod known_roles;
mod misc;
mod realm;
mod series;
mod translated_string;

pub(crate) use self::{
    acl::{AclForDb, AclItem, REALM_ADMIN_ACTION, REALM_MODERATE_ACTION},
    block::BlockType,
    event::{
        TextMatch, TextAssetType, TimespanText, EventState,
        SearchThumbnailInfo, ThumbnailInfo,
    },
    extra_metadata::ExtraMetadata,
    key::Key,
    known_roles::{actions_assignable_by, KnownGroup, KnownUser},
    misc::ByteSpan,
    realm::RealmOrder,
    series::SeriesState,
    translated_string::{LangKey, TranslatedString},
};

#[derive(Debug, GraphQLObject, Clone)]
pub(crate) struct ThumbnailStack {
    pub(crate) thumbnails: Vec<ThumbnailInfo>,
}

/// Wrapper around Opencast IDs.
/// Should prevent using a regular String where an Opencast ID is expected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromSql, ToSql, GraphQLScalar)]
#[postgres(transparent)]
#[graphql(transparent)]
pub(crate) struct OpencastId(pub String);

impl From<String> for OpencastId {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl Deref for OpencastId {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Display for OpencastId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Identifies an entry within a playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, FromSql, ToSql, GraphQLScalar)]
#[postgres(transparent)]
#[graphql(parse_token(String))]
pub(crate) struct PlaylistEntryId(pub i64);

impl PlaylistEntryId {
    fn to_output<S: juniper::ScalarValue>(&self) -> juniper::Value<S> {
        juniper::Value::scalar(self.0.to_string())
    }

    fn from_input<S: juniper::ScalarValue>(v: &juniper::InputValue<S>) -> Result<Self, String> {
        v.as_string_value()
            .ok_or_else(|| format!("Expected `String`, found: {v}"))
            .and_then(|s| {
                s.parse::<i64>()
                    .map(Self)
                    .map_err(|e| format!("Failed to parse `PlaylistEntryId`: {e}"))
            })
    }
}

impl fmt::Display for PlaylistEntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
