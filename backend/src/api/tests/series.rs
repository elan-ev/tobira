use chrono::{DateTime, Utc};
use serde_json::json;

use crate::{
    api::Id,
    model::{Key, SeriesState},
    prelude::*,
    testing::db::data::add,
};
use super::util::{
    TestApi, ADMIN, JOSE_STUDENT, ROOT_REALM_ID, SABINE_INSTRUCTOR, TOBIRADMIN,
};


#[tokio::test]
async fn series_load_paths() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series {
        title: "Animals",
        opencast_id: Some("animals-series"),
        read_roles: &[],
    })?;

    let query = "query ($id: ID!, $ocId: String!) {
        seriesById(id: $id) { title }
        seriesByOpencastId(id: $ocId) { title }
        node(id: $id) { __typename id }
    }";

    // Series have no read access check: anyone can load them, even with empty
    // read roles.
    api.query(query).vars(json!({ "id": series.id(), "ocId": "animals-series" }))
        .run().await?
        .assert_ok(json!({
            "seriesById": { "title": "Animals" },
            "seriesByOpencastId": { "title": "Animals" },
            "node": { "__typename": "Series", "id": series.id() },
        }));

    api.query(query).vars(json!({ "id": Id::series(Key(9999)), "ocId": "unknown" }))
        .run().await?
        .assert_ok(json!({ "seriesById": null, "seriesByOpencastId": null, "node": null }));

    api.query("query ($id: ID!) { seriesById(id: $id) { title } }")
        .vars(json!({ "id": ROOT_REALM_ID }))
        .run().await?
        .assert_ok(json!({ "seriesById": null }));

    Ok(())
}

#[tokio::test]
async fn series_can_write() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series { title: "Animals", write_roles: &["ROLE_STAFF"] })?;

    let query = "query ($id: ID!) { seriesById(id: $id) { canWrite } }";
    let vars = json!({ "id": series.id() });

    api.query(query).vars(&vars)
        .run().await?
        .assert_ok(json!({ "seriesById": { "canWrite": false } }));
    // Tobira admins are not Opencast admins, so they only get access via roles.
    for user in [&JOSE_STUDENT, &TOBIRADMIN] {
        api.query(query).vars(&vars).as_user(user)
            .run().await?
            .assert_ok(json!({ "seriesById": { "canWrite": false } }));
    }
    for user in [&SABINE_INSTRUCTOR, &ADMIN] {
        api.query(query).vars(&vars).as_user(user)
            .run().await?
            .assert_ok(json!({ "seriesById": { "canWrite": true } }));
    }

    Ok(())
}

#[tokio::test]
async fn series_entries() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series { title: "Animals" })?;
    add!(api.db, event { title: "Public", series: Some(series.key()) })?;
    add!(api.db, event {
        title: "Staff",
        series: Some(series.key()),
        read_roles: &["ROLE_STAFF"],
    })?;
    add!(api.db, event {
        title: "Preview",
        series: Some(series.key()),
        read_roles: &["ROLE_STAFF"],
        preview_roles: &["ROLE_STUDENT"],
    })?;

    let query = "query ($id: ID!) {
        seriesById(id: $id) {
            entries { __typename ... on AuthorizedEvent { title } }
        }
    }";
    let vars = json!({ "id": series.id() });
    let event = |title| json!({ "__typename": "AuthorizedEvent", "title": title });
    let not_allowed = json!({ "__typename": "NotAllowed" });

    // Entries are not ordered by the API, the frontend sorts them.
    api.query(query).vars(&vars)
        .run().await?
        .assert_ok_unordered(json!({
            "seriesById": { "entries": [event("Public"), not_allowed, not_allowed] },
        }));
    api.query(query).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok_unordered(json!({
            "seriesById": { "entries": [event("Public"), not_allowed, event("Preview")] },
        }));
    api.query(query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok_unordered(json!({
            "seriesById": { "entries": [event("Public"), event("Staff"), event("Preview")] },
        }));

    Ok(())
}

