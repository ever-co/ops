// SPDX-License-Identifier: Apache-2.0
//! The policy gate (connector-gateway-spec §8.1–§8.2; security-spec §6.6.1): one pure function from what the gateway
//! knows about an action to its fate — **blocked**, **executed** (and why), or **an approval** (and whose). It sees only
//! agent-repo-spec §3.5 kinds, derived by the gateway from the operation and its target; the machine's claims are never
//! inputs.
//!
//! Evaluation, first match wins:
//!
//! 1. **Hard blocks** — a payload that matches a secret pattern (first, so its alert is raised whatever else is wrong);
//!    the connection not active; a provider-branded connection of another provider; the instance suspended; its provider
//!    frozen; an operation the tool does not support; a target outside the instance's routes; an operator posting as an
//!    **automated** agent (§7.7: nobody does); a post of the gateway itself that is none of its fixed templates; an edit
//!    or a deletion of a message the agent did not post; a kind in the release's `forbidden` list or of class F;
//!    `pr.merge` without the engagement's "agent may merge"; `deploy.*` to an environment the customer did not enable.
//! 2. **Class C** — `pr.merge` and `deploy.production` wait for the client's explicit approval each time in every gate
//!    mode (an operated agent's operator reviews first). The one alternative: `deploy.production` of an **automated**
//!    agent under `no_gate` (with its current waiver) to an environment the owner gave the standing deploy consent for.
//! 3. **Gated kinds** — class G always; class R unless an **operated** agent's release moved it to `auto_approved`; class
//!    A unless the release lists it in `auto_approved` (fail closed); plus the release's `outbound_requires_approval`,
//!    the engagement's added requirements, `pr.ready`, `issue.close`, `email.send`, `message.external` whatever the
//!    manifest says, and `deploy.preview` (R, but never trusted and never ungated). Operated agent → its **operator**
//!    (an operator posting as the agent is the approver, except `message.external`, which a second operator decides).
//!    Automated agent → the engagement's gate mode **with a current waiver**, else `buyer_approves`: the **customer**;
//!    under `provider_decides` a trusted kind (class R / G, never a deploy or a merge) executes, audited `trusted`;
//!    under `no_gate` it executes, audited `ungated`.
//! 4. Otherwise it executes.
//!
//! The gateway's own fixed templates (`posted_as = system`) pass only the hard blocks. They are the disclosure
//! (`system.disclose`) and the acknowledgements of §7.5: `chat.ack`, on a tracker a comment on the ticket itself
//! (`comment.progress`) or an agent activity that is no response (`message.progress`).

use ever_ops_connector_api::action::{ActionOp, PostedAs, class_of};

/// Whose agent it is (frozen on the instance).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentKind {
    /// Human-operated (`managed = true`): the operator gate in every mode.
    Operated,
    /// Fully automated (`managed = false`): the engagement's gate mode.
    Automated,
}

/// The customer's gate mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GateMode {
    /// The default: the customer approves.
    BuyerApproves,
    /// The provider's trusted kinds run, the rest goes to the customer.
    ProviderDecides,
    /// No per-action approval.
    NoGate,
}

impl GateMode {
    /// From the database's `gate_mode`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "buyer_approves" => Some(Self::BuyerApproves),
            "provider_decides" => Some(Self::ProviderDecides),
            "no_gate" => Some(Self::NoGate),
            _ => None,
        }
    }

    /// The database's name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::BuyerApproves => "buyer_approves",
            Self::ProviderDecides => "provider_decides",
            Self::NoGate => "no_gate",
        }
    }
}

/// The engagement's gate as the core holds it (`engagement_gate_config`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gate {
    /// The mode the customer chose.
    pub mode: Option<GateMode>,
    /// A current waiver of that mode (the text the owner accepted is the current version).
    pub waiver_current: bool,
    /// The provider's trusted kinds the owner accepted (`provider_decides`).
    pub trusted_action_kinds: Vec<String>,
    /// Environments the owner enabled for deploys ("agent may deploy to <env>").
    pub deploy_envs: Vec<String>,
    /// Environments with a standing deploy consent (automated agents under `no_gate` only).
    pub standing_consent_envs: Vec<String>,
    /// "Agent may merge".
    pub merge_enabled: bool,
    /// Kinds the engagement adds to the approval list (it can only add, §8.1 step 3).
    pub extra_required: Vec<String>,
}

