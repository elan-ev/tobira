use chrono::{DateTime, Utc};
use serde_json::json;

use crate::{
    api::Id,
    model::{EventState, Key},
    prelude::*,
    testing::db::data::add,
};
use super::util::{
    TestApi, ADMIN, JOSE_STUDENT, ROOT_REALM_ID, SABINE_INSTRUCTOR, TOBIRADMIN,
};


const EVENT_ACCESS: &str = "query ($id: ID!) {
    eventById(id: $id) {
        __typename
        ... on AuthorizedEvent {
            title
            canWrite
            authorizedData { tracks { uri } }
        }
    }
}";


#[tokio::test]
async fn event_read_access() -> Result<()> {
    let api = TestApi::new().await?;
    add!(api.db, event {
        title: "Secret",
        opencast_id: Some("secret-event"),
        read_roles: &["ROLE_STAFF"],
    })?;

    let query = r#"query ($id: String!) {
        currentUser { username }
        eventByOpencastId(id: $id) {
            __typename
            ... on AuthorizedEvent { title }
        }
    }"#;
    let vars = json!({ "id": "secret-event" });

    api.query(query).vars(&vars)
        .run().await?
        .assert_ok(json!({
            "currentUser": null,
            "eventByOpencastId": { "__typename": "NotAllowed" },
        }));

    api.query(query).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({
            "currentUser": { "username": "jose" },
            "eventByOpencastId": { "__typename": "NotAllowed" },
        }));

    // Tobira admins are not Opencast admins, so they only get access via roles.
    api.query(query).vars(&vars).as_user(&TOBIRADMIN)
        .run().await?
        .assert_ok(json!({
            "currentUser": { "username": "tobiradmin" },
            "eventByOpencastId": { "__typename": "NotAllowed" },
        }));

    api.query(query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({
            "currentUser": { "username": "sabine" },
            "eventByOpencastId": { "__typename": "AuthorizedEvent", "title": "Secret" },
        }));

    api.query(query).vars(&vars).as_user(&ADMIN)
        .run().await?
        .assert_ok(json!({
            "currentUser": { "username": "admin" },
            "eventByOpencastId": { "__typename": "AuthorizedEvent", "title": "Secret" },
        }));

    Ok(())
}

#[tokio::test]
async fn event_preview_access() -> Result<()> {
    let api = TestApi::new().await?;
    let event = add!(api.db, event {
        title: "Preview",
        read_roles: &["ROLE_STAFF"],
        write_roles: &["ROLE_STAFF"],
        preview_roles: &["ROLE_STUDENT"],
    })?;
    let vars = json!({ "id": event.id() });

    api.query(EVENT_ACCESS).vars(&vars)
        .run().await?
        .assert_ok(json!({ "eventById": { "__typename": "NotAllowed" } }));

    // Preview access: the event is visible, but not its tracks.
    api.query(EVENT_ACCESS).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({
            "eventById": {
                "__typename": "AuthorizedEvent",
                "title": "Preview",
                "canWrite": false,
                "authorizedData": null,
            },
        }));

    for user in [&SABINE_INSTRUCTOR, &ADMIN] {
        api.query(EVENT_ACCESS).vars(&vars).as_user(user)
            .run().await?
            .assert_ok(json!({
                "eventById": {
                    "__typename": "AuthorizedEvent",
                    "title": "Preview",
                    "canWrite": true,
                    "authorizedData": { "tracks": [{ "uri": "https://example.org/video.mp4" }] },
                },
            }));
    }

    Ok(())
}

