// SPDX-License-Identifier: Apache-2.0
//! The canonical `Event` (connector-gateway-spec §4): what a tool told the gateway, normalised. A plugin returns
//! [`NormalisedEvent`]s (verified, not yet stored or routed); the gateway adds the ids, the connection, the actor
//! mapping, redaction and, per delivery, the routing stamp.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// The event kinds (§4.2, v1, complete).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum EventKind {
    /// A chat message.
    #[serde(rename = "chat.message")]
    ChatMessage,
    /// A chat message edited.
    #[serde(rename = "chat.message_edited")]
    ChatMessageEdited,
    /// A chat message deleted.
    #[serde(rename = "chat.message_deleted")]
    ChatMessageDeleted,
    /// The agent was mentioned (in addition to `chat.message`).
    #[serde(rename = "chat.mention")]
    ChatMention,
    /// A direct message to the agent.
    #[serde(rename = "chat.direct_message")]
    ChatDirectMessage,
    /// A reaction added.
    #[serde(rename = "chat.reaction_added")]
    ChatReactionAdded,
    /// A reaction removed.
    #[serde(rename = "chat.reaction_removed")]
    ChatReactionRemoved,
    /// Someone joined the conversation.
    #[serde(rename = "chat.member_joined")]
    ChatMemberJoined,
    /// Someone left the conversation.
    #[serde(rename = "chat.member_left")]
    ChatMemberLeft,
    /// Our bot joined (the disclosure intro follows).
    #[serde(rename = "chat.agent_added")]
    ChatAgentAdded,
    /// Our bot left.
    #[serde(rename = "chat.agent_removed")]
    ChatAgentRemoved,
    /// A slash / bot command.
    #[serde(rename = "chat.command")]
    ChatCommand,
    /// A button or menu (approval buttons).
    #[serde(rename = "chat.interaction")]
    ChatInteraction,
    /// A file shared.
    #[serde(rename = "chat.file_shared")]
    ChatFileShared,
    /// An issue created.
    #[serde(rename = "tracker.issue_created")]
    TrackerIssueCreated,
    /// An issue updated.
    #[serde(rename = "tracker.issue_updated")]
    TrackerIssueUpdated,
    /// An issue deleted.
    #[serde(rename = "tracker.issue_deleted")]
    TrackerIssueDeleted,
    /// An issue assigned (or delegated) to the agent.
    #[serde(rename = "tracker.issue_assigned")]
    TrackerIssueAssigned,
    /// The agent was unassigned.
    #[serde(rename = "tracker.issue_unassigned")]
    TrackerIssueUnassigned,
    /// A workflow state change.
    #[serde(rename = "tracker.issue_state_changed")]
    TrackerIssueStateChanged,
    /// A comment on an issue.
    #[serde(rename = "tracker.issue_commented")]
    TrackerIssueCommented,
    /// A comment mentioning the agent.
    #[serde(rename = "tracker.comment_mention")]
    TrackerCommentMention,
    /// A Linear agent session created or prompted.
    #[serde(rename = "tracker.agent_session")]
    TrackerAgentSession,
    /// A pull request opened.
    #[serde(rename = "code.pr_opened")]
    CodePrOpened,
    /// A pull request updated.
    #[serde(rename = "code.pr_updated")]
    CodePrUpdated,
    /// A pull request closed unmerged.
    #[serde(rename = "code.pr_closed")]
    CodePrClosed,
    /// A pull request merged.
    #[serde(rename = "code.pr_merged")]
    CodePrMerged,
    /// A review requested from the agent.
    #[serde(rename = "code.review_requested")]
    CodeReviewRequested,
    /// A review submitted on the agent's pull request.
    #[serde(rename = "code.review_submitted")]
    CodeReviewSubmitted,
    /// A review comment.
    #[serde(rename = "code.review_comment")]
    CodeReviewComment,
    /// A comment on a pull request.
    #[serde(rename = "code.pr_comment")]
    CodePrComment,
    /// The agent's handle mentioned.
    #[serde(rename = "code.mention")]
    CodeMention,
    /// CI finished (red on the agent's pull request triggers).
    #[serde(rename = "code.ci_completed")]
    CodeCiCompleted,
    /// A push.
    #[serde(rename = "code.push")]
    CodePush,
    /// The repositories the installation reaches changed.
    #[serde(rename = "code.repo_access_changed")]
    CodeRepoAccessChanged,
    /// Mail to the agent's alias.
    #[serde(rename = "email.received")]
    EmailReceived,
    /// Our mail delivered.
    #[serde(rename = "email.delivered")]
    EmailDelivered,
    /// Our mail bounced.
    #[serde(rename = "email.bounced")]
    EmailBounced,
    /// Our mail marked as spam.
    #[serde(rename = "email.complained")]
    EmailComplained,
    /// An install completed.
    #[serde(rename = "system.connection_installed")]
    SystemConnectionInstalled,
    /// The tool revoked our access (uninstall, token revoked).
    #[serde(rename = "system.connection_revoked")]
    SystemConnectionRevoked,
    /// A connection degraded (a scope missing, a health probe failing).
    #[serde(rename = "system.connection_degraded")]
    SystemConnectionDegraded,
    /// Sustained 429s.
    #[serde(rename = "system.rate_limited")]
    SystemRateLimited,
}

