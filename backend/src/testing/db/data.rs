//! Adding test data to a [`TestDb`] and modifying it.
//!
//! Items are added via `TestDb::add_*` methods, which take a `New*` struct
//! describing the item. All fields have defaults, so tests only need to set the
//! relevant ones. These methods return an [`ItemRef`] that can be used to get
//! the item's key/ID and to modify the item later.

use std::marker::PhantomData;
use chrono::{DateTime, Utc};
use postgres_types::ToSql;
use serde_json::json;
use sha1::{Digest, Sha1};

use crate::{
    api::Id,
    db::types::{PlaylistEntry, PlaylistEntryType},
    model::{EventState, Key, RealmOrder, SeriesState},
    prelude::*,
};
use super::TestDb;


/// A type of item stored in its own DB table. Implemented by the marker types
/// below.
pub(crate) trait Item {
    /// The DB table storing these items.
    const TABLE: &'static str;

    /// Returns the API ID for the item with the given key.
    fn id(key: Key) -> Id;
}

/// Marker type for events, see [`Item`].
pub(crate) struct Event;
impl Item for Event {
    const TABLE: &'static str = "all_events";
    fn id(key: Key) -> Id { Id::event(key) }
}

/// Marker type for series, see [`Item`].
pub(crate) struct Series;
impl Item for Series {
    const TABLE: &'static str = "all_series";
    fn id(key: Key) -> Id { Id::series(key) }
}

/// Marker type for playlists, see [`Item`].
pub(crate) struct Playlist;
impl Item for Playlist {
    const TABLE: &'static str = "playlists";
    fn id(key: Key) -> Id { Id::playlist(key) }
}

/// Marker type for realms, see [`Item`].
pub(crate) struct Realm;
impl Item for Realm {
    const TABLE: &'static str = "realms";
    fn id(key: Key) -> Id { Id::realm(key) }
}


/// Refers to an item in the test DB. Returned by the `TestDb::add_*` methods.
pub(crate) struct ItemRef<'a, T: Item> {
    db: &'a TestDb,
    key: Key,
    _ty: PhantomData<T>,
}

impl<T: Item> Clone for ItemRef<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: Item> Copy for ItemRef<'_, T> {}

impl<'a, T: Item> ItemRef<'a, T> {
    fn new(db: &'a TestDb, key: Key) -> Self {
        Self { db, key, _ty: PhantomData }
    }

    /// The DB primary key.
    pub(crate) fn key(&self) -> Key {
        self.key
    }

    /// The API ID, e.g. for GraphQL variables.
    pub(crate) fn id(&self) -> Id {
        T::id(self.key)
    }

    /// Sets the given column to `value`. Prefer specific setters, if they
    /// exist.
    pub(crate) async fn update_column(
        &self,
        column: &str,
        value: &(dyn ToSql + Sync),
    ) -> Result<()> {
        let sql = format!("update {} set {column} = $2 where id = $1", T::TABLE);
        self.db.execute(&sql, &[&self.key, value]).await?;
        Ok(())
    }

    /// Deletes the item from the DB.
    pub(crate) async fn delete(&self) -> Result<()> {
        let sql = format!("delete from {} where id = $1", T::TABLE);
        self.db.execute(&sql, &[&self.key]).await?;
        Ok(())
    }
}

/// Defines setters for single columns on `ItemRef<T>`, via `update_column`.
/// Setters changing multiple columns at once have to be written manually.
macro_rules! setters {
    ($item:ty { $( $(#[$attr:meta])* $name:ident($column:ident: $ty:ty) ),* $(,)? }) => {
        impl ItemRef<'_, $item> {
            $(
                $(#[$attr])*
                pub(crate) async fn $name(&self, value: $ty) -> Result<()> {
                    self.update_column(stringify!($column), &value).await
                }
            )*
        }
    };
}

setters!(Event {
    set_read_roles(read_roles: &[&str]),
});

impl ItemRef<'_, Realm> {
    /// Makes the realm derive its name from the given block, which has to be a
    /// series or video block of this realm.
    pub(crate) async fn set_name_from_block(&self, block: Key) -> Result<()> {
        self.db.execute(
            "update realms set name = null, name_from_block = $2 where id = $1",
            &[&self.key, &block],
        ).await?;
        Ok(())
    }
}


/// Data for a new event, see [`TestDb::add_event`].
pub(crate) struct NewEvent<'a> {
    pub(crate) title: &'a str,
    /// Defaults to one derived from `title`, see [`opencast_id_from_title`].
    pub(crate) opencast_id: Option<&'a str>,
    pub(crate) series: Option<Key>,
    pub(crate) description: Option<&'a str>,
    pub(crate) creators: &'a [&'a str],
    /// Extra metadata, e.g. `json!({ "dcterms": { "language": ["en"] } })`.
    pub(crate) metadata: serde_json::Value,
    pub(crate) duration: u32,
    pub(crate) is_live: bool,
    pub(crate) thumbnail: Option<&'a str>,
    /// Defaults to now.
    pub(crate) created: Option<DateTime<Utc>>,
    pub(crate) start_time: Option<DateTime<Utc>>,
    pub(crate) end_time: Option<DateTime<Utc>>,
    pub(crate) state: EventState,
    /// Whether the event is marked as deleted (pending deletion in Opencast).
    pub(crate) deleted: bool,
    pub(crate) read_roles: &'a [&'a str],
    pub(crate) write_roles: &'a [&'a str],
    pub(crate) preview_roles: &'a [&'a str],
    pub(crate) credentials: Option<(&'a str, &'a str)>,
}

