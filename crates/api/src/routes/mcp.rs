// SPDX-License-Identifier: Apache-2.0
//! `POST /mcp` (api-spec §1.11, §11): the Model Context Protocol over Streamable HTTP — JSON-RPC 2.0, one request per
//! POST, answered as `application/json` (no server-initiated stream: `GET /mcp` is `405`). Every tool **is** a REST
//! call: it is sent through this instance's own router with the caller's credential, so a tool has exactly the REST
//! operation's authorisation and answer (one code path). Public read tools need no credential; provider tools need
//! a provider API key holding the tool's scope. No tool publishes, sends, approves, decides, moderates, provisions,
//! pauses, destroys, adjusts minutes, pays out, pushes to Ever Now, changes a gate mode or grants: every
//! tool is a read. A provider key's tool calls are audited (`mcp.tool_called`). The REST router the
//! tools go through is built once; at most 120 calls a minute per client address or key; an `Origin` other than
//! this instance's is refused (DNS rebinding). Where a REST read needs no scope, a provider tool still asks for its
//! own (stricter than REST, never looser).

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use ever_ops_auth::keys::KeyContext;
use ever_ops_db::events::{ActorKind, Audit};
use serde_json::{Value, json};
use tower::ServiceExt as _;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::middleware::RequestId;
use crate::problem::Problem;
use crate::{ApiState, Peer};

/// The REST router the tools are sent through (built once by `api_router`, without `/mcp`'s extension).
#[derive(Clone)]
pub(crate) struct Rest(pub(crate) axum::Router);

/// The protocol versions this server speaks (newest first); an unknown client version gets the newest.
const PROTOCOL_VERSIONS: [&str; 2] = ["2025-06-18", "2024-11-05"];

/// Who calls.
enum Caller {
    /// No credential: public tools.
    Public,
    /// A provider API key: its provider's slug and the key.
    Provider(String, Box<KeyContext>),
}

/// One tool: its name, what it does, the scope a provider key needs (`None` = public), its input schema.
struct Tool {
    name: &'static str,
    description: &'static str,
    scope: Option<&'static str>,
    schema: fn() -> Value,
}

fn no_args() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

fn slug_arg() -> Value {
    json!({ "type": "object", "required": ["slug"], "additionalProperties": false,
        "properties": { "slug": { "type": "string", "pattern": "^[a-z0-9-]{1,80}$" } } })
}

fn provider_filter() -> Value {
    json!({ "type": "object", "additionalProperties": false,
        "properties": { "provider": { "type": "string", "pattern": "^[a-z0-9-]{1,80}$", "description": "A provider's slug" } } })
}

fn kind_arg() -> Value {
    json!({ "type": "object", "required": ["kind"], "additionalProperties": false,
        "properties": { "kind": { "enum": ["agents", "humans", "teams"] } } })
}

fn kind_slug_arg() -> Value {
    json!({ "type": "object", "required": ["kind", "slug"], "additionalProperties": false,
        "properties": { "kind": { "enum": ["agents", "humans", "teams"] },
                        "slug": { "type": "string", "pattern": "^[a-z0-9-]{1,80}$" } } })
}

const TOOLS: [Tool; 10] = [
    Tool {
        name: "list_providers",
        description: "Active providers (agencies) on Ever Ops: name, links, what they offer. No prices: those are Ever Now's.",
        scope: None,
        schema: no_args,
    },
    Tool {
        name: "get_provider",
        description: "One active provider by slug.",
        scope: None,
        schema: slug_arg,
    },
    Tool {
        name: "list_agents",
        description: "Published AI agents (cards: skills, tier, operated or automated), optionally of one provider. No prices or availability.",
        scope: None,
        schema: provider_filter,
    },
    Tool {
        name: "get_agent",
        description: "One published AI agent by slug.",
        scope: None,
        schema: slug_arg,
    },
    Tool {
        name: "list_people",
        description: "Published people (humans and operators), optionally of one provider.",
        scope: None,
        schema: provider_filter,
    },
    Tool {
        name: "list_teams",
        description: "Published teams (members and billing mode, no price), optionally of one provider.",
        scope: None,
        schema: provider_filter,
    },
    Tool {
        name: "get_team",
        description: "One published team by slug.",
        scope: None,
        schema: slug_arg,
    },
    Tool {
        name: "get_provider_catalog",
        description: "A provider's published catalogue (agents, people, teams) by the provider's slug.",
        scope: None,
        schema: slug_arg,
    },
    Tool {
        name: "catalog_list",
        description: "Your provider's operational definitions of one kind (agents, humans or teams), drafts included.",
        scope: Some("provider.catalog.write"),
        schema: kind_arg,
    },
    Tool {
        name: "catalog_get",
        description: "One of your provider's operational definitions (an agent, a human or a team) by slug.",
        scope: Some("provider.catalog.write"),
        schema: kind_slug_arg,
    },
];

