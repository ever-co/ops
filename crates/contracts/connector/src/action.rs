// SPDX-License-Identifier: Apache-2.0
//! The canonical `Action` (connector-gateway-spec §5): the connector **operation** the gateway executes, and the
//! agent-repo-spec §3.5 **action kind** the policy gate, approvals, trusted lists, waivers and the audit use — the one
//! closed vocabulary. The gateway derives the kind from the operation and its target; the kind a machine
//! claims is never trusted.

use serde::{Deserialize, Serialize};

use crate::tool::Tool;

/// The closed action-kind vocabulary of agent-repo-spec §3.5 with each kind's gate class: `A` may be auto-approved,
/// `R` reviewed, `G` gated, `C` the client's approval every time, `F` the platform floor (forbidden). The database enum
/// `action_kind` and the gate's list carry exactly the same 37 kinds (tests compare them).
pub const ACTION_KINDS: [(&str, char); 37] = [
    ("message.ack", 'A'),
    ("message.progress", 'A'),
    ("message.retract", 'A'),
    ("comment.progress", 'A'),
    ("issue.comment.internal", 'A'),
    ("label.add", 'A'),
    ("branch.push", 'A'),
    ("pr.draft", 'A'),
    ("message.reply", 'R'),
    ("message.post", 'R'),
    ("comment.issue", 'R'),
    ("comment.pr", 'R'),
    ("issue.create", 'R'),
    ("issue.update", 'R'),
    ("issue.transition", 'R'),
    ("issue.assign", 'R'),
    ("issue.close", 'R'),
    ("pr.ready", 'R'),
    ("pr.review", 'R'),
    ("deploy.preview", 'R'),
    ("message.external", 'G'),
    ("email.send", 'G'),
    ("branch.delete", 'G'),
    ("dependency.add", 'G'),
    ("migration.run", 'G'),
    ("spend.external", 'G'),
    ("secret.read", 'G'),
    ("repo.create", 'G'),
    ("webhook.create", 'G'),
    ("pr.merge", 'C'),
    ("deploy.production", 'C'),
    ("branch.push_default", 'F'),
    ("branch.force_push", 'F'),
    ("secret.write", 'F'),
    ("repo.delete", 'F'),
    ("repo.settings", 'F'),
    ("member.invite", 'F'),
];

/// The gate class of a kind (`None` outside the vocabulary).
#[must_use]
pub fn class_of(kind: &str) -> Option<char> {
    ACTION_KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, c)| *c)
}

/// The kind of the vocabulary that equals `kind`, as a `'static` string.
#[must_use]
pub fn known_kind(kind: &str) -> Option<&'static str> {
    ACTION_KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(k, _)| *k)
}

/// A connector operation (§5.2, v1, complete).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ActionOp {
    /// An instant acknowledgement from a fixed template (§7.5).
    #[serde(rename = "chat.ack")]
    ChatAck,
    /// A reply in the thread that asked.
    #[serde(rename = "chat.reply")]
    ChatReply,
    /// A new top-level message in a bound channel.
    #[serde(rename = "chat.post")]
    ChatPost,
    /// A direct message.
    #[serde(rename = "chat.dm")]
    ChatDm,
    /// An edit of a message the agent posted.
    #[serde(rename = "chat.edit")]
    ChatEdit,
    /// A deletion of a message the agent posted.
    #[serde(rename = "chat.delete")]
    ChatDelete,
    /// A reaction.
    #[serde(rename = "chat.react")]
    ChatReact,
    /// A file into the thread.
    #[serde(rename = "chat.upload")]
    ChatUpload,
    /// A typing indicator.
    #[serde(rename = "chat.typing")]
    ChatTyping,
    /// A comment on an issue.
    #[serde(rename = "tracker.comment")]
    TrackerComment,
    /// A workflow transition.
    #[serde(rename = "tracker.transition")]
    TrackerTransition,
    /// An assignment.
    #[serde(rename = "tracker.assign")]
    TrackerAssign,
    /// A new issue.
    #[serde(rename = "tracker.create_issue")]
    TrackerCreateIssue,
    /// An edit of an issue's fields.
    #[serde(rename = "tracker.update_issue")]
    TrackerUpdateIssue,
    /// Labels added or removed.
    #[serde(rename = "tracker.label")]
    TrackerLabel,
    /// A Linear agent-session activity.
    #[serde(rename = "tracker.agent_activity")]
    TrackerAgentActivity,
    /// A pull request — always a draft.
    #[serde(rename = "code.open_pr")]
    CodeOpenPr,
    /// A draft marked ready for review.
    #[serde(rename = "code.mark_ready")]
    CodeMarkReady,
    /// A review requested.
    #[serde(rename = "code.request_review")]
    CodeRequestReview,
    /// A comment on a pull request.
    #[serde(rename = "code.comment")]
    CodeComment,
    /// A reply in a review thread.
    #[serde(rename = "code.review_reply")]
    CodeReviewReply,
    /// Labels on a pull request.
    #[serde(rename = "code.label")]
    CodeLabel,
    /// A merge (`pr.merge`: the client's approval of that PR every time).
    #[serde(rename = "pr.merge")]
    PrMerge,
    /// A GitHub Deployment to a production environment.
    #[serde(rename = "deploy.production")]
    DeployProduction,
    /// A GitHub Deployment to another environment.
    #[serde(rename = "deploy.preview")]
    DeployPreview,
    /// An e-mail.
    #[serde(rename = "email.send")]
    EmailSend,
    /// An e-mail reply.
    #[serde(rename = "email.reply")]
    EmailReply,
    /// The disclosure intro (system; agents never request it).
    #[serde(rename = "system.disclose")]
    SystemDisclose,
}