#[tokio::test]
async fn event_load_paths() -> Result<()> {
    let api = TestApi::new().await?;
    let event = add!(api.db, event { title: "Public", opencast_id: Some("public-event") })?;

    let query = "query ($id: ID!, $ocId: String!) {
        eventById(id: $id) { ... on AuthorizedEvent { title } }
        eventByOpencastId(id: $ocId) { ... on AuthorizedEvent { title } }
        node(id: $id) { __typename id }
    }";

    api.query(query).vars(json!({ "id": event.id(), "ocId": "public-event" }))
        .run().await?
        .assert_ok(json!({
            "eventById": { "title": "Public" },
            "eventByOpencastId": { "title": "Public" },
            "node": { "__typename": "AuthorizedEvent", "id": event.id() },
        }));

    api.query(query).vars(json!({ "id": Id::event(Key(9999)), "ocId": "unknown" }))
        .run().await?
        .assert_ok(json!({ "eventById": null, "eventByOpencastId": null, "node": null }));

    // An ID of another kind does not refer to an event.
    api.query("query ($id: ID!) { eventById(id: $id) { __typename } }")
        .vars(json!({ "id": ROOT_REALM_ID }))
        .run().await?
        .assert_ok(json!({ "eventById": null }));

    // Unlike `eventById`, `node` returns an error for events the user cannot see.
    event.set_read_roles(&["ROLE_STAFF"]).await?;
    api.query("query ($id: ID!) { node(id: $id) { id } }")
        .vars(json!({ "id": event.id() }))
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "view.event" }));

    Ok(())
}

#[tokio::test]
async fn event_credentials() -> Result<()> {
    let api = TestApi::new().await?;
    let event = add!(api.db, event {
        title: "Protected",
        read_roles: &["ROLE_STAFF"],
        preview_roles: &["ROLE_ANONYMOUS"],
        credentials: Some(("user", "secret")),
    })?;

    let query = "query ($id: ID!, $user: String, $password: String) {
        eventById(id: $id) {
            ... on AuthorizedEvent {
                hasPassword
                authorizedData(user: $user, password: $password) { tracks { uri } }
            }
        }
    }";
    let no_data = json!({ "eventById": { "hasPassword": true, "authorizedData": null } });
    let data = json!({
        "eventById": {
            "hasPassword": true,
            "authorizedData": { "tracks": [{ "uri": "https://example.org/video.mp4" }] },
        },
    });

    api.query(query).vars(json!({ "id": event.id() }))
        .run().await?
        .assert_ok(no_data.clone());

    api.query(query).vars(json!({ "id": event.id(), "user": "user", "password": "wrong" }))
        .run().await?
        .assert_ok(no_data);

    api.query(query).vars(json!({ "id": event.id(), "user": "user", "password": "secret" }))
        .run().await?
        .assert_ok(data.clone());

    // Read access works without credentials.
    api.query(query).vars(json!({ "id": event.id() })).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(data);

    Ok(())
}

#[tokio::test]
async fn waiting_event() -> Result<()> {
    let api = TestApi::new().await?;
    let ready = add!(api.db, event { title: "Ready" })?;
    let waiting = add!(api.db, event { title: "Waiting", state: EventState::Waiting })?;

    let query = "query ($ready: ID!, $waiting: ID!) {
        ready: eventById(id: $ready) { ...Data }
        waiting: eventById(id: $waiting) { ...Data }
    }
    fragment Data on AuthorizedEvent {
        title
        syncedData { duration }
        authorizedData { tracks { uri } }
    }";

    api.query(query).vars(json!({ "ready": ready.id(), "waiting": waiting.id() }))
        .as_user(&ADMIN)
        .run().await?
        .assert_ok(json!({
            "ready": {
                "title": "Ready",
                "syncedData": { "duration": 60000.0 },
                "authorizedData": { "tracks": [{ "uri": "https://example.org/video.mp4" }] },
            },
            "waiting": { "title": "Waiting", "syncedData": null, "authorizedData": null },
        }));

    Ok(())
}

#[tokio::test]
async fn event_series() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series { title: "Animals", opencast_id: Some("animals-series") })?;
    let in_series = add!(api.db, event { title: "Cat", series: Some(series.key()) })?;
    let no_series = add!(api.db, event { title: "Dog" })?;

    // Only preloaded fields.
    let query = "query ($id: ID!) {
        eventById(id: $id) { ... on AuthorizedEvent { series { id title opencastId } } }
    }";
    api.query(query).vars(json!({ "id": in_series.id() }))
        .run().await?
        .assert_ok(json!({
            "eventById": {
                "series": {
                    "id": series.id(),
                    "title": "Animals",
                    "opencastId": "animals-series",
                },
            },
        }));
    api.query(query).vars(json!({ "id": no_series.id() }))
        .run().await?
        .assert_ok(json!({ "eventById": { "series": null } }));

    // Fields that require loading the series.
    let query = "query ($id: ID!) {
        eventById(id: $id) {
            ... on AuthorizedEvent { series { title isBookmark hasPublicVideos } }
        }
    }";
    api.query(query).vars(json!({ "id": in_series.id() }))
        .run().await?
        .assert_ok(json!({
            "eventById": {
                "series": { "title": "Animals", "isBookmark": false, "hasPublicVideos": true },
            },
        }));

    Ok(())
}

