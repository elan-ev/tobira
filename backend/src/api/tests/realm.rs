use serde_json::json;

use crate::{
    api::Id,
    model::{Key, RealmOrder},
    prelude::*,
    testing::db::data::add,
};
use super::{
    realm_mutations::ADD_REALM,
    util::{
        TestApi, ADMIN, GUSTAV_PAGE_ADMIN, JOSE_STUDENT, ROOT_REALM_ID, SABINE_INSTRUCTOR,
        TOBIRADMIN,
    },
};


#[tokio::test]
async fn root_realm() -> Result<()> {
    let api = TestApi::new().await?;

    api.query("{ rootRealm { id path } }")
        .run().await?
        .assert_ok(json!({
            "rootRealm": { "id": ROOT_REALM_ID, "path": "/" },
        }));

    Ok(())
}

#[tokio::test]
async fn realm_by_path() -> Result<()> {
    let api = TestApi::new().await?;
    add!(api.db, realm { name: "Animals" })?;

    api.query(r#"{ realmByPath(path: "/animals") { name path } }"#)
        .run().await?
        .assert_ok(json!({
            "realmByPath": { "name": "Animals", "path": "/animals" },
        }));

    Ok(())
}

#[tokio::test]
async fn realm_load_paths() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals" })?;

    let query = "query ($id: ID!) {
        realmById(id: $id) { name path }
        node(id: $id) { __typename id }
    }";
    api.query(query).vars(json!({ "id": animals.id() }))
        .run().await?
        .assert_ok(json!({
            "realmById": { "name": "Animals", "path": "/animals" },
            "node": { "__typename": "Realm", "id": animals.id() },
        }));
    api.query(query).vars(json!({ "id": Id::realm(Key(9999)) }))
        .run().await?
        .assert_ok(json!({ "realmById": null, "node": null }));
    api.query("query ($id: ID!) { realmById(id: $id) { name } }")
        .vars(json!({ "id": Id::event(animals.key()) }))
        .run().await?
        .assert_ok(json!({ "realmById": null }));

    api.query(r#"{
        trailingSlash: realmByPath(path: "/animals/") { path }
        empty: realmByPath(path: "") { path }
        slash: realmByPath(path: "/") { path }
        unknown: realmByPath(path: "/plants") { path }
    }"#)
        .run().await?
        .assert_ok(json!({
            "trailingSlash": { "path": "/animals" },
            "empty": { "path": "/" },
            "slash": { "path": "/" },
            "unknown": null,
        }));

    Ok(())
}

#[tokio::test]
async fn realm_tree() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals" })?;
    let birds = add!(api.db, realm { name: "Birds", parent: animals.key() })?;
    add!(api.db, realm { name: "Crows", parent: birds.key() })?;
    add!(api.db, realm { name: "Cats", parent: animals.key() })?;

    // Children are ordered by index, which is the same for all of them here.
    // Sorting by `childOrder` (alphabetical by default) is up to the frontend.
    api.query(r#"{
        rootRealm {
            name isMainRoot isUserRoot isUserRealm numberOfDescendants
            parent { path } ancestors { path } children { path }
        }
        animals: realmByPath(path: "/animals") {
            name isMainRoot isUserRoot isUserRealm numberOfDescendants
            parent { path } ancestors { path } children { path }
        }
        crows: realmByPath(path: "/animals/birds/crows") {
            numberOfDescendants parent { path } ancestors { path } children { path }
        }
    }"#)
        .run().await?
        .assert_ok_unordered(json!({
            "rootRealm": {
                "name": null,
                "isMainRoot": true,
                "isUserRoot": false,
                "isUserRealm": false,
                "numberOfDescendants": 4,
                "parent": null,
                "ancestors": [],
                "children": [{ "path": "/animals" }],
            },
            "animals": {
                "name": "Animals",
                "isMainRoot": false,
                "isUserRoot": false,
                "isUserRealm": false,
                "numberOfDescendants": 3,
                "parent": { "path": "/" },
                "ancestors": [],
                "children": [{ "path": "/animals/birds" }, { "path": "/animals/cats" }],
            },
            "crows": {
                "numberOfDescendants": 0,
                "parent": { "path": "/animals/birds" },
                "ancestors": [{ "path": "/animals" }, { "path": "/animals/birds" }],
                "children": [],
            },
        }));

    // Ancestors are ordered from the top.
    api.query(r#"{ realmByPath(path: "/animals/birds/crows") { ancestors { path } } }"#)
        .run().await?
        .assert_ok(json!({
            "realmByPath": { "ancestors": [{ "path": "/animals" }, { "path": "/animals/birds" }] },
        }));

    Ok(())
}