impl ActionOp {
    /// Every operation.
    pub const ALL: [Self; 28] = [
        Self::ChatAck,
        Self::ChatReply,
        Self::ChatPost,
        Self::ChatDm,
        Self::ChatEdit,
        Self::ChatDelete,
        Self::ChatReact,
        Self::ChatUpload,
        Self::ChatTyping,
        Self::TrackerComment,
        Self::TrackerTransition,
        Self::TrackerAssign,
        Self::TrackerCreateIssue,
        Self::TrackerUpdateIssue,
        Self::TrackerLabel,
        Self::TrackerAgentActivity,
        Self::CodeOpenPr,
        Self::CodeMarkReady,
        Self::CodeRequestReview,
        Self::CodeComment,
        Self::CodeReviewReply,
        Self::CodeLabel,
        Self::PrMerge,
        Self::DeployProduction,
        Self::DeployPreview,
        Self::EmailSend,
        Self::EmailReply,
        Self::SystemDisclose,
    ];

    /// The operation's name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ChatAck => "chat.ack",
            Self::ChatReply => "chat.reply",
            Self::ChatPost => "chat.post",
            Self::ChatDm => "chat.dm",
            Self::ChatEdit => "chat.edit",
            Self::ChatDelete => "chat.delete",
            Self::ChatReact => "chat.react",
            Self::ChatUpload => "chat.upload",
            Self::ChatTyping => "chat.typing",
            Self::TrackerComment => "tracker.comment",
            Self::TrackerTransition => "tracker.transition",
            Self::TrackerAssign => "tracker.assign",
            Self::TrackerCreateIssue => "tracker.create_issue",
            Self::TrackerUpdateIssue => "tracker.update_issue",
            Self::TrackerLabel => "tracker.label",
            Self::TrackerAgentActivity => "tracker.agent_activity",
            Self::CodeOpenPr => "code.open_pr",
            Self::CodeMarkReady => "code.mark_ready",
            Self::CodeRequestReview => "code.request_review",
            Self::CodeComment => "code.comment",
            Self::CodeReviewReply => "code.review_reply",
            Self::CodeLabel => "code.label",
            Self::PrMerge => "pr.merge",
            Self::DeployProduction => "deploy.production",
            Self::DeployPreview => "deploy.preview",
            Self::EmailSend => "email.send",
            Self::EmailReply => "email.reply",
            Self::SystemDisclose => "system.disclose",
        }
    }

    /// The operation of a name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| o.as_str() == name)
    }

    /// The tools that support the operation (§5.2 "Tools").
    #[must_use]
    pub const fn tools(self) -> &'static [Tool] {
        const CHAT: &[Tool] = &[Tool::Slack, Tool::Telegram, Tool::Discord];
        const CHAT_TYPING: &[Tool] = &[Tool::Telegram, Tool::Discord];
        const TRACKER: &[Tool] = &[Tool::Linear, Tool::Plane, Tool::Github, Tool::Everworks];
        const LABELS: &[Tool] = &[Tool::Linear, Tool::Plane, Tool::Github];
        const LINEAR: &[Tool] = &[Tool::Linear];
        const GITHUB: &[Tool] = &[Tool::Github];
        const EMAIL: &[Tool] = &[Tool::Email];
        match self {
            Self::ChatAck
            | Self::ChatReply
            | Self::ChatPost
            | Self::ChatDm
            | Self::ChatEdit
            | Self::ChatDelete
            | Self::ChatReact
            | Self::ChatUpload
            | Self::SystemDisclose => CHAT,
            Self::ChatTyping => CHAT_TYPING,
            Self::TrackerComment
            | Self::TrackerTransition
            | Self::TrackerAssign
            | Self::TrackerCreateIssue
            | Self::TrackerUpdateIssue => TRACKER,
            Self::TrackerLabel => LABELS,
            Self::TrackerAgentActivity => LINEAR,
            Self::CodeOpenPr
            | Self::CodeMarkReady
            | Self::CodeRequestReview
            | Self::CodeComment
            | Self::CodeReviewReply
            | Self::CodeLabel
            | Self::PrMerge
            | Self::DeployProduction
            | Self::DeployPreview => GITHUB,
            Self::EmailSend | Self::EmailReply => EMAIL,
        }
    }

    /// Whether `tool` supports the operation. The disclosure intro is posted on trackers and GitHub too (as a comment),
    /// so it is supported everywhere the gateway posts.
    #[must_use]
    pub fn supported_by(self, tool: Tool) -> bool {
        self == Self::SystemDisclose || self.tools().contains(&tool)
    }
}