#[tokio::test]
async fn event_host_realms() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series { title: "Animals" })?;
    let event = add!(api.db, event { title: "Cat", series: Some(series.key()) })?;
    let playlist = add!(api.db, playlist { title: "Pets", entries: &[event.key()] })?;

    let video_realm = add!(api.db, realm { name: "Video" })?;
    let series_realm = add!(api.db, realm { name: "Series" })?;
    let playlist_realm = add!(api.db, realm { name: "Playlist" })?;
    add!(api.db, realm { name: "Empty" })?;
    api.db.add_video_block(video_realm.key(), event.key(), 0).await?;
    api.db.add_series_block(series_realm.key(), series.key(), 0).await?;
    api.db.add_playlist_block(playlist_realm.key(), playlist.key(), 0).await?;

    api.query(r#"query ($id: ID!) {
        eventById(id: $id) {
            ... on AuthorizedEvent {
                hostRealms { path }
                video: isReferencedByRealm(path: "/video")
                videoTrailingSlash: isReferencedByRealm(path: "/video/")
                series: isReferencedByRealm(path: "/series")
                playlist: isReferencedByRealm(path: "/playlist")
                empty: isReferencedByRealm(path: "/empty")
            }
        }
    }"#)
        .vars(json!({ "id": event.id() }))
        .run().await?
        .assert_ok_unordered(json!({
            "eventById": {
                "hostRealms": [
                    { "path": "/video" },
                    { "path": "/series" },
                    { "path": "/playlist" },
                ],
                "video": true,
                "videoTrailingSlash": true,
                "series": true,
                "playlist": true,
                "empty": false,
            },
        }));

    Ok(())
}

#[tokio::test]
async fn event_acl() -> Result<()> {
    let api = TestApi::new().await?;
    let event = add!(api.db, event {
        title: "Preview",
        read_roles: &["ROLE_STAFF", "ROLE_STUDENT"],
        write_roles: &["ROLE_STAFF"],
        preview_roles: &["ROLE_ANONYMOUS"],
    })?;

    // The ACL is visible to everyone with preview access, not only to users
    // with write access.
    api.query("query ($id: ID!) {
        eventById(id: $id) {
            ... on AuthorizedEvent {
                readRoles
                writeRoles
                previewRoles
                acl { role actions info { label } }
            }
        }
    }")
        .vars(json!({ "id": event.id() }))
        .run().await?
        .assert_ok_unordered(json!({
            "eventById": {
                "readRoles": ["ROLE_STAFF", "ROLE_STUDENT"],
                "writeRoles": ["ROLE_STAFF"],
                "previewRoles": ["ROLE_ANONYMOUS"],
                // Preview roles are not part of `acl`.
                "acl": [
                    { "role": "ROLE_STAFF", "actions": ["read", "write"], "info": null },
                    { "role": "ROLE_STUDENT", "actions": ["read"], "info": null },
                ],
            },
        }));

    Ok(())
}