#[tokio::test]
async fn realm_nav() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals" })?;
    let birds = add!(api.db, realm { name: "Birds", parent: animals.key() })?;
    add!(api.db, realm { name: "Crows", parent: birds.key() })?;
    add!(api.db, realm { name: "Cats", parent: animals.key() })?;

    let query = "query ($path: String!) {
        realmByPath(path: $path) {
            nav {
                header { name path hasChildren }
                list { name path hasChildren }
                listOrder
            }
        }
    }";
    let item = |name: Option<&str>, path, has_children| json!({
        "name": name,
        "path": path,
        "hasChildren": has_children,
    });
    let nav = |header, list| json!({
        "realmByPath": { "nav": { "header": header, "list": list, "listOrder": "ALPHABETIC_ASC" } },
    });
    let root = item(None, "", true);
    let animals = item(Some("Animals"), "/animals", true);
    let birds = item(Some("Birds"), "/animals/birds", true);
    let cats = item(Some("Cats"), "/animals/cats", false);

    // Main root: only children.
    api.query(query).vars(json!({ "path": "/" }))
        .run().await?
        .assert_ok(nav(json!([]), json!([animals])));

    // Realm with children: parent and itself, then its children. Note that
    // the root realm has the path "" here.
    api.query(query).vars(json!({ "path": "/animals" }))
        .run().await?
        .assert_ok_unordered(nav(json!([root, animals]), json!([birds, cats])));

    // Leaf: grandparent and parent, then its siblings (including itself).
    api.query(query).vars(json!({ "path": "/animals/cats" }))
        .run().await?
        .assert_ok_unordered(nav(json!([root, animals]), json!([birds, cats])));
    api.query(query).vars(json!({ "path": "/animals/birds/crows" }))
        .run().await?
        .assert_ok(nav(
            json!([animals, birds]),
            json!([item(Some("Crows"), "/animals/birds/crows", false)]),
        ));

    Ok(())
}

#[tokio::test]
async fn user_realm_nav() -> Result<()> {
    let api = TestApi::new().await?;
    let response = api.query("mutation { createMyUserRealm { id } }")
        .as_user(&JOSE_STUDENT)
        .run().await?;
    let user_realm = response.data["createMyUserRealm"]["id"].clone();
    for name in ["Talks", "Videos"] {
        api.query(ADD_REALM)
            .vars(json!({ "parent": user_realm, "name": name, "path": name.to_lowercase() }))
            .as_user(&JOSE_STUDENT)
            .run().await?
            .assert_no_errors();
    }
    let response = api.query(r#"{ realmByPath(path: "/@jose/videos") { id } }"#).run().await?;
    let videos = response.data["realmByPath"]["id"].clone();
    api.query(ADD_REALM)
        .vars(json!({ "parent": videos, "name": "Old", "path": "old" }))
        .as_user(&JOSE_STUDENT)
        .run().await?
        .assert_no_errors();

    let query = "query ($path: String!) {
        realmByPath(path: $path) {
            nav {
                header { name path hasChildren }
                list { name path hasChildren }
                listOrder
            }
        }
    }";
    let item = |name: Option<&str>, path, has_children| json!({
        "name": name,
        "path": path,
        "hasChildren": has_children,
    });
    let nav = |header, list| json!({
        "realmByPath": { "nav": { "header": header, "list": list, "listOrder": "ALPHABETIC_ASC" } },
    });
    // The main root realm is treated as parent of user root realms.
    let root = item(None, "", false);
    let jose = item(Some("José Carreño Quiñones"), "/@jose", true);
    let talks = item(Some("Talks"), "/@jose/talks", false);
    let videos = item(Some("Videos"), "/@jose/videos", true);

    api.query(query).vars(json!({ "path": "/@jose" }))
        .run().await?
        .assert_ok_unordered(nav(json!([root, jose]), json!([talks, videos])));
    api.query(query).vars(json!({ "path": "/@jose/talks" }))
        .run().await?
        .assert_ok_unordered(nav(json!([root, jose]), json!([talks, videos])));
    api.query(query).vars(json!({ "path": "/@jose/videos/old" }))
        .run().await?
        .assert_ok(nav(
            json!([jose, videos]),
            json!([item(Some("Old"), "/@jose/videos/old", false)]),
        ));

    Ok(())
}

const PERMISSIONS: &str = r#"{
    root: rootRealm { ...Permissions }
    animals: realmByPath(path: "/animals") { ...Permissions }
    cats: realmByPath(path: "/animals/cats") { ...Permissions }
}
fragment Permissions on Realm { isCurrentUserPageAdmin canCurrentUserModerate }"#;