fn rpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn rpc_result(id: &Value, result: Value) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("jsonrpc".to_owned(), Value::String("2.0".to_owned()));
    m.insert("id".to_owned(), id.clone());
    m.insert("result".to_owned(), result);
    Value::Object(m)
}

fn available(caller: &Caller) -> impl Iterator<Item = &'static Tool> + '_ {
    TOOLS.iter().filter(move |t| match (t.scope, caller) {
        (None, _) => true,
        (Some(scope), Caller::Provider(_, key)) => key.has(scope),
        (Some(_), Caller::Public) => false,
    })
}

/// A slug argument, checked (`^[a-z0-9-]{1,80}$`): nothing else reaches a path.
fn slug(args: &Value, name: &str) -> Result<String, String> {
    let s = args[name]
        .as_str()
        .ok_or_else(|| format!("`{name}` is required"))?;
    if s.is_empty()
        || s.len() > 80
        || !s
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(format!("`{name}` is a slug (a-z, 0-9, -)"));
    }
    Ok(s.to_owned())
}

fn kind(args: &Value) -> Result<&'static str, String> {
    match args["kind"].as_str() {
        Some("agents") => Ok("agents"),
        Some("humans") => Ok("humans"),
        Some("teams") => Ok("teams"),
        _ => Err("`kind` is agents, humans or teams".to_owned()),
    }
}

/// The REST path a tool calls.
fn path_of(tool: &str, args: &Value, caller: &Caller) -> Result<String, String> {
    let filter = |base: &str| -> Result<String, String> {
        if args.get("provider").is_some_and(|v| !v.is_null()) {
            Ok(format!("{base}?provider={}", slug(args, "provider")?))
        } else {
            Ok(base.to_owned())
        }
    };
    let own = || match caller {
        Caller::Provider(p, _) => Ok(p.clone()),
        Caller::Public => Err("a provider API key is required".to_owned()),
    };
    match tool {
        "list_providers" => Ok("/v1/public/providers".to_owned()),
        "get_provider" => Ok(format!("/v1/public/providers/{}", slug(args, "slug")?)),
        "list_agents" => filter("/v1/public/agents"),
        "get_agent" => Ok(format!("/v1/public/agents/{}", slug(args, "slug")?)),
        "list_people" => filter("/v1/public/people"),
        "list_teams" => filter("/v1/public/teams"),
        "get_team" => Ok(format!("/v1/public/teams/{}", slug(args, "slug")?)),
        "get_provider_catalog" => Ok(format!(
            "/v1/public/providers/{}/catalog",
            slug(args, "slug")?
        )),
        "catalog_list" => Ok(format!("/v1/provider/{}/catalog/{}", own()?, kind(args)?)),
        "catalog_get" => Ok(format!(
            "/v1/provider/{}/catalog/{}/{}",
            own()?,
            kind(args)?,
            slug(args, "slug")?
        )),
        _ => Err(format!("no tool `{tool}`")),
    }
}

/// Calls the tool's REST operation through the REST router (built once) with the given credential and request id.
async fn call_rest(
    rest: &Rest,
    path: &str,
    bearer: Option<&str>,
    request_id: Option<&str>,
) -> Result<(StatusCode, Value), Problem> {
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(header::ACCEPT, "application/json");
    if let Some(b) = bearer {
        req = req.header(header::AUTHORIZATION, format!("Bearer {b}"));
    }
    if let Some(id) = request_id {
        req = req.header("x-request-id", id);
    }
    let req = req.body(Body::empty()).map_err(|e| Problem::internal(&e))?;
    let res = rest
        .0
        .clone()
        .oneshot(req)
        .await
        .map_err(|e| Problem::internal(&e))?;
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 8 << 20)
        .await
        .map_err(|e| Problem::internal(&e))?;
    let body: Value = serde_json::from_slice(&bytes)
        .map_err(|_| Problem::internal(&"the REST answer is not JSON"))?;
    Ok((status, body))
}