#[tokio::test]
async fn event_fields() -> Result<()> {
    let api = TestApi::new().await?;
    let created: DateTime<Utc> = "2026-01-01T10:00:00Z".parse()?;
    let start: DateTime<Utc> = "2026-01-01T10:05:00Z".parse()?;
    let end: DateTime<Utc> = "2026-01-01T11:00:00Z".parse()?;
    let event = add!(api.db, event {
        title: "Cat",
        description: Some("A cat video"),
        creators: &["Alice", "Bob"],
        metadata: json!({ "dcterms": { "language": ["en"] } }),
        is_live: true,
        thumbnail: Some("https://example.org/thumbnail.jpg"),
        created: Some(created),
        start_time: Some(start),
        end_time: Some(end),
    })?;

    api.query("query ($id: ID!) {
        eventById(id: $id) {
            ... on AuthorizedEvent {
                opencastId
                description
                creators
                metadata
                isLive
                created
                tobiraDeletionTimestamp
                hasPassword
                syncedData { startTime endTime thumbnail audioOnly duration }
                authorizedData {
                    tracks { uri flavor mimetype resolution isMaster }
                    captions { uri }
                    segments { uri }
                }
            }
        }
    }")
        .vars(json!({ "id": event.id() }))
        .run().await?
        .assert_ok(json!({
            "eventById": {
                "opencastId": "cat",
                "description": "A cat video",
                "creators": ["Alice", "Bob"],
                "metadata": { "dcterms": { "language": ["en"] } },
                "isLive": true,
                "created": created,
                "tobiraDeletionTimestamp": null,
                "hasPassword": false,
                "syncedData": {
                    "startTime": start,
                    "endTime": end,
                    "thumbnail": "https://example.org/thumbnail.jpg",
                    "audioOnly": false,
                    "duration": 60000.0,
                },
                "authorizedData": {
                    "tracks": [{
                        "uri": "https://example.org/video.mp4",
                        "flavor": "presenter/preview",
                        "mimetype": "video/mp4",
                        "resolution": [1280, 720],
                        "isMaster": true,
                    }],
                    "captions": [],
                    "segments": [],
                },
            },
        }));

    Ok(())
}

#[tokio::test]
async fn deleted_event() -> Result<()> {
    let api = TestApi::new().await?;
    let event = add!(api.db, event { title: "Cat", deleted: true })?;

    // Events pending deletion are invisible, even for admins.
    api.query(r#"query ($id: ID!) {
        eventById(id: $id) { __typename }
        eventByOpencastId(id: "cat") { __typename }
        node(id: $id) { __typename }
    }"#)
        .vars(json!({ "id": event.id() }))
        .as_user(&ADMIN)
        .run().await?
        .assert_ok(json!({ "eventById": null, "eventByOpencastId": null, "node": null }));

    Ok(())
}

#[tokio::test]
async fn event_workflow_status() -> Result<()> {
    let api = TestApi::new().await?;
    let event = add!(api.db, event { title: "Cat", write_roles: &["ROLE_STAFF"] })?;

    let query = "query ($id: ID!) {
        eventById(id: $id) { ... on AuthorizedEvent { workflowStatus } }
    }";
    let vars = json!({ "id": event.id() });

    api.query(query).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "event.workflow.not-allowed" }));

    // The test config points to an Opencast host that does not exist.
    api.query(query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({ "eventById": { "workflowStatus": "UNOBTAINABLE" } }));

    Ok(())
}

#[tokio::test]
async fn event_referencing_playlists() -> Result<()> {
    let api = TestApi::new().await?;
    let event = add!(api.db, event { title: "Cat" })?;
    add!(api.db, playlist { title: "Public", entries: &[event.key()] })?;
    add!(api.db, playlist {
        title: "Staff",
        entries: &[event.key()],
        read_roles: &["ROLE_STAFF"],
    })?;
    add!(api.db, playlist { title: "Other" })?;

    let query = "query ($id: ID!) {
        eventById(id: $id) {
            ... on AuthorizedEvent {
                referencingPlaylists { __typename ... on AuthorizedPlaylist { title } }
            }
        }
    }";
    let vars = json!({ "id": event.id() });
    let playlist = |title| json!({ "__typename": "AuthorizedPlaylist", "title": title });

    api.query(query).vars(&vars)
        .run().await?
        .assert_ok_unordered(json!({
            "eventById": {
                "referencingPlaylists": [playlist("Public"), { "__typename": "NotAllowed" }],
            },
        }));
    api.query(query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok_unordered(json!({
            "eventById": { "referencingPlaylists": [playlist("Public"), playlist("Staff")] },
        }));

    Ok(())
}
