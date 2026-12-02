use serde_json::{json, Value};

use std::collections::HashSet;

use crate::{
    api::Id,
    model::Key,
    prelude::*,
    search::IndexItemKind,
    testing::db::data::add,
};
use super::util::{
    TestApi, ADMIN, GUSTAV_PAGE_ADMIN, JOSE_STUDENT, ROOT_REALM_ID, SABINE_INSTRUCTOR, TOBIRADMIN,
};


pub(super) const ADD_REALM: &str = "mutation ($parent: ID!, $name: String!, $path: String!) {
    addRealm(realm: { parent: $parent, name: $name, pathSegment: $path }) {
        name path
    }
}";

const RENAME_REALM: &str = "mutation ($id: ID!, $name: UpdatedRealmName!) {
    renameRealm(id: $id, name: $name) {
        name
        nameSource { __typename }
    }
}";

const SET_CHILD_ORDER: &str = "mutation ($parent: ID!, $order: RealmOrder!, $indices: [ChildIndex!]) {
    setChildOrder(parent: $parent, childOrder: $order, childIndices: $indices) {
        childOrder
        children { path index }
    }
}";

const UPDATE_REALM: &str = "mutation ($id: ID!, $set: UpdateRealm!) {
    updateRealm(id: $id, set: $set) { path }
}";

const REMOVE_REALM: &str = "mutation ($id: ID!) {
    removeRealm(id: $id) { parent { path } }
}";

const UPDATE_PERMISSIONS: &str = "mutation ($id: ID!, $permissions: UpdatedPermissions!) {
    updatePermissions(id: $id, permissions: $permissions) {
        ownAcl { role actions }
    }
}";

const CREATE_MY_USER_REALM: &str = "mutation { createMyUserRealm { id path } }";


#[tokio::test]
async fn add_realm() -> Result<()> {
    let api = TestApi::new().await?;
    let vars = json!({ "parent": ROOT_REALM_ID, "name": "Animals", "path": "animals" });

    api.query(ADD_REALM).vars(&vars).as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_ok(json!({
            "addRealm": { "name": "Animals", "path": "/animals" },
        }));

    // The mutation was committed, so the realm is visible in later requests.
    api.query(r#"{ realmByPath(path: "/animals") { name } }"#)
        .run().await?
        .assert_ok(json!({
            "realmByPath": { "name": "Animals" },
        }));

    Ok(())
}

#[tokio::test]
async fn add_realm_not_allowed() -> Result<()> {
    let api = TestApi::new().await?;
    let vars = json!({ "parent": ROOT_REALM_ID, "name": "Animals", "path": "animals" });

    api.query(ADD_REALM).vars(&vars)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "mutation.not-logged-in" }));

    api.query(ADD_REALM).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "realm.no-moderator-rights" }));

    api.query(r#"{ realmByPath(path: "/animals") { name } }"#)
        .run().await?
        .assert_ok(json!({ "realmByPath": null }));

    Ok(())
}

#[tokio::test]
async fn add_realm_path_collision() -> Result<()> {
    let api = TestApi::new().await?;
    let vars = json!({ "parent": ROOT_REALM_ID, "name": "Animals", "path": "animals" });

    api.query(ADD_REALM).vars(&vars).as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_no_errors();

    api.query(ADD_REALM).vars(&vars).as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT", "key": "realm.path-collision" }));

    Ok(())
}