impl std::fmt::Display for ActionOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the gateway knows about an operation's target when it derives the kind (§5.2): never what the machine says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each bool is one independent fact about the target (§5.2)"
)]
pub struct KindFacts {
    /// The comment goes on the task's own ticket (`comment.progress`) rather than another issue (`comment.issue`).
    pub own_ticket: bool,
    /// The transition goes to a `completed` / `canceled` state (`issue.close`).
    pub to_closed_state: bool,
    /// The DM's recipient is a mapped member of the customer org in a bound DM.
    pub recipient_is_member: bool,
    /// The conversation has external members (Slack Connect, a group with unmapped people): a reply or post there is
    /// `message.external`.
    pub external_conversation: bool,
    /// The deployment environment is marked production in the customer's enablement.
    pub production_env: bool,
    /// A Linear agent activity of type `response` (else a progress note).
    pub activity_is_response: bool,
    /// For an edit: the kind the edited message was posted under, from the gateway's own record of it (`None`: no such
    /// record).
    pub edited_kind: Option<&'static str>,
}

/// The workflow-state types a transition closes an issue with (`issue.close`).
pub const CLOSED_STATE_TYPES: [&str; 2] = ["completed", "canceled"];

impl KindFacts {
    /// These facts with the two the operation's **payload** decides, read from the very field the connector executes,
    /// so the gate classifies exactly what runs: a transition's `to_state_type` (a `to_state_id` must name a state of
    /// that type, or the connector refuses it) and an agent activity's `type` (only a `response` is posted). Whatever
    /// the caller said about those two is replaced.
    #[must_use]
    pub fn with_payload(self, op: ActionOp, payload: &serde_json::Value) -> Self {
        let field = |k: &str| payload.get(k).and_then(serde_json::Value::as_str);
        Self {
            to_closed_state: op == ActionOp::TrackerTransition
                && field("to_state_type").is_some_and(|t| CLOSED_STATE_TYPES.contains(&t)),
            activity_is_response: op == ActionOp::TrackerAgentActivity
                && field("type") == Some("response"),
            ..self
        }
    }
}

