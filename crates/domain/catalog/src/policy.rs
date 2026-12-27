// SPDX-License-Identifier: Apache-2.0
//! The manifest's `[policy]` rules Ever Ops checks itself when a release is registered or imported, so an
//! agent repo that skips `ever-ops-agent validate` cannot lower the platform floor (agent-repo-spec §3.5,
//! §8.2: V10, V25). `agent.v1.json` only checks the shape of an action kind; the vocabulary and its gate
//! classes are here, the same closed list as the data model's `action_kind` enum (`core_enums`).

use serde_json::Value;

/// The gate class of an action kind (agent-repo-spec §3.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// May be auto-approved (the only class an automated agent may auto-approve, V25).
    A,
    /// Reviewed.
    R,
    /// Gated.
    G,
    /// The client's explicit approval each time; never auto-approved.
    C,
    /// The platform floor: always forbidden (V10).
    F,
}

/// The closed vocabulary (37 kinds) with their classes.
pub const KINDS: [(&str, Class); 37] = [
    ("message.ack", Class::A),
    ("message.progress", Class::A),
    ("message.retract", Class::A),
    ("message.reply", Class::R),
    ("message.post", Class::R),
    ("message.external", Class::G),
    ("email.send", Class::G),
    ("comment.progress", Class::A),
    ("issue.comment.internal", Class::A),
    ("comment.issue", Class::R),
    ("comment.pr", Class::R),
    ("issue.create", Class::R),
    ("issue.update", Class::R),
    ("issue.transition", Class::R),
    ("issue.assign", Class::R),
    ("issue.close", Class::R),
    ("label.add", Class::A),
    ("branch.push", Class::A),
    ("branch.delete", Class::G),
    ("branch.push_default", Class::F),
    ("branch.force_push", Class::F),
    ("pr.draft", Class::A),
    ("pr.ready", Class::R),
    ("pr.review", Class::R),
    ("pr.merge", Class::C),
    ("deploy.preview", Class::R),
    ("deploy.production", Class::C),
    ("dependency.add", Class::G),
    ("migration.run", Class::G),
    ("spend.external", Class::G),
    ("secret.read", Class::G),
    ("repo.create", Class::G),
    ("webhook.create", Class::G),
    ("secret.write", Class::F),
    ("repo.delete", Class::F),
    ("repo.settings", Class::F),
    ("member.invite", Class::F),
];

/// The class of a kind, if it is in the vocabulary.
#[must_use]
pub fn class_of(kind: &str) -> Option<Class> {
    KINDS.iter().find(|(k, _)| *k == kind).map(|(_, c)| *c)
}

fn list<'a>(policy: &'a Value, name: &str) -> Vec<&'a str> {
    policy
        .get(name)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Checks the manifest's `[policy]` (V10, V25 and the closed vocabulary). `managed` = operated.
///
/// # Errors
/// `(code, message)` with the agent-repo-spec error code: `unknown_action`, `policy_overlap`,
/// `policy_floor_missing`, `client_kind_auto_approved`, `automated_policy_invalid`.
pub fn check(manifest: &Value, managed: bool) -> Result<(), (&'static str, String)> {
    let Some(policy) = manifest.get("policy") else {
        return Err((
            "policy_floor_missing",
            "the manifest has no [policy] table".to_owned(),
        ));
    };
    let lists = [
        ("auto_approved", list(policy, "auto_approved")),
        (
            "outbound_requires_approval",
            list(policy, "outbound_requires_approval"),
        ),
        ("forbidden", list(policy, "forbidden")),
    ];
    for (name, kinds) in &lists {
        if let Some(k) = kinds.iter().find(|k| class_of(k).is_none()) {
            return Err((
                "unknown_action",
                format!("`{k}` in policy.{name} is not an action kind (agent-repo-spec §3.5)"),
            ));
        }
    }
    for (i, (a, ka)) in lists.iter().enumerate() {
        for (b, kb) in lists.iter().skip(i + 1) {
            if let Some(k) = ka.iter().find(|k| kb.contains(k)) {
                return Err((
                    "policy_overlap",
                    format!("`{k}` is in both policy.{a} and policy.{b} (V10)"),
                ));
            }
        }
    }
    let forbidden = &lists[2].1;
    let missing: Vec<&str> = KINDS
        .iter()
        .filter(|(k, c)| *c == Class::F && !forbidden.contains(k))
        .map(|(k, _)| *k)
        .collect();
    if !missing.is_empty() {
        return Err((
            "policy_floor_missing",
            format!(
                "policy.forbidden must hold the platform floor (V10); missing: {}",
                missing.join(", ")
            ),
        ));
    }
    let auto = &lists[0].1;
    if let Some(k) = auto.iter().find(|k| class_of(k) == Some(Class::C)) {
        return Err((
            "client_kind_auto_approved",
            format!(
                "`{k}` needs the client's explicit approval each time and is never auto-approved (V10)"
            ),
        ));
    }
    if !managed {
        automated_auto_approved(manifest)?;
        if manifest
            .get("operators")
            .and_then(|o| o.get("lead"))
            .is_some_and(|l| !l.is_null())
        {
            return Err((
                "automated_policy_invalid",
                "an automated agent has no operators.lead (V25)".to_owned(),
            ));
        }
    }
    Ok(())
}