#[tokio::test]
async fn series_public_videos_and_bookmark() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series { title: "Animals" })?;
    let event = add!(api.db, event {
        title: "Cat",
        series: Some(series.key()),
        read_roles: &["ROLE_STAFF"],
    })?;
    api.db.execute(
        "insert into bookmarks (username, series) values ('jose', $1)",
        &[&series.key()],
    ).await?;

    let query = "query ($id: ID!) { seriesById(id: $id) { hasPublicVideos isBookmark } }";
    let vars = json!({ "id": series.id() });
    let expected = |public, bookmark| json!({
        "seriesById": { "hasPublicVideos": public, "isBookmark": bookmark },
    });

    api.query(query).vars(&vars)
        .run().await?
        .assert_ok(expected(false, false));
    api.query(query).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(expected(false, true));
    api.query(query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(expected(false, false));

    event.set_read_roles(&["ROLE_ANONYMOUS"]).await?;
    api.query(query).vars(&vars)
        .run().await?
        .assert_ok(expected(true, false));

    Ok(())
}

#[tokio::test]
async fn series_host_realms() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series { title: "Animals" })?;
    let event = add!(api.db, event { title: "Cat", series: Some(series.key()) })?;
    let series_realm = add!(api.db, realm { name: "Series" })?;
    let video_realm = add!(api.db, realm { name: "Video" })?;
    api.db.add_series_block(series_realm.key(), series.key(), 0).await?;
    api.db.add_video_block(video_realm.key(), event.key(), 0).await?;

    // Only series blocks count, not blocks of events in the series.
    api.query(r#"query ($id: ID!) {
        seriesById(id: $id) {
            hostRealms { path }
            series: isReferencedByRealm(path: "/series")
            video: isReferencedByRealm(path: "/video")
        }
    }"#)
        .vars(json!({ "id": series.id() }))
        .run().await?
        .assert_ok(json!({
            "seriesById": {
                "hostRealms": [{ "path": "/series" }],
                "series": true,
                "video": false,
            },
        }));

    Ok(())
}

#[tokio::test]
async fn series_fields() -> Result<()> {
    let api = TestApi::new().await?;
    let created: DateTime<Utc> = "2026-01-01T10:00:00Z".parse()?;
    let series = add!(api.db, series {
        title: "Animals",
        description: Some("All about animals"),
        created: Some(created),
        metadata: Some(json!({ "dcterms": { "creator": ["Alice", "Bob"], "language": ["en"] } })),
    })?;

    api.query("query ($id: ID!) {
        seriesById(id: $id) {
            opencastId title description created metadata creators state tobiraDeletionTimestamp
        }
    }")
        .vars(json!({ "id": series.id() }))
        .run().await?
        .assert_ok(json!({
            "seriesById": {
                "opencastId": "animals",
                "title": "Animals",
                "description": "All about animals",
                "created": created,
                "metadata": { "dcterms": { "creator": ["Alice", "Bob"], "language": ["en"] } },
                "creators": ["Alice", "Bob"],
                "state": "READY",
                "tobiraDeletionTimestamp": null,
            },
        }));

    Ok(())
}

#[tokio::test]
async fn waiting_series() -> Result<()> {
    let api = TestApi::new().await?;
    let ready = add!(api.db, series { title: "Ready" })?;
    let waiting = add!(api.db, series { title: "Waiting", state: SeriesState::Waiting })?;

    // `updated` is `-infinity` in the DB for waiting series, which the API
    // returns as `null`.
    api.query("query ($ready: ID!, $waiting: ID!) {
        ready: seriesById(id: $ready) { state }
        waiting: seriesById(id: $waiting) { state updated }
    }")
        .vars(json!({ "ready": ready.id(), "waiting": waiting.id() }))
        .run().await?
        .assert_ok(json!({
            "ready": { "state": "READY" },
            "waiting": { "state": "WAITING", "updated": null },
        }));

    Ok(())
}

