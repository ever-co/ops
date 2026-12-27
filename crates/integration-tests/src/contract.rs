// SPDX-License-Identifier: Apache-2.0
//! Contract tests from the OpenAPI document (api-spec §13.1, testing-strategy §2.1 C).
//!
//! [`Contract`] loads `/v1/openapi.json` as this build generates it and checks **every** response a
//! test receives: the operation must be in the document (method + path template), the status must
//! be one the operation declares, a `problem+json` body must be a `Problem`, and a JSON body must
//! validate against the declared schema (JSON Schema 2020-12, `$ref`s resolved inside the
//! document). It also records which operations were exercised, so a suite can demand that every
//! operation of its surfaces was called at least once (a route nobody calls fails CI).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use serde_json::{Value, json};

const METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

/// One operation of the document.
#[derive(Debug, Clone)]
pub struct Operation {
    /// `GET`, `POST` …
    pub method: String,
    /// `/v1/client/orgs/{org}`.
    pub template: String,
    /// The operation object.
    pub spec: Value,
}

impl Operation {
    /// `METHOD /template`.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{} {}", self.method, self.template)
    }

    /// The operation's tags.
    #[must_use]
    pub fn tags(&self) -> Vec<String> {
        self.spec["tags"]
            .as_array()
            .map(|t| {
                t.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The path parameter names, in order.
    #[must_use]
    pub fn path_params(&self) -> Vec<String> {
        self.template
            .split('/')
            .filter_map(|s| s.strip_prefix('{').and_then(|s| s.strip_suffix('}')))
            .map(ToOwned::to_owned)
            .collect()
    }

    fn matches(&self, path: &str) -> Option<usize> {
        let a: Vec<&str> = self.template.split('/').collect();
        let b: Vec<&str> = path.split('/').collect();
        if a.len() != b.len() {
            return None;
        }
        let mut statics = 0;
        for (t, p) in a.iter().zip(&b) {
            if t.starts_with('{') && t.ends_with('}') {
                if p.is_empty() {
                    return None;
                }
            } else if t == p {
                statics += 1;
            } else {
                return None;
            }
        }
        Some(statics)
    }
}

/// The document, its operations and what was exercised.
pub struct Contract {
    doc: Value,
    ops: Vec<Operation>,
    covered: Mutex<BTreeSet<String>>,
}

impl Contract {
    /// Loads a document.
    #[must_use]
    pub fn new(doc: Value) -> Self {
        let mut ops = Vec::new();
        if let Some(paths) = doc["paths"].as_object() {
            for (template, item) in paths {
                for m in METHODS {
                    if let Some(op) = item.get(m) {
                        ops.push(Operation {
                            method: m.to_uppercase(),
                            template: template.clone(),
                            spec: op.clone(),
                        });
                    }
                }
            }
        }
        Self {
            doc,
            ops,
            covered: Mutex::new(BTreeSet::new()),
        }
    }

    /// The document.
    #[must_use]
    pub fn doc(&self) -> &Value {
        &self.doc
    }

    /// Every operation.
    #[must_use]
    pub fn operations(&self) -> &[Operation] {
        &self.ops
    }

    /// The operation a request hits (the most specific template wins).
    #[must_use]
    pub fn find(&self, method: &str, path: &str) -> Option<&Operation> {
        let path = path.split('?').next().unwrap_or(path);
        self.ops
            .iter()
            .filter(|o| o.method == method)
            .filter_map(|o| o.matches(path).map(|s| (s, o)))
            .max_by_key(|(s, _)| *s)
            .map(|(_, o)| o)
    }

    fn validate(&self, schema: &Value, instance: &Value) -> Result<(), String> {
        let mut root = json!({ "$schema": "https://json-schema.org/draft/2020-12/schema" });
        root["components"] = self.doc["components"].clone();
        root["$defs"] = json!({ "__response": schema });
        root["$ref"] = json!("#/$defs/__response");
        let validator = jsonschema::validator_for(&root)
            .map_err(|e| format!("schema does not compile: {e}"))?;
        let errors: Vec<String> = validator
            .iter_errors(instance)
            .map(|e| format!("{} at {}", e, e.instance_path()))
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    /// Checks one exchange against the document; records the operation as exercised.
    pub fn check(
        &self,
        method: &str,
        path: &str,
        status: u16,
        content_type: &str,
        body: &Value,
    ) -> Result<(), String> {
        let Some(op) = self.find(method, path) else {
            // Router fallbacks (unknown paths) answer 404 problems and are not operations.
            if status == 404 && content_type.starts_with("application/problem+json") {
                return Ok(());
            }
            return Err(format!(
                "{method} {path} → {status}: not an operation of the OpenAPI document"
            ));
        };
        self.covered
            .lock()
            .map_err(|e| e.to_string())?
            .insert(op.key());
        let responses = &op.spec["responses"];
        let Some(declared) = responses
            .get(status.to_string())
            .or_else(|| responses.get("default"))
        else {
            return Err(format!(
                "{} → {status}: status not declared (declared: {:?})",
                op.key(),
                responses
                    .as_object()
                    .map(|r| r.keys().cloned().collect::<Vec<_>>())
                    .unwrap_or_default()
            ));
        };
        if status == 204 || status == 304 {
            return Ok(());
        }
        // an answer without a body (`202` to an MCP notification) where the operation declares none
        if content_type.is_empty()
            && declared["content"]
                .as_object()
                .is_none_or(serde_json::Map::is_empty)
        {
            return Ok(());
        }
        let media = if content_type.starts_with("application/problem+json") {
            "application/problem+json"
        } else {
            content_type.split(';').next().unwrap_or_default().trim()
        };
        let content = &declared["content"];
        if !media.contains("json") {
            // Non-JSON answers (`text/plain` build sha): the media type must be the declared one.
            return if content.get(media).is_some() {
                Ok(())
            } else {
                Err(format!(
                    "{} → {status}: answered `{media}`, which the operation does not declare",
                    op.key()
                ))
            };
        }
        let schema = content
            .get(media)
            .or_else(|| {
                (media == "application/problem+json")
                    .then(|| content.get("application/json"))
                    .flatten()
            })
            .map(|c| c["schema"].clone());
        match schema {
            Some(schema) if !schema.is_null() => self
                .validate(&schema, body)
                .map_err(|e| format!("{} → {status} ({media}): {e}\nbody: {body}", op.key())),
            _ if media == "application/problem+json" => self
                .validate(&json!({ "$ref": "#/components/schemas/Problem" }), body)
                .map_err(|e| format!("{} → {status}: problem body: {e}", op.key())),
            _ if content.as_object().is_none_or(serde_json::Map::is_empty) => Ok(()),
            _ if content.get("text/plain").is_some() && media.starts_with("text/") => Ok(()),
            _ => Err(format!(
                "{} → {status}: answered `{media}`, which the operation does not declare",
                op.key()
            )),
        }
    }

    /// The operations with any of `tags` that no check has seen.
    #[must_use]
    pub fn uncovered(&self, tags: &[&str]) -> Vec<String> {
        let covered = self.covered.lock().map(|c| c.clone()).unwrap_or_default();
        self.ops
            .iter()
            .filter(|o| o.tags().iter().any(|t| tags.contains(&t.as_str())))
            .map(Operation::key)
            .filter(|k| !covered.contains(k))
            .collect()
    }

    /// The operations selected by `pick` that no check has seen.
    #[must_use]
    pub fn uncovered_where(&self, pick: impl Fn(&Operation) -> bool) -> Vec<String> {
        let covered = self.covered.lock().map(|c| c.clone()).unwrap_or_default();
        self.ops
            .iter()
            .filter(|o| pick(o))
            .map(Operation::key)
            .filter(|k| !covered.contains(k))
            .collect()
    }

    /// Operations per tag (for reports).
    #[must_use]
    pub fn by_tag(&self) -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        for o in &self.ops {
            for t in o.tags() {
                *out.entry(t).or_insert(0) += 1;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny() -> Contract {
        Contract::new(json!({
            "openapi": "3.1.0",
            "paths": {
                "/v1/things/{id}": { "get": { "tags": ["client"], "responses": {
                    "200": { "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Thing" } } } },
                    "default": { "content": { "application/problem+json": { "schema": { "$ref": "#/components/schemas/Problem" } } } }
                } } },
                "/v1/things/mine": { "get": { "tags": ["client"], "responses": { "204": { "description": "none" } } } }
            },
            "components": { "schemas": {
                "Thing": { "type": "object", "required": ["id"], "properties": { "id": { "type": "string" } } },
                "Problem": { "type": "object", "required": ["code", "status"], "properties": { "code": { "type": "string" }, "status": { "type": "integer" } } }
            } }
        }))
    }

    #[test]
    fn the_checker_bites() {
        let c = tiny();
        assert!(
            c.check(
                "GET",
                "/v1/things/1",
                200,
                "application/json",
                &json!({ "id": "1" })
            )
            .is_ok()
        );
        // Known-bad controls: a body off the schema, an undeclared media type, a problem off the
        // Problem schema, an operation that is not in the document.
        assert!(
            c.check(
                "GET",
                "/v1/things/1",
                200,
                "application/json",
                &json!({ "name": "x" })
            )
            .is_err()
        );
        assert!(
            c.check("GET", "/v1/things/1", 200, "text/html", &Value::Null)
                .is_err()
        );
        assert!(
            c.check(
                "GET",
                "/v1/things/1",
                409,
                "application/problem+json",
                &json!({ "title": "x" })
            )
            .is_err()
        );
        assert!(
            c.check(
                "POST",
                "/v1/things/1",
                200,
                "application/json",
                &json!({ "id": "1" })
            )
            .is_err()
        );
        assert!(
            c.check(
                "GET",
                "/v1/things/1",
                409,
                "application/problem+json",
                &json!({ "code": "stale", "status": 409 })
            )
            .is_ok()
        );
        // The static segment wins over the parameter.
        assert_eq!(
            c.find("GET", "/v1/things/mine")
                .map(Operation::key)
                .as_deref(),
            Some("GET /v1/things/mine")
        );
        assert!(
            c.uncovered(&["client"])
                .contains(&"GET /v1/things/mine".to_owned())
        );
    }
}