impl Default for NewEvent<'_> {
    /// A ready, public event, with one track.
    fn default() -> Self {
        Self {
            title: "Event",
            opencast_id: None,
            series: None,
            description: None,
            creators: &[],
            metadata: json!({}),
            duration: 60_000,
            is_live: false,
            thumbnail: None,
            created: None,
            start_time: None,
            end_time: None,
            state: EventState::Ready,
            deleted: false,
            read_roles: &["ROLE_ANONYMOUS"],
            write_roles: &[],
            preview_roles: &[],
            credentials: None,
        }
    }
}

/// Data for a new series, see [`TestDb::add_series`].
pub(crate) struct NewSeries<'a> {
    pub(crate) title: &'a str,
    /// Defaults to one derived from `title`, see [`opencast_id_from_title`].
    pub(crate) opencast_id: Option<&'a str>,
    pub(crate) description: Option<&'a str>,
    /// Extra metadata, e.g. `json!({ "dcterms": { "creator": ["Alice"] } })`.
    pub(crate) metadata: Option<serde_json::Value>,
    pub(crate) created: Option<DateTime<Utc>>,
    pub(crate) state: SeriesState,
    /// Whether the series is marked as deleted (pending deletion in Opencast).
    pub(crate) deleted: bool,
    pub(crate) read_roles: &'a [&'a str],
    pub(crate) write_roles: &'a [&'a str],
}

impl Default for NewSeries<'_> {
    /// A ready, public series.
    fn default() -> Self {
        Self {
            title: "Series",
            opencast_id: None,
            description: None,
            metadata: None,
            created: None,
            state: SeriesState::Ready,
            deleted: false,
            read_roles: &["ROLE_ANONYMOUS"],
            write_roles: &[],
        }
    }
}

/// Data for a new playlist, see [`TestDb::add_playlist`].
pub(crate) struct NewPlaylist<'a> {
    pub(crate) title: &'a str,
    /// Defaults to one derived from `title`, see [`opencast_id_from_title`].
    pub(crate) opencast_id: Option<&'a str>,
    pub(crate) description: Option<&'a str>,
    pub(crate) creator: Option<&'a str>,
    /// Defaults to now.
    pub(crate) updated: Option<DateTime<Utc>>,
    /// Events in the playlist, in order. They have to exist.
    pub(crate) entries: &'a [Key],
    pub(crate) read_roles: &'a [&'a str],
    pub(crate) write_roles: &'a [&'a str],
}

impl Default for NewPlaylist<'_> {
    /// An empty, public playlist.
    fn default() -> Self {
        Self {
            title: "Playlist",
            opencast_id: None,
            description: None,
            creator: Some("Creator"),
            updated: None,
            entries: &[],
            read_roles: &["ROLE_ANONYMOUS"],
            write_roles: &[],
        }
    }
}

/// Data for a new realm, see [`TestDb::add_realm`].
pub(crate) struct NewRealm<'a> {
    pub(crate) name: &'a str,
    /// Defaults to `name` in lowercase.
    pub(crate) path_segment: Option<&'a str>,
    pub(crate) parent: Key,
    /// Position among its siblings. Defaults to the DB default (`i32::MAX`).
    pub(crate) index: i32,
    /// Defaults to the DB default (alphabetical, ascending).
    pub(crate) child_order: RealmOrder,
    pub(crate) moderator_roles: &'a [&'a str],
    pub(crate) admin_roles: &'a [&'a str],
}

impl Default for NewRealm<'_> {
    /// A child of the root realm without roles.
    fn default() -> Self {
        Self {
            name: "Realm",
            path_segment: None,
            parent: Key(0),
            index: i32::MAX,
            child_order: RealmOrder::AlphabeticAsc,
            moderator_roles: &[],
            admin_roles: &[],
        }
    }
}