#[tokio::test]
async fn add_realm_roles() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals", moderator_roles: &["ROLE_STUDENT"] })?;
    let acl_query = "query ($path: String!) {
        realmByPath(path: $path) {
            ownAcl { role actions }
            isCurrentUserPageAdmin
        }
    }";

    // The creator's user role is added as moderator and admin role. That makes
    // Jose page admin of the new realm, although he is only moderator of the
    // parent.
    let vars = json!({ "parent": animals.id(), "name": "Cats", "path": "cats" });
    api.query(ADD_REALM).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "addRealm": { "name": "Cats", "path": "/animals/cats" } }));
    api.query(acl_query).vars(json!({ "path": "/animals/cats" })).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok_unordered(json!({
            "realmByPath": {
                "ownAcl": [{
                    "role": "ROLE_USER_JOSE",
                    "actions": ["tobira:realm:moderate", "tobira:realm:admin"],
                }],
                "isCurrentUserPageAdmin": true,
            },
        }));

    // Same for admins.
    let vars = json!({ "parent": ROOT_REALM_ID, "name": "Plants", "path": "plants" });
    api.query(ADD_REALM).vars(&vars).as_user(&ADMIN)
        .run().await?
        .assert_no_errors();
    api.query(acl_query).vars(json!({ "path": "/plants" }))
        .run().await?
        .assert_ok_unordered(json!({
            "realmByPath": {
                "ownAcl": [{
                    "role": "ROLE_USER_ADMIN",
                    "actions": ["tobira:realm:moderate", "tobira:realm:admin"],
                }],
                "isCurrentUserPageAdmin": false,
            },
        }));

    // But not in the own user realm.
    let response = api.query(CREATE_MY_USER_REALM).as_user(&JOSE_STUDENT).run().await?;
    let user_realm = response.data["createMyUserRealm"]["id"].clone();
    let vars = json!({ "parent": user_realm, "name": "Sub", "path": "sub" });
    api.query(ADD_REALM).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_no_errors();
    api.query(acl_query).vars(json!({ "path": "/@jose/sub" }))
        .run().await?
        .assert_ok(json!({
            "realmByPath": { "ownAcl": [], "isCurrentUserPageAdmin": false },
        }));

    Ok(())
}

#[tokio::test]
async fn add_realm_invalid() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals" })?;
    let add = |parent: Id, path: &str| api.query(ADD_REALM)
        .vars(json!({ "parent": parent, "name": "Foo", "path": path }))
        .as_user(&GUSTAV_PAGE_ADMIN);

    add(Id::realm(Key(9999)), "foo").run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));
    add(Id::event(animals.key()), "foo").run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));

    // Some paths are reserved at the top level, but fine below.
    add(ROOT_REALM_ID, "robots.txt").run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT", "key": "realm.path-is-reserved" }));
    add(animals.id(), "robots.txt").run().await?
        .assert_ok(json!({ "addRealm": { "name": "Foo", "path": "/animals/robots.txt" } }));

    // Invalid path segments are rejected by the DB. The frontend checks this
    // as well, so there is no translation key.
    add(ROOT_REALM_ID, "a b").run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));
    add(ROOT_REALM_ID, "").run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));

    Ok(())
}

#[tokio::test]
async fn rename_realm() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals", moderator_roles: &["ROLE_STUDENT"] })?;
    let series = add!(api.db, series { title: "Cat videos" })?;
    let block = api.db.add_series_block(animals.key(), series.key(), 0).await?;
    let plain = json!({ "id": animals.id(), "name": { "plain": "Beasts" } });

    api.query(RENAME_REALM).vars(&plain)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "mutation.not-logged-in" }));
    api.query(RENAME_REALM).vars(&plain).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "realm.no-moderator-rights" }));

    // Moderator rights are sufficient.
    api.query(RENAME_REALM).vars(&plain).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({
            "renameRealm": { "name": "Beasts", "nameSource": { "__typename": "PlainRealmName" } },
        }));

    let vars = json!({ "id": animals.id(), "name": { "block": Id::block(block) } });
    api.query(RENAME_REALM).vars(vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({
            "renameRealm": {
                "name": "Cat videos",
                "nameSource": { "__typename": "RealmNameFromBlock" },
            },
        }));

    api.query(RENAME_REALM).vars(&plain).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({
            "renameRealm": { "name": "Beasts", "nameSource": { "__typename": "PlainRealmName" } },
        }));

    // Only the main root realm may have no name.
    api.query(RENAME_REALM).vars(json!({ "id": ROOT_REALM_ID, "name": {} }))
        .as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_ok(json!({ "renameRealm": { "name": null, "nameSource": null } }));

    Ok(())
}