/// The agent-repo-spec §3.5 kind of an operation on a target (§5.2); `None` for `system.disclose`, which is no agent
/// action. Every kind returned is in [`ACTION_KINDS`]. The payload's facts come from [`KindFacts::with_payload`].
#[must_use]
pub fn kind_of(op: ActionOp, f: KindFacts) -> Option<&'static str> {
    let message = |k: &'static str| {
        if f.external_conversation {
            "message.external"
        } else {
            k
        }
    };
    Some(match op {
        ActionOp::ChatAck | ActionOp::ChatReact | ActionOp::ChatTyping => "message.ack",
        ActionOp::ChatReply | ActionOp::ChatUpload => message("message.reply"),
        ActionOp::ChatPost => message("message.post"),
        ActionOp::ChatDm => {
            if f.recipient_is_member && !f.external_conversation {
                "message.reply"
            } else {
                "message.external"
            }
        }
        // an edit is checked again as the message it rewrites, in the conversation as it is now. An acknowledgement is a
        // fixed template: new words in its place are a reply. Without a record it stays a retract, which the policy
        // gate refuses for an edit
        ActionOp::ChatEdit => match f.edited_kind {
            Some("message.external") => "message.external",
            Some("message.post") => message("message.post"),
            Some("message.reply" | "message.ack") => message("message.reply"),
            _ => "message.retract",
        },
        ActionOp::ChatDelete => "message.retract",
        ActionOp::TrackerComment => {
            if f.own_ticket {
                "comment.progress"
            } else {
                "comment.issue"
            }
        }
        ActionOp::TrackerTransition => {
            if f.to_closed_state {
                "issue.close"
            } else {
                "issue.transition"
            }
        }
        ActionOp::TrackerAssign => "issue.assign",
        ActionOp::TrackerCreateIssue => "issue.create",
        ActionOp::TrackerUpdateIssue => "issue.update",
        ActionOp::TrackerLabel | ActionOp::CodeLabel => "label.add",
        ActionOp::TrackerAgentActivity => {
            if f.activity_is_response {
                message("message.reply")
            } else {
                "message.progress"
            }
        }
        ActionOp::CodeOpenPr => "pr.draft",
        ActionOp::CodeMarkReady | ActionOp::CodeRequestReview => "pr.ready",
        ActionOp::CodeComment | ActionOp::CodeReviewReply => "comment.pr",
        ActionOp::PrMerge => "pr.merge",
        ActionOp::DeployProduction | ActionOp::DeployPreview => {
            if f.production_env {
                "deploy.production"
            } else {
                "deploy.preview"
            }
        }
        ActionOp::EmailSend | ActionOp::EmailReply => "email.send",
        ActionOp::SystemDisclose => return None,
    })
}