impl Gate {
    /// The mode that applies: `provider_decides` / `no_gate` only with a current waiver.
    #[must_use]
    pub fn effective_mode(&self) -> GateMode {
        match self.mode {
            Some(m @ (GateMode::ProviderDecides | GateMode::NoGate)) if self.waiver_current => m,
            _ => GateMode::BuyerApproves,
        }
    }
}

/// The release's `[policy]` (agent.toml, validated at release time).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleasePolicy {
    /// Kinds that go out without a decision.
    pub auto_approved: Vec<String>,
    /// Kinds that wait for an approval.
    pub outbound_requires_approval: Vec<String>,
    /// Kinds never allowed (always includes the class F floor).
    pub forbidden: Vec<String>,
}

/// What the gateway established about the action, its connection and its instance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each bool is one independent fact of §8.1 step 1"
)]
pub struct Facts {
    /// The connection is `active`.
    pub connection_active: bool,
    /// The target lies inside one of the instance's routes.
    pub target_routed: bool,
    /// The tool supports the operation.
    pub tool_supports_op: bool,
    /// The message an edit or a deletion names is one the agent itself posted.
    pub retract_own: bool,
    /// The instance is `suspended` (kill switch).
    pub instance_suspended: bool,
    /// The instance's provider is frozen (`provider_freezes`).
    pub provider_frozen: bool,
    /// The connection is provider-branded for another provider than the instance's.
    pub foreign_branded_connection: bool,
    /// The deploy environment the action names (deploys only).
    pub deploy_env: Option<String>,
    /// The payload matched a secret pattern (its name).
    pub secret_hit: Option<String>,
}

/// Why an action is blocked (status `blocked`; a secret hit also raises a critical item).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockReason {
    /// The connection is not active.
    ConnectionInactive,
    /// The target is outside the instance's routes.
    NotRouted,
    /// The tool does not support the operation.
    Unsupported,
    /// A forbidden kind (the release's list or the platform floor).
    Forbidden,
    /// `pr.merge` while "agent may merge" is off.
    MergeNotEnabled,
    /// The payload carries a secret.
    Secret,
    /// An edit or a deletion of a message the agent did not post, or an edit of one the gateway has no record of.
    NotOwnMessage,
    /// The instance is suspended.
    Suspended,
    /// The instance's provider is frozen.
    ProviderFrozen,
    /// A provider-branded connection of another provider.
    ForeignConnection,
    /// A deploy to an environment the customer did not enable.
    DeployEnvNotEnabled,
    /// An action without a kind of the vocabulary.
    UnknownKind,
    /// An operator posting as an automated agent (§7.7).
    OperatorAsAutomated,
    /// A post of the gateway itself that is none of its fixed templates.
    SystemNotAllowed,
}

impl BlockReason {
    /// The reason's name (`gw_actions.result`, metrics `blocked_actions_total{reason}`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ConnectionInactive => "connection_inactive",
            Self::NotRouted => "not_routed",
            Self::Unsupported => "unsupported",
            Self::Forbidden => "forbidden",
            Self::MergeNotEnabled => "merge_not_enabled",
            Self::Secret => "secret",
            Self::NotOwnMessage => "not_own_message",
            Self::Suspended => "suspended",
            Self::ProviderFrozen => "provider_frozen",
            Self::ForeignConnection => "foreign_connection",
            Self::DeployEnvNotEnabled => "deploy_env_not_enabled",
            Self::UnknownKind => "unknown_kind",
            Self::OperatorAsAutomated => "operator_as_automated",
            Self::SystemNotAllowed => "system_not_allowed",
        }
    }
}

/// Why an action executes without a per-action approval (the audit's `gateway.action.<basis>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExecBasis {
    /// Not a gated kind for this agent.
    NotGated,
    /// A trusted kind under `provider_decides` (with its waiver).
    Trusted,
    /// Under `no_gate` (with its waiver).
    Ungated,
    /// `deploy.production` of an automated agent under `no_gate` on the standing deploy consent.
    StandingConsent,
    /// An operator posted it as the agent (the operator is the approver).
    OperatorPosted,
    /// The gateway's own fixed template.
    System,
}

