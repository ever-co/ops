// SPDX-License-Identifier: Apache-2.0
//! The rules the connector gateway's rows keep, enforced by the database (connector-gateway-spec §0A.2, §3.1, §5.3,
//! §7.7; migration `…003700`). Each refusal runs as `ever_ops_worker` and must fail with its own message; next to it the
//! valid shape is accepted, so a refusal is never "everything is refused".
//!
//! - `a_branded_connection_serves_only_its_provider` — through the code that stores a grant and sets routes: the
//!   connection carries the app's owner, its credential opens only for that owner, and only that provider's instances
//!   are routed to it.
//! - `an_app_somebody_connected_keeps_what_it_stands_for` — its tool, key, agent, identity mode and owner.
//! - `an_action_names_its_own_instance_s_operator_task_and_event` — operators (operated agents only, of the same
//!   provider; a blocked action records the refused attempt), tasks and events of a binding, a delivery and an action.
//! - `an_action_moves_only_along_its_state_machine` — every pair of states, and the columns that never change.
//! - `a_requester_is_a_member_of_the_connected_organization`.

use anyhow::{Result, ensure};
use ever_ops_auth::sealed::{SealKey, Sealed};
use ever_ops_connector_api::plugin::{InstallGrant, Secret};
use ever_ops_connector_api::tool::Tool;
use ever_ops_domain_gateway::connections::{
    Claimed, ConnectionError, RouteSpec, Routes, set_routes, store_grant,
};
use ever_ops_domain_gateway::secrets::{Credential, SealedCredential, open_credential};
use ever_ops_integration_tests::{World, expect_accepted, expect_refused, world};
use sqlx::{Connection as _, PgConnection};
use uuid::Uuid;

const KEK: &str = "4242424242424242424242424242424242424242424242424242424242424242";

/// A fixture row's id, in SQL.
fn fx(name: &str) -> String {
    format!("md5('ever-ops-tenancy-fixture:{name}')::uuid")
}

async fn id(conn: &mut PgConnection, name: &str) -> Result<Uuid> {
    ever_ops_integration_tests::fixture_id(conn, name).await
}

/// Registers a Linear app: shared, or `owner`'s branded one.
async fn app(conn: &mut PgConnection, key: &str, owner: Option<Uuid>) -> Result<Uuid> {
    Ok(sqlx::query_scalar(
        "INSERT INTO provider_apps (tool, app_key, display_name, identity_mode, owner_provider_id) \
         VALUES ('linear', $1, $1, CASE WHEN $2::uuid IS NULL THEN 'shared' ELSE 'provider_branded' END, $2) \
         RETURNING id",
    )
    .bind(key)
    .bind(owner)
    .fetch_one(conn)
    .await?)
}

fn claimed(org: Uuid, app_id: Uuid, app_key: &str) -> Claimed {
    Claimed {
        org,
        tool: Tool::Linear,
        app_id,
        app_key: app_key.to_owned(),
        redirect_uri: "https://app.example.test/connections/callback/linear".to_owned(),
    }
}

fn grant(workspace: &str, token: &str) -> InstallGrant {
    InstallGrant {
        workspace: workspace.to_owned(),
        workspace_name: "Acme".to_owned(),
        credential: Secret::new(token),
        refresh: None,
        expires_at: None,
        scopes: vec!["write".to_owned()],
        app_user_id: Some("app-user".to_owned()),
    }
}

async fn sealed(conn: &mut PgConnection, connection: Uuid) -> Result<SealedCredential> {
    let (ct, nonce, dek): (Vec<u8>, Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT ciphertext, nonce, wrapped_dek FROM connection_secrets WHERE connection_id = $1",
    )
    .bind(connection)
    .fetch_one(conn)
    .await?;
    Ok(SealedCredential {
        sealed: Sealed {
            ct: String::from_utf8(ct)?,
            nonce: String::from_utf8(nonce)?,
        },
        wrapped_dek: String::from_utf8(dek)?,
    })
}

