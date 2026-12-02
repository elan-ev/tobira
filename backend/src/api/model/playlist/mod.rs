use chrono::{DateTime, Utc};
use juniper::{graphql_object, GraphQLEnum, GraphQLInputObject};

use crate::{
    api::{
        common::NotAllowed,
        err::{self, ApiResult},
        model::{
            acl::{self, Acl},
            event::{Missing, VideoListEntry},
            realm::Realm,
            shared::{
                define_sort_column_and_order,
                load_writable_for_user,
                Connection,
                ConnectionQueryParts,
                PageInfo,
                SearchFilter,
                SortDirection,
                SortOrder,
                ToSqlColumn,
            },
        },
        util::{OcItemId, LazyLoad},
        Context,
        Id,
        Node,
        NodeValue,
    },
    auth::{AuthContext, ROLE_ANONYMOUS},
    db::util::{impl_from_db, select},
    model::{AclForDb, Key, OpencastId, PlaylistEntryId, SearchThumbnailInfo, ThumbnailInfo, ThumbnailStack},
    prelude::*,
};

use super::event::AuthorizedEvent;

mod mutations;

pub(crate) use mutations::{PlaylistEntrySlot, RemovedPlaylist};


#[derive(juniper::GraphQLUnion)]
#[graphql(Context = Context)]
pub(crate) enum Playlist {
    Playlist(AuthorizedPlaylist),
    NotAllowed(NotAllowed),
}

/// A playlist entry has its own ID within the playlist and can also be used to identify
/// missing or not-allowed items. `Node` holds the actual data, if present.
#[derive(juniper::GraphQLObject)]
#[graphql(Context = Context)]
pub(crate) struct PlaylistEntry {
    entry_id: PlaylistEntryId,
    node: VideoListEntry,
}

pub(crate) struct AuthorizedPlaylist {
    pub(crate) key: Key,
    opencast_id: OpencastId,
    title: String,
    description: Option<String>,
    creator: Option<String>,
    updated: DateTime<Utc>,
    is_bookmark: LazyLoad<bool>,
    num_entries: LazyLoad<u32>,
    thumbnail_stack: LazyLoad<ThumbnailStack>,
    has_public_videos: LazyLoad<bool>,

    pub(crate) acl: AclForDb,
}

impl_from_db!(
    AuthorizedPlaylist,
    select: {
        playlists.{
            id, opencast_id, title, description,
            creator, read_roles, write_roles, updated,
        },
    },
    |row| {
        Self {
            key: row.id(),
            opencast_id: row.opencast_id(),
            title: row.title(),
            description: row.description(),
            creator: row.creator(),
            acl: AclForDb {
                read_roles: row.read_roles(),
                write_roles: row.write_roles(),
            },
            updated: row.updated(),
            is_bookmark: LazyLoad::NotLoaded,
            num_entries: LazyLoad::NotLoaded,
            thumbnail_stack: LazyLoad::NotLoaded,
            has_public_videos: LazyLoad::NotLoaded,
        }
    },
);

impl Playlist {
    /// Loads the playlist with the specified ID.
    pub(crate) async fn load(id: impl OcItemId, context: &Context) -> ApiResult<Option<Self>> {
        let Some(id_arg) = id.arg(Id::PLAYLIST_KIND) else {
            return Ok(None);
        };

        let (selection, mapping) = select!(
            playlist: AuthorizedPlaylist,
            is_bookmark: "exists(select from bookmarks where playlist = playlists.id and username = $2)",
            has_public_videos: "exists(\
                select from events \
                where opencast_id = any(event_entry_ids(playlists.entries)) \
                and 'ROLE_ANONYMOUS' = any(events.read_roles)\
            )",
        );
        let col = id.column();
        let query = format!("select {selection} from playlists where {col} = $1");
        context.db
            .query_opt(&query, &[&id_arg, &context.auth.state.username()])
            .await?
            .map(|row| {
                let mut playlist = AuthorizedPlaylist::from_row(&row, mapping.playlist);
                playlist.is_bookmark = LazyLoad::Loaded(mapping.is_bookmark.of(&row));
                playlist.has_public_videos =
                    LazyLoad::Loaded(mapping.has_public_videos.of::<bool>(&row));
                Self::check_auth(playlist, &context.auth)
            })
            .pipe(Ok)
    }

    pub(crate) fn check_auth(playlist: AuthorizedPlaylist, auth: &AuthContext) -> Self {
        if auth.overlaps_roles(&playlist.acl.read_roles) {
            Self::Playlist(playlist)
        } else {
            Self::NotAllowed(NotAllowed)
        }
    }