impl ExecBasis {
    /// The basis's name (`approvals.auto_decision` where one is recorded, the audit).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotGated => "not_gated",
            Self::Trusted => "trusted",
            Self::Ungated => "ungated",
            Self::StandingConsent => "deploy_consent",
            Self::OperatorPosted => "operator_as_agent",
            Self::System => "system",
        }
    }
}

/// Who decides an approval (§8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Approver {
    /// The instance's operator (operated agents; the operator gate).
    Operator,
    /// The customer's owners (and approvers, where the engagement lets members approve).
    Customer,
    /// The operator reviews, then the customer owner approves (an operated agent's merge or production deploy).
    OperatorThenCustomer,
}

/// The gate's verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Decision {
    /// Never executed.
    Block(BlockReason),
    /// Executed now.
    Execute(ExecBasis),
    /// Waits for an approval (24 h, then `expired`, never executed).
    Approve(Approver),
}

/// Everything the gate looks at.
#[derive(Debug, Clone)]
pub struct Input<'a> {
    /// The operation.
    pub op: ActionOp,
    /// Its §3.5 kind as the gateway derived it (`None` only for `system.disclose`).
    pub kind: Option<&'a str>,
    /// Who posts it.
    pub posted_as: PostedAs,
    /// Operated or automated.
    pub agent: AgentKind,
    /// The engagement's gate.
    pub gate: &'a Gate,
    /// The release's policy.
    pub release: &'a ReleasePolicy,
    /// The facts.
    pub facts: &'a Facts,
}

/// Kinds gated whatever the manifest says (§8.1 step 3).
const ALWAYS_GATED: [&str; 5] = [
    "pr.ready",
    "issue.close",
    "email.send",
    "message.external",
    "deploy.preview",
];

fn listed(list: &[String], kind: &str) -> bool {
    list.iter().any(|k| k == kind)
}

/// Whether a provider may trust `kind` under `provider_decides`: class R or G, never a deploy or a merge.
#[must_use]
pub fn trustable(kind: &str) -> bool {
    matches!(class_of(kind), Some('R' | 'G')) && !kind.starts_with("deploy.") && kind != "pr.merge"
}

/// What the gateway itself may post (`posted_as = system`): its fixed templates (§7.5), nothing else.
fn system_post(op: ActionOp, kind: Option<&str>) -> bool {
    matches!(
        (op, kind),
        (ActionOp::SystemDisclose, None)
            | (ActionOp::ChatAck, Some("message.ack"))
            | (ActionOp::TrackerComment, Some("comment.progress"))
            | (ActionOp::TrackerAgentActivity, Some("message.progress"))
    )
}

/// Whether an edit or a deletion names a message that is not the agent's to change. An edit whose original the gateway
/// has no record of has the kind of a retract: nothing says what it would rewrite.
fn not_own_message(i: &Input<'_>) -> bool {
    match i.op {
        ActionOp::ChatEdit => !i.facts.retract_own || i.kind == Some("message.retract"),
        ActionOp::ChatDelete => !i.facts.retract_own,
        _ => false,
    }
}

fn hard_block(i: &Input<'_>) -> Option<BlockReason> {
    let f = i.facts;
    if f.secret_hit.is_some() {
        return Some(BlockReason::Secret);
    }
    if !f.connection_active {
        return Some(BlockReason::ConnectionInactive);
    }
    if f.foreign_branded_connection {
        return Some(BlockReason::ForeignConnection);
    }
    if f.instance_suspended {
        return Some(BlockReason::Suspended);
    }
    if f.provider_frozen {
        return Some(BlockReason::ProviderFrozen);
    }
    if !f.tool_supports_op {
        return Some(BlockReason::Unsupported);
    }
    if !f.target_routed {
        return Some(BlockReason::NotRouted);
    }
    if i.posted_as == PostedAs::OperatorAsAgent && i.agent == AgentKind::Automated {
        return Some(BlockReason::OperatorAsAutomated);
    }
    if i.posted_as == PostedAs::System && !system_post(i.op, i.kind) {
        return Some(BlockReason::SystemNotAllowed);
    }
    if not_own_message(i) {
        return Some(BlockReason::NotOwnMessage);
    }
    let Some(kind) = i.kind else {
        // only the disclosure has no kind, and only the gateway posts it
        return (i.op != ActionOp::SystemDisclose || i.posted_as != PostedAs::System)
            .then_some(BlockReason::UnknownKind);
    };
    match class_of(kind) {
        None => return Some(BlockReason::UnknownKind),
        Some('F') => return Some(BlockReason::Forbidden),
        _ => {}
    }
    if listed(&i.release.forbidden, kind) {
        return Some(BlockReason::Forbidden);
    }
    if kind == "pr.merge" && !i.gate.merge_enabled {
        return Some(BlockReason::MergeNotEnabled);
    }
    if kind.starts_with("deploy.")
        && !f
            .deploy_env
            .as_ref()
            .is_some_and(|e| listed(&i.gate.deploy_envs, e))
    {
        return Some(BlockReason::DeployEnvNotEnabled);
    }
    None
}