#[tokio::test]
async fn a_branded_connection_serves_only_its_provider() -> Result<()> {
    let w = world().await?;
    let kek = SealKey::parse(KEK).map_err(|e| anyhow::anyhow!("{e}"))?;
    let (a, b) = (w.t.provider_a, w.t.provider_b);
    let (org, owner) = (w.t.org_a, w.t.org_a_owner.0);
    let mut conn = PgConnection::connect(&w.db.worker_url).await?;
    let (instance, engagement) = (
        id(&mut conn, "a-inst-auto").await?,
        id(&mut conn, "a-eng").await?,
    );

    // the org's instance is provider A's: A's branded app and the shared one may serve it, B's may not
    for (key, app_owner, served) in [
        ("brand-a", Some(a), true),
        ("shared-x", None, true),
        ("brand-b", Some(b), false),
    ] {
        let app_id = app(&mut conn, key, app_owner).await?;
        let claim = claimed(org, app_id, key);
        let connection =
            store_grant(&mut conn, &kek, &claim, owner, &grant("ws-1", "token-1")).await?;
        // connecting again refreshes the same row and seals the new credential for the same owner
        let again = store_grant(&mut conn, &kek, &claim, owner, &grant("ws-1", "token-2")).await?;
        ensure!(connection.id == again.id, "{key}: one row per install");
        let stored: Option<Uuid> =
            sqlx::query_scalar("SELECT owner_provider_id FROM connections WHERE id = $1")
                .bind(connection.id)
                .fetch_one(&mut conn)
                .await?;
        ensure!(
            stored == app_owner,
            "{key}: the connection's owner is {stored:?}"
        );

        let credential = sealed(&mut conn, connection.id).await?;
        let wanted = Credential {
            access: Secret::new("token-2"),
            refresh: None,
        };
        ensure!(
            open_credential(&kek, connection.id, "linear", app_owner, &credential) == Ok(wanted),
            "{key}: the credential opens for its owner"
        );
        for other in [None, Some(a), Some(b)] {
            ensure!(
                other == app_owner
                    || open_credential(&kek, connection.id, "linear", other, &credential).is_err(),
                "{key}: the credential opened for {other:?}"
            );
        }

        let routes = Routes {
            routes: vec![RouteSpec {
                connection_id: connection.id,
                instance_id: instance,
                target: "team-1".to_owned(),
                listen: None,
                is_primary: None,
            }],
        };
        let mut tx = conn.begin().await?;
        let set = set_routes(&mut tx, org, engagement, &routes).await;
        if served {
            ensure!(set?.len() == 1, "{key}: the route is stored");
            tx.commit().await?;
        } else {
            ensure!(
                matches!(
                    set,
                    Err(ConnectionError::Invalid("routes", "connection_refused", _))
                ),
                "{key}: routed to another provider's instance"
            );
            tx.rollback().await?;
        }
    }
    conn.close().await?;
    Ok(())
}

#[tokio::test]
async fn an_app_somebody_connected_keeps_what_it_stands_for() -> Result<()> {
    let w = world().await?;
    let (a, b) = (w.t.provider_a, w.t.provider_b);
    let mut conn = PgConnection::connect(&w.db.worker_url).await?;
    app(&mut conn, "brand-a", Some(a)).await?;
    app(&mut conn, "free", Some(a)).await?;
    conn.close().await?;

    // the connection's owner is the app's, whatever a statement says
    let owned_by_a = format!(
        "DO $$ BEGIN ASSERT (SELECT bool_and(c.owner_provider_id = '{a}') FROM connections c \
           JOIN provider_apps p ON p.id = c.provider_app_id WHERE p.app_key = 'brand-a'); END $$"
    );
    expect_accepted(
        &w,
        &format!(
            "INSERT INTO connections (org_id, kind, external_account_id, display_name, provider_app_id) \
             SELECT '{}', 'linear', 'ws-1', 'Acme', id FROM provider_apps WHERE app_key = 'brand-a'; {owned_by_a}",
            w.t.org_a
        ),
    )
    .await?;
    expect_accepted(
        &w,
        &format!(
            "UPDATE connections SET owner_provider_id = '{b}' WHERE provider_app_id = \
             (SELECT id FROM provider_apps WHERE app_key = 'brand-a'); {owned_by_a}"
        ),
    )
    .await?;

    // what one app refuses, an app nobody connected takes
    for (change, back) in [
        (
            format!("owner_provider_id = '{b}'"),
            format!("owner_provider_id = '{a}'"),
        ),
        (
            "identity_mode = 'shared', owner_provider_id = NULL".to_owned(),
            format!("identity_mode = 'provider_branded', owner_provider_id = '{a}'"),
        ),
        (
            format!("agent_profile_id = {}", fx("a-automated")),
            "agent_profile_id = NULL".to_owned(),
        ),
        (
            "app_key = 'renamed'".to_owned(),
            "app_key = 'free'".to_owned(),
        ),
    ] {
        let set = |what: &str, key: &str| {
            format!("UPDATE provider_apps SET {what} WHERE app_key = '{key}'")
        };
        expect_refused(&w, &set(&change, "brand-a"), "has connections").await?;
        expect_accepted(&w, &set(&change, "free")).await?;
        let key = if change.starts_with("app_key") {
            "renamed"
        } else {
            "free"
        };
        expect_accepted(&w, &set(&back, key)).await?;
    }
    expect_accepted(
        &w,
        "UPDATE provider_apps SET display_name = 'Brand A', status = 'disabled' WHERE app_key = 'brand-a'",
    )
    .await
}

