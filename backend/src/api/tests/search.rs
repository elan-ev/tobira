//! Search tests that do not need Meilisearch.

use serde_json::json;

use crate::{prelude::*, testing::db::data::add};
use super::util::{TestApi, ADMIN, JOSE_STUDENT, SABINE_INSTRUCTOR};


const SEARCH: &str = "query ($query: String!) {
    search(query: $query, filters: {}) {
        __typename
        ... on SearchResults {
            totalHits
            items { __typename ... on SearchEvent { title userIsAuthorized } }
        }
    }
}";

#[tokio::test]
async fn search_empty_query() -> Result<()> {
    let api = TestApi::new().await?;

    api.query(SEARCH).vars(json!({ "query": "" }))
        .run().await?
        .assert_ok(json!({ "search": { "__typename": "EmptyQuery" } }));

    Ok(())
}

#[tokio::test]
async fn search_by_opencast_id() -> Result<()> {
    let api = TestApi::new().await?;
    let oc_id = "3a6e4c1d-0b5f-4c2e-9a7d-1e2f3a4b5c6d";
    add!(api.db, event {
        title: "Preview",
        opencast_id: Some(oc_id),
        read_roles: &["ROLE_STAFF"],
        preview_roles: &["ROLE_STUDENT"],
    })?;

    // Surrounding whitespace is ignored.
    let vars = json!({ "query": format!(" {oc_id} ") });
    let results = |items| json!({
        "search": { "__typename": "SearchResults", "totalHits": 1, "items": items },
    });

    api.query(SEARCH).vars(&vars)
        .run().await?
        .assert_ok(json!({
            "search": { "__typename": "SearchResults", "totalHits": 0, "items": [] },
        }));
    api.query(SEARCH).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(results(json!([
            { "__typename": "SearchEvent", "title": "Preview", "userIsAuthorized": false },
        ])));
    for user in [&SABINE_INSTRUCTOR, &ADMIN] {
        api.query(SEARCH).vars(&vars).as_user(user)
            .run().await?
            .assert_ok(results(json!([
                { "__typename": "SearchEvent", "title": "Preview", "userIsAuthorized": true },
            ])));
    }

    Ok(())
}

#[tokio::test]
async fn search_by_opencast_id_upper_case() -> Result<()> {
    let api = TestApi::new().await?;
    let oc_id = "3a6e4c1d-0b5f-4c2e-9a7d-1e2f3a4b5c6d";
    add!(api.db, event { title: "Cat", opencast_id: Some(oc_id) })?;

    // Opencast IDs are opaque strings and thus compared case-sensitively. A
    // query that looks like a UUID is only looked up as Opencast ID, so
    // nothing is found.
    api.query(SEARCH).vars(json!({ "query": oc_id.to_uppercase() }))
        .run().await?
        .assert_ok(json!({
            "search": { "__typename": "SearchResults", "totalHits": 0, "items": [] },
        }));

    Ok(())
}

#[tokio::test]
async fn search_by_opencast_id_deleted() -> Result<()> {
    let api = TestApi::new().await?;
    let oc_id = "3a6e4c1d-0b5f-4c2e-9a7d-1e2f3a4b5c6d";
    add!(api.db, event { title: "Cat", opencast_id: Some(oc_id), deleted: true })?;

    // Events pending deletion are not found, even by admins.
    api.query(SEARCH).vars(json!({ "query": oc_id })).as_user(&ADMIN)
        .run().await?
        .assert_ok(json!({
            "search": { "__typename": "SearchResults", "totalHits": 0, "items": [] },
        }));

    Ok(())
}

#[tokio::test]
async fn search_requires_login() -> Result<()> {
    let api = TestApi::new().await?;

    for query in [
        r#"{ searchAllEvents(query: "cat", writableOnly: false) { __typename } }"#,
        r#"{ searchAllSeries(query: "cat", writableOnly: false) { __typename } }"#,
        r#"{ searchAllPlaylists(query: "cat", writableOnly: false) { __typename } }"#,
        r#"{ searchKnownUsers(query: "cat") { __typename } }"#,
    ] {
        api.query(query)
            .run().await?
            .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "mutation.not-logged-in" }));
    }

    Ok(())
}

#[tokio::test]
async fn search_unavailable() -> Result<()> {
    let api = TestApi::new().await?;

    // The test config points to a Meilisearch host that does not exist.
    api.query(SEARCH).vars(json!({ "query": "cat" }))
        .run().await?
        .assert_ok(json!({ "search": { "__typename": "SearchUnavailable" } }));

    for query in [
        r#"{ result: searchAllEvents(query: "cat", writableOnly: false) { __typename } }"#,
        r#"{ result: searchAllSeries(query: "cat", writableOnly: false) { __typename } }"#,
        r#"{ result: searchAllPlaylists(query: "cat", writableOnly: false) { __typename } }"#,
    ] {
        api.query(query).as_user(&SABINE_INSTRUCTOR)
            .run().await?
            .assert_ok(json!({ "result": { "__typename": "SearchUnavailable" } }));
    }

    Ok(())
}