impl EventKind {
    /// The kind's name (its serde name: [`Self::NAMES`] lists them in declaration order, which a test checks).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        Self::NAMES[self as usize]
    }

    /// Every kind's name, in declaration order.
    pub const NAMES: [&'static str; 43] = [
        "chat.message",
        "chat.message_edited",
        "chat.message_deleted",
        "chat.mention",
        "chat.direct_message",
        "chat.reaction_added",
        "chat.reaction_removed",
        "chat.member_joined",
        "chat.member_left",
        "chat.agent_added",
        "chat.agent_removed",
        "chat.command",
        "chat.interaction",
        "chat.file_shared",
        "tracker.issue_created",
        "tracker.issue_updated",
        "tracker.issue_deleted",
        "tracker.issue_assigned",
        "tracker.issue_unassigned",
        "tracker.issue_state_changed",
        "tracker.issue_commented",
        "tracker.comment_mention",
        "tracker.agent_session",
        "code.pr_opened",
        "code.pr_updated",
        "code.pr_closed",
        "code.pr_merged",
        "code.review_requested",
        "code.review_submitted",
        "code.review_comment",
        "code.pr_comment",
        "code.mention",
        "code.ci_completed",
        "code.push",
        "code.repo_access_changed",
        "email.received",
        "email.delivered",
        "email.bounced",
        "email.complained",
        "system.connection_installed",
        "system.connection_revoked",
        "system.connection_degraded",
        "system.rate_limited",
    ];

    /// Whether the kind can trigger work (the **T** column of §4.2). Whether it does is the router's call (§7.2:
    /// a route covers it, an entitled actor, a fired trigger).
    #[must_use]
    pub const fn can_trigger(self) -> bool {
        matches!(
            self,
            Self::ChatMention
                | Self::ChatDirectMessage
                | Self::ChatCommand
                | Self::TrackerIssueAssigned
                | Self::TrackerCommentMention
                | Self::TrackerAgentSession
                | Self::CodeReviewRequested
                | Self::CodeReviewSubmitted
                | Self::CodeMention
                | Self::CodeCiCompleted
                | Self::EmailReceived
        )
    }
}

/// Who acted, as the tool names them (the gateway maps them to a client, an operator, an agent or the system).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalActor {
    /// The tool's user id (`None` for an anonymous system event).
    pub external_id: Option<String>,
    /// A display name.
    pub display_name: String,
    /// A bot (ours or someone else's).
    pub is_bot: bool,
    /// A full member of the tool's workspace (not a guest, not a Slack Connect or other external user): the
    /// customer's entitled requesters are the members of the workspace it connected (§7.2).
    #[serde(default)]
    pub workspace_member: bool,
}

/// What an event is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// A chat message.
    Message,
    /// A tracker issue.
    Issue,
    /// A pull request.
    PullRequest,
    /// An e-mail.
    Email,
}

/// The item an event concerns (§4.1 `ConversationRef.item`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRef {
    /// What it is.
    pub kind: ItemKind,
    /// The tool's id.
    pub id: String,
    /// A number (`ENG-123` → 123, PR #77).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
    /// A human identifier (`ENG-123`, `acme/web#77`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// A title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// A link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Where an event happened (§4.1 `ConversationRef`, without the workspace, which is the connection's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    /// Channel | chat | repo | Linear team | Plane project | mailbox.
    pub conversation: String,
    /// Slack `thread_ts` | Telegram `message_thread_id` | issue / PR | e-mail root `Message-ID`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemRef>,
}

/// A workflow state (§4.3 `StateRef`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateRef {
    /// The tool's id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// `triage` | `backlog` | `unstarted` | `started` | `review` | `completed` | `canceled`.
    pub state_type: String,
}

/// A tracker issue (§4.3 `TrackerIssue`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerIssue {
    /// The tool's id.
    pub issue_id: String,
    /// `ENG-123`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    /// The title.
    pub title: String,
    /// The description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The current state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<StateRef>,
    /// The priority.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// Labels.
    #[serde(default)]
    pub labels: Vec<String>,
    /// Assignees (the tool's user ids).
    #[serde(default)]
    pub assignees: Vec<String>,
    /// A link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Changed fields (updates).
    #[serde(default)]
    pub changed_fields: Vec<String>,
}