    async fn load_for_mutation(id: impl OcItemId, context: &Context) -> ApiResult<AuthorizedPlaylist> {
        let playlist = Self::load(id, context)
            .await?
            .ok_or_else(|| err::invalid_input!(key = "playlist.not-found", "playlist not found"))?
            .into_result()?;

        if !context.auth.overlaps_roles(&playlist.acl.write_roles) {
            return Err(err::not_authorized!(key = "playlist.not-allowed", "playlist action not allowed"));
        }

        Ok(playlist)
    }

    pub(crate) async fn load_writable_for_user(
        context: &Context,
        order: SortOrder<PlaylistsSortColumn>,
        offset: i32,
        limit: i32,
        filter: Option<SearchFilter>,
    ) -> ApiResult<Connection<AuthorizedPlaylist>> {
        let parts = ConnectionQueryParts {
            table: "playlists",
            alias: None,
            join_clause: "",
            date_column: "playlists.updated",
        };
        let (selection, mapping) = select!(
            playlist: AuthorizedPlaylist,
            num_entries: "cardinality(playlists.entries)",
            thumbnails: "array(\
                select search_thumbnail_info_for_event(events.*) \
                from events \
                where events.opencast_id = any( \
                    select (playlist_entry).content_id \
                    from unnest(playlists.entries) as playlist_entry \
                ) \
            )",
            has_public_videos: "exists(\
                select from events \
                where opencast_id = any(event_entry_ids(playlists.entries)) \
                and 'ROLE_ANONYMOUS' = any(events.read_roles)\
            )",
        );
        load_writable_for_user(context, order, filter, offset, limit, parts, selection, |row| {
            let mut out = AuthorizedPlaylist::from_row(row, mapping.playlist);
            out.num_entries = LazyLoad::Loaded(mapping.num_entries.of::<i32>(row) as u32);
            out.thumbnail_stack = LazyLoad::Loaded(ThumbnailStack {
                thumbnails: mapping.thumbnails.of::<Vec<SearchThumbnailInfo>>(row)
                    .into_iter()
                    .filter_map(|info| ThumbnailInfo::from_search(info, &context))
                    .collect(),
            });
            out.has_public_videos = LazyLoad::Loaded(mapping.has_public_videos.of::<bool>(row));
            out
        }).await
    }

    pub(crate) fn into_result(self) -> ApiResult<AuthorizedPlaylist> {
        match self {
            Self::Playlist(p) => Ok(p),
            Self::NotAllowed(_) => Err(err::not_authorized!(
                key = "view.playlist",
                "you cannot access this playlist",
            )),
        }
    }
}

/// Represents an Opencast playlist.
#[graphql_object(Context = Context, impl = NodeValue)]
impl AuthorizedPlaylist {
    fn id(&self) -> Id {
        Node::id(self)
    }

    fn opencast_id(&self) -> &str {
        &self.opencast_id
    }

    fn title(&self) -> &str {
        &self.title
    }

    fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    fn creator(&self) -> Option<&str> {
        self.creator.as_deref()
    }

    fn updated(&self) -> DateTime<Utc> {
        self.updated
    }

    /// Returns `true` iff this playlist is a bookmark of the current user. Note:
    /// this is lazily loaded and only available in certain contexts.
    fn is_bookmark(&self) -> bool {
        self.is_bookmark.unwrap()
    }

    /// Returns the number of entries in this playlist. Note: this is lazily loaded
    /// and only available in certain contexts (e.g., playlist listings).
    fn num_entries(&self) -> i32 {
        self.num_entries.unwrap() as i32
    }

    /// Returns a stack of thumbnails from the events in this playlist.
    /// This is lazily loaded and pre-loaded in certain contexts (like in `load_writable_for_user`).
    /// In other contexts the thumbnails will be fetched from the database on demand.
    async fn thumbnail_stack(&self, context: &Context) -> ApiResult<ThumbnailStack> {
        if let LazyLoad::Loaded(stack) = &self.thumbnail_stack {
            return Ok(stack.clone());
        }

        let query = "select array(\
            select search_thumbnail_info_for_event(events.*) \
            from events \
            where events.opencast_id = any( \
                select (playlist_entry).content_id \
                from unnest((select entries from playlists where id = $1)) as playlist_entry \
            ) \
        )";

        let thumbnails = context.db
            .query_one(query, &[&self.key])
            .await?
            .get::<_, Vec<SearchThumbnailInfo>>(0)
            .into_iter()
            .filter_map(|info| ThumbnailInfo::from_search(info, context))
            .collect();

        Ok(ThumbnailStack { thumbnails })
    }

