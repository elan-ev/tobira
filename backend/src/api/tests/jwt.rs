use serde_json::json;

use crate::{prelude::*, testing::db::data::add};
use super::util::{TestApi, ADMIN, JOSE_STUDENT, ROOT_REALM_ID, SABINE_INSTRUCTOR};


#[tokio::test]
async fn event_jwts() -> Result<()> {
    let api = TestApi::new().await?;
    let event = add!(api.db, event {
        title: "Preview",
        read_roles: &["ROLE_STAFF"],
        preview_roles: &["ROLE_STUDENT"],
    })?;

    let query = "query ($id: ID!) {
        eventById(id: $id) { ... on AuthorizedEvent { jwtForRead jwtForDownload } }
    }";
    let vars = json!({ "id": event.id() });

    // Preview access is not enough.
    api.query(query).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "eventById": { "jwtForRead": null, "jwtForDownload": null } }));

    for user in [&SABINE_INSTRUCTOR, &ADMIN] {
        let response = api.query(query).vars(&vars).as_user(user).run().await?;
        response.assert_no_errors();
        assert!(response.data["eventById"]["jwtForRead"].is_string());
        assert!(response.data["eventById"]["jwtForDownload"].is_string());
    }

    Ok(())
}

#[tokio::test]
async fn event_read_jwts() -> Result<()> {
    let api = TestApi::new().await?;
    add!(api.db, event { title: "Public" })?;
    add!(api.db, event { title: "Staff", read_roles: &["ROLE_STAFF"] })?;
    add!(api.db, event {
        title: "Preview",
        read_roles: &["ROLE_STAFF"],
        preview_roles: &["ROLE_STUDENT"],
    })?;

    let query = "query ($events: [String!]!) { eventReadJwts(events: $events) { event } }";
    let vars = json!({ "events": ["public", "staff", "preview", "unknown"] });

    api.query(query).vars(&vars)
        .run().await?
        .assert_ok(json!({ "eventReadJwts": [{ "event": "public" }] }));
    // Preview access is not enough.
    api.query(query).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "eventReadJwts": [{ "event": "public" }] }));
    for user in [&SABINE_INSTRUCTOR, &ADMIN] {
        api.query(query).vars(&vars).as_user(user)
            .run().await?
            .assert_ok_unordered(json!({
                "eventReadJwts": [
                    { "event": "public" },
                    { "event": "staff" },
                    { "event": "preview" },
                ],
            }));
    }

    Ok(())
}

#[tokio::test]
async fn service_jwt() -> Result<()> {
    let api = TestApi::new().await?;
    let event = add!(api.db, event {
        title: "Staff",
        read_roles: &["ROLE_STAFF"],
        write_roles: &["ROLE_STAFF"],
    })?;

    let query = "query ($service: JwtService!, $event: ID) {
        serviceJwt(service: $service, event: $event)
    }";
    let not_authorized = json!({ "kind": "NOT_AUTHORIZED" });
    let invalid_input = json!({ "kind": "INVALID_INPUT" });

    api.query(query).vars(json!({ "service": "STUDIO" }))
        .run().await?
        .assert_error(not_authorized.clone());

    for service in ["UPLOAD", "STUDIO"] {
        let vars = json!({ "service": service });
        api.query(query).vars(&vars).as_user(&JOSE_STUDENT)
            .run().await?
            .assert_error(not_authorized.clone());
        for user in [&SABINE_INSTRUCTOR, &ADMIN] {
            let response = api.query(query).vars(&vars).as_user(user).run().await?;
            response.assert_no_errors();
            assert!(response.data["serviceJwt"].is_string());
        }
    }

    // Editor: requires write access to the given event.
    let vars = json!({ "service": "EDITOR", "event": event.id() });
    api.query(query).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_error(not_authorized);
    for user in [&SABINE_INSTRUCTOR, &ADMIN] {
        let response = api.query(query).vars(&vars).as_user(user).run().await?;
        response.assert_no_errors();
        assert!(response.data["serviceJwt"].is_string());
    }

    api.query(query).vars(json!({ "service": "EDITOR" })).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_error(invalid_input.clone());
    api.query(query).vars(json!({ "service": "EDITOR", "event": ROOT_REALM_ID }))
        .as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_error(invalid_input);

    Ok(())
}