/// The payload of an event, by its shape (§4.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Payload {
    /// A chat message (text redacted by the gateway before it is stored).
    ChatMessage {
        /// The text.
        text: String,
        /// Mentioned tool user ids.
        #[serde(default)]
        mentions: Vec<String>,
        /// Sent by a bot.
        #[serde(default)]
        is_bot: bool,
        /// The message it replies to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<String>,
    },
    /// A command (`/ever ask jolt …`, `/task …`).
    ChatCommand {
        /// The command.
        command: String,
        /// Its arguments.
        args: String,
    },
    /// A button.
    ChatInteraction {
        /// The action id.
        action_id: String,
        /// The value (opaque, ≤ 1,900 characters).
        value: String,
    },
    /// Membership.
    ChatMembership {
        /// The member's tool id.
        user: String,
    },
    /// An issue.
    TrackerIssue(TrackerIssue),
    /// A comment on an issue.
    TrackerComment {
        /// The issue.
        issue: TrackerIssue,
        /// The comment's id.
        comment_id: String,
        /// Its body.
        body: String,
        /// The comment it replies to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_comment_id: Option<String>,
    },
    /// A session the tool opened for the agent on an issue (a delegation, a mention), or a follow-up in it.
    AgentSession {
        /// The session's id.
        session_id: String,
        /// The issue.
        issue: TrackerIssue,
        /// What the person wrote (`prompted`), or the context the tool wrote for the session (`created`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        /// `created` or `prompted`.
        action: String,
    },
    /// A pull request.
    CodePullRequest {
        /// `owner/name`.
        repo: String,
        /// Its number.
        number: u64,
        /// Its title.
        title: String,
        /// Its body.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        /// The head branch.
        head_ref: String,
        /// The head commit.
        head_sha: String,
        /// The base branch.
        base_ref: String,
        /// A draft.
        draft: bool,
        /// Opened by one of our agents.
        opened_by_us: bool,
        /// A link.
        url: String,
    },
    /// A comment or review on a pull request.
    CodeComment {
        /// `owner/name`.
        repo: String,
        /// The PR or issue number.
        number: u64,
        /// The comment or review id.
        comment_id: String,
        /// Its body.
        body: String,
        /// A review state (`approved`, `changes_requested`, `commented`) for reviews.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_state: Option<String>,
    },
    /// A CI result.
    CodeCi {
        /// `owner/name`.
        repo: String,
        /// The commit.
        head_sha: String,
        /// The PRs it belongs to.
        pr_numbers: Vec<u64>,
        /// `success`, `failure`, `timed_out`, …
        conclusion: String,
        /// A link.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_url: Option<String>,
    },
    /// A connection change.
    SystemConnection {
        /// Why.
        reason: String,
    },
    /// Nothing more than the envelope.
    Empty,
}

/// One verified, normalised event a plugin returns (not stored, not routed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalisedEvent {
    /// The kind.
    pub kind: EventKind,
    /// The dedupe key (§10.1: `linear:{delivery}`, `slack:{event_id}`, `github:{delivery}`, `telegram:{bot}:{update}`).
    pub idempotency_key: String,
    /// The tool's own event id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_event_id: Option<String>,
    /// The tool's workspace (Linear organization, Slack team, GitHub installation, Telegram chat): selects the
    /// connection.
    pub workspace: String,
    /// Who acted.
    pub actor: ExternalActor,
    /// Where.
    pub conversation: Conversation,
    /// What.
    pub payload: Payload,
    /// When the tool says it happened.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub occurred_at: Option<OffsetDateTime>,
    /// A link to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    /// The tool user ids this event addresses (the assignee, the mentioned, the requested reviewer) — the router
    /// matches them against the agents' identities.
    #[serde(default)]
    pub addressed: Vec<String>,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn names_are_the_serde_names_and_unique() {
        let names: BTreeSet<&str> = EventKind::NAMES.iter().copied().collect();
        assert_eq!(names.len(), EventKind::NAMES.len());
        for (i, n) in EventKind::NAMES.iter().enumerate() {
            let k: EventKind = serde_json::from_value(serde_json::Value::from(*n))
                .unwrap_or_else(|e| panic!("{n}: {e}"));
            assert_eq!(k as usize, i, "{n} is out of declaration order");
            assert_eq!(k.as_str(), *n);
            assert_eq!(
                serde_json::to_value(k).ok(),
                Some(serde_json::Value::from(*n))
            );
        }
        assert!(EventKind::TrackerIssueAssigned.can_trigger());
        assert!(!EventKind::ChatMessage.can_trigger());
    }
}