#[tokio::test]
async fn realm_permissions() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm {
        name: "Animals",
        moderator_roles: &["ROLE_STUDENT", "ROLE_STAFF"],
        admin_roles: &["ROLE_STAFF"],
    })?;
    // Inherits the roles of `/animals`.
    add!(api.db, realm { name: "Cats", parent: animals.key() })?;

    let none = json!({ "isCurrentUserPageAdmin": false, "canCurrentUserModerate": false });
    let moderator = json!({ "isCurrentUserPageAdmin": false, "canCurrentUserModerate": true });
    let admin = json!({ "isCurrentUserPageAdmin": true, "canCurrentUserModerate": true });

    api.query(PERMISSIONS)
        .run().await?
        .assert_ok(json!({ "root": none, "animals": none, "cats": none }));
    api.query(PERMISSIONS).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "root": none, "animals": moderator, "cats": moderator }));
    api.query(PERMISSIONS).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({ "root": none, "animals": admin, "cats": admin }));
    for user in [&GUSTAV_PAGE_ADMIN, &TOBIRADMIN, &ADMIN] {
        api.query(PERMISSIONS).as_user(user)
            .run().await?
            .assert_ok(json!({ "root": admin, "animals": admin, "cats": admin }));
    }

    Ok(())
}

#[tokio::test]
async fn realm_admin_role_without_moderator_role() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals", admin_roles: &["ROLE_STAFF"] })?;
    add!(api.db, realm { name: "Cats", parent: animals.key() })?;

    // Page admin rights imply moderator rights.
    let admin = json!({ "isCurrentUserPageAdmin": true, "canCurrentUserModerate": true });
    let none = json!({ "isCurrentUserPageAdmin": false, "canCurrentUserModerate": false });
    api.query(PERMISSIONS).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({ "root": none, "animals": admin, "cats": admin }));

    Ok(())
}

#[tokio::test]
async fn user_realm_permissions() -> Result<()> {
    let api = TestApi::new().await?;
    let response = api.query("mutation {
        createMyUserRealm { id path isUserRealm isUserRoot isMainRoot ownerDisplayName }
    }")
        .as_user(&JOSE_STUDENT)
        .run().await?;
    let id = response.data["createMyUserRealm"]["id"].clone();
    response.assert_ok(json!({
        "createMyUserRealm": {
            "id": id,
            "path": "/@jose",
            "isUserRealm": true,
            "isUserRoot": true,
            "isMainRoot": false,
            "ownerDisplayName": "José Carreño Quiñones",
        },
    }));

    api.query(ADD_REALM).vars(json!({ "parent": id, "name": "Sub", "path": "sub" }))
        .as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "addRealm": { "name": "Sub", "path": "/@jose/sub" } }));

    let query = r#"{
        root: realmByPath(path: "/@jose") { ...Permissions }
        sub: realmByPath(path: "/@jose/sub") { ...Permissions }
    }
    fragment Permissions on Realm { isCurrentUserPageAdmin canCurrentUserModerate }"#;
    let none = json!({ "isCurrentUserPageAdmin": false, "canCurrentUserModerate": false });
    let admin = json!({ "isCurrentUserPageAdmin": true, "canCurrentUserModerate": true });

    api.query(query)
        .run().await?
        .assert_ok(json!({ "root": none, "sub": none }));
    api.query(query).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({ "root": none, "sub": none }));
    for user in [&JOSE_STUDENT, &GUSTAV_PAGE_ADMIN, &TOBIRADMIN, &ADMIN] {
        api.query(query).as_user(user)
            .run().await?
            .assert_ok(json!({ "root": admin, "sub": admin }));
    }

    Ok(())
}

#[tokio::test]
async fn realm_acl() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm {
        name: "Animals",
        moderator_roles: &["ROLE_STUDENT"],
        admin_roles: &["ROLE_STAFF"],
    })?;
    add!(api.db, realm { name: "Cats", parent: animals.key(), moderator_roles: &["ROLE_TUTOR"] })?;

    api.query(r#"{
        realmByPath(path: "/animals/cats") {
            ownAcl { role actions info { label } }
            inheritedAcl { role actions info { label } }
        }
    }"#)
        .run().await?
        .assert_ok_unordered(json!({
            "realmByPath": {
                "ownAcl": [
                    { "role": "ROLE_TUTOR", "actions": ["tobira:realm:moderate"], "info": null },
                ],
                "inheritedAcl": [
                    { "role": "ROLE_STUDENT", "actions": ["tobira:realm:moderate"], "info": null },
                    { "role": "ROLE_STAFF", "actions": ["tobira:realm:admin"], "info": null },
                ],
            },
        }));

    Ok(())
}

