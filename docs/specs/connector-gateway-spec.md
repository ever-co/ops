# Ever Ops Connector Gateway — build specification

Build-level specification for the service in [`../architecture.md`](../architecture.md) §5. The gateway is a service of
**Ever Ops** (repo `ever-co/ops`; hosts `ops-app.ever.co` / `ops-admin.ever.co`; public webhook host
**`ops-hooks.ever.co`**). It serves every **provider** (agency) listed on Ever Ops; Sample Agency appears below only as
an example. The agent machines, the agent runtime on them and model access are **Ever One** services (Ever One's
provisioning, instance agent and inference gateway specs, in `ever-co/one`). Sales-channel integrations:
[`integrations-spec.md`](integrations-spec.md).

> **Key rules.** A self-hosted Ever Ops instance runs its own gateway with its own apps; the shared "Ever Agents" apps
> belong to the hosted service.

> **What is built.** The `gateway` role as one process, with **Linear** as its only tool: it verifies a Linear webhook,
> redacts it, stores the event and the encrypted raw payload, and puts the event id on a Valkey stream
> when Valkey is configured; an owner connects a Linear workspace by OAuth and binds teams to an engagement's instances
> (routes); staff register an app; connection secrets are sealed under the connectors key (§3.3). The Linear writes of
> §6.4, the policy decision of §8.1, the redaction patterns (§11.1) and the ack and disclosure templates (§7.5) exist as
> tested library code. **Not built:** the router and delivery to instances (§7, §9), acks, the execution of any action and
> its approval (§5, §8), Slack, Telegram, Discord, GitHub, Plane, e-mail and Ever Works (the plugin crates are empty), the
> sub-roles of §1.2, the internal API (§14) and the `ever-ops-gateway` command. The variables the code reads are
> `EVER_OPS_GW_LINEAR_ENABLED`, `EVER_OPS_VALKEY_URL` (or `_SENTINELS` and `_MASTER`), `EVER_OPS_VALKEY_PASSWORD`,
> `EVER_OPS_VALKEY_PREFIX` and `EVER_OPS_CONNECTORS_KEK`; the other names of §1.4 are not read.

**Two meanings of "provider".** In this spec the column `provider` and phrases like "per provider" in §6/§10 mean a
**tool provider** (Slack, Telegram, Discord, GitHub, Linear, Plane, e-mail, Ever Works). An **agency** listed on Ever
Ops is always written **provider (agency)** or referred to by its id, `provider_id`.

---

## 0. Assumptions

