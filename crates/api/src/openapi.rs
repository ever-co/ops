// SPDX-License-Identifier: Apache-2.0
//! `/v1/openapi.json` (api-spec §1.10): generated from the request / response types and the
//! `#[utoipa::path]` declarations the routers are built from — the document cannot drift from the
//! router. Hosted-only routes whose flag is off are left out (testing-strategy §6.6); every
//! operation carries `x-ever-ops-role` (`api` | `hooks`); `?surface=` narrows the document to one
//! tag. `tools/check-no-commerce.mjs` reads it (no commerce path; no price in any request body).

use ever_ops_plugin_api::{
    EVER_NOW_SELLER_WORKSPACE, EVERWORKS_DOOR, Flag, PAYOUTS_STRIPE_CONNECT,
};
use ever_ops_plugin_host::Host;
use serde_json::{Map, Value};
use utoipa::openapi::security::{Http, HttpAuthScheme, SecurityScheme};
use utoipa::{Modify, OpenApi};

use crate::problem::{FieldError, Problem};

/// The document's frame: info, shared components, security schemes, tags.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Ever Ops API",
        description = "The operations engine for operated agents (ever-co/ops). No commerce: prices are only ever mirrored from Ever Now.",
        license(name = "Apache-2.0", identifier = "Apache-2.0")
    ),
    components(schemas(Problem, FieldError)),
    modifiers(&Security),
    tags(
        (name = "meta", description = "Health, build, this document"),
        (name = "auth", description = "Sign-in (magic link; OIDC: Ever ID, Rauthy), /v1/me"),
        (name = "public", description = "Public catalogue (/v1/public): operational facts and Ever Now links — no price, no availability"),
        (name = "client", description = "Customer surface (/v1/client): an org-scoped session or customer key"),
        (name = "provider", description = "Provider surface (/v1/provider): one provider per request, second factor by role"),
        (name = "staff", description = "Ever Ops staff (/v1/staff): admin session, factor, platform.* scopes"),
        (name = "activation", description = "The activation door of an Ever Now purchase (/v1/activate): the e-mailed token is the credential"),
        (name = "hooks", description = "Inbound webhooks on ops-hooks (flagged)"),
        (name = "internal", description = "Cluster-only service routes outside /v1 (never proxied to a public origin): Ever One's events in"),
        (name = "instance", description = "Ever One's Runtime API served on ops-instance (mTLS, instance certificates of Ever One's Instance CA; the contract is ever-one-instance-proto)")
    )
)]
pub(crate) struct ApiDoc;

struct Security;

impl Modify for Security {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        let bearer = |format: &str, what: &str| {
            let mut http = Http::new(HttpAuthScheme::Bearer);
            http.bearer_format = Some(format.to_owned());
            http.description = Some(what.to_owned());
            SecurityScheme::Http(http)
        };
        components.add_security_scheme(
            "session",
            bearer(
                "ops_sess_…",
                "An ops-app.ever.co session (origin web), forwarded by the web server",
            ),
        );
        components.add_security_scheme(
            "staff_session",
            bearer("ops_sess_…", "An ops-admin.ever.co session (origin admin)"),
        );
        components.add_security_scheme(
            "customer_key",
            bearer(
                "ops_live_… / ops_test_…",
                "A customer API key (one organization, fixed scopes)",
            ),
        );
        components.add_security_scheme(
            "instance_mtls",
            SecurityScheme::MutualTls {
                description: Some(
                    "An instance certificate of Ever One's Instance CA, URI SAN spiffe://one.ever.co/instance/<id>, whose serial Ever Ops recorded at enrollment"
                        .to_owned(),
                ),
                extensions: None,
            },
        );
        components.add_security_scheme(
            "ever_one_service_token",
            bearer(
                "EVER_OPS_EVER_ONE_EVENTS_TOKEN",
                "Ever One's service token for its events (cluster only)",
            ),
        );
        components.add_security_scheme(
            "provider_key",
            bearer(
                "ops_prov_…",
                "A provider API key (one provider, scopes ⊆ provider scopes)",
            ),
        );
    }
}