#[tokio::test]
async fn rename_realm_invalid() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals" })?;
    let plants = add!(api.db, realm { name: "Plants" })?;
    let series = add!(api.db, series { title: "Cat videos" })?;
    let block = api.db.add_series_block(animals.key(), series.key(), 0).await?;
    let rename = |name: Value| api.query(RENAME_REALM)
        .vars(json!({ "id": animals.id(), "name": name }))
        .as_user(&GUSTAV_PAGE_ADMIN);

    rename(json!({})).run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));
    rename(json!({ "plain": "Beasts", "block": Id::block(block) })).run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));
    rename(json!({ "block": animals.id() })).run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));

    // BUG: these are rejected by the DB, but result in internal server errors
    // instead of invalid input errors (see TODO in `Realm::rename`).
    rename(json!({ "block": Id::block(Key(9999)) })).run().await?
        .assert_error(json!({ "kind": "INTERNAL_SERVER_ERROR" }));
    api.query(RENAME_REALM)
        .vars(json!({ "id": plants.id(), "name": { "block": Id::block(block) } }))
        .as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_error(json!({ "kind": "INTERNAL_SERVER_ERROR" }));

    api.query("{ realmByPath(path: \"/animals\") { name } }")
        .run().await?
        .assert_ok(json!({ "realmByPath": { "name": "Animals" } }));

    Ok(())
}

#[tokio::test]
async fn set_child_order() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals", moderator_roles: &["ROLE_STUDENT"] })?;
    let cats = add!(api.db, realm { name: "Cats", parent: animals.key() })?;
    let birds = add!(api.db, realm { name: "Birds", parent: animals.key() })?;
    let dogs = add!(api.db, realm { name: "Dogs", parent: animals.key() })?;
    let by_index = json!({
        "parent": animals.id(),
        "order": "BY_INDEX",
        "indices": [
            { "id": dogs.id(), "index": 0 },
            { "id": cats.id(), "index": 1 },
            { "id": birds.id(), "index": 2 },
        ],
    });

    api.query(SET_CHILD_ORDER).vars(&by_index)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "mutation.not-logged-in" }));
    api.query(SET_CHILD_ORDER).vars(&by_index).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "realm.no-moderator-rights" }));

    // Moderator rights are sufficient.
    api.query(SET_CHILD_ORDER).vars(&by_index).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({
            "setChildOrder": {
                "childOrder": "BY_INDEX",
                "children": [
                    { "path": "/animals/dogs", "index": 0 },
                    { "path": "/animals/cats", "index": 1 },
                    { "path": "/animals/birds", "index": 2 },
                ],
            },
        }));

    // Other orders reset the indices to the default.
    api.query(SET_CHILD_ORDER)
        .vars(json!({ "parent": animals.id(), "order": "ALPHABETIC_DESC" }))
        .as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok_unordered(json!({
            "setChildOrder": {
                "childOrder": "ALPHABETIC_DESC",
                "children": [
                    { "path": "/animals/dogs", "index": i32::MAX },
                    { "path": "/animals/cats", "index": i32::MAX },
                    { "path": "/animals/birds", "index": i32::MAX },
                ],
            },
        }));

    Ok(())
}