#[tokio::test]
async fn series_creators() -> Result<()> {
    let api = TestApi::new().await?;
    let no_metadata = add!(api.db, series { title: "No metadata" })?;
    let created_by = add!(api.db, series {
        title: "Created by",
        metadata: Some(json!({ "dcterms": { "createdBy": ["Alice"] } })),
    })?;
    let both = add!(api.db, series {
        title: "Both",
        metadata: Some(json!({ "dcterms": { "creator": ["Alice"], "createdBy": ["Bob"] } })),
    })?;

    // `creator` takes precedence over `createdBy`.
    api.query("query ($a: ID!, $b: ID!, $c: ID!) {
        a: seriesById(id: $a) { metadata creators }
        b: seriesById(id: $b) { creators }
        c: seriesById(id: $c) { creators }
    }")
        .vars(json!({ "a": no_metadata.id(), "b": created_by.id(), "c": both.id() }))
        .run().await?
        .assert_ok(json!({
            "a": { "metadata": null, "creators": [] },
            "b": { "creators": ["Alice"] },
            "c": { "creators": ["Alice"] },
        }));

    Ok(())
}

#[tokio::test]
async fn deleted_series() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series { title: "Animals", deleted: true })?;

    // Series pending deletion are invisible, even for admins.
    api.query(r#"query ($id: ID!) {
        seriesById(id: $id) { title }
        seriesByOpencastId(id: "animals") { title }
        node(id: $id) { __typename }
    }"#)
        .vars(json!({ "id": series.id() }))
        .as_user(&ADMIN)
        .run().await?
        .assert_ok(json!({ "seriesById": null, "seriesByOpencastId": null, "node": null }));

    Ok(())
}

#[tokio::test]
async fn series_thumbnail_stack_and_acl() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series { title: "Animals", write_roles: &["ROLE_STAFF"] })?;
    add!(api.db, event {
        title: "Public",
        series: Some(series.key()),
        thumbnail: Some("https://example.org/public.jpg"),
    })?;
    add!(api.db, event {
        title: "Staff",
        series: Some(series.key()),
        read_roles: &["ROLE_STAFF"],
    })?;

    let query = "query ($id: ID!) {
        seriesById(id: $id) {
            thumbnailStack { thumbnails { url live audioOnly state } }
            acl { role actions info { label } }
        }
    }";
    let vars = json!({ "id": series.id() });
    let public_thumbnail = Some("https://example.org/public.jpg");
    let thumbnail = |url: Option<&str>| json!({
        "url": url,
        "live": false,
        "audioOnly": false,
        "state": "READY",
    });
    let acl = json!([
        { "role": "ROLE_ANONYMOUS", "actions": ["read"], "info": null },
        { "role": "ROLE_STAFF", "actions": ["write"], "info": null },
    ]);

    // Only thumbnails of events the user can read are included.
    api.query(query).vars(&vars)
        .run().await?
        .assert_ok_unordered(json!({
            "seriesById": {
                "thumbnailStack": { "thumbnails": [thumbnail(public_thumbnail)] },
                "acl": acl,
            },
        }));
    api.query(query).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok_unordered(json!({
            "seriesById": {
                "thumbnailStack": {
                    "thumbnails": [thumbnail(public_thumbnail), thumbnail(None)],
                },
                "acl": acl,
            },
        }));

    Ok(())
}

// BUG: `numVideos` is only loaded for `mySeries`, so loading it via
// `seriesById` panics. Should be `numVideos: 1`.
#[tokio::test]
#[should_panic(expected = "unwrapped a unloaded LazyLoad")]
async fn series_num_videos() {
    let api = TestApi::new().await.unwrap();
    let series = add!(api.db, series { title: "Animals" }).unwrap();
    add!(api.db, event { title: "Cat", series: Some(series.key()) }).unwrap();

    api.query("query ($id: ID!) { seriesById(id: $id) { numVideos } }")
        .vars(json!({ "id": series.id() }))
        .run().await.unwrap()
        .assert_ok(json!({ "seriesById": { "numVideos": 1 } }));
}