/// Routes that exist only while their flag is on (the hosted-only ones answer `404 feature_disabled`).
const FLAGGED: [(&str, Flag); 3] = [
    (
        "/v1/webhooks/ever-now/{workspace_id}",
        EVER_NOW_SELLER_WORKSPACE,
    ),
    ("/v1/webhooks/stripe/connect", PAYOUTS_STRIPE_CONNECT),
    ("/v1/webhooks/everworks", EVERWORKS_DOOR),
];

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Marks each operation with its binary role and gives it the `default` problem answer: any
/// operation may answer a catalogued problem (api-spec §1.5) — authentication, validation, rate
/// limits, the unexpected — so a problem never needs declaring per status to be in the contract.
fn tag_role(doc: &mut Value, role: &str) {
    let problem = serde_json::json!({
        "description": "A problem (`application/problem+json`, RFC 9457; `code` from the closed catalogue)",
        "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } }
    });
    if let Some(paths) = doc.get_mut("paths").and_then(Value::as_object_mut) {
        for item in paths.values_mut() {
            for m in METHODS {
                if let Some(op) = item.get_mut(m).and_then(Value::as_object_mut) {
                    op.insert("x-ever-ops-role".to_owned(), Value::from(role));
                    if let Some(responses) = op.get_mut("responses").and_then(Value::as_object_mut)
                    {
                        responses
                            .entry("default")
                            .or_insert_with(|| problem.clone());
                        // A declared problem status answers problem+json, not application/json.
                        for (status, answer) in responses.iter_mut() {
                            let is_problem = answer
                                .pointer("/content/application~1json/schema/$ref")
                                .and_then(Value::as_str)
                                .is_some_and(|r| r.ends_with("/Problem"));
                            if is_problem
                                && status != "default"
                                && let Some(content) =
                                    answer.get_mut("content").and_then(Value::as_object_mut)
                                && let Some(schema) = content.remove("application/json")
                            {
                                content.insert("application/problem+json".to_owned(), schema);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The full document of this build for the flags of `host`.
#[must_use]
pub fn document(host: &Host) -> Value {
    let (_, api) = crate::routes::api().split_for_parts();
    let (_, hooks) = crate::hooks::routes().split_for_parts();
    let (_, instance) = crate::instance::routes().split_for_parts();
    let mut instance = serde_json::to_value(instance).unwrap_or_default();
    tag_role(&mut instance, "instance");
    let mut api = serde_json::to_value(ApiDoc::openapi().merge_from(api)).unwrap_or_default();
    let mut hooks = serde_json::to_value(hooks).unwrap_or_default();
    tag_role(&mut api, "api");
    tag_role(&mut hooks, "hooks");
    if let (Some(paths), Some(hook_paths)) = (
        api.get_mut("paths").and_then(Value::as_object_mut),
        hooks.get("paths").and_then(Value::as_object),
    ) {
        for (path, item) in hook_paths {
            if FLAGGED.iter().any(|(p, f)| *p == path && !host.enabled(*f)) {
                continue;
            }
            paths.insert(path.clone(), item.clone());
        }
    }
    // The instance role's operations (served on ops-instance only) and the contract types they use.
    if let (Some(paths), Some(inst)) = (
        api.get_mut("paths").and_then(Value::as_object_mut),
        instance.get("paths").and_then(Value::as_object),
    ) {
        for (path, item) in inst {
            paths.insert(path.clone(), item.clone());
        }
    }
    // ... and the types the instance and hooks operations answer with
    for role in [&instance, &hooks] {
        if let (Some(schemas), Some(theirs)) = (
            api.pointer_mut("/components/schemas")
                .and_then(Value::as_object_mut),
            role.pointer("/components/schemas")
                .and_then(Value::as_object),
        ) {
            for (name, schema) in theirs {
                schemas
                    .entry(name.clone())
                    .or_insert_with(|| schema.clone());
            }
        }
    }
    if let Some(info) = api.get_mut("info").and_then(Value::as_object_mut) {
        info.insert("version".to_owned(), Value::from(ever_ops_core::VERSION));
    }
    api
}

/// The document narrowed to one surface (tag); `None` = everything.
#[must_use]
pub(crate) fn surface(doc: &Value, surface: Option<&str>) -> Value {
    let Some(tag) = surface else {
        return doc.clone();
    };
    let mut out = doc.clone();
    if let Some(paths) = out.get_mut("paths").and_then(Value::as_object_mut) {
        let mut kept = Map::new();
        for (path, item) in paths.iter() {
            let mut item = item.clone();
            if let Some(obj) = item.as_object_mut() {
                obj.retain(|k, op| {
                    !METHODS.contains(&k.as_str())
                        || op
                            .get("tags")
                            .and_then(Value::as_array)
                            .is_some_and(|t| t.iter().any(|x| x == tag))
                });
                if obj.keys().any(|k| METHODS.contains(&k.as_str())) {
                    kept.insert(path.clone(), item);
                }
            }
        }
        *paths = kept;
    }
    out
}
