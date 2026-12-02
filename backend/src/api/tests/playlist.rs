use chrono::{DateTime, Utc};
use serde_json::json;

use crate::{
    api::Id,
    model::Key,
    prelude::*,
    testing::db::data::add,
};
use super::util::{
    TestApi, ADMIN, JOSE_STUDENT, ROOT_REALM_ID, SABINE_INSTRUCTOR, TOBIRADMIN,
};


#[tokio::test]
async fn playlist_read_access() -> Result<()> {
    let api = TestApi::new().await?;
    let playlist = add!(api.db, playlist {
        title: "Secret",
        opencast_id: Some("secret-playlist"),
        read_roles: &["ROLE_STAFF"],
        write_roles: &["ROLE_STAFF"],
    })?;

    let query = "query ($id: ID!, $ocId: String!) {
        playlistById(id: $id) { ...Data }
        playlistByOpencastId(id: $ocId) { ...Data }
    }
    fragment Data on Playlist {
        __typename
        ... on AuthorizedPlaylist { title canWrite }
    }";
    let vars = json!({ "id": playlist.id(), "ocId": "secret-playlist" });

    // Tobira admins are not Opencast admins, so they only get access via roles.
    for user in [None, Some(&JOSE_STUDENT), Some(&TOBIRADMIN)] {
        let mut query = api.query(query).vars(&vars);
        if let Some(user) = user {
            query = query.as_user(user);
        }
        query.run().await?.assert_ok(json!({
            "playlistById": { "__typename": "NotAllowed" },
            "playlistByOpencastId": { "__typename": "NotAllowed" },
        }));
    }

    let allowed = json!({
        "__typename": "AuthorizedPlaylist",
        "title": "Secret",
        "canWrite": true,
    });
    for user in [&SABINE_INSTRUCTOR, &ADMIN] {
        api.query(query).vars(&vars).as_user(user)
            .run().await?
            .assert_ok(json!({ "playlistById": allowed, "playlistByOpencastId": allowed }));
    }

    // Unlike `playlistById`, `node` returns an error for playlists the user
    // cannot see.
    let node_query = "query ($id: ID!) { node(id: $id) { __typename id } }";
    let vars = json!({ "id": playlist.id() });
    api.query(node_query).vars(&vars)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "view.playlist" }));
    api.query(node_query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({
            "node": { "__typename": "AuthorizedPlaylist", "id": playlist.id() },
        }));

    Ok(())
}

#[tokio::test]
async fn playlist_unknown() -> Result<()> {
    let api = TestApi::new().await?;

    api.query("query ($id: ID!) {
        playlistById(id: $id) { __typename }
        playlistByOpencastId(id: \"unknown\") { __typename }
        node(id: $id) { __typename }
    }")
        .vars(json!({ "id": Id::playlist(Key(9999)) }))
        .run().await?
        .assert_ok(json!({ "playlistById": null, "playlistByOpencastId": null, "node": null }));

    api.query("query ($id: ID!) { playlistById(id: $id) { __typename } }")
        .vars(json!({ "id": ROOT_REALM_ID }))
        .run().await?
        .assert_ok(json!({ "playlistById": null }));

    Ok(())
}

#[tokio::test]
async fn playlist_entries() -> Result<()> {
    let api = TestApi::new().await?;
    let public = add!(api.db, event { title: "Public" })?;
    let staff = add!(api.db, event { title: "Staff", read_roles: &["ROLE_STAFF"] })?;
    let preview = add!(api.db, event {
        title: "Preview",
        read_roles: &["ROLE_STAFF"],
        preview_roles: &["ROLE_ANONYMOUS"],
    })?;
    let deleted = add!(api.db, event { title: "Deleted" })?;

    let playlist = add!(api.db, playlist {
        title: "Pets",
        entries: &[public.key(), staff.key(), preview.key(), deleted.key()],
    })?;
    deleted.delete().await?;

    let query = "query ($id: ID!) {
        playlistById(id: $id) {
            ... on AuthorizedPlaylist {
                entries { node { __typename ... on AuthorizedEvent { title } } }
            }
        }
    }";
    let vars = json!({ "id": playlist.id() });
    let event = |title| json!({ "node": { "__typename": "AuthorizedEvent", "title": title } });
    let not_allowed = json!({ "node": { "__typename": "NotAllowed" } });
    let missing = json!({ "node": { "__typename": "Missing" } });

    api.query(query).vars(&vars)
        .run().await?
        .assert_ok(json!({
            "playlistById": {
                "entries": [
                    event("Public"),
                    not_allowed,
                    // BUG: preview access is ignored for playlist entries, unlike for
                    // series entries and `eventById`. Should be `event("Preview")`.
                    not_allowed,
                    missing,
                ],
            },
        }));

    api.query(query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({
            "playlistById": {
                "entries": [event("Public"), event("Staff"), event("Preview"), missing],
            },
        }));

    Ok(())
}

// BUG: `creator` is nullable in the DB (and optional when harvesting), but the
// API panics when loading a playlist without creator. Should return
// `creator: null`.
#[tokio::test]
#[should_panic(expected = "error deserializing column")]
async fn playlist_without_creator() {
    let api = TestApi::new().await.unwrap();
    let playlist = add!(api.db, playlist { title: "Pets", creator: None }).unwrap();

    api.query("query ($id: ID!) {
        playlistById(id: $id) { ... on AuthorizedPlaylist { title creator } }
    }")
        .vars(json!({ "id": playlist.id() }))
        .run().await.unwrap()
        .assert_ok(json!({ "playlistById": { "title": "Pets", "creator": null } }));
}