    async fn acl(&self, context: &Context) -> ApiResult<Acl> {
        acl::load_for(context, &acl::query_for("playlists"), dbargs![&self.key]).await
    }

    /// Returns whether at least one video in this playlist is public, i.e. accessible to
    /// anonymous users.
    /// Note: this is lazily loaded and only available in certain contexts (`load` and
    /// `load_writable_for_user`).
    fn has_public_videos(&self) -> bool {
        self.has_public_videos.unwrap()
    }

    /// Returns whether this playlist's RSS feed is public (i.e. the playlist itself is
    /// accessible to anonymous users, and it contains at least one public video).
    fn has_public_rss_feed(&self) -> bool {
        self.has_public_videos() && self.acl.read_roles.iter().any(|role| role == ROLE_ANONYMOUS)
    }

    /// Returns `true` if the realm has a playlist block with this playlist.
    /// Otherwise, `false` is returned.
    pub(crate) async fn is_referenced_by_realm(&self, path: String, context: &Context) -> ApiResult<bool> {
       let query = "select exists(\
            select 1 \
            from blocks \
            join realms on blocks.realm = realms.id \
            where realms.full_path = $1 and blocks.playlist = $2 \
        )";
        context.db.query_one(&query, &[&path.trim_end_matches('/'), &self.key])
            .await?
            .get::<_, bool>(0)
            .pipe(Ok)
    }

    async fn entries(&self, context: &Context) -> ApiResult<Vec<PlaylistEntry>> {
        let (selection, mapping) = select!(
            found: "events.id is not null",
            entry_id: "t.entry_id",
            event: AuthorizedEvent,
        );
        let query = format!("\
            select {selection} \
            from playlists, \
            lateral unnest(playlists.entries) with ordinality as t \
            left join events on events.opencast_id = t.content_id \
            left join series on series.id = events.series \
            where playlists.id = $1 and t.type = 'event' \
            order by t.ordinality\
        ");
        context.db
            .query_mapped(&query, dbargs![&self.key], |row| {
                let entry_id = mapping.entry_id.of::<PlaylistEntryId>(&row);
                let node = if !mapping.found.of::<bool>(&row) {
                    VideoListEntry::Missing(Missing)
                } else {
                    let event = AuthorizedEvent::from_row(&row, mapping.event);
                    if !event.can_be_previewed(&context.auth) {
                        VideoListEntry::NotAllowed(NotAllowed)
                    } else {
                        VideoListEntry::Event(event)
                    }
                };

                PlaylistEntry { entry_id, node }
            })
            .await?
            .pipe(Ok)
    }

    async fn host_realms(&self, context: &Context) -> ApiResult<Vec<Realm>> {
        let selection = Realm::select();
        let query = format!("\
            select {selection} \
            from realms \
            where exists ( \
                select from blocks \
                where realm = realms.id \
                and type = 'playlist' \
                and playlist = $1 \
            ) \
        ");
        let id = self.id().key_for(Id::PLAYLIST_KIND).unwrap();
        context.db.query_mapped(&query, dbargs![&id], |row| Realm::from_row_start(&row))
            .await?
            .pipe(Ok)
    }


    /// This doesn't contain `ROLE_ADMIN` as that is included implicitly.
    fn read_roles(&self) -> &[String] {
        &self.acl.read_roles
    }

    /// This doesn't contain `ROLE_ADMIN` as that is included implicitly.
    fn write_roles(&self) -> &[String] {
        &self.acl.write_roles
    }

    /// Whether the current user has write access to this playlist.
    fn can_write(&self, context: &Context) -> bool {
        context.auth.overlaps_roles(&self.acl.write_roles)
    }
}

impl Node for AuthorizedPlaylist {
    fn id(&self) -> Id {
        Id::playlist(self.key)
    }
}

#[graphql_object(name = "PlaylistConnection", context = Context)]
impl Connection<AuthorizedPlaylist> {
    fn page_info(&self) -> &PageInfo {
        &self.page_info
    }
    fn items(&self) -> &[AuthorizedPlaylist] {
        &self.items
    }
    fn total_count(&self) -> i32 {
        self.total_count
    }
}

define_sort_column_and_order!(
    pub enum PlaylistsSortColumn {
        Title      => "title",
        #[default]
        Updated    => "updated",
        EntryCount => "cardinality(playlists.entries)",
    };
    pub struct PlaylistsSortOrder
);