#[tokio::test]
async fn realm_fields() -> Result<()> {
    let api = TestApi::new().await?;
    add!(api.db, realm { name: "Animals", index: 3, child_order: RealmOrder::ByIndex })?;

    api.query(r#"{
        rootRealm { name pathSegment nameSource { __typename } }
        realmByPath(path: "/animals") {
            name
            pathSegment
            index
            childOrder
            ownerDisplayName
            nameSource { __typename ... on PlainRealmName { name } }
        }
        upperCase: realmByPath(path: "/Animals") { name }
    }"#)
        .run().await?
        .assert_ok(json!({
            "rootRealm": { "name": null, "pathSegment": "", "nameSource": null },
            "realmByPath": {
                "name": "Animals",
                "pathSegment": "animals",
                "index": 3,
                "childOrder": "BY_INDEX",
                "ownerDisplayName": null,
                "nameSource": { "__typename": "PlainRealmName", "name": "Animals" },
            },
            // Paths are case sensitive.
            "upperCase": null,
        }));

    Ok(())
}

#[tokio::test]
async fn realm_children_by_index() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals", child_order: RealmOrder::ByIndex })?;
    add!(api.db, realm { name: "Cats", parent: animals.key(), index: 2 })?;
    add!(api.db, realm { name: "Birds", parent: animals.key(), index: 0 })?;
    add!(api.db, realm { name: "Dogs", parent: animals.key(), index: 1 })?;

    api.query(r#"{
        realmByPath(path: "/animals") {
            children { path }
            nav { list { path } listOrder }
        }
    }"#)
        .run().await?
        .assert_ok(json!({
            "realmByPath": {
                "children": [
                    { "path": "/animals/birds" },
                    { "path": "/animals/dogs" },
                    { "path": "/animals/cats" },
                ],
                "nav": {
                    "list": [
                        { "path": "/animals/birds" },
                        { "path": "/animals/dogs" },
                        { "path": "/animals/cats" },
                    ],
                    "listOrder": "BY_INDEX",
                },
            },
        }));

    Ok(())
}

#[tokio::test]
async fn realm_name_from_block() -> Result<()> {
    let api = TestApi::new().await?;
    let series = add!(api.db, series { title: "Cat videos" })?;
    let event = add!(api.db, event { title: "Best cat" })?;

    let cats = add!(api.db, realm { name: "Cats" })?;
    let series_block = api.db.add_series_block(cats.key(), series.key(), 0).await?;
    cats.set_name_from_block(series_block).await?;
    add!(api.db, realm { name: "Kittens", parent: cats.key() })?;
    let video = add!(api.db, realm { name: "Video" })?;
    let video_block = api.db.add_video_block(video.key(), event.key(), 0).await?;
    video.set_name_from_block(video_block).await?;

    api.query(r#"{
        cats: realmByPath(path: "/cats") {
            name
            nameSource { __typename ... on RealmNameFromBlock { block { id } } }
        }
        video: realmByPath(path: "/video") { name }
        kittens: realmByPath(path: "/cats/kittens") {
            ancestors { name }
            nav { header { name } }
        }
    }"#)
        .run().await?
        .assert_ok(json!({
            "cats": {
                "name": "Cat videos",
                "nameSource": {
                    "__typename": "RealmNameFromBlock",
                    "block": { "id": Id::block(series_block) },
                },
            },
            "video": { "name": "Best cat" },
            // The derived name is also used in other places.
            "kittens": {
                "ancestors": [{ "name": "Cat videos" }],
                "nav": { "header": [{ "name": null }, { "name": "Cat videos" }] },
            },
        }));

    // Without the series, the realm has no name.
    series.delete().await?;
    api.query(r#"{ realmByPath(path: "/cats") { name nameSource { __typename } } }"#)
        .run().await?
        .assert_ok(json!({
            "realmByPath": { "name": null, "nameSource": { "__typename": "RealmNameFromBlock" } },
        }));

    Ok(())
}

#[tokio::test]
async fn realm_acl_without_inherited_roles() -> Result<()> {
    let api = TestApi::new().await?;
    add!(api.db, realm { name: "Animals", moderator_roles: &["ROLE_STUDENT"] })?;

    api.query(r#"{
        rootRealm { ownAcl { role } inheritedAcl { role } }
        realmByPath(path: "/animals") { inheritedAcl { role } }
    }"#)
        .run().await?
        .assert_ok(json!({
            "rootRealm": { "ownAcl": [], "inheritedAcl": [] },
            "realmByPath": { "inheritedAcl": [] },
        }));

    Ok(())
}