#[tokio::test]
async fn playlist_public_rss_feed() -> Result<()> {
    let api = TestApi::new().await?;
    let public = add!(api.db, event { title: "Public" })?;
    let staff = add!(api.db, event { title: "Staff", read_roles: &["ROLE_STAFF"] })?;

    let public_playlist = add!(api.db, playlist { title: "Public", entries: &[public.key()] })?;
    let staff_playlist = add!(api.db, playlist {
        title: "Staff",
        entries: &[public.key()],
        read_roles: &["ROLE_STAFF"],
    })?;
    let no_public_videos = add!(api.db, playlist {
        title: "No public videos",
        entries: &[staff.key()],
    })?;

    api.query("query ($a: ID!, $b: ID!, $c: ID!) {
        a: playlistById(id: $a) { ...Data }
        b: playlistById(id: $b) { ...Data }
        c: playlistById(id: $c) { ...Data }
    }
    fragment Data on AuthorizedPlaylist { hasPublicVideos hasPublicRssFeed }")
        .vars(json!({
            "a": public_playlist.id(),
            "b": staff_playlist.id(),
            "c": no_public_videos.id(),
        }))
        .as_user(&ADMIN)
        .run().await?
        .assert_ok(json!({
            "a": { "hasPublicVideos": true, "hasPublicRssFeed": true },
            "b": { "hasPublicVideos": true, "hasPublicRssFeed": false },
            "c": { "hasPublicVideos": false, "hasPublicRssFeed": false },
        }));

    Ok(())
}

#[tokio::test]
async fn playlist_bookmark() -> Result<()> {
    let api = TestApi::new().await?;
    let playlist = add!(api.db, playlist { title: "Pets" })?;
    api.db.execute(
        "insert into bookmarks (username, playlist) values ('jose', $1)",
        &[&playlist.key()],
    ).await?;

    let query = "query ($id: ID!) {
        playlistById(id: $id) { ... on AuthorizedPlaylist { isBookmark } }
    }";
    let vars = json!({ "id": playlist.id() });

    api.query(query).vars(&vars)
        .run().await?
        .assert_ok(json!({ "playlistById": { "isBookmark": false } }));
    api.query(query).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "playlistById": { "isBookmark": true } }));
    api.query(query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({ "playlistById": { "isBookmark": false } }));

    Ok(())
}

#[tokio::test]
async fn playlist_host_realms() -> Result<()> {
    let api = TestApi::new().await?;
    let playlist = add!(api.db, playlist { title: "Pets" })?;
    let realm = add!(api.db, realm { name: "Pets" })?;
    add!(api.db, realm { name: "Empty" })?;
    api.db.add_playlist_block(realm.key(), playlist.key(), 0).await?;

    api.query(r#"query ($id: ID!) {
        playlistById(id: $id) {
            ... on AuthorizedPlaylist {
                hostRealms { path }
                pets: isReferencedByRealm(path: "/pets")
                empty: isReferencedByRealm(path: "/empty")
            }
        }
    }"#)
        .vars(json!({ "id": playlist.id() }))
        .run().await?
        .assert_ok(json!({
            "playlistById": {
                "hostRealms": [{ "path": "/pets" }],
                "pets": true,
                "empty": false,
            },
        }));

    Ok(())
}

#[tokio::test]
async fn playlist_fields() -> Result<()> {
    let api = TestApi::new().await?;
    let public = add!(api.db, event { title: "Public" })?;
    let staff = add!(api.db, event { title: "Staff", read_roles: &["ROLE_STAFF"] })?;
    let updated: DateTime<Utc> = "2026-01-01T10:00:00Z".parse()?;
    let playlist = add!(api.db, playlist {
        title: "Pets",
        description: Some("All the pets"),
        updated: Some(updated),
        entries: &[public.key(), staff.key()],
        write_roles: &["ROLE_STAFF"],
    })?;

    let query = "query ($id: ID!) {
        playlistById(id: $id) {
            ... on AuthorizedPlaylist {
                opencastId title description creator updated readRoles writeRoles
                acl { role actions info { label } }
                thumbnailStack { thumbnails { url } }
            }
        }
    }";
    let vars = json!({ "id": playlist.id() });
    let expected = |thumbnails| json!({
        "playlistById": {
            "opencastId": "pets",
            "title": "Pets",
            "description": "All the pets",
            "creator": "Creator",
            "updated": updated,
            "readRoles": ["ROLE_ANONYMOUS"],
            "writeRoles": ["ROLE_STAFF"],
            "acl": [
                { "role": "ROLE_ANONYMOUS", "actions": ["read"], "info": null },
                { "role": "ROLE_STAFF", "actions": ["write"], "info": null },
            ],
            "thumbnailStack": { "thumbnails": thumbnails },
        },
    });

    // Only thumbnails of events the user can read are included.
    api.query(query).vars(&vars)
        .run().await?
        .assert_ok_unordered(expected(json!([{ "url": null }])));
    api.query(query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok_unordered(expected(json!([{ "url": null }, { "url": null }])));

    Ok(())
}

// BUG: `numEntries` is only loaded for `myPlaylists`, so loading it via
// `playlistById` panics. Should be `numEntries: 1`.
#[tokio::test]
#[should_panic(expected = "unwrapped a unloaded LazyLoad")]
async fn playlist_num_entries() {
    let api = TestApi::new().await.unwrap();
    let event = add!(api.db, event { title: "Cat" }).unwrap();
    let playlist = add!(api.db, playlist { title: "Pets", entries: &[event.key()] }).unwrap();

    api.query("query ($id: ID!) {
        playlistById(id: $id) { ... on AuthorizedPlaylist { numEntries } }
    }")
        .vars(json!({ "id": playlist.id() }))
        .run().await.unwrap()
        .assert_ok(json!({ "playlistById": { "numEntries": 1 } }));
}