#[tokio::test]
async fn set_child_order_invalid() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals" })?;
    let cats = add!(api.db, realm { name: "Cats", parent: animals.key() })?;
    let birds = add!(api.db, realm { name: "Birds", parent: animals.key() })?;
    let plants = add!(api.db, realm { name: "Plants" })?;
    let set = |parent: Id, order: &str, indices: Value| api.query(SET_CHILD_ORDER)
        .vars(json!({ "parent": parent, "order": order, "indices": indices }))
        .as_user(&GUSTAV_PAGE_ADMIN);
    let index = |realm: Id, index: i32| json!({ "id": realm, "index": index });

    let cases = [
        // Unknown parent
        set(Id::realm(Key(9999)), "ALPHABETIC_ASC", json!(null)),
        // Indices are required for `BY_INDEX` and forbidden otherwise.
        set(animals.id(), "BY_INDEX", json!(null)),
        set(animals.id(), "ALPHABETIC_ASC", json!([index(cats.id(), 0), index(birds.id(), 1)])),
        // Duplicate index
        set(animals.id(), "BY_INDEX", json!([index(cats.id(), 0), index(birds.id(), 0)])),
        // Missing child
        set(animals.id(), "BY_INDEX", json!([index(cats.id(), 0)])),
        // Not a child
        set(animals.id(), "BY_INDEX", json!([index(cats.id(), 0), index(plants.id(), 1)])),
        // Not a realm
        set(animals.id(), "BY_INDEX", json!([index(cats.id(), 0), index(Id::event(birds.key()), 1)])),
    ];
    for query in cases {
        query.run().await?.assert_error(json!({ "kind": "INVALID_INPUT" }));
    }

    api.query(r#"{ realmByPath(path: "/animals") { childOrder children { index } } }"#)
        .run().await?
        .assert_ok(json!({
            "realmByPath": {
                "childOrder": "ALPHABETIC_ASC",
                "children": [{ "index": i32::MAX }, { "index": i32::MAX }],
            },
        }));

    Ok(())
}

#[tokio::test]
async fn update_realm_path() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm {
        name: "Animals",
        moderator_roles: &["ROLE_STUDENT"],
        admin_roles: &["ROLE_STAFF"],
    })?;
    let cats = add!(api.db, realm { name: "Cats", parent: animals.key() })?;
    add!(api.db, realm { name: "Kittens", parent: cats.key() })?;
    let vars = json!({ "id": animals.id(), "set": { "pathSegment": "beasts" } });

    api.query(UPDATE_REALM).vars(&vars)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "mutation.not-logged-in" }));
    // Moderator rights are not sufficient.
    api.query(UPDATE_REALM).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "realm.no-page-admin-rights" }));

    api.query(UPDATE_REALM).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({ "updateRealm": { "path": "/beasts" } }));

    // Paths of descendants are updated as well.
    api.query(r#"{
        old: realmByPath(path: "/animals/cats/kittens") { path }
        new: realmByPath(path: "/beasts/cats/kittens") { path }
    }"#)
        .run().await?
        .assert_ok(json!({ "old": null, "new": { "path": "/beasts/cats/kittens" } }));

    // Some paths are reserved at the top level, but fine below.
    // BUG: no translation key, unlike `addRealm` ("realm.path-is-reserved").
    api.query(UPDATE_REALM)
        .vars(json!({ "id": animals.id(), "set": { "pathSegment": "robots.txt" } }))
        .as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));
    api.query(UPDATE_REALM)
        .vars(json!({ "id": cats.id(), "set": { "pathSegment": "robots.txt" } }))
        .as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({ "updateRealm": { "path": "/beasts/robots.txt" } }));

    // The path of user root realms is fixed.
    let response = api.query(CREATE_MY_USER_REALM).as_user(&JOSE_STUDENT).run().await?;
    let user_realm = response.data["createMyUserRealm"]["id"].clone();
    api.query(UPDATE_REALM)
        .vars(json!({ "id": user_realm, "set": { "pathSegment": "@jose2" } }))
        .as_user(&JOSE_STUDENT)
        .run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));

    Ok(())
}