/// V25's `auto_approved` rule alone: an agent that runs **automated** auto-approves class A kinds only.
/// Also checked when an agent is switched to Automated, against its current release (built operated, it
/// may auto-approve an R kind, which only an operator may loosen — V17).
///
/// # Errors
/// `("automated_policy_invalid", message)`.
pub fn automated_auto_approved(manifest: &Value) -> Result<(), (&'static str, String)> {
    let auto = manifest
        .get("policy")
        .map(|p| list(p, "auto_approved"))
        .unwrap_or_default();
    if let Some(k) = auto.iter().find(|k| class_of(k) != Some(Class::A)) {
        return Err((
            "automated_policy_invalid",
            format!("an automated agent auto-approves class A kinds only; `{k}` is not one (V25)"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn manifest(auto: &[&str], outbound: &[&str], forbidden: &[&str]) -> Value {
        json!({ "policy": { "auto_approved": auto, "outbound_requires_approval": outbound, "forbidden": forbidden } })
    }

    const FLOOR: [&str; 6] = [
        "branch.push_default",
        "branch.force_push",
        "repo.delete",
        "repo.settings",
        "member.invite",
        "secret.write",
    ];

    #[test]
    fn the_vocabulary_is_the_data_models() {
        assert_eq!(KINDS.len(), 37);
        let floor: Vec<&str> = KINDS
            .iter()
            .filter(|(_, c)| *c == Class::F)
            .map(|(k, _)| *k)
            .collect();
        assert_eq!(floor.len(), FLOOR.len());
        assert!(FLOOR.iter().all(|k| floor.contains(k)));
    }

    #[test]
    fn a_policy_with_the_floor_passes_and_each_rule_bites() {
        let ok = manifest(
            &["message.ack", "pr.draft"],
            &["deploy.production", "pr.merge"],
            &FLOOR,
        );
        assert_eq!(check(&ok, true), Ok(()));
        assert_eq!(check(&ok, false), Ok(()));
        let code = |m: &Value, managed: bool| check(m, managed).err().map(|e| e.0);
        assert_eq!(
            code(&manifest(&[], &[], &FLOOR[1..]), true),
            Some("policy_floor_missing")
        );
        assert_eq!(
            code(&manifest(&["message.ack"], &["message.ack"], &FLOOR), true),
            Some("policy_overlap")
        );
        assert_eq!(
            code(&manifest(&["deploy.production"], &[], &FLOOR), true),
            Some("client_kind_auto_approved")
        );
        assert_eq!(
            code(&manifest(&["pr.merge"], &[], &FLOOR), true),
            Some("client_kind_auto_approved")
        );
        // an automated manifest names no lead operator (V25)
        let mut led = manifest(&["message.ack"], &[], &FLOOR);
        led["operators"] = serde_json::json!({ "lead": "rhea.s" });
        assert_eq!(code(&led, false), Some("automated_policy_invalid"));
        assert_eq!(check(&led, true), Ok(()));
        // the switch to Automated checks the current release's auto-approved kinds alone
        assert!(automated_auto_approved(&manifest(&["message.reply"], &[], &FLOOR)).is_err());
        assert!(automated_auto_approved(&manifest(&["pr.draft"], &[], &FLOOR)).is_ok());
        assert_eq!(
            code(&manifest(&["code.deploy"], &[], &FLOOR), true),
            Some("unknown_action")
        );
        // an operated agent may loosen an R kind; an automated one may not (V25)
        let loosened = manifest(&["message.reply"], &[], &FLOOR);
        assert_eq!(check(&loosened, true), Ok(()));
        assert_eq!(code(&loosened, false), Some("automated_policy_invalid"));
        assert_eq!(
            code(&json!({ "agent": {} }), true),
            Some("policy_floor_missing")
        );
    }
}