/// Who the bearer is: none (public), a provider key, or refused (an unreadable `Authorization` is `401`).
async fn caller_of(
    state: &ApiState,
    headers: &HeaderMap,
) -> Result<(Caller, Option<String>), Problem> {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return Ok((Caller::Public, None));
    };
    let Some(raw) = value
        .to_str()
        .ok()
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return Err(Problem::new(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "Send `Authorization: Bearer <provider API key>`, or no credential for the public tools",
        ));
    };
    let refused = || {
        Problem::new(
            StatusCode::FORBIDDEN,
            "mcp_credential",
            "MCP takes no credential (public tools) or a provider API key",
        )
    };
    if !ever_ops_auth::keys::is_api_key(raw) {
        return Err(refused());
    }
    let key = ever_ops_auth::keys::resolve(&state.inner.sys, raw).await?;
    let Some(provider) = key.provider_id else {
        return Err(refused());
    };
    let slug: Option<String> = sqlx::query_scalar(
        "/* tenancy: the slug of the key's own provider, to build its REST paths */ \
         SELECT slug::text FROM providers WHERE id = $1",
    )
    .bind(provider)
    .fetch_optional(&state.inner.sys)
    .await?;
    let slug = slug.ok_or_else(refused)?;
    Ok((Caller::Provider(slug, Box::new(key)), Some(raw.to_owned())))
}

/// The answer of `tools/call`: the REST answer as structured content (and as text), `isError` for a refusal.
async fn tools_call(
    state: &ApiState,
    rest: &Rest,
    caller: &Caller,
    bearer: Option<&str>,
    request_id: Option<&str>,
    params: &Value,
) -> Result<Value, (i64, String)> {
    let name = params["name"]
        .as_str()
        .ok_or((-32602, "`name` is required".to_owned()))?;
    let tool = available(caller)
        .find(|t| t.name == name)
        .ok_or((-32602, format!("no tool `{name}` for this credential")))?;
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err((-32602, "`arguments` is an object".to_owned()));
    }
    let path = path_of(tool.name, &args, caller).map_err(|e| (-32602, e))?;
    // public tools never carry the credential: they read exactly what an anonymous caller reads
    let (status, body) = call_rest(rest, &path, tool.scope.and(bearer), request_id)
        .await
        .map_err(|e| (-32603, e.title))?;
    if let Caller::Provider(_, key) = caller {
        let audit = Audit {
            org_id: None,
            provider_id: key.provider_id,
            actor_kind: ActorKind::ProviderMember,
            actor_id: format!("key:{}", key.id),
            scope: tool.scope,
            action: "mcp.tool_called",
            target_kind: "mcp_tool",
            target_id: tool.name.to_owned(),
            before: None,
            after: Some(json!({ "status": status.as_u16() })),
            request_id,
        };
        let mut conn = state
            .inner
            .sys
            .acquire()
            .await
            .map_err(|e| (-32603, Problem::internal(&e).title))?;
        ever_ops_db::events::audit(&mut conn, &audit)
            .await
            .map_err(|e| (-32603, Problem::internal(&e).title))?;
    }
    let text = body.to_string();
    Ok(if status.is_success() {
        json!({ "content": [{ "type": "text", "text": text }], "structuredContent": body, "isError": false })
    } else {
        json!({ "content": [{ "type": "text", "text": text }], "isError": true })
    })
}

/// The transport's checks before any JSON-RPC: the `Origin` (DNS rebinding), the protocol version header.
fn check_transport(state: &ApiState, headers: &HeaderMap) -> Result<(), Problem> {
    if let Some(origin) = headers.get(header::ORIGIN) {
        let origin = origin.to_str().unwrap_or_default().trim_end_matches('/');
        let ours = [&state.inner.cfg.public_url, &state.inner.cfg.admin_url];
        let same = |u: &String| {
            url::Url::parse(u).is_ok_and(|u| u.origin().ascii_serialization() == origin)
        };
        if origin.is_empty() || !ours.into_iter().any(same) {
            return Err(Problem::new(
                StatusCode::FORBIDDEN,
                "origin_refused",
                "MCP answers this instance's own origin only",
            ));
        }
    }
    if let Some(v) = headers.get("mcp-protocol-version")
        && !PROTOCOL_VERSIONS.contains(&v.to_str().unwrap_or_default())
    {
        return Err(Problem::new(
            StatusCode::BAD_REQUEST,
            "unsupported_protocol_version",
            format!(
                "MCP-Protocol-Version is one of {}",
                PROTOCOL_VERSIONS.join(", ")
            ),
        ));
    }
    Ok(())
}