#[tokio::test]
async fn update_realm_invalid() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals" })?;
    add!(api.db, realm { name: "Plants" })?;
    let update = |id: Id, set: Value| api.query(UPDATE_REALM)
        .vars(json!({ "id": id, "set": set }))
        .as_user(&GUSTAV_PAGE_ADMIN);

    update(Id::realm(Key(9999)), json!({ "pathSegment": "beasts" })).run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));
    update(animals.id(), json!({ "parent": Id::event(Key(0)) })).run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));

    // BUG: these are rejected by the DB, but result in internal server errors.
    // `addRealm` returns "realm.path-collision" and an invalid input error
    // for the first two.
    update(animals.id(), json!({ "pathSegment": "plants" })).run().await?
        .assert_error(json!({ "kind": "INTERNAL_SERVER_ERROR" }));
    update(animals.id(), json!({ "pathSegment": "a b" })).run().await?
        .assert_error(json!({ "kind": "INTERNAL_SERVER_ERROR" }));
    update(animals.id(), json!({ "parent": Id::realm(Key(9999)) })).run().await?
        .assert_error(json!({ "kind": "INTERNAL_SERVER_ERROR" }));

    api.query(r#"{ realmByPath(path: "/animals") { path } }"#)
        .run().await?
        .assert_ok(json!({ "realmByPath": { "path": "/animals" } }));

    Ok(())
}

#[tokio::test]
async fn update_realm_parent() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals", moderator_roles: &["ROLE_STUDENT"] })?;
    let birds = add!(api.db, realm { name: "Birds", parent: animals.key() })?;
    let crows = add!(api.db, realm { name: "Crows", parent: birds.key() })?;

    // Jose creates a realm, making him its page admin.
    let response = api.query(ADD_REALM)
        .vars(json!({ "parent": animals.id(), "name": "Cats", "path": "cats" }))
        .as_user(&JOSE_STUDENT)
        .run().await?;
    response.assert_no_errors();
    let response = api.query(r#"{ realmByPath(path: "/animals/cats") { id } }"#).run().await?;
    let cats = response.data["realmByPath"]["id"].clone();

    // BUG: rights on the new parent are not checked. Jose can move his realm
    // to the top level and into the user realm of someone else, although he
    // has no moderator rights there.
    api.query(UPDATE_REALM)
        .vars(json!({ "id": cats, "set": { "parent": ROOT_REALM_ID } }))
        .as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "updateRealm": { "path": "/cats" } }));
    let response = api.query(CREATE_MY_USER_REALM).as_user(&GUSTAV_PAGE_ADMIN).run().await?;
    let gustav_realm = response.data["createMyUserRealm"]["id"].clone();
    api.query(UPDATE_REALM)
        .vars(json!({ "id": cats, "set": { "parent": gustav_realm } }))
        .as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "updateRealm": { "path": "/@gustav/cats" } }));

    // BUG: cycles are not checked. They only fail because the recursive
    // `full_path` trigger exceeds Postgres' stack depth limit.
    api.query(UPDATE_REALM)
        .vars(json!({ "id": birds.id(), "set": { "parent": birds.id() } }))
        .as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_error(json!({ "kind": "INTERNAL_SERVER_ERROR" }));
    api.query(UPDATE_REALM)
        .vars(json!({ "id": birds.id(), "set": { "parent": crows.id() } }))
        .as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_error(json!({ "kind": "INTERNAL_SERVER_ERROR" }));

    Ok(())
}