/// Who posts an action (§5.1 `posted_as`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostedAs {
    /// The agent (its own request over the instance link).
    Agent,
    /// An operator of the instance's provider, as the agent (operated agents only, §7.7).
    OperatorAsAgent,
    /// The gateway itself (fixed templates: acks, the disclosure).
    System,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn every_facts() -> Vec<KindFacts> {
        let mut out = Vec::new();
        for bits in 0u8..64 {
            for edited_kind in [
                None,
                Some("message.reply"),
                Some("message.external"),
                Some("deploy.production"),
                Some("not.a.kind"),
            ] {
                out.push(KindFacts {
                    own_ticket: bits & 1 != 0,
                    to_closed_state: bits & 2 != 0,
                    recipient_is_member: bits & 4 != 0,
                    external_conversation: bits & 8 != 0,
                    production_env: bits & 16 != 0,
                    activity_is_response: bits & 32 != 0,
                    edited_kind,
                });
            }
        }
        out
    }

    #[test]
    fn every_operation_maps_into_the_closed_vocabulary_only() {
        let names: BTreeSet<&str> = ACTION_KINDS.iter().map(|(k, _)| *k).collect();
        assert_eq!(names.len(), 37, "37 distinct kinds");
        for op in ActionOp::ALL {
            assert_eq!(ActionOp::parse(op.as_str()), Some(op));
            assert_eq!(
                serde_json::to_value(op).ok(),
                Some(serde_json::Value::from(op.as_str()))
            );
            for f in every_facts() {
                match kind_of(op, f) {
                    None => assert_eq!(op, ActionOp::SystemDisclose),
                    Some(k) => {
                        assert!(names.contains(k), "{op} → {k} is outside §3.5");
                        assert_ne!(class_of(k), Some('F'), "{op} maps onto a forbidden kind");
                    }
                }
            }
        }
    }

    #[test]
    fn merges_and_deploys_keep_their_names_and_external_targets_are_external() {
        let f = KindFacts::default();
        assert_eq!(kind_of(ActionOp::PrMerge, f), Some("pr.merge"));
        assert_eq!(kind_of(ActionOp::DeployPreview, f), Some("deploy.preview"));
        let prod = KindFacts {
            production_env: true,
            ..f
        };
        // the kind follows the environment, whichever deploy op the machine named
        assert_eq!(
            kind_of(ActionOp::DeployPreview, prod),
            Some("deploy.production")
        );
        assert_eq!(
            kind_of(ActionOp::DeployProduction, prod),
            Some("deploy.production")
        );
        let ext = KindFacts {
            external_conversation: true,
            recipient_is_member: true,
            ..f
        };
        for op in [ActionOp::ChatReply, ActionOp::ChatPost, ActionOp::ChatDm] {
            assert_eq!(kind_of(op, ext), Some("message.external"), "{op}");
        }
        assert_eq!(kind_of(ActionOp::ChatDm, f), Some("message.external"));
        assert_eq!(
            kind_of(
                ActionOp::TrackerTransition,
                KindFacts {
                    to_closed_state: true,
                    ..f
                }
            ),
            Some("issue.close")
        );
        assert!(ActionOp::SystemDisclose.supported_by(Tool::Linear));
        assert!(!ActionOp::ChatReply.supported_by(Tool::Linear));
        assert!(ActionOp::TrackerComment.supported_by(Tool::Github));
    }

    #[test]
    fn an_edit_has_the_kind_of_the_message_it_rewrites_and_a_deletion_is_a_retract() {
        let of = |op, edited_kind, external_conversation| {
            kind_of(
                op,
                KindFacts {
                    external_conversation,
                    edited_kind,
                    ..KindFacts::default()
                },
            )
        };
        for (original, inside, outside) in [
            (Some("message.reply"), "message.reply", "message.external"),
            (Some("message.post"), "message.post", "message.external"),
            (
                Some("message.external"),
                "message.external",
                "message.external",
            ),
            // new words in the place of a fixed template are a reply
            (Some("message.ack"), "message.reply", "message.external"),
            // no record, or none a chat message can have
            (None, "message.retract", "message.retract"),
            (Some("issue.close"), "message.retract", "message.retract"),
        ] {
            let edit = ActionOp::ChatEdit;
            assert_eq!(of(edit, original, false), Some(inside), "{original:?}");
            assert_eq!(of(edit, original, true), Some(outside), "{original:?}");
            let delete = ActionOp::ChatDelete;
            assert_eq!(of(delete, original, false), Some("message.retract"));
            assert_eq!(of(delete, original, true), Some("message.retract"));
        }
    }

    #[test]
    fn the_payload_facts_come_from_the_executed_fields_never_the_caller() {
        let claimed = KindFacts {
            to_closed_state: false,
            activity_is_response: true,
            ..KindFacts::default()
        };
        let close =
            serde_json::json!({ "to_state_type": "completed", "to_state_id": "st-started" });
        let f = claimed.with_payload(ActionOp::TrackerTransition, &close);
        assert_eq!(kind_of(ActionOp::TrackerTransition, f), Some("issue.close"));
        let start = serde_json::json!({ "to_state_type": "started" });
        let f = KindFacts {
            to_closed_state: true,
            ..claimed
        }
        .with_payload(ActionOp::TrackerTransition, &start);
        assert_eq!(
            kind_of(ActionOp::TrackerTransition, f),
            Some("issue.transition")
        );
        // an activity is a reply only when its own `type` says so; a claim of `response` is replaced
        let thought = serde_json::json!({ "type": "thought", "body": "x" });
        let f = claimed.with_payload(ActionOp::TrackerAgentActivity, &thought);
        assert_eq!(
            kind_of(ActionOp::TrackerAgentActivity, f),
            Some("message.progress")
        );
        let response = serde_json::json!({ "type": "response", "body": "x" });
        let f = KindFacts::default().with_payload(ActionOp::TrackerAgentActivity, &response);
        assert_eq!(
            kind_of(ActionOp::TrackerAgentActivity, f),
            Some("message.reply")
        );
    }
}
