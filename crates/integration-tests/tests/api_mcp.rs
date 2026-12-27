// SPDX-License-Identifier: Apache-2.0
//! MCP (`POST /mcp`, api-spec §1.11, §11), every answer checked against `/v1/openapi.json`.
//!
//! Covers: the JSON-RPC lifecycle (`initialize` with version negotiation, the `initialized` notification, `ping`,
//! `tools/list`, `tools/call`); without a credential the public read tools, which read exactly what the public REST
//! routes read (a draft agent stays out); a provider API key adds its provider's catalogue tools when it holds
//! `provider.catalog.write`, and those calls are the REST calls of that key (another provider's definitions stay
//! out) and are audited. Known-bad controls: a parse error, a non-JSON-RPC body, an unknown method, an unknown tool,
//! a tool the key's scopes do not allow, a slug that is not one (a path traversal), a customer key and a session.

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use serde_json::{Value, json};

async fn rpc(api: &Api, req: Req, method: &str, params: Value) -> Result<Answer> {
    api.post(
        "/mcp",
        req.json(json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params })),
    )
    .await
}

fn tool_names(a: &Answer) -> Vec<String> {
    a.json["result"]["tools"]
        .as_array()
        .map(|t| {
            t.iter()
                .filter_map(|x| x["name"].as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn public_and_provider_tools_are_rest_calls() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();

    // ── the lifecycle ─────────────────────────────────────────────────────────────────────────────
    let init = rpc(
        &api,
        Req::anonymous(),
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {},
                "clientInfo": { "name": "ci", "version": "1" } }),
    )
    .await?;
    ensure!(
        init.status == StatusCode::OK
            && init.json["id"] == 7
            && init.json["result"]["protocolVersion"] == "2025-06-18"
            && init.json["result"]["serverInfo"]["name"] == "ever-ops"
            && init.json["result"]["capabilities"]["tools"].is_object(),
        "{}",
        init.json
    );
    let old = rpc(
        &api,
        Req::anonymous(),
        "initialize",
        json!({ "protocolVersion": "1999-01-01" }),
    )
    .await?;
    ensure!(
        old.json["result"]["protocolVersion"] == "2025-06-18",
        "an unknown version gets the newest"
    );
    let note = api
        .post(
            "/mcp",
            Req::anonymous()
                .json(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })),
        )
        .await?;
    ensure!(
        note.status == StatusCode::ACCEPTED,
        "a notification: {}",
        note.status
    );
    let ping = rpc(&api, Req::anonymous(), "ping", json!({})).await?;
    ensure!(ping.json["result"] == json!({}), "{}", ping.json);

    // ── refusals ──────────────────────────────────────────────────────────────────────────────────
    let parse = api
        .send(
            axum::http::Method::POST,
            "/mcp",
            Req::anonymous().header("content-type", "application/json"),
        )
        .await?;
    ensure!(
        parse.status == StatusCode::BAD_REQUEST && parse.json["error"]["code"] == -32700,
        "a parse error (control): {} {}",
        parse.status,
        parse.json
    );
    let not_rpc = api
        .post("/mcp", Req::anonymous().json(json!({ "method": "ping" })))
        .await?;
    ensure!(
        not_rpc.status == StatusCode::BAD_REQUEST && not_rpc.json["error"]["code"] == -32600,
        "not JSON-RPC 2.0 (control): {}",
        not_rpc.json
    );
    let batch = api
        .post(
            "/mcp",
            Req::anonymous().json(json!([{ "jsonrpc": "2.0", "id": 1, "method": "ping" }])),
        )
        .await?;
    ensure!(
        batch.json["error"]["code"] == -32600,
        "a batch (control): {}",
        batch.json
    );
    let unknown = rpc(&api, Req::anonymous(), "resources/list", json!({})).await?;
    ensure!(
        unknown.json["error"]["code"] == -32601,
        "an unknown method (control): {}",
        unknown.json
    );
    let null_id = api
        .post(
            "/mcp",
            Req::anonymous().json(json!({ "jsonrpc": "2.0", "id": null, "method": "ping" })),
        )
        .await?;
    ensure!(
        null_id.status == StatusCode::BAD_REQUEST && null_id.json["error"]["code"] == -32600,
        "a null id (control): {}",
        null_id.json
    );
    for (name, value, status, code, what) in [
        (
            "origin",
            "https://evil.example.com",
            StatusCode::FORBIDDEN,
            "origin_refused",
            "another origin",
        ),
        (
            "mcp-protocol-version",
            "1999-01-01",
            StatusCode::BAD_REQUEST,
            "unsupported_protocol_version",
            "an unknown protocol version",
        ),
        (
            "authorization",
            "bearer ops_prov_x",
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "a malformed Authorization",
        ),
    ] {
        let a = api
            .post(
                "/mcp",
                Req::anonymous()
                    .header(name, value)
                    .json(json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" })),
            )
            .await?;
        ensure!(
            a.status == status && a.json["code"] == code,
            "{what} (control): {} {}",
            a.status,
            a.json
        );
    }
    let same_origin = api
        .post(
            "/mcp",
            Req::anonymous()
                .header("origin", "http://localhost:3000")
                .json(json!({ "jsonrpc": "2.0", "id": "s", "method": "ping" })),
        )
        .await?;
    ensure!(
        same_origin.json["result"] == json!({}) && same_origin.json["id"] == "s",
        "this instance's own origin: {}",
        same_origin.json
    );

    // ── the public tools ──────────────────────────────────────────────────────────────────────────
    let public = rpc(&api, Req::anonymous(), "tools/list", json!({})).await?;
    let names = tool_names(&public);
    ensure!(
        names.len() == 8
            && names.contains(&"get_agent".to_owned())
            && !names.iter().any(|n| n.starts_with("catalog_")),
        "{names:?}"
    );
    let providers = rpc(
        &api,
        Req::anonymous(),
        "tools/call",
        json!({ "name": "list_providers", "arguments": {} }),
    )
    .await?;
    let listed = providers.json["result"]["structuredContent"]["items"]
        .as_array()
        .context("providers")?;
    ensure!(
        providers.json["result"]["isError"] == false
            && listed.iter().any(|p| p["slug"] == "agency-a")
            && !listed.iter().any(|p| p["slug"] == "agency-b"),
        "an onboarding provider is not listed: {}",
        providers.json
    );
    let agent = rpc(
        &api,
        Req::anonymous(),
        "tools/call",
        json!({ "name": "get_agent", "arguments": { "slug": "fx-a-operated" } }),
    )
    .await?;
    ensure!(
        agent.json["result"]["isError"] == false
            && agent.json["result"]["structuredContent"]["slug"] == "fx-a-operated"
            && agent.json["result"]["content"][0]["type"] == "text",
        "{}",
        agent.json
    );
    let draft = rpc(
        &api,
        Req::anonymous(),
        "tools/call",
        json!({ "name": "get_agent", "arguments": { "slug": "fx-b-operated" } }),
    )
    .await?;
    ensure!(
        draft.json["result"]["isError"] == true
            && !draft.json.to_string().contains("Agent Boperated"),
        "a draft agent stays out (control): {}",
        draft.json
    );
    for (args, what) in [
        (
            json!({ "name": "get_agent", "arguments": { "slug": "../../v1/staff/me" } }),
            "a path in a slug",
        ),
        (
            json!({ "name": "get_agent", "arguments": {} }),
            "a missing slug",
        ),
        (
            json!({ "name": "nope", "arguments": {} }),
            "an unknown tool",
        ),
        (
            json!({ "name": "list_agents", "arguments": { "provider": "a&operators_only=true" } }),
            "a query in an argument",
        ),
        (
            json!({ "name": "list_agents", "arguments": { "provider": "AGENCY-A" } }),
            "an upper-case slug",
        ),
        (
            json!({ "name": "list_agents", "arguments": "agency-a" }),
            "arguments that are not an object",
        ),
        (
            json!({ "name": "catalog_get", "arguments": { "kind": "agents", "slug": "fx-a-operated" } }),
            "a provider tool without a key",
        ),
    ] {
        let a = rpc(&api, Req::anonymous(), "tools/call", args).await?;
        ensure!(
            a.json["error"]["code"] == -32602,
            "{what} (control): {}",
            a.json
        );
    }

    // ── credentials ───────────────────────────────────────────────────────────────────────────────
    let owner = api.sign_in(&t.org_a_owner.1, "web").await?;
    let ckey = api
        .post(
            &format!("/v1/client/orgs/{}/api-keys", t.org_a),
            Req::as_(&owner)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["engagements:read"] })),
        )
        .await?;
    let ckey = ckey.json["key"]
        .as_str()
        .context("customer key")?
        .to_owned();
    for (bearer, what) in [
        (ckey.as_str(), "a customer key"),
        (owner.as_str(), "a session"),
    ] {
        let a = rpc(&api, Req::as_(bearer), "tools/list", json!({})).await?;
        ensure!(
            a.status == StatusCode::FORBIDDEN && a.json["code"] == "mcp_credential",
            "{what} (control): {} {}",
            a.status,
            a.json
        );
    }
    let powner = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&powner, "/v1/provider/2fa").await?;
    let key = |scopes: Value| {
        let api = &api;
        let powner = powner.clone();
        async move {
            let a = api
                .post(
                    "/v1/provider/agency-a/api-keys",
                    Req::as_(&powner)
                        .idem()
                        .json(json!({ "name": "mcp", "scopes": scopes })),
                )
                .await?;
            a.json["key"]
                .as_str()
                .map(ToOwned::to_owned)
                .context("provider key")
        }
    };
    let writer = key(json!(["provider.catalog.write"])).await?;
    let reader = key(json!(["provider.engagements.read"])).await?;
    let with_catalog = tool_names(&rpc(&api, Req::as_(&writer), "tools/list", json!({})).await?);
    let without = tool_names(&rpc(&api, Req::as_(&reader), "tools/list", json!({})).await?);
    ensure!(
        with_catalog.contains(&"catalog_get".to_owned())
            && with_catalog.contains(&"catalog_list".to_owned())
            && !without.iter().any(|n| n.starts_with("catalog_")),
        "{with_catalog:?} / {without:?}"
    );
    let denied = rpc(
        &api,
        Req::as_(&reader),
        "tools/call",
        json!({ "name": "catalog_get", "arguments": { "kind": "agents", "slug": "fx-a-operated" } }),
    )
    .await?;
    ensure!(
        denied.json["error"]["code"] == -32602,
        "a tool the key's scopes do not allow (control): {}",
        denied.json
    );
    let own = rpc(
        &api,
        Req::as_(&writer),
        "tools/call",
        json!({ "name": "catalog_list", "arguments": { "kind": "agents" } }),
    )
    .await?;
    let defs = own.json["result"]["structuredContent"]["items"]
        .as_array()
        .context("own definitions")?;
    ensure!(
        defs.iter().any(|d| d["slug"] == "fx-a-automated")
            && !own.json.to_string().contains("fx-b-"),
        "{}",
        own.json
    );
    let foreign = rpc(
        &api,
        Req::as_(&writer),
        "tools/call",
        json!({ "name": "catalog_get", "arguments": { "kind": "agents", "slug": "fx-b-operated" } }),
    )
    .await?;
    ensure!(
        foreign.json["result"]["isError"] == true
            && !foreign.json.to_string().contains("Agent Boperated"),
        "another provider's definition stays out (control): {}",
        foreign.json
    );
    sqlx::query("UPDATE agent_profiles SET publication = 'draft' WHERE slug = 'fx-a-automated'")
        .execute(&api.sys)
        .await?;
    let own_draft = rpc(
        &api,
        Req::as_(&writer),
        "tools/call",
        json!({ "name": "get_agent", "arguments": { "slug": "fx-a-automated" } }),
    )
    .await?;
    ensure!(
        own_draft.json["result"]["isError"] == true,
        "a public tool never carries the key: its own draft stays out (control): {}",
        own_draft.json
    );
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action = 'mcp.tool_called' AND provider_id = $1",
    )
    .bind(t.provider_a)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        audited >= 3,
        "a provider key's tool calls are audited: {audited}"
    );
    let (actor, status): (String, i64) = sqlx::query_as(
        "SELECT actor_id, (after ->> 'status')::bigint FROM audit_events \
         WHERE action = 'mcp.tool_called' AND provider_id = $1 AND target_id = 'catalog_get' \
         ORDER BY at DESC LIMIT 1",
    )
    .bind(t.provider_a)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        actor.starts_with("key:") && status == 404,
        "the audit names the key and the REST answer: {actor} {status}"
    );
    let note = api
        .post(
            "/mcp",
            Req::as_(&writer).json(json!({ "jsonrpc": "2.0", "method": "tools/call",
                "params": { "name": "catalog_list", "arguments": { "kind": "agents" } } })),
        )
        .await?;
    let after_note: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action = 'mcp.tool_called' AND provider_id = $1",
    )
    .bind(t.provider_a)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        note.status == StatusCode::ACCEPTED && after_note == audited,
        "a tools/call sent as a notification runs nothing (control)"
    );

    let uncovered = api.contract.uncovered_where(|o| o.template == "/mcp");
    ensure!(uncovered.is_empty(), "never exercised: {uncovered:?}");
    api.world.db.drop_database().await?;
    Ok(())
}