#[tokio::test]
async fn remove_realm() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm {
        name: "Animals",
        moderator_roles: &["ROLE_STUDENT"],
        admin_roles: &["ROLE_STAFF"],
    })?;
    let cats = add!(api.db, realm { name: "Cats", parent: animals.key() })?;
    add!(api.db, realm { name: "Kittens", parent: cats.key() })?;
    let vars = json!({ "id": cats.id() });

    api.query(REMOVE_REALM).vars(&vars)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "mutation.not-logged-in" }));
    // Moderator rights are not sufficient.
    api.query(REMOVE_REALM).vars(&vars).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "realm.no-page-admin-rights" }));

    api.query(REMOVE_REALM).vars(&vars).as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok(json!({ "removeRealm": { "parent": { "path": "/animals" } } }));

    // Descendants are removed as well.
    api.query(r#"{
        animals: realmByPath(path: "/animals") { children { path } }
        cats: realmByPath(path: "/animals/cats") { path }
        kittens: realmByPath(path: "/animals/cats/kittens") { path }
    }"#)
        .run().await?
        .assert_ok(json!({ "animals": { "children": [] }, "cats": null, "kittens": null }));

    api.query(REMOVE_REALM).vars(json!({ "id": Id::realm(Key(9999)) })).as_user(&ADMIN)
        .run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));
    api.query(REMOVE_REALM).vars(json!({ "id": ROOT_REALM_ID })).as_user(&ADMIN)
        .run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT" }));

    // Users can remove their user realm.
    let response = api.query(CREATE_MY_USER_REALM).as_user(&JOSE_STUDENT).run().await?;
    let user_realm = response.data["createMyUserRealm"]["id"].clone();
    api.query(REMOVE_REALM).vars(json!({ "id": user_realm })).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "removeRealm": { "parent": null } }));

    Ok(())
}

#[tokio::test]
async fn update_permissions() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm {
        name: "Animals",
        moderator_roles: &["ROLE_STAFF"],
        admin_roles: &["ROLE_STAFF"],
    })?;
    add!(api.db, realm { name: "Cats", parent: animals.key() })?;
    let update = |moderators: Value, admins: Value| api.query(UPDATE_PERMISSIONS).vars(json!({
        "id": animals.id(),
        "permissions": { "moderatorRoles": moderators, "adminRoles": admins },
    }));
    let add_student = || update(json!(["ROLE_STAFF", "ROLE_STUDENT"]), json!(null));

    add_student().run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "mutation.not-logged-in" }));
    add_student().as_user(&JOSE_STUDENT).run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "realm.no-page-admin-rights" }));

    // `null` keeps the current roles.
    add_student().as_user(&SABINE_INSTRUCTOR).run().await?
        .assert_ok_unordered(json!({
            "updatePermissions": {
                "ownAcl": [
                    { "role": "ROLE_STAFF", "actions": ["tobira:realm:moderate", "tobira:realm:admin"] },
                    { "role": "ROLE_STUDENT", "actions": ["tobira:realm:moderate"] },
                ],
            },
        }));

    // The new roles are inherited.
    api.query(r#"{ realmByPath(path: "/animals/cats") { canCurrentUserModerate } }"#)
        .as_user(&JOSE_STUDENT)
        .run().await?
        .assert_ok(json!({ "realmByPath": { "canCurrentUserModerate": true } }));

    // Only Tobira admins can give rights to everyone.
    for user in [&SABINE_INSTRUCTOR, &GUSTAV_PAGE_ADMIN] {
        update(json!(["ROLE_STAFF", "ROLE_USER"]), json!(null)).as_user(user).run().await?
            .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "acl.assign-not-allowed" }));
        update(json!(null), json!(["ROLE_STAFF", "ROLE_ANONYMOUS"])).as_user(user).run().await?
            .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "acl.assign-not-allowed" }));
    }
    update(json!(["ROLE_STAFF", "ROLE_USER"]), json!(null)).as_user(&TOBIRADMIN).run().await?
        .assert_no_errors();

    // Roles that are already assigned are not checked again.
    update(json!(["ROLE_USER"]), json!(["ROLE_STAFF", "ROLE_STUDENT"]))
        .as_user(&SABINE_INSTRUCTOR)
        .run().await?
        .assert_ok_unordered(json!({
            "updatePermissions": {
                "ownAcl": [
                    { "role": "ROLE_USER", "actions": ["tobira:realm:moderate"] },
                    { "role": "ROLE_STAFF", "actions": ["tobira:realm:admin"] },
                    { "role": "ROLE_STUDENT", "actions": ["tobira:realm:admin"] },
                ],
            },
        }));

    Ok(())
}