/// The MCP endpoint (Streamable HTTP, JSON-RPC 2.0): `initialize`, `ping`, `tools/list`, `tools/call`; notifications
/// are acknowledged with `202` and run nothing. No credential = the public read tools; a provider API key adds the
/// provider tools its scopes allow. At most 120 calls a minute per address or key (`429`); another `Origin` is
/// `403`.
#[utoipa::path(post, path = "/mcp", tag = "mcp", security((), ("provider_key" = [])),
    request_body(content = Object, content_type = "application/json", description = "A JSON-RPC 2.0 request or notification"),
    responses((status = 200, description = "A JSON-RPC 2.0 response", body = Object),
              (status = 202, description = "A notification, acknowledged"),
              (status = 400, description = "Not a JSON-RPC request, or an unsupported protocol version", body = Object),
              (status = 401, body = Problem), (status = 403, body = Problem), (status = 429, body = Problem)))]
#[allow(
    clippy::too_many_lines,
    reason = "the transport's checks, then one arm per JSON-RPC method"
)]
pub(crate) async fn mcp(
    State(state): State<ApiState>,
    Peer(peer): Peer,
    rest: Option<Extension<Rest>>,
    request_id: Option<Extension<RequestId>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Problem> {
    check_transport(&state, &headers)?;
    let (caller, bearer) = caller_of(&state, &headers).await?;
    let bucket = match &caller {
        Caller::Provider(_, key) => format!("key:{}", key.id),
        Caller::Public => format!("ip:{}", state.client_ip(&headers, peer)),
    };
    if !state.inner.mcp_limiter.allow(&bucket) {
        return Err(Problem::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "At most 120 MCP calls a minute",
        ));
    }
    let Some(Extension(rest)) = rest else {
        return Err(Problem::internal(&"MCP runs only on the served router"));
    };
    let request_id = request_id.map(|Extension(RequestId(id))| id);
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(rpc_error(&Value::Null, -32700, "parse error")),
        )
            .into_response());
    };
    if !msg.is_object() || msg["jsonrpc"] != "2.0" || !msg["method"].is_string() {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(rpc_error(
                &Value::Null,
                -32600,
                "not a JSON-RPC 2.0 request (one per POST)",
            )),
        )
            .into_response());
    }
    let method = msg["method"].as_str().unwrap_or_default();
    let Some(id) = msg.get("id").cloned() else {
        // a notification (`notifications/initialized`, …): nothing to answer, nothing run
        return Ok(StatusCode::ACCEPTED.into_response());
    };
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(rpc_error(
                &Value::Null,
                -32600,
                "the id is a string or an integer",
            )),
        )
            .into_response());
    }
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
    let answer = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = PROTOCOL_VERSIONS
                .iter()
                .find(|v| **v == asked)
                .copied()
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            rpc_result(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "ever-ops", "version": ever_ops_core::VERSION },
                    "instructions": "Ever Ops's catalogue of AI agents, people and teams (read only). Prices and \
                        availability are Ever Now's and never come from these tools."
                }),
            )
        }
        "ping" => rpc_result(&id, json!({})),
        "tools/list" => rpc_result(
            &id,
            json!({ "tools": available(&caller).map(|t| json!({
                "name": t.name, "description": t.description, "inputSchema": (t.schema)(),
                "annotations": { "readOnlyHint": true, "openWorldHint": false }
            })).collect::<Vec<_>>() }),
        ),
        "tools/call" => match tools_call(
            &state,
            &rest,
            &caller,
            bearer.as_deref(),
            request_id.as_deref(),
            &params,
        )
        .await
        {
            Ok(result) => rpc_result(&id, result),
            Err((code, message)) => rpc_error(&id, code, &message),
        },
        _ => rpc_error(&id, -32601, &format!("no method `{method}`")),
    };
    Ok((StatusCode::OK, Json(answer)).into_response())
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new().routes(routes!(mcp))
}