| # | Assumption |
|---|---|
| A1 | Code lives in `ever-co/ops` (architecture §13): Rust 2024, axum 0.8, tokio, sqlx, Postgres (CNPG); workspace tiers and lints follow `ever-co/now`. |
| A2 | The gateway is the **`gateway` role of the one `ever-ops-server` binary** (`ever-ops-server --roles gateway`; architecture §13), deployed as its own Deployment and Service **`ever-ops-gateway`**; compose runs it with every other role in one process. It shares `crates/core`, `crates/db`, `crates/contracts/connector` and `crates/plugins/connector-*` with the API and worker roles. |
| A3 | Agent machines are provisioned by **Ever One** and run the **Ever One agent runtime** (Ever One's instance agent spec). They reach the gateway only outbound over Tailscale (`tag:agent-instance` → `tag:ever-ops-gateway`) with an mTLS client certificate issued at enrolment by Ever One's instance CA. **No customer token ever reaches a machine.** |
| A4 | Valkey is reached **Sentinel-aware** (not through a TCP load balancer, which can pin a client to a replica). Postgres is the durable truth; Valkey is transport and may be lost (§10.8). |
| A5 | The Slack and Discord connectors build on Ever's own chat connector code; the Telegram connector is written new. |
| A6 | Tool-provider facts are as of 2026-10; items marked **(verify)** change often — the implementer re-reads the provider doc and records URL + date in the adapter's module doc. |
| A7 | Policy comes from the `agent.toml` of the **release the instance is pinned to**, read from the Ever Ops Agent Registry (core API) — the release bundle a provider (agency) published from its own agent repo — never from the machine. |
| A8 | Slack = one shared **"Ever Agents"** app (internal `app_key = ever-ops-agents`; buyers only ever see the name "Ever") posting as each agent (`chat:write.customize`); Telegram/Discord = one bot per agent profile; GitHub/Linear = one app per agent profile. All of these exist in **two identity modes** — `shared` (owned by Ever Ops, the default) and `provider_branded` (owned by the provider, optional) — §0A.2. |
| A9 | Deployment rules: config in Git, secrets in the deployment's secret store, no secret logged or committed, changes additive and reversible. |
| A10 | Multi-provider: every customer-facing row the gateway writes is attributable to exactly one **provider (agency)** and one **customer**; an engagement links one customer to one provider; a customer may hold engagements with several providers on one connection (e.g. one Slack workspace). Isolation rules: [`security-spec.md`](security-spec.md) §6.2.4. |
| A11 | Teams ([`teams-spec.md`](teams-spec.md)) are first-class: a team engagement has one hour pool, several agent instances (one per member instance) and human members; the gateway routes per instance and tags every outbound action with `team_id`. |

---

## 0A. Providers, identity modes, teams

### 0A.1 Providers in the gateway

- Each **provider (agency)** chooses: use Ever Ops's **shared** apps (default) or register **provider-branded** apps
  under its own name.
- Routing: connection → route → instance → **engagement → `provider_id`, `team_id?`**; the router stamps both on every
  delivery and action.
- **Per-app** secrets; provider-branded apps' secrets are kept apart from other providers' and are verified only
  for that provider's app keys.
- Approvals happen in the provider's internal workspace (a `provider_internal` connection) or the Ever Ops console.
- Kill switches per instance / client / release, plus one per **provider (agency)** that freezes every action of that
  provider's instances on every connection (§14).
- Host **`ops-hooks.ever.co`** (the hosted service's name; `EVER_OPS_HOOKS_URL`), tool webhooks under
  **`/v1/webhooks/<tool>/…`** (the same route shape as the api spec; Ever Now's own webhook is
  `/v1/webhooks/ever-now/{workspace_id}`, served by the `hooks` role).

### 0A.2 Identity modes

| Mode | Who owns the app/bot | Brand the customer sees | Who creates it | When |
|---|---|---|---|---|
| **`shared`** (default) | Ever Ops (Ever Co. LTD) | "Ever Agents" app (Slack); per-agent bots/apps named `<Agent name> · Ever` with "operated by {provider_name} via Ever" in every description and disclosure (buyers' tools say "Ever", never "Ever Ops") | Ever Ops staff, from the catalogue, when a provider publishes an agent | every provider unless it opts in to branded mode |
| **`provider_branded`** (optional) | the provider (agency), in its own Slack/Discord/Telegram/GitHub/Linear accounts | the provider's brand, e.g. "Sample Agents" (Sample Agency), `jolt-ever[bot]`, `@JoltCraneBot` | the provider's staff, following the same runbooks and manifests; the provider hands credentials to Ever Ops through the provider console's secret form (one-way, never shown again) | after the provider passes the branded-app checklist (§15 acceptance item 9 + review of every manifest/permission against this spec by Ever Ops staff) |

Rules for both modes:

1. **Same code, same manifests.** `provider_apps.identity_mode` and `provider_apps.owner_provider_id` (null for
   shared apps) are the only differences; a provider-branded manifest is generated from this spec's templates with
   the provider's name, icon, hosts paths and command name substituted, and Ever Ops refuses to activate an app whose
   granted permissions exceed the template (checked by `verify_connection`).
2. **Webhook URLs always carry the app key:** `/v1/webhooks/{tool}/{app_key}/…` (e.g.
   `/v1/webhooks/slack/ever-ops-agents/events`, `/v1/webhooks/slack/ever-agents/events`). The shared Slack app also answers
   on the unkeyed paths of §6.1 (`/v1/webhooks/slack/events`, `/commands`, `/interactions`) which resolve to
   `app_key = ever-ops-agents`.
3. **Per-provider webhook secrets.** Verification loads the secret of the `provider_apps` row named by the URL's
   `app_key`; a provider-branded secret is readable only by the gateway role
   (security spec §6.3.1). A provider can rotate its own app's secret from the provider console (dual-secret overlap
   7 days, like platform secrets).
4. **One customer, several providers, one tool.** In `shared` mode a customer that hires agents from two providers
   installs the shared app once; routes, actions and audit carry the right `provider_id`. In `provider_branded` mode
   each provider's app is a separate install (a separate `connections` row).
5. **Disclosure is never provider-optional:** every agent identity in either mode names its provider ("operated by
   Sample Agency") and is marked as AI (§7.5, security spec §8.5); in shared mode the platform is named "via Ever", the
   same for every provider.
6. **Switching modes** (shared → branded) is a per-agent-profile migration: the new identity is installed by the
   customer, routes move, the old identity posts a one-time "I've moved to @…" notice and is removed; history stays.
7. **Provider offboarding:** the provider's branded apps are revoked at every customer (§13 revocation table), its
   secrets crypto-shredded after the retention window, its shared-mode bots/apps retired (Telegram/Discord bots
   deleted by Ever Ops staff, GitHub/Linear apps suspended), and every route of its instances disabled first.

### 0A.3 Teams in channels

- **One channel per engagement.** A team engagement gets one primary chat channel (Slack channel, Telegram group,
  Discord channel) and one tracker project/team where the customer wants it; the connections wizard proposes
  `#<team-slug>-<customer-slug>` and creates the routes for **all** agent members at once (`routes.team_id`).
- **Agents post as themselves with a team tag.** Each member posts under its own identity; the display name in
  `customize` mode becomes `"{agent_full_name} · {team_name}"` (e.g. "Jolt Crane · Jigsaw Squad"); per-agent bots and
  apps add the tag as a prefix line in the first message of each thread and in the disclosure intro.
- **Addressing.** "@Jigsaw Squad …" / `/ever ask jigsaw-squad …` addresses the team: the router delivers it to the
  team's **dispatch member** (the member marked `is_primary` on the team routes, default the first engineer agent),
  which may hand work to other members through the engagement's task board; a named agent ("Jolt, …") is addressed
  directly as before (§7.4).
- **Human members and the lead** join the channel as themselves (§7.7). Approvers per member: an **operated**
  agent member's actions go to **its own operator** (`team_members.operator_ref`; the lead is notified and may approve
  as a backup if certified for that agent), whatever the engagement's gate mode; an **automated** member's gated
  actions follow the engagement's **gate mode** (§8.1, §8.2) — to the **customer** under `buyer_approves`, to the
  customer only for kinds the provider did not mark trusted under `provider_decides`, none per action under `no_gate`.
  A team of only automated agents and a human lead routes gated actions the same way — the lead is not an operator for
  automated members.

---

## 1. Service shape

### 1.1 Crates

Of the connector crates, only `connector-linear` holds code today; the others marked "planned" are empty skeletons.

```
crates/contracts/connector         ConnectorPlugin trait (§2.2), Event/Action types (§4, §5), errors
crates/domain/gateway              routing (§7), policy gate (§8), idempotency, redaction (§11), limiter, templates
crates/plugins/connector-slack     Slack (planned)
crates/plugins/connector-discord   Discord, with a Gateway WebSocket client (planned)
crates/plugins/connector-telegram  Telegram (planned)
crates/plugins/connector-github    GitHub App auth, webhooks and tokens (planned)
crates/plugins/connector-linear    Linear (built)
crates/plugins/connector-plane     Plane (planned)
crates/plugins/connector-email     e-mail (Postmark; planned)
crates/plugins/connector-everworks bridge to the Ever Works integrations API (companion spec §3; planned)
crates/gateway                     binary: routers, stream workers, Discord shard runner, sweeper, metrics
```

Plugins depend only on `contracts/*` + `core` (tier check from Ever Now `tools/check-crate-tiers.mjs`); no provider
type crosses the trait.

### 1.2 Sub-roles of the `gateway` role (`EVER_OPS_GATEWAY_ROLES`, default all)

| Sub-role | Runs | Prod replicas |
|---|---|---|
| `ingress` | public `/v1/webhooks/<tool>/*`, `/oauth/*` on `ops-hooks.ever.co`: verify → raw persist → normalise → ack | ≥ 3, HPA to 10 (CPU 60 %, p95 ack), spread across nodes |
| `router` | normalised stream → routes → instance streams → instant acks | 3, sharded leases (§10.4) |
| `egress` | action streams → policy → approvals → provider calls → retries | 3, sharded |
| `discord` | one Gateway WebSocket per Discord bot; per-bot leader lease `gw:lease:discord:{bot}` (TTL 15 s, renew 5 s) | 3 |
| `sweeper` | GitHub redelivery, DLQ re-drive, approval timers, token refresh, health probes | 2, leader-elected |

The machines' link is **not** a gateway sub-role: it is the binary's **`instance` role** behind
`ops-instance.ever.co`, which carries the gateway frames of §9 and hands them to the gateway over
`gateway.ever-ops.internal`. Every sub-role serves `/healthz`, `/readyz`, `/metrics` on internal port 9090.

### 1.3 Hosts (the host → Service → role table of record is deployment-spec §1)

| Host | Exposure | Routes |
|---|---|---|
| `ops-hooks.ever.co` | public, on an origin of its own so that no proxy rewrites signature headers; no extra gate in front of it (tool providers cannot pass one); body limit 26 MiB | `/v1/webhooks/{tool}[/{app_key}]/…` → Service `ever-ops-gateway` (sub-role `ingress`); `/v1/webhooks/ever-now/{workspace_id}` → `ever-ops-api` role `hooks` (integrations spec); `/oauth/{tool}/{callback\|setup}`; the `app_key` resolves the `provider_apps` row and therefore the secret and the owning provider (agency), §0A.2 |
| `ops-instance.ever.co` | Tailscale only, mTLS (instance certificates issued by Ever One, `spiffe://one.ever.co/instance/<id>`) | `/v1/instance/*` — Ever One's `instance-proto` link served by `ever-ops-api` role `instance` (§9) |
| `gateway.ever-ops.internal` | cluster / tailnet only, mTLS between Ever Ops roles | Service `ever-ops-gateway`: the gateway frames forwarded by the `instance` role, `/v1/internal/*` (§14) with a service token |

### 1.4 Configuration (environment variables only)

All configuration is **environment variables with the one prefix `EVER_OPS_`** — non-secrets from the deployment's
configuration, secrets from its secret store; there is no TOML file. The variable table of record is deployment-spec §2.3; by this design the gateway reads:
`EVER_OPS_ENV`, `EVER_OPS_GATEWAY_PUBLIC_BASE_URL` (`https://ops-hooks.ever.co`), `EVER_OPS_APP_BASE_URL`,
`EVER_OPS_CORE_API_URL`, `EVER_OPS_CORE_API_TOKEN` (secret), `EVER_OPS_DATABASE_URL` (secret,
`EVER_OPS_GATEWAY_DB_MAX_CONNECTIONS = 20`), `EVER_OPS_VALKEY_SENTINELS`, `EVER_OPS_VALKEY_MASTER_NAME`, `EVER_OPS_VALKEY_PASSWORD`
(secret), `EVER_OPS_VALKEY_KEY_PREFIX` (`cm:<env>:`), `EVER_OPS_OPENBAO_ADDR`, `EVER_OPS_OPENBAO_ROLE`,
`EVER_OPS_GATEWAY_STREAM_SHARDS = 16`, `EVER_OPS_GATEWAY_INSTANCE_STREAM_MAXLEN = 100000`, `EVER_OPS_GATEWAY_STREAM_RETENTION_DAYS = 7`,
`EVER_OPS_GATEWAY_INSTANCE_INBOX_MAX_PENDING = 500`, `EVER_OPS_GATEWAY_EVENT_PAYLOAD_MAX_BYTES = 262144`,
`EVER_OPS_GATEWAY_FILE_MAX_BYTES = 52428800`, `EVER_OPS_GATEWAY_EMAIL_DOMAIN = ops-agents.ever.co` (shared mode;
provider-branded mail domains, e.g. `agents.sample-agency.example.com`, are rows in `provider_apps`, not config).

Flags (env, prod default off until the adapter passes §15):
`EVER_OPS_GATEWAY_{SLACK,TELEGRAM,DISCORD,GITHUB,LINEAR,PLANE,EMAIL,EVERWORKS}_ENABLED`,
`EVER_OPS_GATEWAY_FLEET_LINK_ENABLED`. A disabled tool's `/v1/webhooks/{tool}` answers `404`.

### 1.5 Secrets

The gateway reads its secrets from the environment (deployment-spec §2.3–§2.4): the service token, the Ever Works partner
secret, the server certificate and key for `gateway.ever-ops.internal`, the **connectors KEK** (§3.3) and the **app-level**
secrets, which exist in two sets (§0A.2):

- **Ever Ops's own apps**: Slack (client id/secret, signing secret, app-config token); Telegram, per agent (bot token,
  webhook secret); Discord, per agent (app id, public key, bot token, client secret); GitHub, per app (app id, private key
  PEM, webhook secret, client id/secret); Linear, per app (client id/secret, webhook secret); e-mail (Postmark server
  token, inbound and status basic-auth pairs);
- **each provider's branded apps**: the same shapes. Keep every provider's set in an object of its own, so that a leak of
  one provider's set does not expose another's.

An `<agent-key>` is `<provider-slug>--<agent-slug>`, unique across providers. **Per-connection** credentials (Slack bot
tokens, Linear tokens, Plane keys, Ever Works integration keys) are **ciphertext in the DB** (`connection_secrets`)
under the connectors KEK — the single connector-token model (§3.3) — with AAD that includes the owning
`provider_id` for provider-branded connections.

---

## 2. The connector contract

### 2.2 Contract

```rust
#[async_trait]
pub trait ConnectorPlugin: Send + Sync {
    fn info(&self) -> PluginInfo;
    /// Verify the signature over RAW bytes first, then normalise. Never touches storage.
    async fn ingest(&self, ctx: &IngestCtx, req: IngressRequest) -> Result<IngressOutcome>;
    /// Execute one approved action with the connection's credential.
    async fn execute(&self, ctx: &ExecCtx, action: &Action) -> Result<ActionResult>;
    async fn verify_connection(&self, ctx: &ExecCtx, conn: &Connection) -> Result<ConnectionReport>;
    async fn revoke(&self, ctx: &ExecCtx, conn: &Connection) -> Result<()>;
    fn rate_class(&self, action: &Action) -> RateClass;
}
pub enum IngressOutcome {
    Events(Vec<NormalisedEvent>),                          // canonical events (§4), not yet routed
    Challenge { status: u16, body: Bytes, content_type: &'static str },
    Ignored { reason: &'static str },                      // our echoes, unsupported subtypes
    Deferred { reply: Bytes },                             // e.g. Discord deferred interaction
}
```

`IngestCtx` carries the receiving `ProviderApp` and a clock; `ExecCtx` carries the decrypted credential
(`secrecy::SecretString`, zeroised on drop), the agent identity (§6.0) and the limiter.

---

## 3. Data model

### 3.1 Tables (all have `created_at`/`updated_at`)

The tables of record are the migrations (`fleet_connectivity`, `gateway`) and [`data-model.md`](data-model.md).

| Table | Columns (key ones) |
|---|---|
| `provider_apps` | `id, provider, app_key, agent_profile_id?` (null = one app for many agents, e.g. the Slack "Ever Agents" app), **`identity_mode`** (`shared` / `provider_branded`), **`owner_provider_id?`** (null = owned by Ever Ops; set = the provider (agency) that owns a branded app), `display_name, external_app_id, secret_ref` (KV path under `shared/` or `providers/<provider_id>/`), `status`, **`permissions_hash`** (granted permissions, checked against the template); unique `(provider, app_key)` |
| `agent_identities` | `agent_profile_id, provider, provider_app_id, mode` (`own_app`/`customize`/`shared_app`), **`provider_id`** (the agent profile's provider (agency), denormalised), `display_name, avatar_url, external_user_id?, external_handle?`; unique `(agent_profile_id, provider)` |
| `connections` | `id, organization_id` (= the **customer** org), `provider, provider_app_id, external_workspace_id` (Slack team, Telegram chat, Discord guild, GitHub installation, Linear org, Plane workspace, e-mail alias, Ever Works tenant), **`owner_provider_id?`** (copied from the app: set only for provider-branded connections; a shared connection can serve several providers' engagements), **`kind`** (`customer` default / `provider_internal` — a provider's own workspace used for operator approvals, §8.4), `external_workspace_name, status` (`pending, active, degraded, needs_reauth, revoking, revoked, error`), `scopes[], installed_by_user_id, settings jsonb, last_verified_at, last_error, revoked_at`; unique `(provider, provider_app_id, external_workspace_id)` |
| `connection_secrets` | `connection_id` pk, `ciphertext, nonce, wrapped_dek, kek_version, expires_at?, refresh_after?` |
| `routes` | `connection_id, instance_id`, **`engagement_id, provider_id, team_id?`** (denormalised from the instance's engagement at creation, immutable; a route can never point at an instance of another customer or another provider than `connections.owner_provider_id` when that is set — CHECK via trigger), `scope_kind` (`workspace, conversation, repository, project, team, alias`), `scope_ref?, listen` (`addressed` default / `ambient`), `is_primary` (per conversation; for a team engagement, the **dispatch member**, §0A.3), `disabled_at?` |
| `actor_identities` | `connection_id, external_user_id, kind` (`client, operator, agent, system`), `ref_id?`, **`provider_id?`** (for `operator` rows: the operator's provider (agency); an operator is `staff` trust only for instances of that provider), `display_name, trust` (`member, unknown, external, staff, self`); unique `(connection_id, external_user_id)` |
| `thread_bindings` | `connection_id, conversation_ref, thread_ref, task_id, instance_id`, **`provider_id, team_id?`**, `disclosed, last_activity_at`; unique `(connection_id, conversation_ref, thread_ref)` |
| `gw_events` | `id` (UUIDv7), `organization_id, connection_id, provider, kind, idempotency_key, provider_event_id, conversation_key, actor, conversation, payload` (redacted jsonb), `content_trust, raw_ref?, trace_id, received_at, routed_at?`; unique `(provider, idempotency_key)`. No `provider_id` column: one inbound event can be delivered to instances of several providers (agencies); attribution lives on the deliveries |
| `gw_event_deliveries` | pk `(event_id, instance_id)`, **`provider_id, engagement_id, team_id?`**, `status` (`queued, delivered, acked, expired, dead`), `attempts, delivered_at, acked_at` |
| `gw_actions` | `id, instance_id, organization_id`, **`provider_id, engagement_id, team_id?`** (from the instance identity, never from the payload), `connection_id, op` (the connector operation, §5.2), `kind` (its agent-repo §3.5 action kind — the only kind vocabulary), `idempotency_key, target, payload, requires_approval, approval_id?, status` (§5.3), `result?, attempts, next_attempt_at?, posted_as` (`agent, operator_as_agent, system`), `operator_id?, trace_id`; unique `(instance_id, idempotency_key)` |
| `provider_freezes` | `provider_id` pk, `mode` (`freeze` / `isolate`), `reason, incident_id?, engaged_by, engaged_at, released_at?` — the per-provider (agency) kill switch read by egress on every action (§8.1 step 1, §14) |
| `gw_dead_letters` | `direction` (`in`/`out`), `ref_id, provider, error_code, error_detail, redriven_at?` |
| `raw_payloads` | `provider, ciphertext, nonce, wrapped_dek, received_at, expires_at` (+72 h; the sweeper deletes) |
| `gw_outbox` | `topic, body, sent_at?` — writes to the core while it is down |

`approvals`, `audit_events` and needs-a-look items are **core** tables (architecture §10); the gateway drives the
approval lifecycle (§8) through `/v1/internal` core endpoints, queued in `gw_outbox` when the core is down.

**Provider isolation in the gateway schema** (security spec §6.2.4): the provider console and provider-scoped
operator views read `routes`, `thread_bindings`, `gw_event_deliveries` (joined to `gw_events`) and `gw_actions` only
through RLS policies on `provider_id = ANY (current_setting('app.provider_ids')::uuid[])`;
a provider principal never reads
`gw_events` rows that have no delivery to one of its instances, and never reads `connections`, `connection_secrets`
or `raw_payloads` directly (it sees connection *status* through a view filtered to connections that route to its
instances). Ever Ops staff read across providers with the staff scopes of the security spec.

### 3.2 Indexes

`gw_events(connection_id, received_at desc)`, `gw_events(conversation_key, received_at)`,
`gw_events(received_at) where routed_at is null`, `gw_actions(status, next_attempt_at)`,
`routes(connection_id) where disabled_at is null`, `gw_actions(provider_id, created_at desc)`,
`gw_event_deliveries(provider_id, delivered_at desc)`, `routes(team_id) where team_id is not null`.

### 3.3 Credential encryption

Per row: random 256-bit DEK, XChaCha20-Poly1305 with AAD = `connection_id || provider` (`|| owner_provider_id` for
provider-branded connections, so a ciphertext copied to another provider's connection fails to decrypt); the DEK is
wrapped by the **connectors KEK** `EVER_OPS_CONNECTORS_KEK` (versioned; the row's
`kek_version` names the version — the single model: ciphertext in the DB, KEK in OpenBao); the KEK is cached in
memory ≤ 5 min per process and never written to disk or logs. KEK rotation = a new version in OpenBao + a sweeper
rewrap pass over `connection_secrets` and `raw_payloads`. Plaintext credentials never reach logs, traces, metric labels,
`gw_events` or a VM.

---

## 4. Canonical `Event`

### 4.1 Envelope

```rust
pub struct Event {
    pub id: Uuid,                            // UUIDv7, gateway-assigned
    pub organization_id: Uuid,
    pub connection_id: Uuid,
    pub provider: Provider,                  // slack|telegram|discord|github|linear|plane|email|everworks
    pub channel_kind: ChannelKind,           // chat|tracker|code|email|system
    pub kind: EventKind,                     // §4.2
    pub actor: Actor,
    pub conversation: ConversationRef,
    pub payload: EventPayload,               // tagged by kind, §4.3
    pub content_trust: ContentTrust,         // instruction|context (§7.3)
    pub received_at: DateTime<Utc>,
    pub occurred_at: Option<DateTime<Utc>>,
    pub idempotency_key: String,             // §10.1
    pub provider_event_id: Option<String>,
    pub source_url: Option<Url>,
    pub schema_version: u16,                 // 1 (2 adds `routing` below; v1 consumers ignore it)
    pub routing: Option<RoutingStamp>,       // None in gw_events; set per delivery by the router (§7.1)
}
pub struct RoutingStamp {                    // what one instance receives; never taken from the payload
    instance_id: Uuid, engagement_id: Uuid,
    provider_id: Uuid,                       // the provider (agency) that operates the instance
    team_id: Option<Uuid>, team_member_ref: Option<Uuid>,   // teams-spec §7
    identity_mode: IdentityMode,             // shared|provider_branded — which identity the agent answers with
}
pub struct Actor { kind: ActorKind /* client|operator|agent|system */, id: Option<Uuid>,
    external_id: Option<String>, display_name: String, trust: ActorTrust /* member|unknown|external|staff|self */ }
pub struct ConversationRef {
    key: String,              // "{provider}:{workspace}:{conversation}[:{thread}]" — the ordering key
    workspace: String,        // Slack team | Discord guild | Telegram chat | GitHub owner | Linear org | Plane ws | alias
    conversation: String,     // channel | chat | repo | Linear team | Plane project | mailbox
    thread: Option<String>,   // Slack thread_ts | Discord thread | Telegram message_thread_id | issue/PR | e-mail root Message-ID
    item: Option<ItemRef>,    // {kind: message|issue|pull_request|email, id, number?, title?, url?}
}
```

`agent` = any agent identity run by Ever Ops (incl. other instances, **of any provider (agency)** — the loop guard of
§7.4 applies across providers); `system` = tool provider/gateway/allowlisted CI bots; third-party bots are `client`
with `trust = external`. An `operator` actor is `staff` trust only towards instances of the operator's own provider;
towards another provider's instance in the same channel it is treated as `client` (member of the customer org if
mapped, else `external`).

### 4.2 `EventKind` (complete)

| Kind | Sources (examples); **T** = can trigger work (§7.2) |
|---|---|
| `chat.message` · `chat.message_edited` · `chat.message_deleted` | Slack `message.*` / `message_changed` / `message_deleted`; Telegram `message` / `edited_message` (no delete event); Discord `MESSAGE_CREATE/UPDATE/DELETE` |
| `chat.mention` **T** | Slack `app_mention` or name-mention; Telegram `@bot` or reply-to-bot; Discord `<@bot>` — emitted *in addition to* `chat.message` |
| `chat.direct_message` **T** | Slack `message.im`; Telegram private chat; Discord DM |
| `chat.reaction_added` · `chat.reaction_removed` | Slack `reaction_*`; Telegram `message_reaction` (admin bot); Discord `MESSAGE_REACTION_*` |
| `chat.member_joined` · `chat.member_left` | Slack `member_*_channel`; Telegram `chat_member` |
| `chat.agent_added` · `chat.agent_removed` | our bot joined/left (Slack member event for our bot, Telegram `my_chat_member`, Discord `GUILD_CREATE/DELETE`) → disclosure intro |
| `chat.command` **T** · `chat.interaction` | slash/bot/application commands; Block Kit, `callback_query`, Discord components (approval buttons) |
| `chat.file_shared` | Slack `file_share`, Telegram document/photo, Discord attachment (metadata + `fetch_ref`) |
| `tracker.issue_created` · `tracker.issue_updated` (`changed_fields[]`) · `tracker.issue_deleted` | Linear `Issue`, Plane work items, GitHub `issues.*`, Ever Works `task.*` |
| `tracker.issue_assigned` **T** · `tracker.issue_unassigned` | assignee/delegate set to / removed from our agent |
| `tracker.issue_state_changed` | workflow state change (`from`/`to` with `state_type`) |
| `tracker.issue_commented` · `tracker.comment_mention` **T** | comments; comments mentioning our agent |
| `tracker.agent_session` **T** | Linear `AgentSessionEvent` created/prompted, on an issue |
| `code.pr_opened` · `code.pr_updated` · `code.pr_closed` · `code.pr_merged` | `pull_request` opened / synchronize+edited / closed unmerged / closed merged |
| `code.review_requested` **T** · `code.review_submitted` **T** (our PRs) · `code.review_comment` · `code.pr_comment` · `code.mention` **T** | `pull_request.review_requested`, `pull_request_review`, `pull_request_review_comment/_thread`, `issue_comment` on PRs, `@<bot-login>` |
| `code.ci_completed` **T** (our red PR) · `code.push` · `code.repo_access_changed` | `check_suite`/`workflow_run`/`status`; `push`; `installation_repositories`, `repository` |
| `email.received` **T** · `email.delivered` · `email.bounced` · `email.complained` | Postmark inbound and status webhooks |
| `system.connection_installed` · `system.connection_revoked` · `system.connection_degraded` · `system.rate_limited` | install callbacks; Slack `app_uninstalled`/`tokens_revoked`; GitHub `installation.*`; Linear revocation; health probes; sustained 429 |

GitHub **Issues** map to `tracker.*` with `provider = github`.

### 4.3 Payloads (`#[serde(tag = "kind")]`)

```rust
ChatMessage     { text /* redacted; mentions as "@Name" */, blocks: Option<Value>, mentions: Vec<MentionRef>,
                  links: Vec<Url>, files: Vec<FileRef>, is_bot: bool, reply_to: Option<String> }
ChatReaction    { message_ref, emoji }
ChatMembership  { user: Actor, conversation_name: Option<String> }
ChatCommand     { command /* "/ever" (shared app) or the provider app's command */, args, response_ref: Option<String> }
ChatInteraction { action_id, value /* opaque ≤1900 chars */, message_ref }
FileRef         { file_id, name, mime, size, fetch_ref /* gateway handle */ }
TrackerIssue    { issue_id, identifier: Option<String> /* ENG-123 */, title, description: Option<String>,
                  state: Option<StateRef>, priority: Option<String>, labels: Vec<String>, assignees: Vec<Actor>,
                  url, changed_fields: Vec<String>, from_state: Option<StateRef>, to_state: Option<StateRef> }
StateRef        { id, name, state_type /* triage|backlog|unstarted|started|review|completed|canceled */ }
TrackerComment  { issue: TrackerIssue, comment_id, body, parent_comment_id: Option<String> }
AgentSession    { session_id, issue: TrackerIssue, prompt: Option<String> /* what the person wrote; created: the tool's context */, action }
CodePullRequest { repo /* owner/name */, number, title, body: Option<String>, head_ref, head_sha, base_ref, draft,
                  author: Actor, url, opened_by_us: bool, requested_reviewers: Vec<Actor> }
CodeReview      { pr: CodePullRequest, review_id, state, body: Option<String> }
CodeComment     { pr: Option<CodePullRequest>, comment_id, body, path: Option<String>, line: Option<u32> }
CodeCi          { repo, head_sha, pr_numbers: Vec<u64>, conclusion, failed: Vec<CiJob /* name, url, summary ≤4 KB */>, run_url }
CodePush        { repo, r#ref, before, after, commits: u32, pusher: Actor }
EmailMessage    { message_id, in_reply_to: Option<String>, references: Vec<String>, from, to, cc, subject,
                  text /* stripped reply */, html_ref: Option<String>, attachments: Vec<FileRef>, alias /* jolt+acme */ }
EmailStatus     { action_id, provider_message_id, status, detail: Option<String> }
SystemConnection{ connection_id, reason }
```

Large bodies and attachments are never inlined: the VM fetches `GET /v1/instance/files/{fetch_ref}` (§9).

---

## 5. Canonical `Action`

### 5.1 Envelope

```rust
pub struct Action {
    pub id: Uuid,                          // gateway-assigned
    pub instance_id: Uuid,                 // from the mTLS identity only
    pub provider_id: Uuid,                 // provider (agency) of the instance's engagement — derived, never sent by the VM
    pub engagement_id: Uuid,               // derived
    pub team_id: Option<Uuid>,             // derived; drives the team tag in the posted identity (§0A.3)
    pub op: ActionOp,                      // the connector operation, §5.2
    pub kind: ActionKind,                  // its agent-repo-spec §3.5 kind (policy, approvals, audit); derived from
                                           //   (op, target) by the gateway, never trusted from the VM
    pub target: TargetRef,                 // {connection_id, conversation?, thread?, item?}
    pub payload: ActionPayload,            // tagged by kind
    pub idempotency_key: String,           // ≤128 chars, unique per instance
    pub in_reply_to_event: Option<Uuid>,
    pub task_id: Option<Uuid>,
    pub requires_approval: bool,           // computed by the policy gate; the VM's hint is ignored
    pub approval: Option<ApprovalRef>,     // {id, state, approver_role, due_at}
    pub posted_as: PostedAs,               // agent|operator_as_agent|system
    pub result: Option<ActionResult>,      // {status, provider_ref, url, error, executed_at}
}
```

### 5.2 `ActionOp` (complete) and its §3.5 action kind

The **op** is the connector operation the gateway executes; the **kind** is the agent-repo-spec §3.5 action kind the
policy gate, approvals, trusted lists, waivers and audit use (the only kind vocabulary). The gateway derives the
kind from the op and its target; for the merge and deploy operations the op name **is** the kind. The class (A / R / G
/ C / F) and therefore the default approval come from §3.5 and the release's `[policy]`.

| Op | §3.5 kind | Payload | Default approval | Tools |
|---|---|---|---|---|
| `chat.ack` | `message.ack` | `{template_id, vars}` | never (fixed templates, §7.5) | slack, telegram, discord |
| `chat.reply` | `message.reply` | `{text, blocks?, files?}` in a thread | per `agent.toml` | slack, telegram, discord |
| `chat.post` | `message.post` | `{text, blocks?}` top-level | yes | slack, telegram, discord |
| `chat.dm` | `message.reply` to a mapped client member in a bound DM; else `message.external` | `{user_ref, text}` | yes if the recipient is not a client member | slack, telegram, discord |
| `chat.edit` / `chat.delete` | `message.retract` | `{provider_ref, text?}` own messages only | edit is re-checked as the original message's kind (an ack as a reply); delete never | slack, telegram, discord |
| `chat.react` | `message.ack` | `{message_ref, emoji}` | never | slack, telegram, discord |
| `chat.upload` | `message.reply` | `{file_ref, title, comment?}` | as `chat.reply` | slack, telegram, discord |
| `chat.typing` | `message.ack` | `{}` | never | telegram, discord |
| `tracker.comment` | `comment.progress` on the task's own ticket; else `comment.issue` | `{issue_ref, body}` | no (engagement may require) | linear, plane, github, everworks |
| `tracker.transition` | `issue.transition`; `issue.close` to `completed`/`canceled` | `{issue_ref, to_state_type, to_state_id?}` | no to `started`/`review`; **yes** to `completed`/`canceled` | linear, plane, github, everworks |
| `tracker.assign` | `issue.assign` | `{issue_ref, assignee: self\|unassign\|user}` | yes unless self/unassign | linear, plane, github, everworks |
| `tracker.create_issue` | `issue.create` | `{project_ref, title, body, labels[], parent?}` | yes | linear, plane, github, everworks |
| `tracker.update_issue` | `issue.update` | `{issue_ref, fields}` | yes on issues we did not create | linear, plane, github, everworks |
| `tracker.label` | `label.add` | `{issue_ref, add[], remove[]}` | no | linear, plane, github |
| `tracker.agent_activity` | `message.reply` (`response`); `message.progress` (other types) | `{session_ref, type: thought\|action\|response\|elicitation\|error, body}` | `response` as `chat.reply`; others never | linear (verify) |
| `code.open_pr` | `pr.draft` | `{repo, head, base, title, body}` | no — **always draft** | github |
| `code.mark_ready` | `pr.ready` | `{repo, number}` | **yes** | github |
| `code.request_review` | `pr.ready` | `{repo, number, reviewers[]}` | **yes** for client reviewers | github |
| `code.comment` / `code.review_reply` | `comment.pr` | `{repo, number, comment_id?, body}` | no | github |
| `code.label` | `label.add` | `{repo, number, add[], remove[]}` | no | github |
| `pr.merge` | `pr.merge` (class C) | `{repo, number, method}` | **the client's explicit approval of that PR, every time**, in every gate mode (operated: the operator reviews first); refused unless a customer owner enabled "agent may merge" on the engagement (default off); never trusted, never standing | github |
| `deploy.production` / `deploy.preview` | the same (C / R) | `{repo, environment, ref, sha, description}` — creates a GitHub **Deployment** for the client's environment, which the client's own `on: deployment` workflow (with its own environment protection rules) runs; the kind is `deploy.production` when the environment is marked production in the enablement, else `deploy.preview` | `deploy.production`: **always the client's explicit approval** — per deploy by a customer owner (for an operated agent the operator reviews first, then the client approves) in every gate mode; the one exception is an **automated** agent under `no_gate`, where the owner's separate **standing deploy consent** for that environment (given at activation, a consent artefact in `deploy_consents`) counts. `deploy.preview`: per `agent.toml`, never trusted. Both are refused unless a customer owner enabled "agent may deploy to <environment>" on this engagement (default off) | github |
| `email.send` | `email.send` | `{to[], cc[], subject, text, html?}` | **yes** | email |
| `email.reply` | `email.send` | `{in_reply_to_event, text, html?}` | **yes** | email |
| `system.disclose` | — (system, `posted_as = system`; agents never request it) | `{conversation}` | never | all chat |

Git pushes are **not** actions: the VM leases a repo-scoped token (§9, git lease); "PRs are always draft" plus client branch
protection is the control. **Deploys** go only through the `deploy.*` operations: the token for them is minted per deploy
(after the approval or under the recorded standing consent), for one repo, with `deployments: write` only, lifetime ≤ 1 h,
never handed to the VM (the gateway creates the Deployment itself), and every deploy is audited
`gateway.deploy.{requested,approved,created}` with the environment and sha.
`secret.read` (from `outbound_requires_approval`) has **no** gateway operation — secrets reach a machine only through the
portal secret form and an approved lease — and is therefore blocked here by construction. The kinds
`dependency.add`, `migration.run`, `spend.external`, `repo.create` and `webhook.create` have no gateway operation either:
they are raised by the instance agent as approvals (operator console / customer app) and carried out by the client's CI or
by the operator.

### 5.3 Status machine

```
received ─► blocked                          (policy hard block, secret hit, connection not active)
received ─► executing ─► succeeded           (no approval needed)
received ─► awaiting_approval ─► approved (with or without edits) ─► executing ─► succeeded
                 ├─► rejected | withdrawn | expired | superseded     executing ─► failed ─(retry)─► executing … ─► dead
```

The `awaiting_approval` branch follows the one approval state machine of §8.3.

Each transition writes an audit event `gateway.action.<state>` and is streamed to the VM as `ActionUpdate`.

---

## 6. Provider integrations

### 6.0 Identity summary

| Tool provider | Shared mode (default, owned by Ever Ops) | Provider-branded mode (optional, owned by the provider (agency); Sample Agency example) | Installed by |
|---|---|---|---|
| Slack | one app **Ever Agents** for every provider; per message `username` = `"{agent_full_name}"` (+ `" · {team_name}"`) and `icon_url` (`chat:write.customize`); per-agent apps are possible via the App Manifest API, same code (`mode = own_app`), named `"<Agent> · Ever"` | one app per provider, e.g. **Sample Agents** with `/ever`; same `customize` posting | customer workspace admin |
| Telegram | one bot per agent profile, created by Ever Ops staff (`@JoltCrane_EverBot`, display "Jolt Crane · Ever"), shared across customers, routed by `chat_id` | one bot per agent profile created by the provider (`@JoltCraneBot`, "Jolt Crane — Sample Agents") | customer group admin |
| Discord | one application + bot per agent profile ("Jolt Crane · Ever") in Ever Ops's developer team (team name shown to buyers: "Ever"), routed by `guild_id` | the same, in the provider's developer team | customer server admin |
| GitHub | one GitHub App per agent profile named **"Jolt Crane · Ever"**, owned by the org **`ever-agents`**, so GitHub derives the slug `<agent-slug>-ever` → bot `jolt-crane-ever[bot]` (no "Ever Ops" in any name a buyer sees) | one App per agent profile owned by the provider's org, e.g. `jolt-ever[bot]` owned by `sample-agency` | customer org owner |
| Linear | one OAuth app per agent profile ("Jolt Crane · Ever") in Ever Ops's Linear workspace, `actor=app` → assignable/mentionable "Jolt Crane" | the same in the provider's Linear workspace | customer workspace admin |
| Plane | customer-created member **"Ever Agents"** + API token; comments prefixed with the agent's name and provider | member named after the provider ("Sample Agents") | customer admin |
| E-mail | `<agent-slug>.<provider-slug>@ops-agents.ever.co`; per customer `<agent-slug>.<provider-slug>+<org-slug>@ops-agents.ever.co` | the provider's domain, e.g. `jolt@agents.sample-agency.example.com`, `jolt+<org-slug>@agents.sample-agency.example.com`, after the provider has published the DNS of §6.7 | us (Ever Ops) / the provider's DNS admin |

Avatars: the agent profile's `avatar_url` from the Ever Ops catalogue (`https://ops-media.ever.co/agents/<provider-slug>/<agent-slug>/avatar-512.png`,
public, 512×512 PNG; Sample Agency's existing `https://cdn.ever.co/agents/<slug>/avatar-512.png` is imported once). The
identity a delivery answers with is the one stamped in `RoutingStamp.identity_mode` (§4.1).

### 6.1 Slack

**Manifest (shared distributed app "Ever Agents", internal `app_key = ever-ops-agents`; dev/stage are separate apps with
their hosts; a provider-branded app uses the same manifest with its own name, description, command and `{app_key}`
paths, §0A.2):**

```yaml
display_information: { name: Ever Agents, description: Human-operated AI agents from agencies, via Ever }
features:
  bot_user: { display_name: Ever Agents, always_online: true }
  app_home: { home_tab_enabled: true, messages_tab_enabled: true }
  slash_commands:
    - { command: /ever, url: https://ops-hooks.ever.co/v1/webhooks/slack/commands, description: Talk to your agents and teams,
        usage_hint: "help | status | hours | ask <agent|team> <text> | pause <agent> | resume <agent>" }
  shortcuts:
    - { name: Send to agent, type: message, callback_id: send_to_agent, description: Hand this message to an agent }
oauth_config:
  redirect_urls: [ https://ops-hooks.ever.co/oauth/slack/callback ]
  scopes:
    bot: [ app_mentions:read, channels:history, channels:read, groups:history, groups:read, im:history, im:read,
           im:write, mpim:history, mpim:read, chat:write, chat:write.customize, reactions:read, reactions:write,
           files:read, files:write, commands, users:read, team:read ]
settings:
  event_subscriptions:
    request_url: https://ops-hooks.ever.co/v1/webhooks/slack/events
    bot_events: [ app_mention, message.channels, message.groups, message.im, message.mpim, reaction_added,
                  reaction_removed, member_joined_channel, member_left_channel, channel_rename, app_home_opened,
                  app_uninstalled, tokens_revoked ]
  interactivity: { is_enabled: true, request_url: https://ops-hooks.ever.co/v1/webhooks/slack/interactions }
  token_rotation_enabled: true
```

Not requested: `users:read.email` (mapping by Slack user id), `chat:write.public`, `channels:join`, `admin.*`.
Non-Marketplace distributed apps get very low `conversations.history/replies` limits (1 request/min, 15 messages, apps
created after 2025-05-29) (verify) → the gateway builds thread context from its own `gw_events` and calls
`conversations.replies` only for threads older than the install (Marketplace listing).

**Install (OAuth v2).** `https://slack.com/oauth/v2/authorize?client_id&scope&redirect_uri&state` → callback →
`oauth.v2.access` → store `team.id/name`, `enterprise.id?`, `bot_user_id`, bot token, refresh token, expiry, granted
scopes (missing scope → `degraded`). `state` = HMAC-SHA256-signed `{org_id, user_id, provider, nonce, exp = +10 min}`,
nonce single-use (Valkey `SET NX`). The sweeper refreshes tokens 30 min before expiry; failure → `needs_reauth` +
needs-a-look + e-mail to the installer. The client invites `@Ever Agents` to chosen channels; our bot's
`member_joined_channel` creates the `routes` row for the instance picked in the portal (for a team engagement: one row
per agent member, §0A.3) and posts the disclosure intro. When the customer already has the shared app installed for
another provider's engagement, the portal skips the OAuth step and only adds routes.

**Inbound.** Verify `X-Slack-Signature = v0=` + HMAC-SHA256(signing secret, `v0:{timestamp}:{raw body}`), timestamp
±300 s, constant-time; `url_verification` → echo `challenge`. Always answer 200 within **3 s**
(persist + enqueue only). Slack retries 3× (`X-Slack-Retry-Num`), absorbed by idempotency. Our own messages (bot user
id or our `metadata.event_type`) → `Ignored`. Handled `message` subtypes: none, `thread_broadcast`, `file_share`,
`message_changed`, `message_deleted`. Slash commands: ephemeral "On it" within 3 s, async processing; `response_url`
kept in Valkey 25 min, never logged. Interactions: `block_actions` (approvals, §8.4), `view_submission` (Send-to-agent
modal). `app_uninstalled`/`tokens_revoked` → connection `revoked`.

**Outbound.**

| Action | Call |
|---|---|
| `chat.ack/reply/post` | `chat.postMessage` (`channel`, `thread_ts` for replies, `text` always, `blocks?`, `username`, `icon_url`, `unfurl_links=false`, `metadata={event_type:"ever_ops_agent_message", event_payload:{action_id}}`) |
| `chat.dm` | `conversations.open` → `chat.postMessage` |
| `chat.edit/delete` | `chat.update` / `chat.delete` on `ts` values we posted |
| `chat.react` | `reactions.add` |
| `chat.upload` | `files.getUploadURLExternal` → upload → `files.completeUploadExternal` (`channel_id`, `thread_ts`) — `files.upload` is retired (verify) |

Limits: `chat.postMessage` ≈ 1/s per channel; Web API tiers ≈ 20/50/100 per minute (verify); honour `Retry-After`.

**Identity, threads, commands, files.** Customize mode: Slack shows the agent name + avatar with an `APP` badge; clients
address `@Ever Agents Jolt, …`, write in a thread the agent owns, or (ambient routes) start with "Jolt, …". `/ever`:
`help`, `status` (agents and teams here, provider, state, task; a scheduled engagement shows "Starts <date>"),
`hours` (mapped owners/members only; per engagement, so a customer with two providers sees two lines; each line ends
with the "Buy more hours on Ever Now" link of that agent's or team's Ever Now profile when the engagement has one),
`ask <agent|team> <text>` (a team name goes to its dispatch member,
§0A.3), `pause|resume <agent>` (portal `owner` only; a core API call, not an Action). In a provider-branded app the
command is the provider's (Sample Agency: `/ever`) and only that provider's agents are listed. Files in: `fetch_ref = slack:{file_id}`,
downloaded with the bot token only on request, size/MIME checked and ClamAV-scanned (§11.3).

### 6.2 Telegram

**Bot creation (staff, per agent; BotFather has no API):** shared mode — Ever Ops staff, from the Ever Ops Telegram
account: `/newbot` ("Jolt Crane · Ever", `JoltCrane_EverBot`); provider-branded mode — the provider's staff from
the provider's account ("Jolt Crane — Sample Agents", `JoltCraneBot`), token handed over through the provider
console's secret form. Then `/setuserpic`, `/setdescription` + `/setabouttext` (with AI disclosure **naming the
provider**: "AI agent operated by Sample Agency via Ever"), `/setjoingroups` Enable, `/setprivacy` **Enable**,
`/setinline` Disable; token → OpenBao (`shared/telegram/<agent-key>` or `providers/<provider_id>/telegram/<agent-key>`).
The runbook of these steps is not written.
Examples below use the provider-branded `@JoltCraneBot`; the shared bot behaves identically.

**Webhook:** `setWebhook(url=https://ops-hooks.ever.co/v1/webhooks/telegram/{bot_id}, secret_token=<32 chars [A-Za-z0-9_-]>,
allowed_updates=["message","edited_message","callback_query","my_chat_member","chat_member","message_reaction"],
max_connections=40, drop_pending_updates=false)`; check header `X-Telegram-Bot-Api-Secret-Token` constant-time; dedupe
`telegram:{bot_id}:{update_id}`. Telegram keeps undelivered updates ~24 h and retries (verify). The sweeper polls
`getWebhookInfo` every 5 min (pending count, last error → metrics).

**Groups and privacy.** Privacy mode on: in groups the bot sees only commands for it, `@JoltCraneBot` mentions, replies
to its messages and service messages — exactly the `addressed` listen mode. Ambient = client makes the bot an admin and
sets the route to `ambient`. **Binding:** the portal shows `https://t.me/JoltCraneBot?startgroup=<bind_token>`
(+ QR); adding the bot through it sends `/start <bind_token>`, which (single-use, 24 h) creates connection
(`external_workspace_id = chat_id`) and route, then posts the intro. A group joined without a valid token gets one
refusal ("I work only for teams that hired me via Ever — ask your admin to connect me at ops-app.ever.co") and
`leaveChat` after 10 min. A bound group can hold several providers' bots; each binding is per bot and per engagement.
DMs work only for users linked from their portal profile (`/start <link_token>`). `migrate_to_chat_id` updates the
connection. Forum topics: `message_thread_id` = thread.

**Commands** (`setMyCommands`, group and private scopes): `/help`, `/status`, `/task <text>`, `/hours`, `/pause`,
`/resume`; in groups matched with the `@bot` suffix.

**Outbound:** `sendMessage` (`parse_mode=HTML` with strict escaping, `reply_parameters.message_id`, `message_thread_id`,
`link_preview_options.is_disabled`), `editMessageText`, `deleteMessage`, `setMessageReaction`, `sendDocument` (≤ 50 MB),
`sendChatAction(typing)`, `answerCallbackQuery` within 10 s; `getFile` downloads ≤ 20 MB. Limits ≈ 1 msg/s per chat,
20/min per group, 30/s per bot (verify).

### 6.3 Discord

**Application per agent (Ever Ops staff in the developer team named "Ever" for shared mode, app name "<Agent> · Ever";
the provider's staff in its own team for provider-branded mode):** name/avatar/description with disclosure naming the
provider ("operated by {provider_name} via Ever"); public bot **off**; privileged intents off
(Message Content off by default); Interactions Endpoint `https://ops-hooks.ever.co/v1/webhooks/discord/{app_id}/interactions`
(Ed25519 over `X-Signature-Timestamp || raw body` with `X-Signature-Ed25519`; `PING` → type 1).

**Install link:** `https://discord.com/oauth2/authorize?client_id={app_id}&scope=bot%20applications.commands&permissions=311385246784&response_type=code&redirect_uri=https://ops-hooks.ever.co/oauth/discord/callback&state=<state>`.
`311385246784` = View Channels, Send Messages, Send Messages in Threads, Create Public Threads, Read Message History,
Embed Links, Attach Files, Add Reactions, Use Application Commands (no Manage Messages / Mention Everyone / Administrator).
The callback's `guild_id` creates the connection; the portal picks channels.

**Gateway WebSocket** (ordinary messages arrive only here): one connection per bot (`twilight-gateway` or equivalent,
one shard below 2,500 guilds), intents **13825** = GUILDS | GUILD_MESSAGES | GUILD_MESSAGE_REACTIONS | DIRECT_MESSAGES |
DIRECT_MESSAGE_REACTIONS. Without Message Content the bot still gets content of messages that mention it, DMs and its
own — the `addressed` posture. Ambient = **46593** (adds MESSAGE_CONTENT; Discord review needed at 100+
servers). Resume with `resume_gateway_url`/`session_id`/`seq`; identify budget 1,000/day per bot (alert at 50 %).
Normalised: `MESSAGE_CREATE/UPDATE/DELETE`, `MESSAGE_REACTION_ADD/REMOVE`, `THREAD_CREATE`, `GUILD_CREATE/DELETE`.

**Commands and threads:** global commands via `PUT /applications/{app_id}/commands`: `/agent status|task|hours|pause|resume`;
respond type 5 (deferred) within 3 s, follow up with the interaction token (15 min). A task started in a channel gets a
public thread on the triggering message (`POST /channels/{c}/messages/{m}/threads`, `auto_archive_duration=1440`).
Limits: per-route buckets (`X-RateLimit-*`), global 50 req/s per bot, obey `retry_after`.

### 6.4 Linear

**OAuth app per agent**, created in Ever Ops's Linear workspace (shared mode) or in the provider's own Linear
workspace (provider-branded mode, e.g. Sample Agency's): name/icon = agent, description naming the provider, public, callback
`https://ops-hooks.ever.co/oauth/linear/callback`, app-level webhook `https://ops-hooks.ever.co/v1/webhooks/linear/{app_key}` with
resource types `Issue`, `Comment`, `IssueLabel`, `Reaction`, `AgentSessionEvent` (verify) and OAuth revocation events.
Authorize `https://linear.app/oauth/authorize?client_id&redirect_uri&response_type=code&scope=read,write,issues:create,comments:create,app:assignable,app:mentionable&actor=app&state&prompt=consent`;
token `POST https://api.linear.app/oauth/token`; store refresh token/expiry when issued (verify). `actor=app` makes
mutations appear as "Jolt Crane"; `app:assignable` lets clients **assign issues to Jolt**.

**Webhooks:** `Linear-Signature` = hex HMAC-SHA256(secret, raw body); body `webhookTimestamp` (ms) within 60 s;
200 within 5 s; Linear retries a few times with growing delay (verify); dedupe `linear:{Linear-Delivery}`.

| Linear change | Event | Effect |
|---|---|---|
| assignee/delegate → our app user | `tracker.issue_assigned` | new task; ack (agent activity `thought` or comment) ≤ 10 s |
| assignee removed/changed | `tracker.issue_unassigned` | task → `waiting`, operator notified |
| comment mentions the app | `tracker.comment_mention` | follow-up or new task |
| `AgentSessionEvent` created/prompted | `tracker.agent_session` | as assignment/mention; replies as `tracker.agent_activity` |
| state → `completed`/`canceled` by a person | `tracker.issue_state_changed` | task closed |
| issue created with label `agent:<slug>` in a routed team | `tracker.issue_created` | task |

**Our transitions:** per connection a state map (defaults by `state.type`, override by id): start → first `started`
state; PR opened → a `started` state named `/review/i` if present; done → never by the agent. Comments `commentCreate`
(Markdown, `parentId` for replies) on `https://api.linear.app/graphql`; obey rate-limit and complexity headers.

### 6.5 Plane

Auth: the client creates member "Ever Agents" (`plane+<org-slug>@ops-agents.ever.co`; provider-branded: e.g.
"Sample Agents", `plane+<org-slug>@agents.sample-agency.example.com`) and an API token for it; the
portal stores it (`X-API-Key`) plus base URL for self-hosted Plane (HTTPS + public IP only, §11.4). API
`/api/v1/workspaces/{slug}/projects/{id}/work-items/`, `…/comments/`, `…/states/`; limiter 50/min
per key (Plane ≈ 60/min, verify). Webhook created by the client to `https://ops-hooks.ever.co/v1/webhooks/plane/{connection_id}`
(Project, Work item, Work item comment); verify `X-Plane-Signature` = hex HMAC-SHA256(secret, raw body); dedupe
`plane:{X-Plane-Delivery}`. Work items assigned to the member route by label `agent:<slug>` (or `team:<team-slug>` →
the team's dispatch member), else to the primary instance; comments start with
`**Jolt Crane (AI agent · Sample Agency):**` (`**Jolt Crane · Jigsaw Squad (AI agent · Sample Agency):**` in a team engagement).
With the shared member, one Plane connection can serve several providers' engagements; routing by label keeps them apart.

### 6.6 GitHub Apps

**One app per agent**, owned by the org **`ever-agents`** in shared mode (GitHub
allows ≤ 100 Apps per owner, so overflow orgs `ever-agents-2`, … are opened when a provider's catalogue would
exceed it; the org name is shown to buyers on every install page, so it says "Ever" only) or by the provider's own org in provider-branded mode (Sample Agency: `ever-works`, slug `jolt-ever`), created
with the App Manifest flow (`/organizations/<owner-org>/settings/apps/new` → `POST /app-manifests/{code}/conversions` →
id, PEM, webhook secret to OpenBao under `shared/github/<app-slug>` or `providers/<provider_id>/github/<app-slug>`).
Shared-mode example:

```json
{ "name": "Jolt Crane · Ever", "url": "https://now.ever.co/@jolt-crane",
  "hook_attributes": { "url": "https://ops-hooks.ever.co/v1/webhooks/github/jolt-crane-ever", "active": true },
  "redirect_url": "https://ops-hooks.ever.co/oauth/github/callback",
  "setup_url": "https://ops-hooks.ever.co/oauth/github/setup", "setup_on_update": true, "public": true,
  "default_permissions": { "contents": "write", "pull_requests": "write", "issues": "write", "checks": "read",
                           "actions": "read", "statuses": "read", "deployments": "write", "metadata": "read" },
  "default_events": [ "issues", "issue_comment", "pull_request", "pull_request_review", "pull_request_review_comment",
                      "pull_request_review_thread", "check_suite", "check_run", "workflow_run", "status", "push", "repository",
                      "deployment_status" ] }
```

`installation*` events are always delivered. `deployments: write` exists only for the `deploy.*` operations: it is never in a
clone/push/PR token, and a deploy token is minted only after the client approved that deploy or — automated agents under
`no_gate` only — under the client's recorded standing deploy consent (§5.2). Not granted:
`workflows`, `administration`, `secrets`, `environments`, any organization permission. `url` is the agent's
public profile: its **Ever Now** profile URL from the profile link (`ever_now_profile_link`), else the provider's own
page for agencies that integrate directly. Bot login `jolt-crane-ever[bot]` (provider-branded: `jolt-ever[bot]`);
when an operator edited a change, commits carry `Co-authored-by: <operator> <operator's provider e-mail, e.g.
name@sample-agency.example.com>`.

**Install:** portal → `https://github.com/apps/jolt-crane-ever/installations/new?state=<state>` → `setup_url?installation_id&setup_action&state`
→ `GET /app/installations/{id}` (JWT) → connection (`external_workspace_id = installation_id`) → list
`GET /installation/repositories` → the user confirms the repos for the instance (routes `scope_kind = repository`).

**Webhooks:** `X-Hub-Signature-256 = sha256=` + hex HMAC-SHA256(that app's secret, raw body); `X-GitHub-Delivery` =
idempotency; `X-GitHub-Hook-Installation-Target-ID` → `provider_apps`. GitHub does **not** retry: the sweeper lists
`GET /app/hook/deliveries` per app every 5 min (3-day look-back) and redelivers failures/missing ones
(`POST /app/hook/deliveries/{id}/attempts`). Triggers: review requested from the bot; issue assigned to the bot;
`@jolt-crane-ever` mention; review submitted / CI red (`failure`, `timed_out`) on PRs `opened_by_us`; `deployment_status`
of deployments the agent created (`deploy.*`) → the result is posted in the approving thread.

**Tokens:** app JWT RS256 (`iat = now−60 s`, `exp = now+9 min`, cached 8 min). Installation tokens **minted per
operation** via `POST /app/installations/{id}/access_tokens` with `repositories: [one repo]` and the narrowest
`permissions` (`contents:read` to clone; `contents:write` + `pull_requests:write` for push + PR); lifetime 1 h (GitHub
maximum); never cached across operations or written to disk. Limit 5,000 req/h per installation (more for large orgs)
plus secondary limits; pause the connection queue below 200 remaining.

**PR rules:** `code.open_pr` always draft; body ends "Opened by Jolt Crane, an AI agent operated by {provider_name}
(e.g. Sample Agency) via Ever. Operator: <name>. Work diary: <link>" (automated agent: "…a fully automated AI agent by
{provider_name} via Ever. Work diary: <link>"; + "Team: Jigsaw Squad" for a team engagement). `code.mark_ready`/
`code.request_review` (kind `pr.ready`) need approval (operated agents: the operator; automated agents: per gate mode,
§8.1); `pr.merge` is refused unless the engagement enables "agent may merge" **and** a client `owner` approves that PR,
every time (class C; never trusted, never standing). **Deploys**: a customer owner enables "agent may deploy to
<environment>" per engagement in the portal (default off, any environment incl. production); each `deploy.production`
is then an approval item — operator review first for operated agents, then the client's approval — and creates one
GitHub Deployment of the approved sha; the client's own CI and environment protection rules run it. Only for an
**automated** agent in a `no_gate` engagement may the owner instead give, at activation, a separate explicit **standing
deploy consent** per environment ("deploy to <environment> without asking me each time"), stored as a versioned
consent artefact (`deploy_consents`) beside the gate-mode waiver; deploys under it are audited and announced in the
thread, and the owner can withdraw it at any time. An operated agent asks the client for every production deploy.

### 6.7 E-mail (`ops-agents.ever.co` shared; provider domains optional; Postmark)

DNS for the shared domain (a Cloudflare change): `MX 10 inbound.postmarkapp.com`; SPF
`v=spf1 include:spf.mtasv.net -all`; DKIM `<selector>._domainkey` from Postmark; Return-Path
`pm-bounces.ops-agents.ever.co CNAME pm.mtasv.net`; DMARC `v=DMARC1; p=quarantine; rua=mailto:dmarc@ever.co; adkim=s; aspf=r`.
Dev/stage: `ops-agents-dev.ever.co` / `ops-agents-stage.ever.co` with their own Postmark servers.

**Provider-branded domain** (e.g. Sample Agency's `agents.sample-agency.example.com`): the provider publishes the same
five records in its own DNS (Sample Agency's `rua=mailto:dmarc@sample-agency.example.com`), Ever Ops creates a separate
Postmark server for that provider (so a reputation problem of one provider never affects another's deliverability), and
the domain becomes a `provider_apps` row (`provider = email`, `identity_mode = provider_branded`). The inbound hook path
carries the app key (`/v1/webhooks/email/{app_key}/inbound`). Examples below use the shared domain.

**Inbound:** Postmark posts JSON to `https://<user>:<pass>@ops-hooks.ever.co/v1/webhooks/email/inbound` (basic auth, constant-time;
source IP allowlist (verify)). Used: `MessageID`, `FromFull`, `ToFull`, `CcFull`, `OriginalRecipient`, `MailboxHash`,
`Subject`, `StrippedTextReply` (else `TextBody`), `HtmlBody` (file ref), `Headers` (`Message-ID`, `In-Reply-To`, `References`,
`Authentication-Results`, `Auto-Submitted`), `Attachments`. Dedupe `email:{Message-ID}`. Routing: the local part
(`<agent-slug>.<provider-slug>`) names the agent profile and therefore the provider; then (1) `MailboxHash` = org
slug; (2) sender domain verified by exactly one org renting this agent; (3) else **quarantine** (needs-a-look
`unknown-sender`, shown to that provider's operators only). DMARC-failing mail is context only; auto-replies never trigger.

**Outbound:** `POST https://api.postmarkapp.com/email` (`X-Postmark-Server-Token` of the shared or the provider's
server), `From: "Jolt Crane (AI agent · Sample Agency)" <jolt-crane.sample-agency+acme@ops-agents.ever.co>` (branded:
`"Jolt Crane (Sample Agents)" <jolt+acme@agents.sample-agency.example.com>`), `MessageStream: outbound`,
`Message-ID: <{action_id}@ops-agents.ever.co>`, `In-Reply-To` / `References` for replies, footer "Sent by an AI agent
operated by {provider_name} via Ever." (automated agents: "Sent by a fully automated AI agent by {provider_name} via
Ever.") Delivery/Bounce/SpamComplaint webhooks → `/v1/webhooks/email/status` → `email.delivered|bounced|complained`. All
e-mail actions need approval by default (operated agents: the operator; automated agents: per gate mode, §8.1).

### 6.8 Ever Works

Provider `everworks`, `external_workspace_id` = EW tenant. Inbound: EW webhooks v2
(`X-Ever-Works-Signature: t=<unix>,v1=<hex HMAC-SHA256(secret, "<t>.<rawBody>")>`) + `/api/integrations/v1/events?after=`
gap fill. Mapping and calls: companion spec §3.

---

## 7. Routing

### 7.1 Pipeline

```
ingress  verify → raw persist (encrypted, 72 h) → plugin.ingest → connection → actor mapping → redact (§11)
         → INSERT gw_events (unique idempotency) → XADD gw:norm:{shard} → HTTP 200
router   XREADGROUP gw:norm:{shard} (one owner per shard) → routes → triggers (§7.2) → per instance:
         INSERT gw_event_deliveries (+ RoutingStamp: provider_id, engagement_id, team_id)
         + XADD gw:inst:{instance} → instant ack (§7.5) → XACK
instance VM WebSocket ← gw:inst:{instance} → VM ack → XACK, delivery 'acked'
```

`shard = xxhash64(conversation.key) % shards` keeps per-conversation order. Before stamping a delivery the router
checks `provider_freezes` and the instance's engagement state; a frozen provider (agency) still receives events as
`queued` (nothing is lost) but no instant ack is posted except `ack.offline`.

### 7.2 Triggers

An event is an **instruction** for an instance only if: (a) a route covers it; (b) the actor is a `client` with
`trust = member` (mapped person with portal role `owner`/`member` **in the customer org of that instance's
engagement**) or an operator of the instance's provider (agency) assigned to the instance; (c) a trigger fired:

| Trigger | Chat | Tracker | Code | E-mail |
|---|---|---|---|---|
| direct address | mention of the agent identity; DM to the bot; `/ever ask jolt`, `/task` | assigned/delegated; comment mention; Linear agent session | review requested from the bot; `@jolt-crane-ever`; issue assigned to the bot | mail to the alias |
| thread ownership | message in a thread bound to the instance's task (§7.6) | comment on a bound issue | comment/review on a PR `opened_by_us` | reply in a thread the agent sent |
| ambient (route opt-in) | message starting with the agent's first name ("Jolt, …") | label `agent:<slug>` added | — | — |
| system | — | — | CI red on our PR | bounce of our mail |

With `listen = ambient` other visible events are delivered as **context**; with `addressed` (default) they are not
delivered. Content from `unknown`/`external` actors is always context, even when it names the agent; answering it needs
an approved `message.external` action.

### 7.3 Content trust

`instruction` means "an entitled person asked", not "the text is safe". The runtime wraps payload text in a data fence
(`<client_content trust="instruction">…</client_content>`); policy and tools come only from the agent repo.

### 7.4 Fan-out

| Situation | Rule |
|---|---|
| several agents routed on one connection | direct address → named agent; thread ownership → bound instance; unaddressed ambient → every routed instance as context; `/ever ask` without a name → `is_primary` route |
| agents of **several providers (agencies)** on one connection (shared mode) | same rules as above; each delivery is stamped with its own `provider_id`; ambient context is delivered to another provider's instance only if the customer enabled ambient on **that** route; an agent's display name is unique per conversation (the portal refuses a second route whose agent first name collides, unless the customer picks distinct addressing names) |
| **team** engagement (§0A.3) | team name ("@Jigsaw Squad", `/ever ask jigsaw-squad`, label `team:<slug>`) → the team's dispatch member (`routes.is_primary` with `team_id`); named member → that member; thread ownership → bound member; unaddressed ambient → all members as context; acks name the member that took the task ("On it — I'm Jolt, from Jigsaw Squad …") |
| two instances of the same agent on one connection | thread ownership → else `is_primary` → else fewest working tasks (tie: lowest id) |
| events from our own agents | never instruction; context only if ambient (loop guard) — applies to every agent run by Ever Ops, whichever provider operates it |
| operator messages | instruction for instances the operator is assigned to (always instances of the operator's own provider); context for others; another provider's operator is never an instruction source |
| instance `paused`/`suspended`, or its provider frozen | stored as `queued`, holding ack posted (§7.5), delivered on resume; expires after 7 days → needs-a-look |
| engagement scheduled — its start (`start_at`, the next free operator slot of an operated agent or team) is still in the future | stored as `queued`, `ack.scheduled` posted once per conversation (§7.5), delivered when the slot starts; nothing is billed before the start |

### 7.5 Instant acknowledgements and disclosure

The **gateway** posts the ack (the VM may be busy or asleep) when the release has `auto_ack_chat = true` and the event
is an instruction. Target ≤ 2 s p95, always in the triggering thread. Templates in
`crates/domain/gateway/templates/<locale>.toml`; only allowlisted variables (`agent_first_name`, `agent_full_name`,
`operator_name`, `org_name`, `portal_url` (= `https://ops-app.ever.co/…`), `provider_name`, `team_name`, `profile_url` (=
the agent's or team's **Ever Now** profile, from `ever_now_profile_link`; the page where an owner buys more hours),
`start_at` (the engagement's scheduled start, formatted in the organization's timezone)); no event text is ever
interpolated. A provider (agency) may supply its own wording for `ack.*` templates through the provider console
(reviewed by Ever Ops staff, same variable allowlist); `disclose.intro` is fixed by Ever Ops and only translated.

| Template | When | Text (en) |
|---|---|---|
| `ack.start` | new task | "On it — I'm {agent_first_name}. I'll report back in this thread." |
| `ack.followup` | instruction on a bound task | "Got it, adding this to the current task." |
| `ack.queued_busy` | `max_parallel_tasks` reached | "Noted — I'm finishing another task first; I'll pick this up next." |
| `ack.offline` | instance paused/suspended/failed or VM unreachable > 60 s | "I'm offline right now. Your request is queued and {operator_name} has been notified." (automated agent: "…and {provider_name} has been notified.") |
| `ack.not_allowed` | sender not a client member | "I can only take requests from {org_name} members. I've passed this to {operator_name}." (automated agent: "I can only take requests from {org_name} members.") |
| `ack.awaiting_approval` | a gated action is waiting for the customer (automated agents under `buyer_approves`, or a kind the provider did not mark trusted under `provider_decides`; any agent's `pr.merge`; any agent's `deploy.production` unless an automated agent's `no_gate` standing deploy consent covers it) | "This step needs a person's OK before I do it. An owner can approve it at {portal_url}." |
| `ack.scheduled` | instruction for an operated agent or team whose trial or hire has not started yet | "My work starts at the next free operator slot: {start_at}. Your request is queued and I'll pick it up then." (automated agents never get it: they start at once) |
| `ack.hours_exhausted` | the engagement's hours are used up | "Your hours with {provider_name} are used up. An owner can buy more hours on Ever Now at {profile_url}." — engagement without an Ever Now profile (a direct or self-hosted engagement, which carries no money in Ever Ops): "Your hours with {provider_name} are used up. Please contact {provider_name} to add hours." |
| `disclose.intro` | agent added; first message of a new DM/thread; first mail to a new correspondent | **Operated:** "Hi, I'm {agent_full_name}, an AI agent operated by {provider_name} via Ever. {operator_name} supervises my work." — in a team engagement: "Hi, I'm {agent_full_name} from {team_name}, an AI agent operated by {provider_name} via Ever. {operator_name} leads the team." **Automated (`agent.managed = false`)**, by gate mode: `buyer_approves` — "Hi, I'm {agent_full_name}, a fully automated AI agent by {provider_name} via Ever. No person reviews each step; anything that can't be undone waits for your approval."; `provider_decides` — "…No person reviews each step; {provider_name} has cleared some kinds of steps in advance, and anything else that can't be undone waits for your approval."; `no_gate` — "…No person reviews each step and, as your team chose, I act without step-by-step approval." (+ "Deploys still wait for your approval." unless the owner gave the deploy opt-in) (team: "…from {team_name}, a fully automated AI agent…"). The platform is named "via Ever" for every provider in every buyer tool; Ever Ops is named in full only in the portal and the legal footer. |

Per provider: Slack/Discord thread reply (Slack ephemeral for `/ever`); Telegram reply; Linear agent activity `thought`
(else comment); GitHub `eyes` reaction instead of a comment; e-mail **no** ack (portal shows "received"). The disclosure
(EU AI Act Art. 50, first interaction) is sent once per conversation (`thread_bindings.disclosed`) and cannot be turned off.

### 7.6 Threading

| Provider | New task from a top-level message | Replies |
|---|---|---|
| Slack | triggering `ts` becomes `thread_ts`; binding `(channel, ts)` | in that thread, `reply_broadcast=false` |
| Telegram | binding `(chat, message_thread_id?, message_id)` | `reply_parameters` = last client message of the binding |
| Discord | public thread on the message (name = first 80 chars, sanitised) | inside the thread |
| Linear / Plane / GitHub issue | binding on the issue | issue comments / Linear session activities |
| GitHub PR | binding `(repo, number)` | PR comments; review replies in their review thread |
| E-mail | binding on the root `Message-ID` | `In-Reply-To` last inbound, full `References`, `Re:` subject |

The agent posts top-level only for approved `chat.post`, the disclosure intro and the operator-sent daily report. A
delivery after a late approval goes to the same thread; if it was deleted, the gateway posts top-level with "Re: your
request from 14:05" (no new approval needed).

### 7.7 Operator presence

- The operator — a staff member of the instance's **provider (agency)**, never of another provider — joins client
  channels **as themselves**; the operator's tool user id is linked once (`/ever whoami`, Telegram
  `/start <link_token>`) as `actor_identities(kind=operator, trust=staff, provider_id=<their provider>)`. Human team
  members join the same way and are linked as `kind=operator` with their team role.
- **Automated agents have no operator**: nobody is linked as their operator, nobody may "post as" them, and
  provider staff in the channel are just members of the provider (shown with the provider badge); the provider sees
  the automated agent's activity in its console read-only.
- **Post as the agent** (operated agents only): console → core → `POST /v1/internal/actions` with `posted_as = operator_as_agent` and
  `operator_id`; sent with the agent's identity, no approval (the operator is the approver), redacted like any action,
  audited (`gateway.action.operator_as_agent`) and shown in the client's work diary as "sent by operator {name} on behalf
  of {agent}".
- Correcting an agent reply normally = approve-with-edits (§8.3).

---

## 8. Policy gate and approvals

### 8.1 Evaluation (egress, first match wins)

1. **Hard blocks:** connection not `active`; target outside the instance's routes; op unsupported by the tool;
   a kind in the release's `forbidden` list (always the class F floor); `pr.merge` without the engagement's "agent may
   merge" flag; payload hits a secret pattern (§11.1, checked first) → `blocked` + critical needs-a-look; an edit or
   `message.retract` of messages we did not post; `posted_as = operator_as_agent` for an automated agent (§7.7);
   `posted_as = system` for anything but the gateway's fixed templates (the disclosure, an ack, a progress comment or
   activity); instance `suspended`; the instance's **provider (agency) frozen** (`provider_freezes`, §14); the
   action's connection is provider-branded for a **different** provider than the instance's (defence in depth behind the
   routes trigger of §3.1). `deploy.*` to an environment the customer has not enabled ("agent may deploy to <env>")
   is a hard block too.
2. **Class C kinds — merges and production deploys — always need the client's explicit approval, each time, in every
   gate mode**: `pr.merge` and `deploy.production` wait for a customer `owner`'s approval of that PR / deploy;
   for an operated agent the operator reviews first. The only alternative exists for `deploy.production` of an
   **automated** agent in a `no_gate` engagement: a current **standing deploy consent** for that environment, given by
   an owner at activation as a separate explicit consent artefact (`deploy_consents`; not implied by the `no_gate`
   waiver). No `agent.toml`, engagement setting, waiver, trusted list or operator flag removes this step otherwise.
3. **Gated actions** — every kind in the release's `outbound_requires_approval`, plus, whatever the manifest says,
   `pr.ready` to client reviewers, `issue.close`, `email.send`, `message.external` and any `message.reply` /
   `message.post` into a conversation with external members (Slack Connect, groups with unmapped humans), plus
   engagement overrides (which can only **add** requirements, e.g. "approve every reply during the trial"). What happens
   to a gated action depends on the agent:
   - **Operated agent** (`agent.managed = true`): always an approval by its **operator** — the operator gate holds in
     every gate mode and trusted kinds never bypass it.
   - **Automated agent** (`agent.managed = false`): the engagement's **gate mode** (`engagements.gate_mode`, chosen by
     the customer per engagement) decides:

     | Gate mode | Gated action | Precondition |
     |---|---|---|
     | **`buyer_approves`** (default) | approval by the **customer** (§8.2) | none |
     | **`provider_decides`** | kinds in the engagement's **`trusted_action_kinds`** (marked by the provider for this agent, a provider-portal setting versioned with the release; only §3.5 classes R and G, never `deploy.*` or `pr.merge`) execute without a per-action approval and are audited `gateway.action.trusted`; every other gated kind → approval by the customer | a current `provider_decides` waiver acceptance (`waiver_ref`) on the engagement |
     | **`no_gate`** | executes without a per-action approval, audited `gateway.action.ungated` | a current `no_gate` waiver acceptance (`waiver_ref`) on the engagement |

     The waiver is a **versioned acceptance** (`waiver_acceptances`, referenced by the engagement's `waiver_ref`:
     engagement, mode, waiver text version, accepted by a customer `owner`, time, IP/user agent hash) recorded when the
     customer picks the mode; without a current acceptance — or after the waiver text changes until it is re-accepted —
     the gateway applies `buyer_approves`. The gateway reads `gate_mode`, `trusted_action_kinds`, the waiver state,
     `production_deploy_approved` / `deploy_envs` and the standing `deploy_consents` from the core with the engagement
     policy (cached ≤ 60 s; a change is pushed by the core and takes effect on the next action).
4. Else execute.

Hard blocks (step 1), the secret patterns (§11.1), kill switches and freezes (§14) hold in every gate mode.

The policy gate and every approval see only §3.5 kinds; the op → kind mapping is the table of §5.2 (there are no
aliases: `pr.ready` covers `code.mark_ready` and `code.request_review`, `message.external` covers `chat.dm` to
non-members and chat into external conversations, `email.send` covers `email.reply`).

### 8.2 Approver

Who receives an approval request:

| Agent | `buyer_approves` (default) | `provider_decides` | `no_gate` |
|---|---|---|---|
| **Operated** | gated actions → its **operator** (any certified operator of the instance's provider assigned to the instance; in a team engagement the member's own `operator_ref` first, the team's lead notified as backup); `deploy.production`, `pr.merge` and kinds the engagement marks "client decides" → operator review, then the **client** (every production deploy, every merge) | same as `buyer_approves` (the operator gate is not waivable; trusted kinds never skip it) | same as `buyer_approves` (no standing deploy consent for operated agents) |
| **Automated** | every gated action → the **client** (`approval.route = customer`: the customer's `owner`s and members with the `approver` role) | `trusted_action_kinds` → **nobody** (executed, audited, visible to the provider's admins in the console's *Automated* lane); other gated kinds, `deploy.*`, `pr.merge` → the **client** | `pr.merge` → the **client**; `deploy.production` → the **client**, unless the owner gave the standing deploy consent for that environment at activation (then nobody per deploy; audited); nothing else |

Ever Ops staff and provider staff are never per-action approvers of an automated agent's actions (under
`provider_decides` the provider decides **in advance**, by marking kinds trusted, not per action); Ever Ops staff are
never approvers of customer-facing actions at all — they can only freeze.

**Budget extensions are not customer approvals.** When an instance hits its inference budget (Ever One inference
gateway, hard stop at 100 %), the one-off extension request goes to the **operator** (operated agents; the lead above
×1.5) or, for an **automated** agent, to the **provider's admins** in the console's *Automated* lane — the extra model
spend is the provider's Ever One cost, so the buyer is never asked. The request is a provider alert, not an `approval`
row; the agent tells the thread only that it is paused ("I'm paused for a moment; {provider_name} has been notified").

### 8.3 Lifecycle — the one approval state machine

```
pending ─► approved      → executes payload; an approval with edits stores final_payload (edited = true), which is
                           re-redacted and re-checked (except the approval rule) before it executes
        ─► rejected      (reason) → ActionUpdate to the VM
        ─► withdrawn     the VM (or the operator) withdrew it before the decision
        ─► expired       (expires_at) → never executes; VM and operator notified
        ─► superseded    a newer action in the same thread replaced it
```

The same states are used by the core's `approvals` table, the console and the customer app. **Expiry**
(`expires_at`): **24 h** after creation for every gated action (operator and client approvals alike); plans (an
approval subject of the customer app, not an action) expire after 7 days. `due_at` is the separate **SLA clock** for
escalation (operator business hours, EET default; tier SLAs from onboarding §7): chat replies 4 / 2 / 1 business hours
(Engineer / Senior / Lead); `pr.ready` 1 business day / same day / 4 h; e-mail 1 business day — an item past `expires_at`
expires whatever its `due_at`. Escalation: 50 % → `warn`, 90 % → `critical` page. Decisions are final (`409` on
re-decide); each writes an audit event with decider and payload hashes.

### 8.4 Where approvals are decided

Operators: the Ever Ops operator console queue (filtered to their provider); or a DM in **their provider's own internal
workspace** (a `connections.kind = provider_internal` connection the provider installs once — e.g. Sample Agency's
Slack) with Approve / Edit (opens console) / Reject — the button value carries only the approval id and the click is
re-authorised against the operator's linked identity **and** the approval's `provider_id`. Clients:
`ops-app.ever.co/approvals`, or an ephemeral Slack message to the requesting `owner` (same re-authorisation). For
automated agents the request goes to every `owner` and `approver` of the organization (first decision wins), with the
`ack.awaiting_approval` notice in the thread; an undecided request expires at `expires_at` (24 h, §8.3) and is never
executed. A **deploy approval** (`deploy.production` not covered by an automated agent's `no_gate` standing consent) is
decided only by a customer `owner` and shows the environment, the sha, the PR(s) it contains and, for an operated agent,
the operator's review note; it is never decided from a chat button alone — the button opens the portal page, which
re-asks for the environment name.

### 8.5 Needs-a-look producers

Shape as the Ever Works Fleet item (`{id, nodeId?, severity, kind, title, detail, action?, since}`) plus
`provider_id` (every item is shown to that provider's operators only; Ever Ops staff see all), sent idempotently
(`kind + ref`) to the core. **Only operated agents produce operator needs-a-look items**: for an automated
agent, `approval-pending` becomes a customer approval (§8.4) — or no item at all for actions its gate mode lets through
(§8.1) — and operational items (`action-dead`,
`event-undeliverable`, `connection-*`, `rate-limited`, budget-extension requests, …) go to the provider's admins as
provider alerts, not to an operator queue and never to the customer.

| Kind | Severity |
|---|---|
| `approval-pending` | info → warn 50 % → critical 90 % |
| `action-blocked-secret` | critical |
| `action-dead` | warn |
| `event-undeliverable` (VM offline > 15 min with queued instructions) | warn |
| `message-unanswered` (no reply action within the tier SLA) | warn |
| `connection-degraded` / `connection-needs-reauth` | warn / critical |
| `unknown-sender` (e-mail quarantine, unbound Telegram group) | info |
| `rate-limited` (429 > 10 min) | warn |
| `provider-outage` (> 20 % 5xx over 5 min) | critical |
| `external-mention` | info |
| `provider-frozen-queue` (instructions queued for a frozen provider > 1 h) | warn (Ever Ops staff + that provider's admins) |
| `branded-app-permission-drift` (a provider-branded app's granted permissions exceed the template) | critical (Ever Ops staff); the app's actions are blocked until fixed |

---

## 9. Instance API (mTLS)

The agent runtime on the machine is Ever One's (Ever One's instance agent spec),
and **Ever One owns the instance link contract** (`instance-proto`, Ever One's instance agent spec §0A): one mTLS WebSocket
**`wss://ops-instance.ever.co/v1/instance/link`** with a frame catalogue, plus the HTTP endpoints `/v1/instance/meter-events`,
`/v1/instance/uploads` and `/v1/instance/github/token`. Ever Ops serves that host with the `ever-ops-server` binary's **`instance`
role**, which forwards the gateway frames below to the gateway over `gateway.ever-ops.internal`. Identity =
client-cert URI SAN **`spiffe://one.ever.co/instance/{instance_id}`** issued by Ever One; the gateway maps the instance id to its engagement, provider (agency) and team
itself. Body fields naming an instance, provider or team are ignored. This section lists only the gateway's part of
the frame catalogue; the frame names and envelopes of record are in Ever One's instance agent spec §0A.

| On the link | Gateway frame / endpoint | Purpose |
|---|---|---|
| server → VM | `gateway.event`, `gateway.action_update`, `gateway.approval_update` (+ link `ping`) | deliver `Event`s (resumable with `after=<stream id>`), action and approval updates |
| VM → server | `gateway.ack {event_id}` | ack after durable acceptance |
| VM → server | `gateway.action {idempotency_key, op, target, payload, …}` → reply `{action_id, status, requires_approval, approval?}` | submit an action; a replay with the same key returns the stored reply; the gateway derives the §3.5 kind |
| VM → server | `gateway.action_withdraw {action_id}` · `gateway.action_status {action_id}` | withdraw before `executing` (approval → `withdrawn`) · status |
| VM → server | `gateway.file_fetch {fetch_ref}` (streamed) · HTTP `POST /v1/instance/uploads` (≤ 50 MiB) → `file_ref` | inbound attachment · upload |
| HTTP | `POST /v1/instance/github/token` `{repo, purpose: clone\|push\|pr}` → `{token, expires_at}` | git lease (below) |
| VM → server | `gateway.routes` | the instance's connections/conversations/repos (no secrets) |

**Delivery:** at-least-once; the VM dedupes on `event.id` and acks after durable acceptance; unacked events are reclaimed
after 60 s (`XAUTOCLAIM`) and on reconnect. The link's ping is every 15 s, close after 45 s silence (the Ever Works Fleet
link's numbers, so the transport of §10.9 swaps in without retuning).

**Git lease:** the VM's credential helper (`git-credential-ever`, shipped with the Ever One agent runtime) calls
`/v1/instance/github/token` per operation; the gateway checks an active route to that repo, mints a single-repo token
(`contents:read`, or `contents:write` + `pull_requests:write`) **with the GitHub App of the identity mode stamped on the
route** (the shared `<agent-slug>-ever` app or the provider's branded app), audits
`gateway.git_token.issued {instance, provider_id, repo, purpose}` (never the token). Max 120 leases/instance/hour.
Agent-repo access (the provider's own code) is not a gateway concern: the machine receives only the signed release
bundle from the Ever Ops registry (security spec §6.2.4).

---

## 10. Reliability

### 10.1 Idempotency keys

Inbound keys: Slack `slack:{event_id}` (commands `slack:cmd:{trigger_id}`, interactions `slack:int:{trigger_id}`);
Telegram `telegram:{bot_id}:{update_id}`; Discord `discord:{app}:{type}:{id}[:{edited_timestamp}]` (interactions
`discord:int:{id}`); GitHub `github:{X-GitHub-Delivery}` (shared by redeliveries); Linear `linear:{Linear-Delivery}`;
Plane `plane:{X-Plane-Delivery}`; e-mail `email:{Message-ID}`; Ever Works `everworks:{event.id}`.

Fast path Valkey `SET NX EX 86400`; durable path `gw_events unique(provider, idempotency_key)`. Outbound:
`gw_actions unique(instance_id, idempotency_key)`. When an attempt's outcome is unknown (timeout), egress checks whether
it landed before retrying (Slack: our message `metadata.action_id` in the thread; GitHub: PR/comment search by head
branch or marker; Telegram/Discord: the last messages of the chat by our bot).

### 10.2 Retries

Schedule 1 s, 4 s, 15 s, 1 min, 5 min, 15 min, 1 h, 3 h (≈ 4.5 h), ±20 % jitter, `Retry-After` wins. Retryable:
network, 408, 429, 5xx, Slack `ratelimited`, Telegram `retry_after`. Not retryable: 400/404/422, Slack
`channel_not_found`/`not_in_channel`/`is_archived`; 401/403 → health check, `needs_reauth` after 2 in a row. Exhausted →
`dead`, DLQ, needs-a-look.

### 10.3 Dedup and coalescing

Inbound: 24 h fast, 7 days durable. Outbound: forever per instance. Chat edits within 10 s of an unacked original
replace it.

### 10.4 Ordering

One active consumer per `gw:norm:{shard}` (lease `gw:lease:norm:{shard}`, TTL 15 s); one VM per instance stream; egress
`gw:out:{shard}` keyed by `connection + conversation`. A failing head-of-line action blocks only its conversation and
is parked to the DLQ after 3 failures.

### 10.5 Replay and dead letters

Streams keep 7 days (`MAXLEN ~` + daily `XTRIM MINID`). CLI: `ever-ops-gateway replay --instance <id> --since <ts>`
re-enqueues from `gw_events` with `replay=true`; `ever-ops-gateway dlq list|show|redrive <id>` (redrive re-runs the
policy gate; stale approvals do not carry over).

### 10.6 Rate limits (GCRA in Valkey per provider/connection/class)

`slack:post:{channel}` 1/s burst 3 · `slack:tier{2,3,4}:{team}` 20/50/100 per min · `telegram:chat` 1/s, groups 20/min ·
`telegram:bot` 25/s · `discord:*` from headers, global 45/s · `github:installation` adaptive, content-creating ≤ 1/s ·
`linear:{org}` adaptive · `plane:key` 50/min · `postmark:server` 10/s.

### 10.7 Backpressure

Per instance ≤ 500 pending events; beyond that context events are dropped (counted), instructions are stored, the VM
gets one `backpressure` notice and acks become `ack.queued_busy`. Ingress never refuses a provider while it can persist:
Postgres down → spill to Valkey `gw:spill` (1 h) and answer 200; both down → 503 so providers retry (GitHub gaps are
recovered by the sweeper).

### 10.8 Outage behaviour

| Failure | Behaviour |
|---|---|
| VM unreachable | acknowledge-and-queue: `ack.offline` once per conversation per hour; queued 7 days; needs-a-look after 15 min |
| provider down | retries; acks first; `provider-outage` after 5 min |
| Valkey down | ingress writes Postgres and answers 200; router/egress poll Postgres every 2 s (`FOR UPDATE SKIP LOCKED`); `ever_ops_gw_degraded_mode{component="valkey"} = 1` |
| core API down | approvals/needs-a-look queued in `gw_outbox`; policy uses the cached manifest ≤ 24 h old, older → every outbound action needs approval |
| OpenBao down | cached DEKs ≤ 5 min, then egress pauses (no failures counted) |

### 10.9 Fleet link transport

With `EVER_OPS_GATEWAY_FLEET_LINK_ENABLED` for an instance, its stream travels over the Ever Works Fleet link (a WebSocket,
JSON on channel 0) as request family `ever-ops.gateway` (`gateway.event`, `gateway.ack`, `gateway.action`,
`gateway.action_update`). Envelopes, acks and idempotency are unchanged;
rollback = flip the flag (the VM falls back to the direct stream within one heartbeat). The machine link belongs to
**Ever One's agent runtime**, which does not offer the Fleet link: the direct mTLS stream of §9 is the only transport,
and this one is not built.

---

## 11. Redaction and logging

### 11.1 Secret patterns (inbound before storage/model; outbound before execution)

| Name | Pattern |
|---|---|
| `aws_access_key` | `\b(AKIA\|ASIA)[0-9A-Z]{16}\b` |
| `aws_secret` | `(?i)aws.{0,20}(secret\|key).{0,5}[:=]\s*[A-Za-z0-9/+=]{40}` |
| `github_token` | `\b(ghp\|gho\|ghu\|ghs\|ghr)_[A-Za-z0-9]{36,255}\b`, `\bgithub_pat_[A-Za-z0-9_]{60,255}\b` |
| `slack_token` | `\bxox[abposr]-[A-Za-z0-9-]{10,}\b`, `\bxoxe\.xox[bp]-[A-Za-z0-9-]{10,}\b`, `https://hooks\.slack\.com/services/[A-Z0-9/]+` |
| `stripe` | `\b(sk\|rk)_(live\|test)_[A-Za-z0-9]{16,}\b`, `\bwhsec_[A-Za-z0-9+/=]{20,}\b` |
| `llm_keys` | `\bsk-ant-[A-Za-z0-9_-]{20,}\b`, `\bsk-(proj-)?[A-Za-z0-9_-]{32,}\b`, `\bAIza[0-9A-Za-z_-]{35}\b` |
| `telegram_bot_token` | `\b\d{8,10}:[A-Za-z0-9_-]{35}\b` |
| `discord_token` | `\b[MN][A-Za-z\d]{23,25}\.[\w-]{6}\.[\w-]{27,38}\b` |
| `jwt` | `\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b` |
| `private_key` | `-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]+?-----END [A-Z ]*PRIVATE KEY-----` |
| `url_credentials` | `\b[a-z][a-z0-9+.-]*://[^\s:/@]+:[^\s@/]+@` (userinfo only) |
| `password_assignment` | `(?i)\b(pass(word)?\|pwd\|secret\|token\|api[_-]?key)\s*[:=]\s*["']?[^\s"']{6,}` |
| `our_keys` | `\b(ops_live\|ops_test\|ops_staff\|et_live\|et_test\|ever_live\|ew_live\|ew_int\|plane_api)_[A-Za-z0-9]{16,}\b` (Ever Ops key prefixes per the API spec; the `et_` prefixes cover older keys) |
| `held_secrets` | exact-match set of tokens the gateway holds (Postmark, bot tokens) |
| `high_entropy` | ≥ 32 chars, entropy ≥ 4.0 bits/char, within 20 chars of `key\|token\|secret\|bearer` |

Inbound: replaced by `[REDACTED:<name>]` in stored and delivered text; the original exists only in the encrypted raw
payload (72 h, staff scope `GatewayRawRead`, audited); the agent asks the client to use the portal's secret form.
Outbound: a hit **blocks** the action — never "redact and send". Patterns are a versioned file with a
positive and a near-miss test each, plus a 1,000-message corpus test with zero false positives on ordinary code.

### 11.2 PII

Logs (Loki) and traces carry only allowlisted fields (`event_id`, `action_id`, `instance_id`, `connection_id`,
`provider`, `kind`, `status`, `latency_ms`, `bytes`, `error_code`) — a `tracing` layer drops the rest; never bodies,
addresses, names or file names. Stored payloads keep client content (needed for the work), but e-mail addresses and
phone numbers of `external` actors are masked. Display names live only in `actor_identities`.

### 11.3 Files

Allowlist: text, png/jpeg/gif/webp, pdf, office documents, json/yaml/csv, source code, zip/tar.gz (≤ 2 nesting levels).
Executables/scripts refused by MIME **and** extension (`.exe .dll .so .bat .cmd .ps1 .sh .app .dmg .msi .jar`). ≤ 50 MiB,
ClamAV (`clamd` sidecar, daily signatures) before delivery; hit → refused + needs-a-look. Kept in MinIO
`ever-ops-<env>-gateway-files` 30 days.

### 11.4 SSRF

Fixed provider hosts only, except self-hosted Plane/GitLab/Jira: HTTPS, public IPs re-checked at connect, no redirects,
15 s timeout, 10 MiB response cap.

### 11.5 Retention

Raw payloads (encrypted) 72 h · normalised redacted events 90 days of content, then ids/kinds for 13 months · actions
and results for the engagement + its retention window (a per-engagement client setting, **7–180 days, default 30**,
read from `engagements.retention_days`) · approvals and waiver acceptances 7 years (core) · work diary entries (titles,
links, ≤ 280-char excerpts; core) for the engagement + its retention window, included in the verified export taken
before the agent machine is destroyed (export-before-destroy, security spec) and offered to the client at offboarding · files 30 days (MinIO)
· logs / metrics / traces 30 / 30 / 7 days, no content. **Work diary vs transient:** only what the client would
recognise as work output (messages the agent sent, PRs, comments, state changes, operator notes) enters the diary;
inbound chatter, acks, retries and raw payloads are transient.

---

## 12. Observability

**Metrics (prefix `ever_ops_gw_`, names in the observability-spec registry):** `inbound_requests_total{provider,result}`, `inbound_ack_seconds`, `events_total{provider,kind,trust}`,
`event_delivery_seconds`, `instant_ack_seconds`, `actions_total{provider,kind,status}`, `action_exec_seconds`,
`approvals_pending{approver_role}`, `approval_wait_seconds{approver_role,gate_mode}`,
`gated_actions_total{gate_mode,outcome=approved|trusted|ungated|rejected|expired}`, `deploys_total{outcome}`,
`acks_total{template}` (incl. `ack.scheduled`, `ack.hours_exhausted`), `stream_lag_seconds{stream}`, `dlq_depth{direction}`,
`provider_429_total`, `provider_errors_total{provider,code}`, `connections{provider,status}`, `token_refresh_total`,
`redactions_total{direction,pattern}`, `blocked_actions_total{reason}`, `discord_gateway_connected{bot}`,
`discord_identify_used{bot}`, `github_redelivered_total`, `degraded_mode{component}`. Per-provider (agency) views:
`events_delivered_total{provider_id}`, `actions_total` and `approvals_pending` also carry `provider_id` (bounded: one
value per provider on Ever Ops), `provider_frozen{provider_id}`, `apps{identity_mode,status}`. Provider dashboards in
the provider console are generated from these series filtered to the viewer's `provider_id`; Grafana itself is Ever Ops
staff only.

**Traces (OpenTelemetry, W3C context):** `hook.receive → hook.verify → event.normalise → event.persist → event.route →
instance.deliver`; `action.receive → action.policy → approval.wait (link) → action.execute → provider.call`. `trace_id`
is stored on events/actions so the console links to it.

**Alerts (PrometheusRule `ever-ops-gateway`, the shared Alertmanager with `notify` label):**

| Alert | Condition | For | Severity |
|---|---|---|---|
| `GatewayAckSlow` | p95 `inbound_ack_seconds` > 2 | 5m | critical |
| `GatewayVerifyFailuresHigh` | verify_failed > 0.2/s | 10m | warn |
| `GatewayInstantAckSlow` | p95 `instant_ack_seconds` > 5 | 10m | warn |
| `GatewayStreamLag` | `stream_lag_seconds` > 30 | 5m | critical |
| `GatewayDLQGrowing` | `dlq_depth` +10 in 30m | — | warn |
| `GatewayApprovalsStale` | oldest pending > 4 h | 15m | warn |
| `GatewayProvider429` | 429 > 0.5/s | 10m | warn |
| `GatewayConnectionsReauth` | `connections{status="needs_reauth"}` > 0 | 30m | warn |
| `GatewayDiscordDisconnected` | `discord_gateway_connected` == 0 | 5m | critical |
| `GatewayDegraded` | `degraded_mode` == 1 | 5m | critical |
| `GatewaySecretBlocked` | any `blocked_actions_total{reason="secret"}` increase | — | critical |
| `GatewayDown` | ingress `up` < 2 | 2m | critical |
| `GatewayProviderFrozenQueue` | queued instructions for a frozen provider (agency) > 0 | 1h | warn |
| `GatewayBrandedAppDrift` | any `branded-app-permission-drift` item open | — | critical |

Uptime Kuma checks `https://ops-hooks.ever.co/healthz`. The alert rules and the Grafana dashboard are not in this
repository.

---

## 13. Connection onboarding (`ops-app.ever.co`) and revocation

Only customer-portal `owner`s manage connections. Flows use the signed single-use `state` (§6.1, here
`{org_id, user_id, provider, app_key, engagement_id?, nonce, exp}`); callbacks land on the gateway and redirect to
`https://ops-app.ever.co/connections/{id}?result=…`; the portal polls until `active` and shows the checklist. The wizard is
opened per engagement: it offers the identity mode of that engagement's provider (shared app, or that provider's
branded app) and, for a team engagement, binds every agent member in one pass. Provider staff never manage customer
connections; they see the checklist state of connections that route to their instances. A provider's own
`provider_internal` connection (§8.4) is managed in the provider console by a provider admin.

| Provider | Flow | Verification (all pass → `active`) | Revocation at offboarding |
|---|---|---|---|
| Slack | Add to Slack → consent → pick channels + instance → invite `@Ever Agents` | scopes complete; `auth.test`; bot in each channel; intro posted; operator invited or shown as to-do | `auth.revoke` (uninstalls) |
| Telegram | pick agent → `startgroup` deep link / QR → bind | `getChat`; bot member/admin; privacy state shown; intro posted; ≥ 1 member linked | `leaveChat` (bot is shared) |
| Discord | install link → `guild_id` → pick channels | bot in guild; effective permissions per channel; intro posted | `DELETE /users/@me/guilds/{guild}` |
| GitHub | install `<agent-slug>-ever` → choose repos → confirm for the instance; optionally (customer `owner` only) enable "agent may deploy to <environment>" per repo and environment (default off) | not suspended; permissions match §6.6; repos listable; a read token mints; `ping` received; each enabled environment exists in the repo | `DELETE /app/installations/{id}`; deploy enablements cleared |
| Linear | Connect (`actor=app`) → pick teams → state map | `viewer`/`organization` query; app assignable in each team; install webhook received | `POST https://api.linear.app/oauth/revoke` |
| Plane | guided member + token → paste token, slug (+ base URL) → copy our webhook URL, paste secret back | projects listable; first webhook signature verified | delete our copy; show the client how to delete token + member |
| E-mail | alias created automatically; optional company domain verification (`TXT ever-ops-verify=<token>`) | test mail from the portal arrives routed | alias disabled (fixed bounce text) |
| Ever Works | via the enable flow (companion §3) | — | delete our webhooks; EW revokes the key |

Every revocation is verified (an authenticated call then fails with 401/404) and audited (`gateway.connection.revoked`).
Partial failure leaves `revoking` + needs-a-look. Rows stay until the retention window ends.

**Engagement end vs connection end.** In shared mode a connection can outlive one engagement: ending an engagement
disables its routes and posts the farewell; the connection is revoked only when no active engagement of that
customer still routes through it. **Provider offboarding** (§0A.2 rule 7): all of the provider's routes are disabled,
its branded connections are revoked as above at every customer, customers are told which identities will leave and
when, and its shared-mode identities are retired.

---

## 14. Internal API (core ↔ gateway)

`POST /v1/internal/connections/{provider}/start` (authorize URL with `state`) · `GET|DELETE /v1/internal/connections/{id}` ·
`PUT /v1/internal/routes` · `POST /v1/internal/actions` (operator post-as-agent, `system.disclose`, daily report) ·
`POST /v1/internal/approvals/{id}/decide {decision, final_payload?, reason?, decided_by, via}` ·
`POST /v1/internal/replay` · `GET /v1/internal/health` ·
`POST|DELETE /v1/internal/providers/{provider_id}/freeze {mode: freeze|isolate, reason, incident_id?}` (per-provider
(agency) kill switch; engaging is one Ever Ops staff member with step-up, releasing needs two — security spec §7.4.3) ·
`POST /v1/internal/provider-apps` (register a provider-branded app after the checklist; body names the KV path, never
the secret) · `POST /v1/internal/providers/{provider_id}/offboard` (disables routes, schedules revocations, §13).
Every internal call carries the acting principal and its `provider_id` (null for Ever Ops staff); the gateway rejects a
provider-scoped principal acting on another provider's resources. The core's `/v1/client/*`, `/v1/provider/*` and
`/v1/staff/*` routes are their only public face.

---

## 15. Tests and acceptance

**Unit/property:** signature verifiers with official vectors + tampered-body and stale-timestamp negatives; golden
`Event` JSON per kind per provider; a test that every `ActionOp` maps to exactly one agent-repo §3.5 kind and that no
other kind string exists anywhere in the gateway; table-driven policy gate over every `ActionOp` × policy × override ×
agent kind (operated / automated) × gate mode (`buyer_approves` / `provider_decides` / `no_gate`) × waiver state (current /
missing / outdated version), including property tests that (a) no configuration executes `pr.merge` without a customer
owner's approval of that PR, or `deploy.production` without either that approval or (automated agent, `no_gate`) a
current standing deploy consent for that environment — and never to a non-enabled environment, (b) no configuration lets
an operated agent's gated action skip its operator, and no standing consent ever applies to an operated agent,
(c) `provider_decides` / `no_gate` without a current waiver behave exactly like `buyer_approves`, (d) a trusted kind can
never be `deploy.*` or `pr.merge`, (e) an approval left undecided expires at 24 h; template tests that every buyer-facing string (`disclose.intro` in all variants,
acks, PR/e-mail footers, app and bot names in the manifests) contains "via Ever" / "· Ever" and never the string
"Ever Ops", and that `ack.hours_exhausted` links the Ever Now `profile_url` and never an Ever Ops payment page;
redaction positives/negatives + corpus; §7.4 fan-out table; idempotency under 3 concurrent duplicate deliveries.

**Contract fixtures:** `crates/plugins/connector-*/tests/fixtures/<provider>/<kind>.{http,json}` recorded from sandboxes
(tokens replaced, re-signed with test secrets); outbound asserted against `wiremock` replays incl. 429/`Retry-After`, 5xx,
timeouts. Nightly `gateway-contract-live` (stage) runs a small live suite and fails on shape drift. Sandboxes: Slack dev
workspaces ×2; Telegram dev bots + group + forum; Discord "Ever Agents Dev" server; GitHub org `ever-agents-sandbox` with
`jolt-crane-ever-dev`; Linear dev workspace; Plane cloud + self-hosted Plane in `ever-ops-dev`; Postmark dev server on
`ops-agents-dev.ever.co`.

**E2E with a fake instance** (`crates/gateway/tests/e2e/`: testcontainers Postgres + Valkey, all roles in one process, a
Rust fake VM with a test-CA cert, wiremock providers), one test each: (1) Slack mention → ack ≤ 2 s → `chat.reply` in
thread with agent name/icon; (2) same Slack event 3× → one task, one ack; (3) Linear assignment → `thought` → started →
comment; (4) review requested → draft PR → `mark_ready` approved with edits → executed, audit has both hashes;
(5) approval expiry → never executed, escalations at 50/90 %; (6) VM offline → `ack.offline` → reconnect `after=` → all
delivered in order; (7) Valkey killed → 200s continue, degraded = 1, nothing lost; (8) action with a GitHub token →
blocked, nothing sent; (9) unknown e-mail sender quarantined, verified domain routed; (10) revocation per provider →
revoke called, later actions blocked; (11) Telegram group without bind token → refusal + `leaveChat`; (12) two instances
of one agent in one channel → thread-ownership routing; **(13)** two providers' agents in one shared-app Slack channel →
each delivery and action carries the right `provider_id`, provider A's operator console and provider-scoped API never
return provider B's events, actions, approvals or needs-a-look items (RLS test as a provider principal); **(14)** a
provider-branded Slack app and the shared app in the same workspace → events verified with the right secret per
`app_key`, a delivery signed with the other app's secret is rejected; **(15)** team engagement: "@Jigsaw Squad …" → dispatch
member acks with the team tag, a named member is addressed directly, all members' actions carry `team_id`;
**(16)** per-provider freeze → that provider's actions blocked within 10 s on every connection, other providers in the
same channel unaffected; release needs two people; **(17)** gate modes for an automated agent: `buyer_approves` →
`email.send` waits for the customer; `provider_decides` with a current waiver → a trusted `tracker.transition` executes
(audited `trusted`), an untrusted `email.send` waits for the customer; `no_gate` → `email.send` executes (audited
`ungated`); switching the waiver text version → the next action is gated again until re-accepted; **(18)** deploys:
`deploy.production` to a non-enabled environment → blocked; enabled → operated agent: operator review then customer owner
approval → one GitHub Deployment of the approved sha, `deployment_status` posted in the thread; an automated agent
under `no_gate` without the standing deploy consent still waits for the customer owner, with the consent for that environment it
deploys without a per-deploy approval (audited, announced in the thread), and withdrawing the opt-in gates the next
deploy again; an automated agent's budget-extension request reaches the provider's admins, never the customer;
**(19)** an instruction to an operated agent whose engagement starts
tomorrow → `ack.scheduled` with the start time, delivered at the slot start; an automated agent answers at once;
**(20)** hours used up on an Ever Now-linked engagement → `ack.hours_exhausted` with the Ever Now profile URL; on a
direct engagement → the "contact {provider_name}" variant.

**Acceptance (stage, then prod):**

1. Each enabled provider passes its §13 checklist from a real sandbox install via the portal.
2. At 50 events/s sustained (k6 with fixtures): p95 webhook ack < 500 ms, instant ack < 2 s, receipt → VM < 1 s.
3. Chaos run (Valkey restart, pod kills, CNPG switchover **on a test environment only**): every event delivered exactly once per
   instance (by id) and in per-conversation order.
4. No secret or message body in Loki, traces or metrics during the e2e suite (canary-secret log scan).
5. No configuration executes a gated action of an operated agent without its operator, a merge without the customer
   owner, a deploy without the customer owner's approval or (automated, `no_gate`) recorded standing deploy consent, or an
   automated agent's gated action outside its engagement's gate mode and current waiver.
6. The disclosure intro is posted in every new conversation on every chat provider, and names the platform "via Ever".
7. Revocation removes access at every provider (verified failing call) and is audited.
8. Dashboards and all §12 alerts are in Git and fire in a staged test.
9. Someone other than the author can follow the Telegram, Discord and GitHub app runbooks — Ever Ops
   staff for a shared identity, a provider's staff for a provider-branded identity.
10. E2E tests (13)–(20) pass; a provider principal cannot read another provider's gateway rows (RLS proof with a
    known-dirty control: the same query as Ever Ops staff does return the other provider's rows).