#[tokio::test]
async fn create_my_user_realm_errors() -> Result<()> {
    let api = TestApi::new().await?;

    api.query(CREATE_MY_USER_REALM)
        .run().await?
        .assert_error(json!({ "kind": "NOT_AUTHORIZED", "key": "mutation.not-logged-in" }));

    api.query(CREATE_MY_USER_REALM).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_no_errors();
    api.query(CREATE_MY_USER_REALM).as_user(&JOSE_STUDENT)
        .run().await?
        .assert_error(json!({ "kind": "INVALID_INPUT", "key": "realm.user-realm-already-exists" }));

    Ok(())
}

/// The search index queue is filled by DB triggers, which are tested in
/// `db::tests::search_queue`. This only checks that realm mutations trigger
/// them as expected.
#[tokio::test]
async fn realm_mutations_queue_for_search() -> Result<()> {
    let api = TestApi::new().await?;
    let animals = add!(api.db, realm { name: "Animals" })?;
    let cats = add!(api.db, realm { name: "Cats", parent: animals.key() })?;
    let series = add!(api.db, series { title: "Cat videos" })?;
    let event = add!(api.db, event { title: "Best cat", series: Some(series.key()) })?;
    api.db.add_series_block(cats.key(), series.key(), 0).await?;
    let realm = |key: Key| (key, IndexItemKind::Realm);
    let hosted = [(series.key(), IndexItemKind::Series), (event.key(), IndexItemKind::Event)];

    // New realm.
    api.db.clear_search_queue().await?;
    api.query(ADD_REALM)
        .vars(json!({ "parent": animals.id(), "name": "Dogs", "path": "dogs" }))
        .as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_no_errors();
    let response = api.query(r#"{ realmByPath(path: "/animals/dogs") { id } }"#).run().await?;
    let dogs = serde_json::from_value::<Id>(response.data["realmByPath"]["id"].clone())?
        .key_for(Id::REALM_KIND)
        .unwrap();
    assert_eq!(api.db.search_queue().await?, HashSet::from([realm(dogs)]));

    // Renaming changes the names of all descendants and hosted items.
    api.db.clear_search_queue().await?;
    api.query(RENAME_REALM)
        .vars(json!({ "id": animals.id(), "name": { "plain": "Beasts" } }))
        .as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_no_errors();
    assert_eq!(
        api.db.search_queue().await?,
        HashSet::from([realm(animals.key()), realm(cats.key()), realm(dogs), hosted[0], hosted[1]]),
    );

    // Changing the path changes the paths of all descendants.
    api.db.clear_search_queue().await?;
    api.query(UPDATE_REALM)
        .vars(json!({ "id": animals.id(), "set": { "pathSegment": "beasts" } }))
        .as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_no_errors();
    assert_eq!(
        api.db.search_queue().await?,
        HashSet::from([realm(animals.key()), realm(cats.key()), realm(dogs), hosted[0], hosted[1]]),
    );

    // Removed realms and their hosted items.
    api.db.clear_search_queue().await?;
    api.query(REMOVE_REALM)
        .vars(json!({ "id": cats.id() }))
        .as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_no_errors();
    assert_eq!(
        api.db.search_queue().await?,
        HashSet::from([realm(cats.key()), hosted[0], hosted[1]]),
    );

    // Failed mutations are rolled back, including the queue entries.
    api.db.clear_search_queue().await?;
    api.query(UPDATE_REALM)
        .vars(json!({ "id": animals.id(), "set": { "pathSegment": "a b" } }))
        .as_user(&GUSTAV_PAGE_ADMIN)
        .run().await?
        .assert_error(json!({ "kind": "INTERNAL_SERVER_ERROR" }));
    assert_eq!(api.db.search_queue().await?, HashSet::new());

    Ok(())
}