/// Adds an item to the test DB, with defaults for all fields not given.
/// Evaluates to the `Result` of the corresponding `TestDb::add_*` method.
///
/// ```ignore
/// let cat = add!(api.db, event { title: "Cat", read_roles: &["ROLE_STAFF"] })?;
/// // Same as:
/// let cat = api.db.add_event(NewEvent {
///     title: "Cat",
///     read_roles: &["ROLE_STAFF"],
///     ..Default::default()
/// }).await?;
/// ```
macro_rules! add {
    (@impl $db:expr, $method:ident, $ty:ident, $($field:ident: $value:expr),*) => {
        $db.$method($crate::testing::db::data::$ty {
            $($field: $value,)*
            ..Default::default()
        }).await
    };
    ($db:expr, event { $($field:ident: $value:expr),* $(,)? }) => {
        $crate::testing::db::data::add!(@impl $db, add_event, NewEvent, $($field: $value),*)
    };
    ($db:expr, series { $($field:ident: $value:expr),* $(,)? }) => {
        $crate::testing::db::data::add!(@impl $db, add_series, NewSeries, $($field: $value),*)
    };
    ($db:expr, playlist { $($field:ident: $value:expr),* $(,)? }) => {
        $crate::testing::db::data::add!(@impl $db, add_playlist, NewPlaylist, $($field: $value),*)
    };
    ($db:expr, realm { $($field:ident: $value:expr),* $(,)? }) => {
        $crate::testing::db::data::add!(@impl $db, add_realm, NewRealm, $($field: $value),*)
    };
}

pub(crate) use add;

/// Derives an Opencast ID from a title: lowercase, with every character that
/// is not ASCII alphanumeric replaced by `-`. E.g. "Video A0" -> "video-a0".
pub(crate) fn opencast_id_from_title(title: &str) -> String {
    title.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect()
}