/// An action of `instance`, with `more` columns set to `values`.
fn action(key: &str, instance: &str, status: &str, more: &str, values: &str) -> String {
    format!(
        "INSERT INTO gw_actions (id, instance_id, connection_id, op, kind, idempotency_key, target, payload, decision, \
           status{more}) \
         VALUES (md5('{key}')::uuid, {}, {}, 'chat.reply', 'message.reply', '{key}', '{{}}', '{{}}', 'test', \
           '{status}'{values})",
        fx(instance),
        fx("a-conn"),
    )
}

/// An event on `p`'s connection.
fn event(key: &str, p: &str, org: Uuid) -> String {
    format!(
        "INSERT INTO gw_events (id, org_id, connection_id, tool, kind, idempotency_key, conversation_key, actor, \
           conversation, payload) \
         VALUES (md5('{key}')::uuid, '{org}', {}, 'slack', 'chat.message', '{key}', 'slack:T:C', '{{}}', '{{}}', '{{}}')",
        fx(&format!("{p}-conn")),
    )
}

#[tokio::test]
async fn an_action_names_its_own_instance_s_operator_task_and_event() -> Result<()> {
    let w = world().await?;
    // a-inst-team is an operated agent of provider A, a-inst-auto an automated one
    let as_operator = |key: &str, instance: &str, status: &str, person: &str| {
        action(
            key,
            instance,
            status,
            ", posted_as, operator_person_id",
            &format!(", 'operator_as_agent', {}", fx(person)),
        )
    };
    let (operated, automated) = ("a-inst-team", "a-inst-auto");
    expect_accepted(&w, &as_operator("op-1", operated, "executing", "a-op")).await?;
    expect_refused(
        &w,
        &as_operator("op-2", automated, "executing", "a-op"),
        "nobody posts as an automated agent",
    )
    .await?;
    // the refused attempt itself is kept
    expect_accepted(&w, &as_operator("op-3", automated, "blocked", "a-op")).await?;
    expect_refused(
        &w,
        &as_operator("op-4", operated, "executing", "b-op"),
        "belongs to provider",
    )
    .await?;

    expect_accepted(&w, &event("ev-a", "a", w.t.org_a)).await?;
    expect_accepted(&w, &event("ev-b", "b", w.t.org_b)).await?;
    let (own, other) = ("md5('ev-a')::uuid", "md5('ev-b')::uuid");

    let from = |key: &str, column: &str, value: &str| {
        action(
            key,
            operated,
            "executing",
            &format!(", posted_as, {column}"),
            &format!(", 'agent', {value}"),
        )
    };
    let (no_task, no_event) = (
        "is not one of instance",
        "is not one of the instance's customer",
    );
    expect_accepted(&w, &from("t-1", "task_id", &fx("a-task"))).await?;
    expect_refused(&w, &from("t-2", "task_id", &fx("b-task")), no_task).await?;
    expect_accepted(&w, &from("e-1", "in_reply_to_event", own)).await?;
    expect_refused(&w, &from("e-2", "in_reply_to_event", other), no_event).await?;

    let delivery = |event: &str, task: &str| {
        format!(
            "INSERT INTO gw_event_deliveries (event_id, instance_id, role, task_id) \
             VALUES ({event}, {}, 'instruction', {task})",
            fx(operated)
        )
    };
    expect_refused(&w, &delivery(other, "NULL"), no_event).await?;
    expect_refused(&w, &delivery(own, &fx("b-task")), no_task).await?;
    expect_accepted(&w, &delivery(own, "NULL")).await?;
    let bind = |task: &str| format!("UPDATE gw_event_deliveries SET task_id = {}", fx(task));
    expect_refused(&w, &bind("b-task"), no_task).await?;
    expect_accepted(&w, &bind("a-task")).await?;

    let binding = |thread: &str, task: &str| {
        format!(
            "INSERT INTO thread_bindings (connection_id, conversation_ref, thread_ref, instance_id, task_id) \
             VALUES ({}, 'C-ENG', '{thread}', {}, {})",
            fx("a-conn"),
            fx(operated),
            fx(task)
        )
    };
    expect_accepted(&w, &binding("1", "a-task")).await?;
    expect_refused(&w, &binding("2", "b-task"), no_task).await
}