fn gated(i: &Input<'_>, kind: &str) -> bool {
    if ALWAYS_GATED.contains(&kind)
        || listed(&i.release.outbound_requires_approval, kind)
        || listed(&i.gate.extra_required, kind)
    {
        return true;
    }
    match class_of(kind) {
        Some('A') => !listed(&i.release.auto_approved, kind),
        // an operated agent's release may move an R kind to auto_approved (V17); an automated agent auto-approves
        // class A only (V25)
        Some('R') => i.agent == AgentKind::Automated || !listed(&i.release.auto_approved, kind),
        _ => true,
    }
}

/// The gate (§8.1).
#[must_use]
pub fn evaluate(i: &Input<'_>) -> Decision {
    if let Some(reason) = hard_block(i) {
        return Decision::Block(reason);
    }
    // the gateway's own posts: the hard blocks let only its fixed templates through
    let (Some(kind), PostedAs::Agent | PostedAs::OperatorAsAgent) = (i.kind, i.posted_as) else {
        return Decision::Execute(ExecBasis::System);
    };
    // step 2: class C
    if class_of(kind) == Some('C') {
        return match i.agent {
            AgentKind::Operated => Decision::Approve(Approver::OperatorThenCustomer),
            AgentKind::Automated => {
                let consent = kind == "deploy.production"
                    && i.gate.effective_mode() == GateMode::NoGate
                    && i.facts
                        .deploy_env
                        .as_ref()
                        .is_some_and(|e| listed(&i.gate.standing_consent_envs, e));
                if consent {
                    Decision::Execute(ExecBasis::StandingConsent)
                } else {
                    Decision::Approve(Approver::Customer)
                }
            }
        };
    }
    // step 3: gated kinds
    if !gated(i, kind) {
        return Decision::Execute(ExecBasis::NotGated);
    }
    match i.agent {
        AgentKind::Operated => {
            if i.posted_as == PostedAs::OperatorAsAgent && kind != "message.external" {
                Decision::Execute(ExecBasis::OperatorPosted)
            } else {
                Decision::Approve(Approver::Operator)
            }
        }
        AgentKind::Automated => match i.gate.effective_mode() {
            GateMode::BuyerApproves => Decision::Approve(Approver::Customer),
            GateMode::ProviderDecides => {
                if trustable(kind) && listed(&i.gate.trusted_action_kinds, kind) {
                    Decision::Execute(ExecBasis::Trusted)
                } else {
                    Decision::Approve(Approver::Customer)
                }
            }
            GateMode::NoGate => {
                if kind.starts_with("deploy.") {
                    Decision::Approve(Approver::Customer)
                } else {
                    Decision::Execute(ExecBasis::Ungated)
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ever_ops_connector_api::action::{ACTION_KINDS, KindFacts, kind_of};

    use super::*;

    type Spoil = fn(&mut Facts);

    fn facts() -> Facts {
        Facts {
            connection_active: true,
            target_routed: true,
            tool_supports_op: true,
            retract_own: true,
            deploy_env: Some("production".to_owned()),
            ..Facts::default()
        }
    }

    fn release() -> ReleasePolicy {
        ReleasePolicy {
            auto_approved: vec![
                "message.ack".into(),
                "comment.progress".into(),
                "pr.draft".into(),
                "label.add".into(),
            ],
            outbound_requires_approval: vec!["message.reply".into(), "pr.ready".into()],
            forbidden: [
                "branch.push_default",
                "branch.force_push",
                "secret.write",
                "repo.delete",
                "repo.settings",
                "member.invite",
            ]
            .map(String::from)
            .to_vec(),
        }
    }

    fn gates() -> Vec<Gate> {
        let mut out = Vec::new();
        for mode in [
            None,
            Some(GateMode::BuyerApproves),
            Some(GateMode::ProviderDecides),
            Some(GateMode::NoGate),
        ] {
            for waiver_current in [true, false] {
                for trusted in [
                    vec![],
                    vec!["issue.transition".to_owned(), "email.send".to_owned()],
                    // a list that (wrongly) names a deploy and a merge: the gate must never trust them
                    vec![
                        "deploy.production".to_owned(),
                        "deploy.preview".to_owned(),
                        "pr.merge".to_owned(),
                    ],
                ] {
                    for consent in [vec![], vec!["production".to_owned()]] {
                        for merge_enabled in [true, false] {
                            for envs in [vec![], vec!["production".to_owned()]] {
                                out.push(Gate {
                                    mode,
                                    waiver_current,
                                    trusted_action_kinds: trusted.clone(),
                                    deploy_envs: envs,
                                    standing_consent_envs: consent.clone(),
                                    merge_enabled,
                                    extra_required: vec![],
                                });
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Every kind `op` can have, whatever its target.
    fn kinds(op: ActionOp) -> BTreeSet<Option<&'static str>> {
        let originals = ["message.reply", "message.post", "message.external"];
        (0u8..64)
            .flat_map(|b| {
                [None]
                    .into_iter()
                    .chain(originals.map(Some))
                    .map(move |edited_kind| KindFacts {
                        own_ticket: b & 1 != 0,
                        to_closed_state: b & 2 != 0,
                        recipient_is_member: b & 4 != 0,
                        external_conversation: b & 8 != 0,
                        production_env: b & 16 != 0,
                        activity_is_response: b & 32 != 0,
                        edited_kind,
                    })
            })
            .map(|kf| kind_of(op, kf))
            .collect()
    }

    /// Every operation × kind × target × agent × gate (mode, waiver, trusted, consent, merge, envs) × poster.
    fn sweep(mut check: impl FnMut(&Input<'_>, Decision)) {
        let r = release();
        let elsewhere = Facts {
            deploy_env: Some("staging".to_owned()),
            retract_own: false,
            ..facts()
        };
        let all_gates = gates();
        for op in ActionOp::ALL {
            for kind in kinds(op) {
                for f in [&facts(), &elsewhere] {
                    for agent in [AgentKind::Operated, AgentKind::Automated] {
                        for gate in &all_gates {
                            for posted_as in
                                [PostedAs::Agent, PostedAs::OperatorAsAgent, PostedAs::System]
                            {
                                let i = Input {
                                    op,
                                    kind,
                                    posted_as,
                                    agent,
                                    gate,
                                    release: &r,
                                    facts: f,
                                };
                                check(&i, evaluate(&i));
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_gateway_itself_posts_its_fixed_templates_and_nothing_else() {
        let templates = [
            (ActionOp::SystemDisclose, None),
            (ActionOp::ChatAck, Some("message.ack")),
            (ActionOp::TrackerComment, Some("comment.progress")),
            (ActionOp::TrackerAgentActivity, Some("message.progress")),
        ];
        let mut posted = BTreeSet::new();
        sweep(|i, d| {
            if i.posted_as == PostedAs::System {
                if templates.contains(&(i.op, i.kind)) {
                    assert_eq!(d, Decision::Execute(ExecBasis::System), "{i:?}");
                    posted.insert(i.op);
                } else {
                    assert_eq!(d, Decision::Block(BlockReason::SystemNotAllowed), "{i:?}");
                }
            } else {
                assert_ne!(d, Decision::Execute(ExecBasis::System), "{i:?}");
            }
        });
        assert_eq!(
            posted,
            BTreeSet::from(templates.map(|(op, _)| op)),
            "each template was posted"
        );
    }

    #[test]
    fn nobody_posts_as_an_automated_agent_and_an_operator_may_as_an_operated_one() {
        let mut as_operated = 0;
        sweep(|i, d| {
            if i.posted_as == PostedAs::OperatorAsAgent {
                if i.agent == AgentKind::Automated {
                    assert_eq!(
                        d,
                        Decision::Block(BlockReason::OperatorAsAutomated),
                        "{i:?}"
                    );
                } else if d == Decision::Execute(ExecBasis::OperatorPosted) {
                    as_operated += 1;
                }
            }
            if i.posted_as != PostedAs::OperatorAsAgent || i.agent == AgentKind::Operated {
                assert_ne!(d, Decision::Block(BlockReason::OperatorAsAutomated));
            }
        });
        assert!(as_operated > 0, "an operated agent's operator still posts");
    }

    #[test]
    fn an_edit_is_decided_as_the_message_it_rewrites() {
        // the release lets retracts go out on their own: that covers a deletion, never new words
        let r = ReleasePolicy {
            auto_approved: vec!["message.retract".into(), "message.ack".into()],
            ..release()
        };
        let gate = Gate::default();
        let decide = |op, edited_kind, retract_own| {
            let f = Facts {
                retract_own,
                ..facts()
            };
            evaluate(&Input {
                op,
                kind: kind_of(
                    op,
                    KindFacts {
                        edited_kind,
                        ..KindFacts::default()
                    },
                ),
                posted_as: PostedAs::Agent,
                agent: AgentKind::Automated,
                gate: &gate,
                release: &r,
                facts: &f,
            })
        };
        let (edit, delete) = (ActionOp::ChatEdit, ActionOp::ChatDelete);
        for original in [
            "message.reply",
            "message.post",
            "message.external",
            "message.ack",
        ] {
            assert_eq!(
                decide(edit, Some(original), true),
                Decision::Approve(Approver::Customer),
                "{original}"
            );
            assert_eq!(
                decide(edit, Some(original), false),
                Decision::Block(BlockReason::NotOwnMessage),
                "{original}"
            );
        }
        assert_eq!(
            decide(edit, None, true),
            Decision::Block(BlockReason::NotOwnMessage),
            "an edit of a message without a record"
        );
        assert_eq!(
            decide(delete, None, true),
            Decision::Execute(ExecBasis::NotGated)
        );
        assert_eq!(
            decide(delete, None, false),
            Decision::Block(BlockReason::NotOwnMessage)
        );
    }

    #[test]
    fn a_secret_is_reported_whatever_else_is_wrong() {
        let r = release();
        let gate = Gate::default();
        let f = Facts {
            secret_hit: Some("github_token".into()),
            instance_suspended: true,
            provider_frozen: true,
            foreign_branded_connection: true,
            ..Facts::default()
        };
        for posted_as in [PostedAs::Agent, PostedAs::OperatorAsAgent, PostedAs::System] {
            let mut i = Input {
                op: ActionOp::ChatReply,
                kind: Some("message.reply"),
                posted_as,
                agent: AgentKind::Automated,
                gate: &gate,
                release: &r,
                facts: &f,
            };
            assert_eq!(evaluate(&i), Decision::Block(BlockReason::Secret));
            let without = Facts {
                secret_hit: None,
                ..f.clone()
            };
            i.facts = &without;
            assert_eq!(
                evaluate(&i),
                Decision::Block(BlockReason::ConnectionInactive)
            );
        }
    }

    #[test]
    fn a_merge_or_production_deploy_never_executes_without_the_client() {
        // (a) no configuration executes pr.merge without a customer owner's approval of that PR, or
        // deploy.production without that approval or (automated, no_gate) a current standing consent for that
        // environment — and never to an environment that was not enabled
        sweep(|i, d| match i.kind {
            Some("pr.merge") => {
                assert!(
                    matches!(
                        d,
                        Decision::Block(_)
                            | Decision::Approve(
                                Approver::Customer | Approver::OperatorThenCustomer
                            )
                    ),
                    "{i:?} → {d:?}"
                );
            }
            Some("deploy.production") => match d {
                Decision::Execute(ExecBasis::StandingConsent) => {
                    assert_eq!(i.agent, AgentKind::Automated);
                    assert_eq!(i.gate.effective_mode(), GateMode::NoGate);
                    assert!(i.gate.waiver_current && i.gate.mode == Some(GateMode::NoGate));
                    let env = i.facts.deploy_env.clone().unwrap_or_default();
                    assert!(i.gate.standing_consent_envs.contains(&env), "{i:?}");
                    assert!(i.gate.deploy_envs.contains(&env), "{i:?}");
                }
                Decision::Execute(other) => panic!("{i:?} executed as {other:?}"),
                Decision::Approve(a) => {
                    assert!(
                        matches!(a, Approver::Customer | Approver::OperatorThenCustomer),
                        "{i:?}"
                    );
                    assert!(
                        i.gate
                            .deploy_envs
                            .contains(&i.facts.deploy_env.clone().unwrap_or_default())
                    );
                }
                Decision::Block(_) => {}
            },
            Some(k) if k.starts_with("deploy.") && !matches!(d, Decision::Block(_)) => {
                assert!(
                    i.gate
                        .deploy_envs
                        .contains(&i.facts.deploy_env.clone().unwrap_or_default()),
                    "a deploy to a non-enabled environment: {i:?} → {d:?}"
                );
            }
            _ => {}
        });
    }

    #[test]
    fn an_operated_agents_gated_action_never_skips_its_operator() {
        // (b) and no standing consent ever applies to an operated agent
        sweep(|i, d| {
            if i.agent == AgentKind::Operated {
                assert!(
                    !matches!(
                        d,
                        Decision::Execute(
                            ExecBasis::Trusted | ExecBasis::Ungated | ExecBasis::StandingConsent
                        )
                    ),
                    "{i:?} → {d:?}"
                );
                assert_ne!(d, Decision::Approve(Approver::Customer), "{i:?}");
                if let Decision::Execute(ExecBasis::OperatorPosted) = d {
                    assert_eq!(i.posted_as, PostedAs::OperatorAsAgent);
                    assert_ne!(
                        i.kind,
                        Some("message.external"),
                        "a second operator decides"
                    );
                }
            }
        });
    }

    #[test]
    fn without_a_current_waiver_the_modes_behave_like_buyer_approves() {
        // (c)
        let r = release();
        let f = facts();
        for op in ActionOp::ALL {
            for kind in kinds(op) {
                for gate in gates().into_iter().filter(|g| !g.waiver_current) {
                    let i = Input {
                        op,
                        kind,
                        posted_as: PostedAs::Agent,
                        agent: AgentKind::Automated,
                        gate: &gate,
                        release: &r,
                        facts: &f,
                    };
                    let buyer = Gate {
                        mode: Some(GateMode::BuyerApproves),
                        ..gate.clone()
                    };
                    let j = Input {
                        gate: &buyer,
                        ..i.clone()
                    };
                    assert_eq!(evaluate(&i), evaluate(&j), "{i:?}");
                }
            }
        }
    }

    #[test]
    fn a_trusted_kind_is_never_a_deploy_or_a_merge() {
        // (d)
        sweep(|i, d| {
            if d == Decision::Execute(ExecBasis::Trusted) {
                let k = i.kind.unwrap_or_default();
                assert!(trustable(k), "{k} trusted");
                assert!(!k.starts_with("deploy.") && k != "pr.merge");
            }
            if d == Decision::Execute(ExecBasis::Ungated) {
                let k = i.kind.unwrap_or_default();
                assert!(!k.starts_with("deploy.") && k != "pr.merge", "{k} ungated");
            }
        });
        for (k, _) in ACTION_KINDS {
            if trustable(k) {
                assert!(matches!(class_of(k), Some('R' | 'G')));
            }
        }
        assert!(!trustable("deploy.preview"));
        assert!(!trustable("message.ack"));
    }

    #[test]
    fn hard_blocks_hold_in_every_mode() {
        let r = release();
        let mut f = facts();
        f.secret_hit = Some("github_token".into());
        for gate in gates() {
            for agent in [AgentKind::Operated, AgentKind::Automated] {
                let i = Input {
                    op: ActionOp::ChatReply,
                    kind: Some("message.reply"),
                    posted_as: PostedAs::Agent,
                    agent,
                    gate: &gate,
                    release: &r,
                    facts: &f,
                };
                assert_eq!(evaluate(&i), Decision::Block(BlockReason::Secret));
            }
        }
        let checks: [(Spoil, BlockReason); 7] = [
            (
                |f| f.connection_active = false,
                BlockReason::ConnectionInactive,
            ),
            (|f| f.target_routed = false, BlockReason::NotRouted),
            (|f| f.tool_supports_op = false, BlockReason::Unsupported),
            (|f| f.instance_suspended = true, BlockReason::Suspended),
            (|f| f.provider_frozen = true, BlockReason::ProviderFrozen),
            (
                |f| f.foreign_branded_connection = true,
                BlockReason::ForeignConnection,
            ),
            (|f| f.retract_own = false, BlockReason::NotOwnMessage),
        ];
        let open = Gate {
            mode: Some(GateMode::NoGate),
            waiver_current: true,
            ..Gate::default()
        };
        for (spoil, reason) in checks {
            let mut f = facts();
            spoil(&mut f);
            let i = Input {
                op: ActionOp::ChatEdit,
                kind: Some("message.retract"),
                posted_as: PostedAs::Agent,
                agent: AgentKind::Automated,
                gate: &open,
                release: &r,
                facts: &f,
            };
            assert_eq!(evaluate(&i), Decision::Block(reason));
        }
        // the floor and the merge switch
        let i = Input {
            op: ActionOp::PrMerge,
            kind: Some("pr.merge"),
            posted_as: PostedAs::Agent,
            agent: AgentKind::Automated,
            gate: &open,
            release: &r,
            facts: &facts(),
        };
        assert_eq!(evaluate(&i), Decision::Block(BlockReason::MergeNotEnabled));
        let floor = Input {
            kind: Some("branch.force_push"),
            ..i.clone()
        };
        assert_eq!(evaluate(&floor), Decision::Block(BlockReason::Forbidden));
        let unknown = Input {
            kind: Some("code.merge"),
            ..i
        };
        assert_eq!(
            evaluate(&unknown),
            Decision::Block(BlockReason::UnknownKind)
        );
    }

    #[test]
    fn the_modes_route_an_automated_agents_gated_action() {
        use ActionOp::{EmailSend, TrackerTransition};
        use GateMode::{BuyerApproves, NoGate, ProviderDecides};
        let r = release();
        let f = facts();
        let decide = |mode, waiver: bool, kind: &'static str, op| {
            let gate = Gate {
                mode: Some(mode),
                waiver_current: waiver,
                trusted_action_kinds: vec!["issue.transition".into()],
                ..Gate::default()
            };
            evaluate(&Input {
                op,
                kind: Some(kind),
                posted_as: PostedAs::Agent,
                agent: AgentKind::Automated,
                gate: &gate,
                release: &r,
                facts: &f,
            })
        };
        assert_eq!(
            decide(BuyerApproves, true, "email.send", EmailSend),
            Decision::Approve(Approver::Customer)
        );
        assert_eq!(
            decide(ProviderDecides, true, "issue.transition", TrackerTransition),
            Decision::Execute(ExecBasis::Trusted)
        );
        assert_eq!(
            decide(ProviderDecides, true, "email.send", EmailSend),
            Decision::Approve(Approver::Customer)
        );
        assert_eq!(
            decide(NoGate, true, "email.send", EmailSend),
            Decision::Execute(ExecBasis::Ungated)
        );
        // the waiver text changed: gated again until re-accepted
        assert_eq!(
            decide(NoGate, false, "email.send", EmailSend),
            Decision::Approve(Approver::Customer)
        );
        // an operated agent: the operator, whatever the mode
        let gate = Gate {
            mode: Some(NoGate),
            waiver_current: true,
            ..Gate::default()
        };
        let op = Input {
            op: ActionOp::ChatReply,
            kind: Some("message.reply"),
            posted_as: PostedAs::Agent,
            agent: AgentKind::Operated,
            gate: &gate,
            release: &r,
            facts: &f,
        };
        assert_eq!(evaluate(&op), Decision::Approve(Approver::Operator));
        // a class A kind the release lists runs; one it does not list waits (fail closed)
        let ack = Input {
            op: ActionOp::ChatAck,
            kind: Some("message.ack"),
            ..op.clone()
        };
        assert_eq!(evaluate(&ack), Decision::Execute(ExecBasis::NotGated));
        let progress = Input {
            op: ActionOp::TrackerAgentActivity,
            kind: Some("message.progress"),
            ..op
        };
        assert_eq!(evaluate(&progress), Decision::Approve(Approver::Operator));
    }
}