impl TestDb {
    pub(crate) async fn add_event(&self, event: NewEvent<'_>) -> Result<ItemRef<'_, Event>> {
        let opencast_id = event.opencast_id
            .map(str::to_owned)
            .unwrap_or_else(|| opencast_id_from_title(event.title));
        let sql = "insert into all_events
            (state, opencast_id, title, series, is_live, read_roles, write_roles, preview_roles,
                credentials, created, updated, metadata, duration, tracks, captions, segments,
                description, creators, thumbnail, start_time, end_time, tobira_deletion_timestamp)
            values
            ($1, $2, $3, $4, $11, $5, $6, $7,
                case when $8::text is null then null else row($8, $9)::credentials end,
                coalesce($12, now()),
                case when $1 = 'waiting'::event_state then '-infinity'::timestamptz else now() end,
                $13, $10,
                array[row(
                    'https://example.org/video.mp4',
                    'presenter/preview',
                    'video/mp4',
                    '{1280, 720}',
                    true
                )]::event_track[],
             '{}', '{}',
             $14, $15, $16, $17, $18, case when $19 then now() end
            )
            returning id";

        let sha1 = |s: &str| format!("sha1:{}", hex::encode_upper(Sha1::digest(s)));
        let row = self.query_one(sql, &[
            &event.state,
            &opencast_id,
            &event.title,
            &event.series,
            &event.read_roles,
            &event.write_roles,
            &event.preview_roles,
            &event.credentials.map(|(user, _)| sha1(user)),
            &event.credentials.map(|(_, password)| sha1(password)),
            &(event.duration as i64),
            &event.is_live,
            &event.created,
            &event.metadata,
            &event.description,
            &event.creators,
            &event.thumbnail,
            &event.start_time,
            &event.end_time,
            &event.deleted,
        ]).await?;
        Ok(ItemRef::new(self, row.get(0)))
    }

    pub(crate) async fn add_series(&self, series: NewSeries<'_>) -> Result<ItemRef<'_, Series>> {
        let opencast_id = series.opencast_id
            .map(str::to_owned)
            .unwrap_or_else(|| opencast_id_from_title(series.title));
        let row = self.query_one(
            "insert into all_series
                (state, title, opencast_id, read_roles, write_roles, updated,
                    description, metadata, created, tobira_deletion_timestamp)
                values
                ($1, $2, $3, $4, $5,
                    case when $1 = 'waiting'::series_state
                        then '-infinity'::timestamptz
                        else now()
                    end,
                    $6, $7, $8, case when $9 then now() end)
                returning id",
            &[
                &series.state,
                &series.title,
                &opencast_id,
                &series.read_roles,
                &series.write_roles,
                &series.description,
                &series.metadata,
                &series.created,
                &series.deleted,
            ],
        ).await?;
        Ok(ItemRef::new(self, row.get(0)))
    }

    pub(crate) async fn add_playlist(
        &self,
        playlist: NewPlaylist<'_>,
    ) -> Result<ItemRef<'_, Playlist>> {
        let opencast_id = playlist.opencast_id
            .map(str::to_owned)
            .unwrap_or_else(|| opencast_id_from_title(playlist.title));
        let opencast_ids = self.query(
            "select opencast_id
                from unnest($1::bigint[]) with ordinality as t(id, ord)
                join all_events on all_events.id = t.id
                order by t.ord",
            &[&playlist.entries],
        ).await?;
        if opencast_ids.len() != playlist.entries.len() {
            bail!("not all playlist entries exist");
        }

        let entries = opencast_ids.into_iter()
            .enumerate()
            .map(|(i, row)| PlaylistEntry {
                entry_id: i as i64,
                ty: PlaylistEntryType::Event,
                content_id: row.get::<_, String>(0),
            })
            .collect::<Vec<_>>();
        let row = self.query_one(
            "insert into playlists
                (opencast_id, title, creator, entries, read_roles, write_roles, updated,
                    description)
                values
                ($1, $2, $3, $4, $5, $6, coalesce($7, now()), $8)
                returning id",
            &[
                &opencast_id,
                &playlist.title,
                &playlist.creator,
                &entries,
                &playlist.read_roles,
                &playlist.write_roles,
                &playlist.updated,
                &playlist.description,
            ],
        ).await?;
        Ok(ItemRef::new(self, row.get(0)))
    }

    pub(crate) async fn add_realm(&self, realm: NewRealm<'_>) -> Result<ItemRef<'_, Realm>> {
        let path_segment = realm.path_segment
            .map(str::to_owned)
            .unwrap_or_else(|| realm.name.to_lowercase());
        let row = self.query_one(
            "insert into realms
                (name, parent, path_segment, index, child_order, moderator_roles, admin_roles)
                values ($1, $2, $3, $4, $5, $6, $7)
                returning id",
            &[
                &realm.name,
                &realm.parent,
                &path_segment,
                &realm.index,
                &realm.child_order,
                &realm.moderator_roles,
                &realm.admin_roles,
            ],
        ).await?;
        Ok(ItemRef::new(self, row.get(0)))
    }

    pub(crate) async fn add_video_block(&self, realm: Key, video: Key, index: u8) -> Result<Key> {
        let row = self.query_one(
            "insert into blocks (realm, index, type, video, show_title)
                values ($1, $2, 'video', $3, true)
                returning id",
            &[&realm, &(index as i16), &video],
        ).await?;
        Ok(row.get::<_, Key>(0))
    }

    pub(crate) async fn add_series_block(&self, realm: Key, series: Key, index: u8) -> Result<Key> {
        let row = self.query_one(
            "insert into blocks (realm, index, type, series, show_title, videolist_order, videolist_layout)
                values ($1, $2, 'series', $3, true, 'new_to_old', 'gallery')
                returning id",
            &[&realm, &(index as i16), &series],
        ).await?;
        Ok(row.get::<_, Key>(0))
    }

    pub(crate) async fn add_playlist_block(&self, realm: Key, playlist: Key, index: u8) -> Result<Key> {
        let row = self.query_one(
            "insert into blocks (realm, index, type, playlist, show_title, videolist_order, videolist_layout)
                values ($1, $2, 'playlist', $3, true, 'new_to_old', 'gallery')
                returning id",
            &[&realm, &(index as i16), &playlist],
        ).await?;
        Ok(row.get::<_, Key>(0))
    }
}


/// `NewRealm::default()` mirrors the DB defaults, so test data matches realms
/// created without explicitly setting these fields.
#[tokio::test]
async fn new_realm_defaults_match_db() -> Result<()> {
    let db = TestDb::with_migrations().await?;
    let row = db.query_one(
        "insert into realms (name, parent, path_segment)
            values ('Animals', 0, 'animals')
            returning index, child_order, moderator_roles, admin_roles",
        &[],
    ).await?;

    let defaults = NewRealm::default();
    assert_eq!(row.get::<_, i32>("index"), defaults.index);
    assert_eq!(row.get::<_, RealmOrder>("child_order"), defaults.child_order);
    assert_eq!(row.get::<_, Vec<String>>("moderator_roles"), defaults.moderator_roles);
    assert_eq!(row.get::<_, Vec<String>>("admin_roles"), defaults.admin_roles);

    Ok(())
}