/// Puts a new action in `from` (an insert may start anywhere) and moves it to `to`.
async fn moved(w: &World, from: &str, to: &str) -> Result<()> {
    let key = format!("mv-{from}-{to}");
    let approval = format!(", 'agent', {}", fx("a-approval-op"));
    let insert = action(
        &key,
        "a-inst-team",
        from,
        ", posted_as, approval_id",
        &approval,
    );
    let update = format!("UPDATE gw_actions SET status = '{to}' WHERE id = md5('{key}')::uuid");
    expect_accepted(w, &insert).await?;
    let steps: &[&str] = match from {
        "awaiting_approval" => &[
            "executing",
            "blocked",
            "rejected",
            "withdrawn",
            "expired",
            "superseded",
        ],
        "executing" => &["succeeded", "failed", "dead"],
        "failed" => &["executing", "dead"],
        _ => {
            return expect_refused(w, &update, "final").await;
        }
    };
    if from == to || steps.contains(&to) {
        expect_accepted(w, &update).await
    } else {
        expect_refused(w, &update, "is no step of an action").await
    }
}

#[tokio::test]
async fn an_action_moves_only_along_its_state_machine() -> Result<()> {
    let w = world().await?;
    let states = [
        "blocked",
        "awaiting_approval",
        "executing",
        "succeeded",
        "failed",
        "dead",
        "rejected",
        "withdrawn",
        "expired",
        "superseded",
    ];
    for from in states {
        for to in states {
            moved(&w, from, to).await?;
        }
    }

    expect_accepted(
        &w,
        &action(
            "col",
            "a-inst-team",
            "executing",
            ", posted_as",
            ", 'agent'",
        ),
    )
    .await?;
    let set = |what: &str| format!("UPDATE gw_actions SET {what} WHERE id = md5('col')::uuid");
    for what in [
        format!("operator_person_id = {}", fx("a-op")),
        format!("task_id = {}", fx("a-task")),
        "runtime_action_id = 'r-1'".to_owned(),
        format!("approval_id = {}", fx("a-approval-op")),
    ] {
        expect_refused(&w, &set(&what), "never changes its operator").await?;
    }
    expect_accepted(
        &w,
        &set("attempts = 1, last_error = 'timeout', next_attempt_at = now()"),
    )
    .await?;
    expect_accepted(
        &w,
        &set("status = 'succeeded', result = '{\"url\": \"x\"}'"),
    )
    .await?;
    expect_refused(&w, &set("result = '{\"url\": \"y\"}'"), "final").await
}

#[tokio::test]
async fn a_requester_is_a_member_of_the_connected_organization() -> Result<()> {
    let w = world().await?;
    let (member, stranger) = (w.t.org_a_owner.0, w.t.org_b_owner);
    let link = |external: &str, kind: &str, user: &str| {
        format!(
            "INSERT INTO actor_identities (connection_id, external_user_id, kind, user_id, display_name) \
             VALUES ({}, '{external}', '{kind}', {user}, 'Someone')",
            fx("a-conn")
        )
    };
    let refused = "is not a member of the connection's organization";
    expect_accepted(&w, &link("u-1", "client", &format!("'{member}'"))).await?;
    expect_refused(
        &w,
        &link("u-2", "client", &format!("'{stranger}'")),
        refused,
    )
    .await?;
    // a tool user nobody is linked to yet
    expect_accepted(&w, &link("u-3", "client", "NULL")).await?;
    let relink = |user: Uuid| {
        format!("UPDATE actor_identities SET user_id = '{user}' WHERE external_user_id = 'u-3'")
    };
    expect_refused(&w, &relink(stranger), refused).await?;
    expect_accepted(&w, &relink(member)).await?;
    // once a member, a stranger no more; a member who left is no requester again
    let org = w.t.org_a;
    expect_accepted(
        &w,
        &format!(
            "INSERT INTO memberships (org_id, user_id, role) VALUES ('{org}', '{stranger}', 'viewer'); {}",
            link("u-4", "client", &format!("'{stranger}'"))
        ),
    )
    .await?;
    expect_refused(
        &w,
        &format!(
            "UPDATE memberships SET archived_at = now() WHERE org_id = '{org}' AND user_id = '{stranger}'; {}",
            link("u-5", "client", &format!("'{stranger}'"))
        ),
        refused,
    )
    .await
}
