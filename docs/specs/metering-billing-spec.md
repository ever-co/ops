# Ever Ops metering and billing — build specification

> **The boundary: Ever Now is the commerce master, Ever Ops the operations master.** Metering
> is **Ever Ops**'s (repo `ever-co/ops`; hosts `ops-app.ever.co` / `ops-admin.ever.co`) for every
> provider; **Ever Ops has no checkout, no invoices to buyers, no price lists and no fee engine**. This spec covers:
>
> - **Metering** — meter events from **Ever One's agent runtime** → working intervals → billable minutes, **6-minute
>   increments, nearest (half-up), per instance per day** (§4); **team metering** in the two billing
>   modes, which are Ever Now listing attributes mirrored into Ever Ops (§4A); **human time logs** (§4B); the work
>   diary links.
> - **Hour grants and balances** — purchases **arrive from Ever Now webhooks** (`time.slot_won`) as mirrors of Ever Now's minute pools, settled per usage report,
>   **prepaid balances** at the price actually paid (§8, §11.1); **trial grants** come from Ever Now **trial slots**
>   (the $9 verification fee goes to the provider with no platform fees, after seller approval; scheduled at the next
>   free operator slot for human-operated agents and teams, instant for automated agents; §9); staff credits; direct
>   engagements meter without a balance.
> - **Usage reports out** — one report per engagement per day to Ever Now's usage-report API (§10.2); **late events**
>   (closed-day corrections, the golden rows G11 / G16 / G20) become **adjustment reports** — new versions of the same
>   day — that Ever Now applies.
> - **Money-back** — unused hours of the first block, **executed in Ever Now**; Ever Ops reports the used minutes and
>   revokes what Ever Now refunded (§8.3).
> - **Provider payout statements** — Ever Now pays Ever Ops (seller of record for Ever Ops profiles) net of its 5 % + 10 %; Ever
>   Ops accrues the provider's share of consumed minutes, adds trial verification fees in full, deducts **Ever One usage
>   at cost** and pays by Stripe Connect (§11A, §13.6).
> - **Direct and self-hosted** — direct engagements (a provider invites its own client, e.g. an Upwork client)
>   and a **self-hosted Ever Ops** carry **metering + statements only, no money** (§11.4, §11.5); a self-hosted instance
>   listing on Ever Now has its workspace owner paid by Ever Now directly; whoever wants selling and payments
>   while self-hosting self-hosts Ever Now too.

*Companion of [`data-model.md`](data-model.md), which holds the DDL of every table named here.*

> **What is built.** Meter ingest: `POST /v1/instance/meter-events` stores the runtime's events append-only and
> idempotently, records anomalies and marks the instance for the fold (§4.1, §4.2). An Ever Now sale becomes an
> `ever_now_slot` pool on its engagement ([`now-sync-spec.md`](now-sync-spec.md)). Human time logs (§4B): create, edit,
> approve, dispute, approval after 72 hours without an answer. The API reads hours, balances, the provider's ledger
> balance and payout statements. The ledger tables, their hash chain and their invariants are database constraints in
> migration `20261101000400_core_ledger.sql` (§6). **Not built:** the fold into working intervals and billable minutes
> (§4.5–§4.10), team metering (§4A), pool consumption, caps and suspension for balance (§5.2–§5.5), any writer of ledger
> entries and the Rust ledger crate, the reconciliation job (§6.7), trial grants (§9), usage reports to Ever Now and usage
> statements (§10), money-back and expiry (§8.3, §8.4), payout runs and Stripe Connect (§11A), the Gauzy sync (§12), the
> reports of §13, the jobs of §16 and the test suites of §17.1, §17.2 and §17.4.

Read first: [`../architecture.md`](../architecture.md) §4.4 (instance states), §7 (metering), §10 (tables), §11
(APIs), [`../onboarding.md`](../onboarding.md) (the doors), [`integrations-spec.md`](integrations-spec.md) (Ever Now
events and the usage-report contract) and [`teams-spec.md`](teams-spec.md) §3 (team-hour). Inference costs: Ever
One's inference gateway spec.

**Terms used below.** "client" = customer (an organization of buyers); "the provider" = the seller of the
engagement; "instance agent" = Ever One's **agent runtime**; "invoice" to a customer = **usage statement** (§10.4)
or, towards Ever Now, **usage report** (§10.2); "door" = **channel** (`ever_now`, `ever_works`, `direct`).

---

## 0. Assumptions (taken as true; each can be overruled without redesign)

| # | Assumption | Source / why |
|---|---|---|
| A1 | Sample Agency's listed rates are $19/$29/$39 only (specialists sit at a tier; examples — prices are Ever Now's); a trial is ≤ 240 minutes, one per company per provider, **every tier and teams**, an Ever Now trial slot gated by application, seller approval and a non-refundable $9 verification fee that goes to the provider with no platform fees; the Gauzy connector lives in Ever Now and Ever Ops feeds it; the increment is 6 minutes, nearest, per instance per day; operated agents and teams start at the next free operator slot, automated agents instantly; block discounts are the provider's, set in Ever Now. | product rules |
| A2 | Every **listed** price is a whole number of US dollars per hour (an Ever Now listing rule), so one 6-minute increment at a listed price is an integer number of cents. A **purchase** may carry a provider block discount, so its price per minute need not be whole cents; consumed minutes of a purchase are therefore valued by **cumulative apportionment** of the purchase's gross (§5.2), which keeps every amount an integer and makes the values of a pool sum exactly to its gross. | Ever Now listing rules |
| A3 | Ever Ops's Postgres ledger is the **system of record for billable minutes and the provider-side money** (Ever Now imports, provider payables, holdbacks, payouts, Ever One recharges), for every provider. **Ever Now** is the system of record for **buyer money** (charges, fees, refunds, receipts). Gauzy is a provider system fed by **Ever Now's** connector (Ever Ops pushes only for direct engagements, §12). Stripe is the system of record for **Connect transfers** to providers. No fact is mastered in two places. | Now-vs-Ops boundary; Ever Now rule "the browser never states a money fact" |
| A4 | The Ever Now ledger crate (`crates/ledger` in `ever-co/now`, with its ledger migrations) is **shared** as a dependency with Ever Ops's extensions (one extra unit `MIN` (minutes, exponent 0) in `ever_now_core::money::Currency`, one extra account kind `memo`, one extra dimension column `provider_id` (nullable, indexed) on `ledger_entry`) behind a feature flag or a thin wrapper. Everything else (append-only triggers, deferred balance check, single-currency-per-entry, hash chain, `(kind, reference)` idempotency claims, `platform_entity` + `rail` dimensions) is kept verbatim. As built, nothing is shared: migration `20261101000400_core_ledger.sql` implements these invariants and extensions as database constraints, and Ever Ops's `crates/ledger` holds no code. | Ever Now ledger |
| A5 | The **seller of record** for Ever Now sales of the hosted Ever Ops's profiles, and the payer of provider payouts, is **Ever Co. LTD**, entity key `ever-co` (`EVER_OPS_PLATFORM_ENTITY=ever-co`): Ever Ops is its own Stripe Connect platform for provider payouts and holds **one connected account on Ever Now's platform** to receive settlements (two Stripe objects, one legal entity). Changing it is a config change because every ledger entry stores the entity; entries never change entity retroactively. Ever Ops is never a merchant of record towards buyers. | configuration |
| A6 | Currency of every amount Ever Ops records is **USD**, as Ever Now sends it. EUR is display-only (§7.3). Provider payouts are in USD to the provider's Stripe Connect account (the provider's own bank conversion is theirs). | §7.3 |
| A7 | The **Ever One agent runtime** (the binary on each machine, Ever One's instance agent spec) is the only producer of meter events and holds an mTLS identity per instance; Ever Ops hosts the ingestion endpoint (Runtime API, Ever One README §2). | architecture, Ever One contract |
| A8 | Paid minutes come only from **Ever Now purchases** (pre-paid; Ever Now then pays Ever Ops as seller of record, §11.1) and **Ever Works** (post-paid through Ever Works' own billing, settled with Ever Ops, §11.2). **Direct engagements** have no paid minutes inside Ever Ops: their minutes are metered and reported on statements only (§11.4). | Now-vs-Ops boundary |
| A9 | The worker is the only process that calls Ever Now's APIs, Stripe (Connect), Gauzy or Ever Works and the only process that posts ledger entries for metering and payouts; the API posts ledger entries only inside verified webhook handlers (Ever Now purchases, refunds, disputes and payouts; Stripe Connect transfers) (Ever Now `crates/worker/src/rail.rs` rule). | Ever Now worker rule |
| A10 | Times are stored as `timestamptz` (UTC). Every organization has one **billing time zone** (`billing_profiles.billing_tz`, default `UTC`) that defines its billing day and billing week. | this spec §4.6 |
| A11 | **Multi-provider.** Every engagement links one customer to one provider; pools, usage reports and ledger entries that concern an engagement carry its `provider_id`. A customer with engagements with two providers has two sets of pools (purchases are per customer **per provider**) and receives usage statements grouped per provider. | [`../README.md`](../README.md) §3 |
| A12 | **No Ever Ops fee.** The only platform take is **Ever Now's 5 % buyer + 10 % seller fee, charged once by Ever Now**. Every Ever Now purchase webhook carries the purchase's gross, Ever Now's buyer and seller fee amounts and the net Ever Now remits; Ever Ops stores Ever Now's seller fee on the pool (`channel_fee_minor`) and passes it through in the split (§6.2) so the provider bears it. Trial verification fees carry no fee. Direct engagements carry none. Ever One usage is recharged at cost (§11A.5). Ever Ops has **no fee schedule**. | Now-vs-Ops boundary |
| A13 | **Money movement to providers** uses **Stripe Connect** on Ever Ops's platform account — transfers only, no charges: each provider with Ever Now or Ever Works sales has one connected account (Express or Standard). **Ever Now pays Ever Ops** as seller of record for every Ever Ops profile of the hosted instance: the profile's account sits in the provider's **seller workspace** on Ever Now, created and managed by Ever Ops through the seller-workspace API, with Ever Ops's connected account on Ever Now's platform as payout destination (one account, `EVER_OPS_EVER_NOW_PAYOUT_ACCOUNT = shared`). A **self-hosted** Ever Ops uses the same API with its own credentials, and Ever Now pays that workspace's owner directly (§11.5). | Stripe Connect; Ever Now `payments-stripe` crate |
| A14 | **Money mode.** `EVER_OPS_MONEY_MODE ∈ {hosted, statements_only}`. The hosted Ever Ops runs `hosted`. A self-hosted instance runs `statements_only`: pools, MIN entries, usage reports and statements as usual; purchase values are kept on the pool and shown on statements, but no `rail:funds` entries, no Stripe and no payout run (§11.5). | self-hosting (§11.5) |

---

## 1. Definitions

| Term | Definition (normative) |
|---|---|
| **Working second** | A second of wall-clock time during which an agent instance is in meter state `working` **and** is not covered by a non-billable incident window (§4.7). `working` means the harness is executing a turn or a tool call for a task (architecture §4.4). An idle harness that is blocked on CI, a reviewer, the client or the operator is `waiting`, never `working`. |
| **Working minute** | 60 working seconds. Used for display only; metering works on seconds until rounding. |
| **Increment** | The metering quantum: **6 minutes = 0.1 hour**. Constant `INCREMENT_SECONDS = 360`. |
| **Billing day** | `[local midnight, next local midnight)` in the organization's billing time zone. Has 23, 24 or 25 hours across DST changes. |
| **Billable minutes** | Working seconds of one instance in one billing day, rounded to the nearest increment (§4.8). Always a multiple of 6. Allocated to the day's UTC hour buckets by cumulative rounding, so each hour bucket also holds a multiple of 6 and the buckets sum to the day total. |
| **Purchase** | A prepaid purchase made on **Ever Now** for one profile — the next slot, an hour block of the size and discount the provider listed, a won auction or a trial — a `time.slot_won` (`sale_type`) whose **minute pool belongs to Ever Now** (`slot_id`, `pool_minutes`, `expires_at`); Ever Ops mirrors it as one entitlement pool at the **price actually paid** (§8.1). Ever Ops never sells one. |
| **Entitlement pool** ("pool") | A quantity of minutes a customer may consume, with a kind (`trial`, `ever_now_slot`, `staff_credit`, `everworks_postpaid`, `direct`), a scope (organization, engagement or instance), the subject it covers, a validity window and a value rule (§5.1). Every billable minute is drawn from exactly one pool. |
| **Entitlement** | The set of pools usable by one instance at one moment, in consumption order (§5.2). |
| **Cap** | A customer-set ceiling on billable minutes per billing day or billing week, per organization or per instance (§5.4). Reaching a cap suspends the instance until the next period. |
| **Trial grant** | A pool of kind `trial`: 240 minutes, **any tier — Engineer, Senior, Lead — or the team** (a team's 240 minutes are the team pool), one per company per provider, value 0, mirrored when Ever Now reports a **paid trial sale** (`time.slot_won`, `sale_type = trial`, after `trial.approved`) (or granted by the provider on a direct engagement, without money), starting at the scheduled operator slot and expiring **30 days from the scheduled start** (§9). |
| **Overage** | Billable minutes that found no eligible pool. Arise only in the seconds between exhaustion and suspension. Never charged; recorded and written off (§5.6). |
| **Suspension** | Instance state `suspended` (architecture §4.4) entered because of balance exhausted, cap reached, a channel hold (`payment_overdue`) or a staff action. Metering stops at the suspension timestamp; the machine is powered off after a checkpoint (§5.5). |
| **Day close** | The moment a billing day of one instance becomes final for ledger purposes: `local midnight + 2 h` (`DAY_CLOSE_GRACE`). Later changes are **adjustments** (§4.10) and are sent to Ever Now as new usage-report versions (§10.2). |
| **Post-paid minutes** | Minutes drawn from an `everworks_postpaid` pool: delivered first, billed later by Ever Works. |
| **Mirrored price** | The listing price of the linked Ever Now profile, read-only in Ever Ops (§7.1). Used for display and for Ever Works usage; the value of consumed **purchased** minutes is always the pool's purchase price (§5.2). |
| **Provider** | An agency listed on Ever Ops (supply side); owns agent definitions, teams and operators and the links to its Ever Now profiles; receives payouts. The examples use Sample Agency, a made-up agency. |
| **Channel** | Where the customer paid: **`ever_now`** (Ever Now's checkout; Ever Now pays Ever Ops), **`ever_works`** (Ever Works billing), or **`direct`** (the provider bills its own client outside Ever Ops — e.g. an Upwork client — and Ever Ops only meters). Stored as `engagements.channel`; every `usage.split` stores the pool kind it consumed (`ledger_entry.door` keeps its column name) because the money treatment depends on it. |
| **Gross value** | Consumed minutes valued at the purchase price (Ever Now pools) or the mirrored price (Ever Works), before any split. Posted to the pass-through account `rev:provider_services:<provider>:…` and split the same day (§6.3 `usage.split`). |
| **Channel fee** | The seller fee the selling channel retained before paying Ever Ops — Ever Now's 10 % (the amount Ever Now reported on the purchase), or Ever Works' share under the partner terms — passed through in the split so the provider bears it (`exp:channel_fee:ever`, `exp:channel_fee:everworks`). Ever Ops itself takes no fee. |
| **Buyer fee** | Ever Now's 5 % on top of the price, paid by the buyer to Ever Now. It never enters Ever Ops's books. |
| **Provider payable** | Gross value − channel fee + trial verification fees, owed by Ever Ops to the provider (`provider:payable:<provider>`), less Ever One usage at cost, paid out by the payout run (§11A) after the holdback. |
| **Holdback** | The part of a provider's payable withheld for disputes and clawbacks (`provider:holdback:<provider>`), released after `HOLDBACK_DAYS` (§11A.3). |
| **Team-hour / team-minute** | The metered unit of a team engagement in mode **`team_rate`** ("Billed as a team"): the **union** of the agent members' working time and the lead's team time in one billing day, **rounded to the nearest 6 minutes** (teams-spec §3), valued at the team rate (§4A). In mode **`per_member`** ("Billed per member") there is no team-hour: each member's own billable minutes are valued at its own rate (§4A). |
| **Human engagement** | An engagement with `kind = human`: a provider's human operated alone, no machines; metered from approved **human time entries** (§4B). |
| **Usage report** | What Ever Ops sends Ever Now's usage-report API for each engagement and billing day: used minutes, the Ever Now slots (`slot_id`) whose pools they were drawn from, expired and revoked minutes, and a version (§10.2); Ever Now settles each accepted final report. |
| **Payout statement** | The per-provider, per-period statement of accrued payables, Ever One usage, holdbacks, clawbacks and the transfer (§13.6). |

---

## 2. Constants and configuration

All constants live in `crates/domain/meter/src/config.rs` and `crates/domain/ledger/src/billing_config.rs` as
`pub const`, except where marked *env* (read once at boot with the Ever `from_env()` pattern; a malformed value fails the
boot).

| Name | Value | Kind |
|---|---|---|
| `INCREMENT_SECONDS` | 360 | const |
| `ROUNDING_MODE` | `NearestHalfUp` (§4.8) | const (confirmed) |
| `HEARTBEAT_SECONDS` | 60 | const; the instance agent sends a heartbeat every 60 s while `working` or `waiting` |
| `HEARTBEAT_LOSS_SECONDS` | 180 | const; three missed heartbeats close a `working` interval (§4.5) |
| `CLOCK_SKEW_ALARM_SECONDS` | 30 | const |
| `DAY_CLOSE_GRACE` | 2 h | const |
| `SPOOL_MAX_AGE` | 7 days | const; the instance agent keeps unacknowledged events on disk this long |
| `CAP_WARN_SECONDS` | 360 | const; one increment before a cap |
| `TRIAL_MINUTES` | 240 | const |
| `TRIAL_VALIDITY` | 30 days from the **scheduled** start — mirrored from Ever Now's `expires_at` (Ever Now's `EVER_TRIAL_VALIDITY_DAYS`); Ever Ops never defines a purchase validity of its own (block validity is per listing) | mirrored |
| `DISPUTE_WINDOW_DAYS` | 14 days after the billing day closes or after the usage statement is issued, whichever is later (disputes of metered hours, §15.3) | const |
| `USAGE_REPORT_DELAY` | 15 min after the engagement's day close (all member instances closed) | const |
| `USAGE_REPORT_PROVISIONAL_EVERY` | 60 min (provisional reports of the open day, for Ever Now's live balance) | const |
| `EVER_NOW_SWEEP_EVERY` | 15 min (orders, refunds and payouts read back from Ever Now's API when a webhook is missed) | const |
| `PRICE_MIRROR_MAX_AGE` | 24 h; an older mirror row is shown as "price as of <date>" and refreshed | const |
| `EVER_OPS_MONEY_MODE` | `hosted` (Ever Co. LTD's instance) or `statements_only` (every self-hosted instance) | env (A14) |
| `EVER_OPS_PLATFORM_ENTITY` | `ever-co` | env (A5) |
| `EVER_OPS_EVER_NOW_API_URL`, `EVER_OPS_EVER_NOW_WORKSPACE_*` | the Ever Now instance and the seller-workspace credentials (hosted or self-hosted Ever Now; a self-hosted Ever Ops brings its own) | env, secrets in OpenBao |
| Gauzy connector settings | per **provider** and environment, in `provider_integrations` + the secret store — used only for direct engagements (§12) | dev/stage point at Gauzy **stage**, only prod points at `api.gauzy.co` (§12.8) |
| `EVER_OPS_STRIPE_*`, `EVER_OPS_STRIPE_LIVE_MODE_ACK` | per environment, **Connect only** (Ever Now `payments-stripe/src/config.rs`, `mode.rs`); one Stripe platform account with Connect enabled; unused in `statements_only` | env |
| `PAYOUT_SCHEDULE` | **monthly**: run on the 15th (`PAYOUT_DAY = 15`, 06:00 UTC) for every billing day closed in the previous calendar month ("monthly, net 15") | config constant, the same for every provider, staff-editable in admin with an audit row |
| `PAYOUT_MIN_MINOR` | 5 000 ($50); smaller balances roll to the next run | const |
| `HOLDBACK_BPS` / `HOLDBACK_DAYS` | 1000 (10 %) / 60 days rolling — **identical for every provider, Sample Agency included** (a risk setting, not a fee) | one config constant, staff-editable with an audit row |
| `NEGATIVE_BALANCE_INVOICE_DAYS` | 60 — a provider balance below zero for 60 days is invoiced to the provider at cost | const |
| `teams.billing_mode` | **per team**, mirrored from the team's Ever Now listing: `per_member` ("Billed per member") or `team_rate` ("Billed as a team"); `team_rate` uses the union rule — the members' activity per day, rounded to the nearest 6 minutes (§4A); a mode change on Ever Now applies from the next billing day | mirrored listing attribute |

---

## 3. Pipeline overview

```
instance agent (VM)                       API (/v1/instance/*, mTLS)             worker (jobs)                          ledger / exports
───────────────────                       ──────────────────────────             ─────────────                          ────────────────
state change / 60 s heartbeat  ──batch──► validate → meter_events (append) ──►  meter.fold (per instance, ~1/min)  ──► working_intervals
local spool (7 days, acked by seq)        dedupe, anchor clock, mark dirty       meter.rollup (dirty hours)          ──► billable_minutes (versioned)
                                                                                  entitlement.allocate (provisional) ──► pool_consumptions (provisional)
                                                                                  caps/balance checks ──► suspend/notify ("Buy more hours on Ever Now")
                                                                                  team.rollup (team engagements)     ──► team_billable_minutes (§4A)
                                                                                  human.rollup (human engagements)   ──► human_billable_minutes (§4B)
                                                                                  billing.day_close (local 02:00)    ──► pool_consumptions (posted) + ledger entries
                                                                                                                         + usage.split (channel fee / provider payable)
                                                                                  meter.adjust (late data on closed days) ──► delta entries
                                                                                  usage.report (after day close; hourly provisional) ──► Ever Now usage-report API (§10.2)
                                                                                  statement.weekly (Mon 06:00 local) ──► customer usage statements (§10.4)
                                                                                  everworks.usage_push (hourly)      ──► Ever Works usage API
                                                                                  timesheets.sync_gauzy (direct engagements only) ──► the provider's Gauzy time logs
                                                                                  billing.platform_usage_recharge (monthly) ──► Ever One usage at cost (§11A.5)
                                                                                  payouts.run (monthly, 15th)        ──► Stripe Connect transfers + payout statements (§11A)
                                                                                  reconcile.nightly (03:30 UTC)      ──► reconciliation_runs
Ever Now webhooks (time.slot_won, time.slot_started/ended/cancelled, money.refund_*, escrow.*, trial.*, payout.paid) ──► API inbox ──► pools / ledger (§8, §11.1)
```

Upstream of the API sits **Ever One**: its agent runtime posts meter events; its inference gateway and provisioning cost
report feed the cost side of §13 and the at-cost usage recharge of §11A.5. Human engagements have no runtime: their
input is human time entries (§4B). **Ever Now** is upstream for purchases, trial grants, refunds and remittances, and
downstream for usage reports.

Each worker job uses the Ever Now queue (`crates/db/src/outbox.rs`: `enqueue_job`, `enqueue_job_once` with `dedupe_key`,
`claim_job` with `FOR UPDATE SKIP LOCKED`, `complete_job` in the same transaction as the job's effects, `park_job` on
permanent failure, `release_job_with_backoff` on retry). Recurring jobs are "due-dated jobs that re-enqueue their next
run in their own transaction" (Ever Now has no cron library) with
`dedupe_key = '<kind>:<period key>'`.

---

## 4. Meter pipeline

### 4.1 Meter event schema (`ever.meter.v1`)

Sent by the Ever One agent runtime as JSON, in batches, over mTLS. The schema id is `ever.meter.v1`; the API also
accepts `ever-tech.meter.v1` as an exact alias (same fields, same rules) for runtime releases that emit the older id. The event never names a provider, engagement or team: the API derives them from
the instance (A11), so a runtime can never bill one provider's time to another.

```json
{
  "schema": "ever-tech.meter.v1",
  "event_id": "01JBX5Q3M8W1Z9N4H7T2C6K0PA",
  "instance_id": "0192f3a4-5b6c-7d8e-9f01-23456789abcd",
  "boot_id": "0192f3a4-7777-7d8e-9f01-000000000001",
  "seq": 4182,
  "kind": "state_change",
  "state": "working",
  "prev_state": "ready",
  "reason": "task_started",
  "task_id": "0192f3a5-0000-7000-8000-00000000a001",
  "occurred_at": "2026-11-02T09:00:00.123Z",
  "mono_ms": 3600123,
  "release": "jolt-crane@1.4.0",
  "runtime": "claude-code"
}
```

| Field | Type | Rules |
|---|---|---|
| `schema` | string | must equal `ever.meter.v1` (or its alias `ever-tech.meter.v1`); unknown schema → reject `unsupported_schema` |
| `event_id` | ULID | generated by the instance agent; globally unique; the idempotency key |
| `instance_id` | UUID | must equal the instance bound to the client certificate; otherwise reject `identity_mismatch` and raise an `audit_events` row of severity `high` |
| `boot_id` | UUID | new value on every start of the instance agent process (VM boot or restart) |
| `seq` | u64 | starts at 1 for each `boot_id`, +1 per event, never reused |
| `kind` | enum | `state_change` \| `heartbeat` |
| `state` | `instance_state` | the state **after** the event; for heartbeats the current state |
| `prev_state` | `instance_state` | required for `state_change`; ignored for heartbeats |
| `reason` | `meter_reason` | see §4.3; required for `state_change` into `waiting`, `paused`, `suspended`, `failed` |
| `task_id` | UUID or null | required when `state = working` |
| `occurred_at` | RFC 3339 UTC, ms | the VM's wall clock; diagnostic only (§4.4) |
| `mono_ms` | u64 | milliseconds since the instance agent started (`CLOCK_MONOTONIC`, includes no suspend time); authoritative for durations |
| `release`, `runtime` | string | copied into `meter_events` for the tokens-per-release report |

Endpoint: `POST /v1/instance/meter-events` with `{"events":[…]}`, at most 500 events and 512 KB per
request. Response `200`:

```json
{ "accepted": 498, "duplicates": 2, "rejected": [], "acked": { "0192f3a4-7777-…-000000000001": 4182 } }
```

`acked[boot_id]` is the highest `seq` for which **every** `seq ≤ acked` of that boot is stored. The
instance agent deletes spooled events up to it. `rejected` lists `{event_id, code}`; a rejected event is
never retried by the agent (it is logged locally and reported in the next heartbeat as `rejected_count`).
Rate limit: 10 requests/s per instance; `429` → the agent backs off exponentially (1 s … 60 s).

### 4.2 Ingestion and validation (API, one transaction per batch)

1. Authenticate (mTLS → `agent_instances.id`), parse, validate every field (types, enums, `mono_ms`
   monotonic within the batch for the same boot).
2. `INSERT … ON CONFLICT (event_id) DO NOTHING` into `meter_events`; a conflict counts as a duplicate.
   A second unique key `(instance_id, boot_id, seq)` catches an agent that re-mints ULIDs on replay; a
   conflict on it with a **different** payload is an `anomaly` (stored in `meter_anomalies`, operator
   needs-a-look item), never an overwrite.
3. Stamp `received_at = now()` on every row.
4. Update the boot anchor (§4.4) and insert/refresh `meter_dirty(instance_id, from_effective_at)` with the
   minimum `effective_at` of the batch (`ON CONFLICT … DO UPDATE SET from_effective_at = LEAST(…)`).
5. Gaps: if a boot's stored seqs are not contiguous, nothing is rejected; the fold (§4.5) treats a gap
   like a missed heartbeat. A gap still open after `SPOOL_MAX_AGE` is closed as lost (`meter_anomalies`
   kind `seq_gap_lost`) — the missing time is **not billed**.
6. Commit. Enqueue `meter.fold` with `dedupe_key = 'meter.fold:<instance_id>'`.

### 4.3 States and reasons the meter understands

States (`instance_state`, data model §2): `requested, provisioning, enrolling, ready, working, waiting,
paused, suspended, archiving, destroyed, failed`. Only `working` is billable.

`meter_reason` values and their billing meaning:

| Reason | Into state | Billable? | Notes |
|---|---|---|---|
| `task_started`, `task_resumed` | working | yes | |
| `task_done` | ready | — | |
| `client_reply`, `client_review`, `client_merge` | waiting | no | blocked on the client |
| `operator_review`, `operator_takeover`, `approval_pending` | waiting | no | operator time is inside the rate; a take-over session is never agent time |
| `ci_wait` | waiting | no | the instance agent switches to `waiting` when the harness is idle on an external check for > 120 s |
| `provider_outage`, `rate_limited` | waiting | no | the inference gateway reports ≥ 60 s of 5xx/429; our problem, not the client's |
| `budget_stop` | waiting | no | token budget hit (architecture §3 `budget_tokens_per_hour`); the hour already worked stays billed |
| `client_pause`, `operator_pause` | paused | no | |
| `balance_exhausted`, `cap_daily`, `cap_weekly`, `payment_overdue`, `staff_suspend` | suspended | no | §5.5 |
| `upgrade`, `smoke_eval`, `provisioning`, `recovery` | ready/provisioning/enrolling | no | not billed |
| `crash` | failed | no | |

Allowed transitions are validated during the fold. An unexpected transition (e.g. `paused → working`
without `ready`) is applied as stated but recorded in `meter_anomalies` (kind `unexpected_transition`)
so an operator can look. Billing never depends on the transition being "legal"; it depends only on
which state held for which seconds.

### 4.4 Clock: effective time from the monotonic clock

The VM's wall clock can drift or jump (NTP step, snapshot restore). Durations come from `mono_ms`; the
platform converts them to absolute time with a per-boot **anchor**:

```
anchor(boot) = min over the boot's events e of ( e.received_at − e.mono_ms )
effective_at(e) = anchor(boot) + e.mono_ms
```

Because `received_at ≥ true_time(e)`, every candidate is ≥ the true anchor; the minimum converges to the
true anchor plus the fastest observed network latency (typically < 50 ms). Rules:

- The anchor is stored in `meter_boot_anchors(boot_id, instance_id, anchor_at, frozen_at, sample_count)`.
- It may only move **earlier**, and is **frozen** after 10 events or 10 minutes of the boot, whichever
  comes later. After freezing, a later candidate more than 2 s earlier is an `anomaly`
  (`anchor_regression`) and is ignored.
- `skew = occurred_at − effective_at`. `|skew| > CLOCK_SKEW_ALARM_SECONDS` raises a needs-a-look item
  (`clock_skew`) for the operator once per boot. Billing still uses `effective_at`.
- A boot that has delivered no event yet has no anchor; its events wait in `meter_events` with
  `effective_at = NULL` until the first one arrives — which is the first one of the batch by construction.

Example. Events of boot B arrive with `(received_at, mono_ms)`: `(09:00:00.180, 3 600 000)`,
`(09:01:00.090, 3 660 000)`, `(09:02:00.300, 3 720 000)`. Candidates: `08:00:00.180`, `08:00:00.090`,
`08:00:00.300` → anchor `08:00:00.090`; effective times `09:00:00.090`, `09:01:00.090`, `09:02:00.090`.
The VM clock said `09:00:07.000` for the first one → skew 6.9 s, below the alarm.

### 4.5 Fold into `working_intervals`

Job `meter.fold(instance_id)`; one instance at a time (`pg_advisory_xact_lock(hashtext('fold:'||id))`).

```
input : meter_events of the instance with effective_at ≥ meter_dirty.from_effective_at − 1 h,
        ordered by (effective_at, boot_id, seq)
state : the interval open at from_effective_at (if any), loaded from working_intervals
for e in events:
    if e.kind = heartbeat:
        if open interval: open.last_seen_at = e.effective_at
        if e.state ≠ current_state: treat as an implicit state_change (anomaly `heartbeat_state_mismatch`)
        continue
    if current_state = working and e.state ≠ working:      # leaving working
        close(open, ended_at = e.effective_at, close_reason = e.reason)
    if e.state = working and current_state ≠ working:      # entering working
        open = new interval(started_at = e.effective_at, task_id = e.task_id, boot_id = e.boot_id)
    if e.state = working and current_state = working and e.task_id ≠ open.task_id:
        close(open, ended_at = e.effective_at, close_reason = 'task_switch'); open = new interval(…)
    current_state = e.state
after the loop, for an interval still open:
    if now() − last_seen_at > HEARTBEAT_LOSS_SECONDS:
        close(open, ended_at = last_seen_at, close_reason = 'heartbeat_lost')   # crash rule, §15
    else: leave open; ended_at = NULL, provisional_end = last_seen_at
on a new boot_id while an interval of the previous boot is open:
    close(previous, ended_at = previous.last_seen_at, close_reason = 'reboot')
```

Recomputing is idempotent: the job deletes and rewrites the **non-closed-day** intervals that start at or
after `from_effective_at − 1 h` (intervals are derived data; `meter_events` is the record). Intervals that
belong to a closed billing day are never rewritten in place — see §4.10.

`working_intervals` columns (DDL in data model §4.8): `instance_id, started_at, ended_at,
provisional_end, task_id, boot_id, close_reason, fold_version`. Invariant: intervals of one instance never
overlap (exclusion constraint on `tstzrange(started_at, coalesce(ended_at, provisional_end))`).

### 4.6 Hour buckets and billing days

- **Hour bucket**: the UTC hour `date_trunc('hour', t AT TIME ZONE 'UTC')`.
- **Billing day**: the local date of the bucket start in the organization's `billing_tz`.
- `billing_tz` must be an IANA zone whose UTC offset is a whole number of hours at every instant of the
  next 10 years (validated with the tz database when the profile is saved; `Asia/Kolkata`,
  `Asia/Kathmandu`, `Australia/Adelaide` etc. are refused with the message "choose a whole-hour time zone
  for billing; your portal still shows your local time"). This guarantees every UTC hour bucket lies inside
  exactly one billing day.
- Changing `billing_tz` takes effect at the next local midnight **after** the current billing week ends,
  so no day is ever split between two definitions.

### 4.7 Exclusions: outages and incidents

`incidents(id, scope_kind, scope_ref, started_at, ended_at, billable, cause, declared_by, declared_at)`:
`scope_kind ∈ {fleet, provider, region, machine, instance}`; `billable` defaults to `false`. They are
created by the operator console, by the worker (Ever One provisioner target events — Hetzner, Kubernetes, Proxmox … per tenant policy — and the inference-gateway outage detector), or by
staff after the fact. For an instance the **excluded windows** are the union of incidents whose scope
covers it (fleet → all; provider → instances whose current model routing uses that provider; region →
instances in that target location; machine/instance → that one).

`working_seconds(bucket) = |working intervals ∩ bucket| − |working intervals ∩ excluded windows ∩ bucket|`.
The excluded seconds are stored separately (`billable_minutes.excluded_seconds`) so the portal can show
"12 min not billed — incident INC-2026-0412".

Declaring or editing an incident marks every affected instance dirty from `started_at`; for closed days it
produces adjustments (§4.10).

### 4.8 Rounding rule

**One sentence:** for each instance and billing day, the exact working seconds are summed, the total is
rounded to the nearest 6-minute increment (exactly 3 minutes rounds up), and the result is spread over the
day's hour buckets by cumulative rounding so every bucket is a multiple of 6 minutes and the buckets add
up to the day total.

Formally, with `I = 360`:

```
R(s) = I · floor( (s + I/2) / I )                     -- seconds → billable seconds, half-up
C_h  = Σ working_seconds of buckets b ≤ h within the billing day      -- cumulative
billable_seconds(h) = R(C_h) − R(C_{h−1})              -- C_{first−1} = 0
billable_minutes(h) = billable_seconds(h) / 60         -- multiple of 6, ≥ 0 because R is monotone
day_total_minutes   = R(C_last) / 60
```

Properties (all property-tested, §17.1):

1. Every bucket is a non-negative multiple of 6 minutes; the day total is `R(total)`.
2. `|day_total − exact_total| ≤ 3 min` per instance-day.
3. Splitting or merging intervals inside a day never changes the result (rounding sees only sums).
4. Event arrival order never changes the result (the fold orders by effective time).
5. Two instances are rounded independently (each instance-day is a line on the usage statement and in the usage report).
6. Human time entries (§4B) use the same `R` per person per billing day.

Why per day and not per interval: 3 h 10 min + 50 min of work in a day (W1) meters as **exactly 4.0 h**;
rounding each interval up would give 4.1 h. Why half-up and not ceiling: it is unbiased on average and the most
defensible in a dispute.

### 4.9 Worked examples (all are golden tests, §17.2)

Values at Sample Agency's listed rates (examples): Senior $29.00/h → $2.90 per increment; Lead $39.00/h → $3.90;
Engineer $19.00/h → $1.90. `billing_tz = UTC` unless stated.

**W1 — 3 h 10 + wait 2 h + 50 min.** Working 09:00:00–12:10:00, waiting
12:10–14:10, working 14:10–15:00, Senior.

| Bucket | working s | C_h | R(C_h) | billable min |
|---|---|---|---|---|
| 09 | 3600 | 3600 | 3600 | 60 |
| 10 | 3600 | 7200 | 7200 | 60 |
| 11 | 3600 | 10800 | 10800 | 60 |
| 12 | 600 | 11400 | 11520 | 12 |
| 13 | 0 | 11400 | 11520 | 0 |
| 14 | 3000 | 14400 | 14400 | 48 |
| **day** | 14400 | | | **240 = 4.0 h → $116.00** |

**W2 — interval crossing an hour boundary.** Only activity of the day: 10:57:00–11:04:00 (7 min).
Bucket 10: 180 s, C = 180, R = 360 → 6 min. Bucket 11: 240 s, C = 420, R = 360 → 0 min. Day = 6 min
= 0.1 h → $2.90 (Senior). The 11:00 bucket shows "4 min worked, 0 billed (rounded into 10:00)".

**W3 — interval crossing local midnight.** `billing_tz = Europe/Sofia` (UTC+2 in November).
Working 23:50–00:20 local = 21:50–22:20 UTC. Day 1 (local): 600 s → R = 720 → 12 min. Day 2: 1200 s →
R = 1080 → 18 min. Total 30 min for 30 min worked, but split 12 + 18 across two billing days (two usage-report days).

**W4 — pauses and waiting.** Working 09:00–09:40, `client_pause` 09:40–10:30 (VM off), resume → `ready`
10:31, working 10:31–11:05 (34 min), waiting `ci_wait` 11:05–11:20, working 11:20–11:23. Total working =
40 + 34 + 3 = 77 min = 4620 s → R = floor((4620+180)/360) = 13 → 78 min = 1.3 h.

**W5 — operator-caused waiting.** Working 13:00–14:00; the agent asks for review → `waiting/operator_review`
14:00–14:45 (the operator reviews for 45 min); working 14:45–15:15. Metered: 90 min = 1.5 h. The 45 minutes
of review cost the client nothing.

**W6 — provider outage.** Working 09:00–11:00 continuously, but the inference gateway declared a provider incident
09:30–09:42 (non-billable) and the agent stayed `working` because it was running tests locally. Working
seconds = 7200 − 720 = 6480 → R = 6480 → 108 min = 1.8 h. Excluded 12 min shown with the incident id.
If the agent had switched to `waiting/provider_outage`, the result is the same and no incident is needed.

**W7 — two instances, same day.** Instance A 8 h 00 min, instance B 7 h 58 min of the same agent.
A → 480 min. B → 28 680 s → R = floor(28 860/360) = 80 → 480 min. 16.0 agent-hours
— two lines on the usage statement and in the usage report.

**W8 — rounding down.** 2 min 59 s of work in a day → R = floor((179+180)/360) = 0 → **0 min, not billed**.
3 min 00 s → 6 min.

**W9 — DST end (25-hour day).** `billing_tz = Europe/Sofia`, Sunday 2026-10-25 (03:00 EEST → 03:00 EET
repeats). The billing day spans 25 UTC buckets (2026-10-24 21:00 UTC … 2026-10-25 21:59 UTC). Working
00:30–04:30 local (wall clock) is 5 h of real time: 2026-10-24 21:30 UTC – 2026-10-25 02:30 UTC → 300 min.
The portal labels the two "03:00" rows "03:00 (EEST)" and "03:00 (EET)".

**W10 — crash.** Working from 15:00; last heartbeat at 15:37:20; the VM dies. At 15:40:20 the fold sees
`now − last_seen > 180 s` and closes the interval at **15:37:20** (`heartbeat_lost`). Metered 37 min 20 s →
R = 2240+180 → floor(2420/360) = 6 → 36 min. The lost tail is never billed.

### 4.10 Day close, late events, re-rollup and immutability

Rollup job `meter.rollup(instance_id)` (enqueued by the fold) recomputes the hour buckets of every
**open** billing day touched by the dirty window and writes `billable_minutes` version 1 rows with
`status = 'provisional'`.

Day close job `billing.day_close(org_id, billing_day)` runs at `local midnight + DAY_CLOSE_GRACE` for every
organization (one job per org per day, `dedupe_key = 'day_close:<org>:<date>'`). For every instance of the
org with any working seconds that day, in one transaction per instance-day:

1. Run fold + rollup for the instance one last time.
2. Mark the day's `billable_minutes` rows `status = 'closed'`, set `billing_days.status = 'closed'`,
   `version = 1`, `closed_at = now()`.
3. Finalize the allocation (§5.2): provisional `pool_consumptions` → `posted`.
4. Post the ledger entries of §6.3 with reference `day:<instance_id>:<YYYY-MM-DD>:v1`.
5. Append outbox events `billing.day_closed` (portal refresh, usage report, Ever Works push, Gauzy sync for direct
   engagements).

When every instance (and, for a team, the team rollup; for a human engagement, the human rollup) of an engagement has
closed the day, job `usage.report(engagement_id, billing_day, v1)` sends the day's **usage report** to Ever Now
(§10.2; Ever Now channel only).

**Late data** (events whose `effective_at` falls in a closed day, an incident declared afterwards, a staff
adjustment): job `meter.adjust(instance_id, billing_day)`:

1. Recompute the day from scratch into new rows with `version = v + 1` (old versions stay; the current
   version is the highest). A closed day's rows are **never updated or deleted** (trigger
   `billable_minutes_immutable` refuses `UPDATE`/`DELETE` of rows whose `status <> 'provisional'`).
2. `delta = total(v+1) − total(v)`. If `delta = 0` stop (only the version row changes).
3. Positive delta: allocate the extra minutes through the normal consumption order **as of the original
   day** (pools valid that day, even if expired now). Negative delta: return minutes to the pools the day
   consumed from, last-allocated first.
4. Post delta ledger entries with reference `day:<instance>:<date>:v<n>` (kind `usage.adjust` /
   `usage.adjust_min`), occurring now (entries are never back-dated; §6.6).
5. Send the engagement-day's usage report again as **version n** with `previous_minutes` (an **adjustment report**,
   §10.2); Ever Now applies the difference to the buyer's balance and to its Gauzy feed. The next weekly usage
   statement shows an adjustment line ("Adjustment — Jolt Crane #2 — Mon 2 Nov 2026: −0.2 h, late meter data").
6. If the delta concerns a day older than 60 days, it is not auto-applied: it becomes a staff review item
   (`billing_adjustments.status = 'pending_review'`), because a client should not see surprises that old; no
   adjustment report is sent until staff approve it.

Events older than `SPOOL_MAX_AGE` cannot arrive (the agent discards them and reports `spool_expired`).

---

## 4A. Team metering (team-hours)

A team engagement ([`teams-spec.md`](teams-spec.md)) has several agent instances (operated and automated; the
meter treats both alike), human members and one hour pool, metered in the team's **`billing_mode`** — an **Ever Now
listing attribute** mirrored into Ever Ops (§7.1) and shown on every surface with its one-sentence explanation:

| Mode | Badge | Sentence (verbatim, teams-spec §3) | What is drawn from the customer's balance |
|---|---|---|---|
| `per_member` | Billed per member | "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members cost nothing." | each agent member instance's `billable_minutes` (§4.8, per instance per day) at that member's mirrored rate, plus each human member's approved time entries (§4B) at that human's rate; the pool is a **money** pool for the team (a team purchase on Ever Now is made in dollars at the team's reference rate, see §5.1) |
| `team_rate` | Billed as a team | "One team rate per hour. An hour counts whenever at least one team member is working." | **team-minutes** (below) at the team rate |

There is **no floor or cap** on the team rate. Every per-instance rule of §4 runs unchanged in both modes — each
member instance has its own meter events, `working_intervals`, `billable_minutes` (used for cost, margin, diaries,
reports and, in `per_member`, the balance). In `team_rate` the **balance is drawn in team-minutes**, computed by job
`team.rollup(engagement_id, billing_day)` (enqueued by every member's `meter.rollup` and by changes to lead team-time
entries); in `per_member` `team.rollup` only produces the team view (per-member breakdown) and the member minutes are
allocated to the team pool directly.

### 4A.1 Inputs

- the `working_intervals` of every **agent** member instance of the engagement, minus each instance's excluded
  windows (§4.7);
- **lead team-time entries**: `human_time_entries` with `kind = 'team_lead'` logged by the team's lead against the
  engagement (approved, source `manual` or a provider's time tracker through its plugin); other human members'
  routine time is inside the team-hour and is **not** an input; pre-agreed extra human work stays a separate
  `extra_operator` line at the human's rate (§10.4).

### 4A.2 Team-minute rule (mode `team_rate`)

**The `team_rate` rule — union, nearest (the same increment rule as every meter):** take the **union** of all agent members'
working intervals (minus their excluded windows) and the lead's team-time entries within the billing day, sum its
seconds, and apply the rule `R` of §4.8 (nearest 6-minute increment, half-up) with the same cumulative allocation to hour
buckets. Concurrent members never multiply: two members working the same minute count that minute once. This is the
"Billed as a team" rule — "an hour counts whenever at least one team member is working"; a buyer who prefers each
member's own time picks a team billed per member.

**`per_member` rule.** No slots: for each member instance, its day's `billable_minutes` (§4.8) × that member's
mirrored rate ÷ 60; for each human member, its approved human time entries rounded per §4B × its rate. Idle members
produce no minutes and cost nothing. Each member's amount is its own day-close line (`member` reference below).

### 4A.3 Output and properties

`team_billable_minutes(engagement_id, billing_day, hour_bucket, union_seconds, minutes, version, status)` — one row per
hour bucket (each a multiple of 6, at most 60, from the cumulative allocation of `R(union)`); versioned and immutable after day close exactly like `billable_minutes`
(§4.10: provisional → closed, late data → `v+1` and a delta). Properties (property-tested, §17.1 item 8):

1. Team-minutes of a day = `R(union seconds)`, ≤ the day's length and ≥ every single member's billable minutes that day
   (`R` is monotone); `|team-minutes − union| ≤ 3 min`.
2. Adding a member's interval that lies inside the existing union never changes the result.
3. Event arrival order and interval splitting never change the result.
4. The team-minutes are what pools, caps, usage reports and the ledger see for the engagement; member
   `billable_minutes` of a team engagement are **not** allocated to pools (they carry `allocation = 'team'`).

Worked example **WT1**: Lattice Pod billed as a team ($69/team-hour on Ever Now); Jolt works 09:00–13:00,
Keel 11:00–15:00 (UTC billing day). Union 09:00–15:00 = 21 600 s → R = 360 min = 6.0 team-hours → **$414.00** drawn.
**WT1-PM:** the same day with Lattice Pod billed per member (Jolt $29, Keel $29 — specialists sit at Senior): Jolt
240 min × $29 = $116.00, Keel 240 min × $29 = $116.00 → **$232.00**; Marble (idle) $0. **WT2:** only Keel works
10:01:30–10:02:10 (40 s). `team_rate`: R(40 s) = 0 → $0; `per_member`: R(40 s) = 0 → $0. **WT3:** Jolt 09:00–09:04 and
Keel 09:02–09:07 → union 7 min → R = 6 min (0.1 team-hour, $6.90), not 12.

### 4A.4 Pools and ledger

Team pools have subject `team:<team_id>` (purchases for a team are usable only by that team's engagements). In
`team_rate`, allocation (§5.2) runs on `team_billable_minutes` and a purchase's gross is apportioned over its
team-minutes. In `per_member`, a team purchase on Ever Now is made in **dollars at the team's reference rate** (the sum
of the member rates shown on the team page) and stored as a money-valued pool (`unit = USD`); each member's day line
draws its own amount from it. Day close posts the version-1 entries with the team subject — `usage.consume` /
`usage.recognize` against `rev:provider_services:<provider>:team:<team_id>` (the teams spec's `rev:team:<provider>`, made
per team for reporting) and `min:delivered:team:<team_id>` — then `usage.split` (§6.3). References:
`tday:<engagement_id>:<YYYY-MM-DD>:v<n>` (`team_rate`) and `tday:<engagement_id>:<YYYY-MM-DD>:m<member_ref>:v<n>`
(`per_member`). The usage report carries team-minutes (`team_rate`) or the member lines (`per_member`).

---

## 4B. Human engagements and human time logs

Ever Ops operates a provider's humans on their own (hours, portal, diary, no machines) and inside teams; it never sells
them. A human engagement draws on an Ever Now purchase of a human profile linked to Ever Ops, or is a direct engagement. The input is **`human_time_entries`** (data model), one row per span of
work: `person_id`, `engagement_id`, `started_at`, `ended_at`, `source ∈ {timer, manual, gauzy, provider_plugin}`,
`task_ref?`, `note`, `status ∈ {draft, submitted, approved, disputed, rejected}`.

- **Recording:** the human uses the timer in the Ever Ops customer-facing work view (or the provider's time tracker
  through its plugin, e.g. Ever Teams/Gauzy for direct engagements, §12.2 "human hours flow the other way"). Manual
  entries are allowed.
- **Approval:** entries count when `approved` — automatically after `HUMAN_ENTRY_AUTO_APPROVE` = 72 h unless the
  customer owner disputes them, or immediately when the customer approves; manual entries older than 7 days need
  explicit customer approval.
- **Rounding:** job `human.rollup(engagement_id, person_id, billing_day)` sums approved seconds per person per billing
  day and applies rule `R` (§4.8); result in `human_billable_minutes` (versioned like `billable_minutes`).
- **Pools and ledger:** allocation to the engagement's pools (subject `human_role` or `person`), day-close entries
  `human.recognize` (§6.3) and `usage.split`; on a direct engagement only the MIN entry `direct.consume`; disputes per
  §15.3.
- **Ever Now:** a human profile (badge "Human") that the provider links to Ever Ops imports its purchases as a
  `ever_now_slot` pool exactly like an agent's (§11.1).

---

## 5. Entitlements: pools, consumption, caps, suspension

### 5.1 Pool kinds

Every pool carries **`provider_id`**: a pool is usable only by engagements of that provider (purchases are per customer
per provider, A11); team pools have the subject `team:<team_id>` (§4A.4).

| Kind | Created by | Scope | Subject | Value of a consumed minute | Valid | Refundable |
|---|---|---|---|---|---|---|
| `trial` | Ever Now's `time.slot_won` with `sale_type = trial` (after `trial.approved` and the paid $9 fee, §9), or a provider grant on a direct engagement | engagement (organization × provider) | the profile's subject — any tier — or the team | 0 | from the scheduled start until Ever Now's `expires_at` (scheduled start + 30 days) | no |
| `ever_now_slot` | Ever Now's `time.slot_won` (`sale_type` `buy_now` / `auction`, §8.1) — next slot, hour block (with the provider's discount) or won auction; a **mirror of Ever Now's minute pool** | engagement (optionally pinned to instances, §5.7) | the profile's subject (agent tier or profile, human, team) | the price paid: the pool's `gross_minor` apportioned per minute (§5.2) | until Ever Now's `expires_at` (mirrored, a listing attribute; Ever Ops never defaults it) | only through Ever Now (money-back of unused first-block hours, provider exit); Ever Ops removes what Ever Now refunded (§8.3) |
| `staff_credit` | Ever Ops staff or the provider's `billing.credit` scope (§14.2) | org / engagement / instance | chosen | 0 | chosen (default 90 days) | no |
| `everworks_postpaid` | Ever Works enable webhook | engagement (instance-bound) | the agent's profile / the team | mirrored price at bucket time (§7.2) | while enabled | n/a |
| `direct` | the provider opens a **direct** engagement (§11.4) | engagement | all | none — minutes only, no money | while the engagement is direct | n/a |

A pool row stores `minutes_total` and a denormalized `minutes_remaining` (posted + provisional consumption); the ledger
(`min:pool:<id>`) is the authority and reconciliation R2 (§6.7) checks equality nightly. `ever_now_slot` pools also store
`ever_now_slot_id`, `gross_minor`, `channel_fee_minor` (Ever Now's seller fee on the purchase), `net_minor`,
`discount_bps`, `purchased_at` and `first_purchase` (whether it is the customer's first purchase from that provider — the
block the money-back rule covers). Post-paid and `direct` pools have `minutes_total = NULL` (unbounded) and are limited
only by caps.

### 5.2 Consumption order and allocation algorithm

For an instance `i` of organization `o`, provider `p` (of `i`'s engagement), subject `t` (for a team engagement: the
engagement's team-minutes and subject `team:<team_id>`, §4A.4), at hour bucket `h`, the eligible pools are those with
`org_id = o`, `provider_id = p`, `status = 'active'`, `valid_from ≤ h < valid_until` (`valid_until` NULL = open), `t`
covered (or the human role for human entries), scope matching (`organization`, or `engagement = i.engagement_id`, or
`instance = i`), and `minutes_remaining > 0` (post-paid and `direct`: always). They are ordered:

1. `trial` (oldest first);
2. `staff_credit` scoped to the instance, then to the engagement, then to the organization;
3. `ever_now_slot` pinned to the instance, then unpinned `ever_now_slot` pools — **FIFO by `purchased_at`, then `id`**;
4. `everworks_postpaid` bound to the instance;
5. `direct` of the engagement — a direct engagement has **only** this pool (plus trial and staff credit), so steps 3–4
   never apply to it.

Allocation (`entitlement.allocate`, a pure function in `crates/domain/ledger/src/allocate.rs`, called with the day's
buckets in time order):

```
for bucket h in day (ascending):
    need = billable_minutes(h)                         # multiple of 6
    for pool p in eligible_pools(i, h) (ordered as above):
        take = min(need, p.remaining)                  # p.remaining is a multiple of 6 for every pool kind
        if take > 0: emit consumption(i, h, p, take, amount = value(p, take)); p.remaining −= take; need −= take
        if need = 0: break
    if need > 0: emit overage(i, h, need)              # §5.6
```

`value(p, take)`:

- `ever_now_slot` — **cumulative apportionment** of the purchase's gross (A2): with `c` the pool's consumed minutes
  before this consumption, `amount = round_half_up(p.gross_minor × (c + take) / p.minutes_total) −
  round_half_up(p.gross_minor × c / p.minutes_total)`. The amounts of a fully consumed pool sum exactly to its gross,
  whatever discount it carried. For an undiscounted purchase at a whole-dollar price this equals `take / 6 ×
  price_per_increment`.
- `everworks_postpaid` — `take / 6 ×` the mirrored price per increment at `h` (§7.2).
- `trial`, `staff_credit`, `direct` — 0 (a `direct` consumption carries no value at all; statements show hours only).

The provisional allocation runs after each rollup on the open day (so balances, caps and notifications are live); the
day close finalizes the same rows. Because allocation is deterministic from (buckets, pools), re-running it yields the
same rows; it replaces only `provisional` rows.

Example **E1 — exhaustion of one purchase mid-day, then the next, then suspension.** Org has a Senior purchase A (20 h
block at $29, gross $580.00, bought 2026-09-01) with 30 min left and purchase B (20 h at $29, bought 2026-10-01); the
instance works 5.0 h Monday (buckets 09–13 of 60 min each, 14 = 0). Allocation: 09 → A 30, B 30; 10–13 → B 240. Day: A
30 min ($14.50), B 270 min ($130.50). If B had only 2 h left: 09 → A 30 + B 30, 10 → B 60, 11 → B 30, and the
instance is suspended (`balance_exhausted`) at about 11:30 — the customer is shown "Buy more hours on Ever Now"; the
minutes between exhaustion and the effective suspension are overage (§5.6). A purchase with the provider's 10 %
discount (40 h for $1,044.00) values 300 consumed minutes at `round(104 400 × 300 / 2 400)` = $130.50.

### 5.3 Balance and notifications

`balance(o, subject)` = Σ `minutes_remaining` of active `ever_now_slot` and `staff_credit` pools of the org covering
`subject`, excluding `trial` (trial has its own notices). Thresholds per **pool generation**: when the consumed share of
the pools that were active at the last top-up crosses 80 % and 100 %:

| Event | Recipients | Channel | Idempotency key (`billing_notifications.key`) |
|---|---|---|---|
| 80 % used | org `owner`s, lead operator | e-mail + portal banner with "Buy more hours on Ever Now" + operator needs-a-look | `bal80:<org>:<subject>:<generation>` |
| 100 % used → suspension | owners, operator, every member watching the instance | e-mail + chat message from the operator template + portal, with the Ever Now checkout link | `bal100:<org>:<subject>:<generation>` |
| trial 80 % / 100 % | operator (prepares the conversion conversation), owner at 100 % with the Ever Now checkout link | e-mail | `trial80:<pool>` / `trial100:<pool>` |
| purchase expiring in 14 days with ≥ 1 h left | owners | e-mail | `exp14:<pool>` |

`generation` increments whenever a pool is added for that subject (a new Ever Now purchase resets the 80 % notice).
Notifications go through the mail outbox (Ever Now `crates/plugins/notify` → `mail-resend`), so a crash cannot send twice.
The checkout link is the linked profile's Ever Now URL from the mirror (§7.1), with the engagement reference so the
purchase tops up this engagement. Sample Agency's notices never mention Ever Ops by name: the platform is "via Ever".

### 5.4 Caps

`billing_caps(id, org_id, instance_id NULL, period ∈ {day, week}, max_minutes, created_by, updated_at)`;
`max_minutes` is a multiple of 6; at most one cap per `(org, instance, period)`. Instance caps apply to
that instance; org caps to the sum of all instances. Weeks are Monday–Sunday in `billing_tz`. Caps are the only
budget control on direct and Ever Works engagements.

Enforcement runs after each provisional allocation:

```
used = Σ billable minutes of the current period (closed days + provisional current day)
if used ≥ max − 6 and not warned:  notify owner + operator; send instance command `wrap_up` (checkpoint soon)
if used ≥ max:                      command `suspend(reason = cap_daily | cap_weekly)`;
                                    enqueue `caps.resume` at the next period start (dedupe per cap+period)
```

Minutes worked between the cap and the effective suspension (ingestion + command latency, ≤ ~2 min) are
**not counted**: allocation clamps the period's billable total at `max` and records the remainder as
overage with reason `cap_lag` (§5.6). Raising or removing a cap resumes a cap-suspended instance at once.

### 5.5 Suspension and resume

- Triggers: `balance_exhausted` (§5.3), `cap_*` (§5.4), `payment_overdue` — set only when a channel that took the
  customer's money asks for it (an Ever Now dispute hold on the order the engagement draws on, an Ever Works
  non-payment notice) or when the provider of a **direct** engagement requests it with its `billing.suspend` scope
  (its client did not pay it) — and `staff_suspend`.
- Effect: the worker sends `suspend(reason)` to the instance agent over the instance link. The agent emits
  `state_change → suspended` **immediately** (metering stops at that `effective_at`), then runs the
  checkpoint routine (commit work in progress to branch `ever-agents/wip/<task-slug>`, post the status
  template in the task thread, flush the diary), at most 5 minutes, not metered. Then the worker powers the VM
  off (`instance.pause` job; on Hetzner only the disk is billed; other targets per their cost model).
- Resume: automatic when the cause clears — a new pool (Ever Now purchase, credit, Ever Works re-enable), cap period
  starts or cap raised, the channel or the provider lifts its hold. Job `instance.resume` powers the VM on; the agent
  enrolls a new boot, goes `ready`, restores the task and goes `working` when it continues. `staff_suspend` needs a
  staff resume.
- A suspended instance keeps its routes; chat messages to it get the operator's "paused for budget"
  auto-reply (connector gateway template), never silence.

### 5.6 Overage

Overage minutes (no eligible pool, or above a cap) are written to `pool_consumptions` with `pool_id = NULL`,
`reason ∈ {no_entitlement, cap_lag}`. At day close they post a MIN memo entry `usage.overage`
(Dr `min:issued:overage` / Cr `min:delivered:overage`) and **no money entry**. They are never charged and never
reported to Ever Now as used minutes (the usage report lists them separately as `overage_minutes`). A nightly check
raises a staff alert when overage for an instance-day exceeds 12 minutes (that indicates a suspension that did not
happen — a bug or a stuck VM).

### 5.7 Per-instance vs per-engagement pools

Default: an Ever Now purchase is a pool of **the engagement** created or topped up for that profile, usable by every
instance of that engagement. The owner may **pin** a pool to specific instances in the portal
(`pool_pins(pool_id, instance_id)`); a pinned pool is eligible only for those instances and is consumed before unpinned
pools for them (order step 3). Ever Works pools are always instance-bound (team: engagement-bound). Trials are
engagement-wide per provider. No pool is ever shared between providers or moved between engagements.

---

## 6. Ledger design

### 6.1 Model (shared with Ever Now)

Double-entry, append-only, hash-chained, posted inside the caller's transaction:
`crates/ledger/src/lib.rs` → `post(tx, &NewEntry)`, `post_batch`, `reverse_entry`, `ensure_account`,
`balance`, `verify`. One entry = one `ledger_entry` row + ≥ 2 `ledger_posting` rows that sum to zero in one
unit. Debit positive, credit negative (`Posting::debit` / `Posting::credit`). Database guarantees: UPDATE /
DELETE refused by trigger `ledger_immutable()`; balance checked by deferred constraint trigger
`ledger_entry_balances()`; one currency per entry (`ledger_entry_single_currency()`); posting currency =
account currency (`ledger_posting_currency_matches()`); entries to `rail:funds` must name their rail
(`ledger_entry_names_its_rail()`); idempotency by `ledger_idempotency (kind, reference)` — a replay with the
same postings returns the original entry, a replay with different postings is an error (`post()` doc
comment). Every entry stores `platform_entity` (A5) and optional `rail`; Ever Ops adds the dimension `provider_id` (A4),
required for every entry kind in §6.3 that touches a `provider:*`, `rev:provider_services:*`, `exp:channel_fee:*` or pool
account (a trigger `ledger_entry_names_its_provider()` refuses such an entry without it, modelled on
`ledger_entry_names_its_rail()`). Rails: `ever_now` (Ever Now remittances to Ever Ops; the older value `ever` is also
accepted), `everworks`, `stripe_connect` (transfers to providers), `bank` (providers paying usage
invoices).

Adaptation (data model §4.10): units `USD` (minor = cents) and `MIN` (minor = 1 minute); account kind
`memo` added for the MIN accounts. MIN entries never mix with USD entries; a business event that needs
both posts **two entries** with the same reference and different kinds (`*.money` vs `*.min` naming below). In
`EVER_OPS_MONEY_MODE = statements_only` (A14) only the MIN entries are posted; purchase values stay on the pools and
consumption rows for statements.

### 6.2 Chart of accounts

Account keys are stable strings; `<org>`, `<pool>`, `<tier>`, `<role>`, `<provider>`, `<team>` are UUIDs or enum
values. Accounts are created lazily with `ensure_account(key, kind, unit)`.

**Pass-through rule.** The provider is the seller of the service; Ever Ops is the seller of record that
Ever Now pays, and the payout intermediary — **with no revenue of its own from the sale**. Gross value passes
**through** Ever Ops: the revenue keys `rev:provider_services:<provider>:agent:<tier>`, `…:human:<role>`, `…:team:<team>`
and `…:expiry` act as **clearing accounts**: every entry that credits them is followed, in the same transaction, by a
`usage.split` that debits the same amount and credits the selling channel's fee clearing account
(`exp:channel_fee:ever` or `exp:channel_fee:everworks`) and `provider:payable:<provider>`. Their balance is therefore
zero after every day close (R8, §6.7); their credit side remains the "value by tier / by team" report. Examples in §6.3
use the short names `rev:agent:<tier>` etc. for readability; the implementation always uses the namespaced keys.

**Settlement per usage report.** The buyer's money stays with Ever Now until Ever Ops reports
minutes: Ever Now owns the minute pool, settles each **accepted final usage report** (`minutes × price_per_minute` of the
pool, minus its seller fee) to the seller of record and transfers it in tranches (`payout.paid`, one line per `slot_id`).
Ever Ops therefore posts **no money entry at import** (only the MIN pool) and **no prepaid liability**: at day close
`usage.recognize` debits `asset:recv:ever` (the net Ever Now will settle for those minutes) and `exp:channel_fee:ever`
(Ever Now's fee share, `round_half_up(channel_fee_minor × consumed / minutes_total)` cumulatively, the §5.2
apportionment) and credits the pass-through revenue; `usage.split` credits the fee share back and the rest to the
provider's payable. So the provider bears Ever Now's 10 % on what it delivers and `exp:channel_fee:ever` is zero after every
day close (R9). Unused minutes cost nothing: refunds, expiry and revocations are MIN entries only; if the listing's expiry
rule settles expired minutes to the seller of record (Ever Now's decision), Ever Ops books **Ever Now's
settlement line** (`ever.expiry_settle`) and passes it through — it never computes breakage itself. The buyer's 5 % never
enters Ever Ops's books.

**Money (USD)**

| Key | Kind | Normal balance | Meaning |
|---|---|---|---|
| `rail:funds` | asset | debit | money Ever Ops holds at a rail; every entry names the rail: `ever_now`, `everworks`, `stripe_connect`, `bank` |
| `liab:prepaid:<org>:<pool>` | — | — | *not used: the prepaid money stays with Ever Now until a report is settled; the customer's balance is minutes in `min:pool:<pool>`* |
| `asset:recv:ever` | asset | debit | **Ever Now receivable**: what Ever Now owes Ever Ops (seller of record) for reported (consumed) minutes, trial verification fees and expiry settlements, net of Ever Now's fees and of its clawbacks; cleared by `payout.paid` |
| `asset:recv:everworks` | asset | debit | **Ever Works receivable**: usage delivered through Ever Works, not yet settled |
| `rev:agent:<tier>` → `rev:provider_services:<provider>:agent:<tier>` | revenue (clearing, pass-through) | credit | **gross value by tier**: `engineer`, `senior`, `lead`, `specialist`; zero after each `usage.split` |
| `rev:human:<role>` → `rev:provider_services:<provider>:human:<role>` | revenue (clearing, pass-through) | credit | human hours: `engineer`, `senior_engineer`, `lead_engineer`, `designer`, `project_manager`, `qa_engineer` |
| `rev:provider_services:<provider>:team:<team>` | revenue (clearing, pass-through) | credit | team-minutes at the team rate (`team_rate`) or member minutes at member rates (`per_member`) (§4A.4; teams spec `rev:team:<provider>`) |
| `rev:provider_services:<provider>:expiry` | revenue (clearing, pass-through) | credit | only what Ever Now **settles** for expired minutes under the listing's expiry rule (by default: to the seller of record); split like usage. Ever Ops never computes breakage |
| `exp:channel_fee:ever` | expense (clearing) | debit | Ever Now's seller fee on reported minutes: debited by `usage.recognize`, credited back by `usage.split`; zero after day close |
| `exp:channel_fee:everworks` | expense (clearing) | debit | the same 10 % seller fee Ever Works' billing retains (the platform take goes to Ever Co. LTD by partner settlement): debited at accrual, credited back by the split; zero after day close |
| `rev:platform_usage:<provider>` | revenue | credit | Ever One usage recharged to the provider **at cost** — only the lines of Ever One's signed `CostStatement`, kinds `machine` / `storage` / `egress` / `inference` |
| `exp:ever_one_usage` | expense | debit | Ever One usage Ever Ops owes Ever One (settlement between Ever Ops and Ever One); equal to the recharge |
| `liab:ever_one` | liability | credit | Ever One usage not yet settled with Ever One |
| `provider:payable:<provider>` | liability | credit | **what Ever Ops owes the provider**: gross value − channel fee + trial verification fees − Ever One usage at cost, not yet transferred |
| `provider:holdback:<provider>` | liability | credit | payable withheld for disputes and clawbacks (`HOLDBACK_*`), released after `HOLDBACK_DAYS` |
| `provider:receivable:<provider>` | asset | debit | what the provider owes Ever Ops: Ever One usage not covered by payables (incl. its direct engagements), clawback remainders, negative balances |
| `liab:tax:<jurisdiction>` | liability | credit | VAT on at-cost Ever One usage invoices to providers, where due (§7.4) — the only tax Ever Ops collects |
| `exp:payment_fee:stripe` | expense | debit | Stripe Connect fees on transfers to providers, borne by the platform, never added to the provider |
| `exp:chargeback` | expense | debit | Ever Now clawbacks on consumed minutes (lost disputes) not recovered from the provider |
| `exp:writeoff` | expense | debit | **write-offs**: uncollectible provider receivables |

**Minutes (MIN, memo)**

| Key | Normal balance | Meaning |
|---|---|---|
| `min:pool:<pool>` | credit | minutes still owed to the customer from that pool |
| `min:issued:ever` | debit | minutes ever bought on Ever Now (every purchase kind; per provider via the entry's `provider_id`) |
| `min:issued:trial` | debit | **trial grant** minutes ever granted |
| `min:issued:everworks` / `min:issued:direct` | debit | minutes delivered through Ever Works / on direct engagements |
| `min:issued:credit` | debit | staff goodwill minutes |
| `min:issued:overage` | debit | minutes delivered without entitlement |
| `min:delivered:<tier>` / `min:delivered:human:<role>` / `min:delivered:team:<team>` | credit | paid minutes delivered (Ever Now, Ever Works) and direct minutes delivered |
| `min:delivered:trial` / `min:delivered:credit` / `min:delivered:overage` | credit | free minutes delivered |
| `min:refunded` | credit | unused minutes refunded by Ever Now (§8.3) |
| `min:expired` | credit | minutes lost to expiry |
| `min:revoked` | credit | unused minutes revoked after a lost dispute on Ever Now |

### 6.3 Entry types with examples

`ledger_entry.kind` values (the data model's `ledger_entry_type` enum mirrors this list). Amounts: a Senior purchase on
Ever Now, 20 h at $29 = $580.00 gross = 58 000 cents; Ever Now's seller fee 5 800; Ever Now remits 52 200 (the buyer
also paid Ever Now its 5 % = 2 900, which never enters Ever Ops's books). Third-party provider "Acme Agency" with holdback
1000 bps — the same for every provider, Sample Agency included.

| Kind | When | Postings (Dr +, Cr −) | Reference |
|---|---|---|---|
| `ever.import` | *never posted: no money entry at import — the gross, fee and net are stored on the pool for valuation only* | — | — |
| `ever.import_min` (MIN) | Ever Now's `time.slot_won` (§8.1; Ever Ops = seller of record) | Dr `min:issued:ever` 1 200 · Cr `min:pool:<pool>` 1 200 | `ever:<slot_id>` |
| `ever.payout` | Ever Now payout to Ever Ops confirmed (§11.1) | Dr `rail:funds` (rail `ever_now`) 52 200 · Cr `asset:recv:ever` 52 200 | `ever_po:<payout id>` |
| `usage.consume` (MIN) | day close | Dr `min:pool:A` 30 · Dr `min:pool:B` 270 · Cr `min:delivered:senior` 300 | `day:<inst>:<date>:v1` |
| `usage.recognize` | day close, Ever Now pools (the minutes the final usage report hands to Ever Now for settlement) | Dr `asset:recv:ever` 13 050 · Dr `exp:channel_fee:ever` 1 450 · Cr `rev:agent:senior` 14 500 (pools A 1 450 + B 13 050 gross) | `day:<inst>:<date>:v1` |
| `usage.split` | same transaction as every `usage.recognize`, `human.recognize`, `team.recognize`, `everworks.accrue`, `purchase.expire`, and their `usage.adjust` deltas | Dr `rev:agent:senior` 14 500 · Cr `exp:channel_fee:ever` 1 450 (Ever Now's fee share of the consumed minutes, §6.2) · Cr `provider:payable:<p>` 13 050 (identical for Sample Agency). Ever Works minutes credit `exp:channel_fee:everworks` instead. A negative delta splits with the same shares as the original version's entry (largest remainder). | `<original reference>:split` |
| `holdback.withhold` | same transaction as `usage.split` | Dr `provider:payable:<p>` 1 305 · Cr `provider:holdback:<p>` 1 305 (`round_half_up(payable × holdback_bps / 10 000)`; the same for every provider) | `<original reference>:hb` |
| `holdback.release` | daily job `payouts.release_holdbacks`, for split entries older than `HOLDBACK_DAYS` | Dr `provider:holdback:<p>` · Cr `provider:payable:<p>` (sum of matured withholdings) | `hbrel:<p>:<YYYY-MM-DD>` |
| `usage.trial` (MIN) | day close, trial pool | Dr `min:pool:<trial>` 210 · Cr `min:delivered:trial` 210 | `day:<inst>:<date>:v1:trial` |
| `usage.overage` (MIN) | day close | Dr `min:issued:overage` 6 · Cr `min:delivered:overage` 6 | `day:<inst>:<date>:v1:ovg` |
| `usage.adjust` / `usage.adjust_min` | late data (§4.10) | same accounts as the original kinds, signed by the delta | `day:<inst>:<date>:v<n>` |
| `human.recognize` | day close of approved human time (§4B) | as `usage.recognize` with `rev:provider_services:<p>:human:<role>` and `min:delivered:human:<role>`, then `usage.split` | `hday:<person>:<org>:<date>:v<n>` |
| `team.recognize` / `team.consume` (MIN) | team day close (§4A.4) | as `usage.recognize` / `usage.consume` with `rev:provider_services:<p>:team:<team>` and `min:delivered:team:<team>`; in `per_member` one pair per member line | `tday:<engagement>:<date>:v<n>` / `…:m<member>:v<n>` |
| `direct.consume` (MIN) | day close of a **direct** engagement (§11.4) | Dr `min:issued:direct` · Cr `min:delivered:<tier>` (or `…:human:<role>`, `…:team:<team>`); no money entry | `day:<inst>:<date>:v<n>:direct` |
| `everworks.accrue` | day close (§11.2) | Dr `asset:recv:everworks` 13 050 · Dr `exp:channel_fee:everworks` 1 450 · Cr `rev:agent:senior` 14 500; then `usage.split` credits `exp:channel_fee:everworks` 1 450 and `provider:payable:<p>` 13 050 | `day:<inst>:<date>:v1:ew` |
| `everworks.accrue_min` (MIN) | same | Dr `min:issued:everworks` 300 · Cr `min:delivered:senior` 300 | same |
| `everworks.settle` | monthly settlement | Dr `rail:funds` (rail everworks) · Cr `asset:recv:everworks` | `ew_settle:<YYYY-MM>` |
| `trial.verification_fee` | Ever Now's `time.slot_won` with `sale_type = trial` (§9.1 step 3) | Dr `asset:recv:ever` 900 · Cr `provider:payable:<p>` 900 — the whole $9 to the provider, no channel fee, no split, no holdback; never refunded | `trialfee:<slot_id>` |
| `trial.grant` (MIN) | §9 | Dr `min:issued:trial` 240 · Cr `min:pool:<trial>` 240 | `trial:<grant id>` |
| `trial.expire` (MIN) | at the pool's `expires_at` (30 days after the scheduled start) | Dr `min:pool:<trial>` 30 · Cr `min:expired` 30 | `trial_exp:<grant id>` |
| `credit.grant` (MIN) | staff or provider minutes credit | Dr `min:issued:credit` n · Cr `min:pool:<credit pool>` n | `credit:<adjustment id>` |
| `ever.refund_min` (MIN) | Ever Now `money.refund_settled` with `slot_id` and `minutes_refunded` (money-back of unused first-block hours, provider exit; §8.3) — no money entry: the refunded minutes were never settled | Dr `min:pool:<pool>` 540 · Cr `min:refunded` 540 | `ever_rf:<refund id>` |
| `purchase.expire_min` (MIN) | the pool's `expires_at` passes (mirrored from Ever Now, §8.4) | Dr `min:pool` · Cr `min:expired` | `expire:<pool>` |
| `ever.expiry_settle` | only when Ever Now settles expired minutes to the seller of record under the listing's expiry rule (a `payout.paid` line) | Dr `asset:recv:ever` (net) · Dr `exp:channel_fee:ever` (fee) · Cr `rev:provider_services:<p>:expiry`, then `usage.split` | `cn_exp:<slot_id>` |
| `purchase.revoke_min` (MIN) | Ever Now `escrow.resolved` (`outcome = refunded`) on a slot with unused minutes | Dr `min:pool` · Cr `min:revoked` | `revoke:<pool>:<dispute id>` |
| `ever.clawback` | Ever Now claws back money for **consumed** minutes (lost dispute) | Dr `exp:chargeback` · Cr `asset:recv:ever` (the net Ever Now withholds) | `claw_cn:<dispute id>` |
| `provider.clawback` | same, recovering the provider's share (§11A.3) | Dr `provider:holdback:<p>` (first) or `provider:payable:<p>`, remainder Dr `provider:receivable:<p>` · Cr `exp:chargeback` | `claw:<dispute id>` |
| `usage.recharge` | monthly, from Ever One's signed **`CostStatement`** for the provider's instances (kinds `machine` ← compute, `storage` ← volume + object storage, `egress` ← IPv4 + traffic, `inference` ← inference; the inference-gateway statement is evidence only), incl. trials, evals and direct engagements — **at cost, no margin** | Dr `provider:payable:<p>` (or `provider:receivable:<p>` when the payable is short) · Cr `rev:platform_usage:<p>`; and Dr `exp:ever_one_usage` · Cr `liab:ever_one` for Ever Ops's own cost (equal amounts) | `recharge:<p>:<YYYY-MM>` |
| `receivable.net` | payout run nets receivables against payables (§11A.4) | Dr `provider:payable:<p>` · Cr `provider:receivable:<p>` (min of both) | `net:<p>:<payout run id>` |
| `receivable.settle` | the provider pays an at-cost usage invoice (§11A.4) | Dr `rail:funds` (rail `bank` or `stripe_connect`) · Cr `provider:receivable:<p>` (+ Cr `liab:tax:*` if VAT was charged, Dr receivable same) | `recpay:<invoice id>` |
| `receivable.writeoff` | uncollectible provider receivable | Dr `exp:writeoff` · Cr `provider:receivable:<p>` | `wo:<p>:<invoice id>` |
| `provider.payout` | Stripe Connect Transfer created and `transfer.created` / `paid` confirmed (§11A.2) | Dr `provider:payable:<p>` 13 050 · Cr `rail:funds` (rail `stripe_connect`) 13 050 | `po:<transfer id>` |
| `provider.payout_reversal` | Transfer reversed (`transfer.reversed`) | reverse of `provider.payout` | `por:<reversal id>` |
| `payment.fee` | Stripe Connect fee read from the balance transaction | Dr `exp:payment_fee:stripe` · Cr `rail:funds` (rail `stripe_connect`) | `stripe_bt:<txn id>` |

### 6.4 Idempotency

- Every posting call passes `(kind, reference)`; the reference is derived **only** from domain identifiers
  (never a fresh ULID), as listed above. A retried job or a redelivered webhook posts nothing new
  (Ever Now `ledger_idempotency`).
- Webhooks (Ever Now, Ever Works, Stripe Connect) are stored first in the inbox (`ops_rail_event`,
  Ever Now `20260902120200_rail_event_inbox.sql`: `source_event` unique, `acknowledged_at` stamped only after the ledger
  transaction commits).
- Day-close and adjustment entries are versioned (`:v<n>`), so a re-close of the same version is a no-op and
  a new version can never collide with an old one. Usage reports carry the same version (§10.2).

### 6.5 Rules every writer follows

1. Ledger entry + domain change + outbox row in **one** transaction (Ever Now rule, `lib.rs` header).
2. A correction is a compensating entry (`reverse_entry` for an exact inverse; a delta entry otherwise).
3. Amounts are integers; no floating point anywhere in the money path (`rust_decimal` only for display and
   tax-rate math, rounded with §7.5 before posting).
4. The worker is the only writer for metering, recharge and payout kinds; webhook handlers write only import,
   refund, dispute, payout-receipt and transfer kinds.

### 6.6 Periods and month-end close

`accounting_periods(period CHAR(7) 'YYYY-MM', status ∈ {open, closing, closed}, closed_at, closed_by,
trial_balance JSONB)`. Entries are never back-dated (`occurred_at = now()`, Ever Now default); an entry for a
past day carries the day in its reference, not in its timestamp. A trigger refuses an entry while **no**
period is `open` for `now()` (the close runbook opens the next period first).

Month-end close (runbook step list; job `ledger.month_close(period)` does steps 2–6 and stops on any
failure):

1. On the 1st at 04:00 UTC, set the next period `open` and the closing one `closing`.
2. Assert every billing day of the closing month is `closed` for every org (the last one closes at 02:00
   local on the 1st; for `Pacific/*` zones the job waits until all have).
3. Run reconciliations R1–R12 (§6.7) for the period; any failure → park the job, page staff.
4. Run expiry for purchases/trials whose `valid_until` fell in the month (normally already done daily).
5. Compute and store the trial balance per unit and entity in `accounting_periods.trial_balance`.
6. Export `trial-balance.csv`, `value-by-tier-provider.csv`, `prepaid-balances.csv`, `provider-payables.csv`,
   `ever-now-receivable.csv` to MinIO `ever-ops-finance/<entity>/<period>/` and e-mail the accountant link.
7. Staff sets `closed` in admin (scope `LedgerClose`); afterwards adjustments still post in the current
   period with references to the old days.

### 6.7 Reconciliation queries (job `reconcile.nightly`, results in `reconciliation_runs`)

```sql
-- R1 trial balance: every unit and entity sums to zero
SELECT e.platform_entity, p.currency, SUM(p.amount_minor) AS imbalance
FROM ledger_posting p JOIN ledger_entry e ON e.id = p.entry_id
GROUP BY 1, 2 HAVING SUM(p.amount_minor) <> 0;                       -- expect 0 rows

-- R2 pools: ledger remaining = table remaining = total − posted consumption
SELECT ep.id,
       -SUM(p.amount_minor)                         AS ledger_remaining,
       ep.minutes_remaining,
       ep.minutes_total - COALESCE((SELECT SUM(minutes) FROM pool_consumptions c
                                    WHERE c.pool_id = ep.id AND c.status = 'posted'), 0)
         - ep.minutes_refunded - ep.minutes_expired - ep.minutes_revoked AS computed_remaining
FROM entitlement_pools ep
JOIN ledger_account a ON a.key = 'min:pool:' || ep.id
JOIN ledger_posting p ON p.account_id = a.id
WHERE ep.minutes_total IS NOT NULL
GROUP BY ep.id
HAVING -SUM(p.amount_minor) <> (ep.minutes_remaining
        + COALESCE((SELECT SUM(minutes) FROM pool_consumptions c
                    WHERE c.pool_id = ep.id AND c.status = 'provisional'), 0));  -- expect 0 rows

-- R3 metering = ledger: closed billable minutes per day equal delivered credits per day
WITH meter AS (
  SELECT bd.instance_id, bd.billing_day, bd.total_minutes
  FROM billing_days bd WHERE bd.status IN ('closed','reported')),
ledger AS (
  SELECT split_part(e.reference, ':', 2)::uuid AS instance_id,
         split_part(e.reference, ':', 3)::date AS billing_day,
         -SUM(p.amount_minor) AS minutes
  FROM ledger_entry e JOIN ledger_posting p ON p.entry_id = e.id
  JOIN ledger_account a ON a.id = p.account_id
  WHERE e.reference LIKE 'day:%' AND a.key LIKE 'min:delivered:%'
  GROUP BY 1, 2)
SELECT * FROM meter m FULL JOIN ledger l USING (instance_id, billing_day)
WHERE m.total_minutes IS DISTINCT FROM l.minutes;                    -- expect 0 rows

-- R4 Ever Now remittances: per Ever Now payout, the ever.payout postings equal the payout statement Ever Now
--     published (imported into ever_now_payout_import by the sweep, §11.1)
SELECT i.payout_id, i.net_minor AS ever_now_net, -SUM(p.amount_minor) AS ledger_net
FROM ever_now_payout_import i
LEFT JOIN ledger_entry e ON e.reference = 'ever_po:' || i.payout_id AND e.kind = 'ever.payout'
LEFT JOIN ledger_posting p ON p.entry_id = e.id
LEFT JOIN ledger_account a ON a.id = p.account_id AND a.key = 'asset:recv:ever'
GROUP BY i.payout_id, i.net_minor
HAVING -COALESCE(SUM(p.amount_minor), 0) <> i.net_minor;             -- expect 0 rows

-- R5 Gauzy (direct engagements only, §12): per instance per billing week, Gauzy time-log seconds = billable minutes × 60
SELECT gl.local_id AS instance_id, w.week_start, w.minutes * 60 AS ours, gw.gauzy_seconds
FROM weekly_instance_minutes w
JOIN gauzy_links gl ON gl.local_kind = 'instance' AND gl.local_id = w.instance_id
JOIN gauzy_week_totals gw ON gw.gauzy_employee_id = gl.gauzy_id AND gw.week_start = w.week_start
WHERE w.minutes * 60 <> gw.gauzy_seconds;                             -- expect 0 rows

-- R6 usage reports: every closed Ever Now engagement-day has an acknowledged report at its current version
--     with the current minutes (engagement_day_minutes is a view over billable/team/human minutes, data model §4.8)
SELECT d.engagement_id, d.billing_day, d.version, d.minutes, r.version AS reported_version, r.minutes AS reported
FROM engagement_day_minutes d
JOIN engagements g ON g.id = d.engagement_id AND g.channel = 'ever_now'
LEFT JOIN usage_reports r ON r.engagement_id = d.engagement_id AND r.billing_day = d.billing_day
     AND r.version = d.version AND r.acknowledged_at IS NOT NULL
WHERE d.status = 'closed' AND d.closed_at < now() - interval '2 hours'
  AND (r.engagement_id IS NULL OR r.minutes <> d.minutes);            -- expect 0 rows

-- R7 hash chain: `ever-ops-admin verify-ledger` (Ever Now `verify()`), report must be intact

-- R8 pass-through clearing: every rev:provider_services:* account is zero after the day closes
SELECT a.key, SUM(p.amount_minor) AS residue
FROM ledger_posting p JOIN ledger_account a ON a.id = p.account_id
JOIN ledger_entry e ON e.id = p.entry_id
WHERE a.key LIKE 'rev:provider_services:%' AND e.occurred_at < date_trunc('day', now())
GROUP BY a.key HAVING SUM(p.amount_minor) <> 0;                        -- expect 0 rows

-- R9 channel-fee pass-through: exp:channel_fee:ever nets to zero per pool after every day close — the fee share
--     debited by usage.recognize / ever.expiry_settle is credited back by their usage.split (the query below checks the
--     credits of fully consumed pools against channel_fee_minor; refunded / expired / revoked minutes carry no fee entry)
SELECT ep.id, ep.channel_fee_minor,
       -SUM(p.amount_minor) FILTER (WHERE p.amount_minor < 0) AS credited_back
FROM entitlement_pools ep
JOIN ledger_entry e ON e.pool_ref = ep.id
JOIN ledger_posting p ON p.entry_id = e.id
JOIN ledger_account a ON a.id = p.account_id AND a.key = 'exp:channel_fee:ever'
WHERE ep.kind = 'ever_now_slot' AND ep.status IN ('consumed','refunded','expired','revoked')
GROUP BY ep.id, ep.channel_fee_minor
HAVING -SUM(p.amount_minor) FILTER (WHERE p.amount_minor < 0) <> ep.channel_fee_minor;   -- expect 0 rows

-- R10 payouts: Stripe Connect transfers of the day = provider.payout postings of the day (per provider)
SELECT t.provider_id, t.day, t.stripe_total, l.ledger_total FROM (
  SELECT provider_id, date_trunc('day', created_at) AS day, SUM(amount_minor) AS stripe_total
  FROM stripe_transfer_import GROUP BY 1, 2) t
FULL JOIN (
  SELECT e.provider_id, date_trunc('day', e.occurred_at) AS day, -SUM(p.amount_minor) AS ledger_total
  FROM ledger_entry e JOIN ledger_posting p ON p.entry_id = e.id JOIN ledger_account a ON a.id = p.account_id
  WHERE e.kind IN ('provider.payout','provider.payout_reversal') AND a.key = 'rail:funds' GROUP BY 1, 2) l
USING (provider_id, day)
WHERE t.stripe_total IS DISTINCT FROM l.ledger_total;                  -- expect 0 rows

-- R11 provider isolation in money: no entry names one provider and touches another provider's accounts
SELECT e.id FROM ledger_entry e JOIN ledger_posting p ON p.entry_id = e.id JOIN ledger_account a ON a.id = p.account_id
WHERE a.key ~ '^(provider:[a-z]+|rev:provider_services|rev:platform_usage):'
  AND split_part(a.key, ':', 3) <> e.provider_id::text;               -- every such key has the provider in field 3; expect 0 rows

-- R12 trial fees: every trial grant created from an Ever Now trial slot has its trial.verification_fee entry,
--     crediting the provider exactly the amount Ever Now reported
SELECT g.id, g.verification_fee_minor, -SUM(p.amount_minor) AS credited
FROM trial_grants g
LEFT JOIN ledger_entry e ON e.reference = 'trialfee:' || g.ever_now_slot_id AND e.kind = 'trial.verification_fee'
LEFT JOIN ledger_posting p ON p.entry_id = e.id
LEFT JOIN ledger_account a ON a.id = p.account_id AND a.key = 'provider:payable:' || g.provider_id
WHERE g.source = 'ever_now_trial_slot'
GROUP BY g.id, g.verification_fee_minor
HAVING -COALESCE(SUM(p.amount_minor), 0) <> g.verification_fee_minor;  -- expect 0 rows
```

`weekly_instance_minutes` and `engagement_day_minutes` are views (data model §4.8); `gauzy_week_totals` is a table filled
by `timesheets.reconcile_gauzy` from Gauzy's time logs (data model §4.9; direct engagements of providers with the
connector enabled). `ledger_entry.pool_ref` is the pool an import, split, refund, expiry or revocation entry concerns.
`ever_now_payout_import` and `stripe_transfer_import` are filled by the sweep jobs (§11.1, §11A.2). In `statements_only`
mode R4, R9, R10 and R12 are skipped (no money entries). R1–R12 run nightly and in the month-end close (§6.6 step 3).

---

## 7. Price mirror (read-only, from Ever Now)

Ever Ops has **no pricing engine**: prices, block discounts, team rates and billing modes are Ever Now listing attributes,
edited in Ever Now's seller console (or pushed on the provider's behalf through the seller-workspace API by Ever Ops's
"List on Ever Now" wizard — Ever Now validates and stores them). Ever Ops keeps a read-only mirror for metering and
display, and never shows a price it did not get from Ever Now.

### 7.1 The mirror

`ever_now_price_mirror(id, profile_link_id, provider_id, subject_kind, subject_ref, hourly_minor, team_billing_mode,
team_hourly_minor, block_offers JSONB, trial_slot JSONB, next_slot_at, currency, source_version, read_at)` — data model
§4.3; one row per version of a linked profile's listing (`ever_now_profile_links`).

- `subject_kind ∈ {agent_profile, person, team}`; `subject_ref` is the Ever Ops agent profile, person or team linked to
  the Ever Now profile.
- Refreshed by Ever Now's `profile.updated` / `listing.updated` webhooks and a nightly API sweep; a row older than
  `PRICE_MIRROR_MAX_AGE` is shown as "price as of <date>" and refreshed. Rows are append-only (a new version per
  change), never edited by Ever Ops.
- **Team billing mode:** a change of `team_billing_mode` or `team_hourly_minor` on Ever Now updates
  `teams.billing_mode` / the team rate from the next billing day (§4A); pools already bought keep their purchase value.
- `hourly_minor` is per **hour**; listed prices are whole dollars (A2), so `hourly_minor % 100 = 0` is asserted and a
  violation is flagged to staff (it would mean Ever Now changed its listing rule).

### 7.2 Resolution

What a minute is worth, first match wins:

1. a **Ever Now pool** — its frozen purchase value (§5.2 cumulative apportionment);
2. an **Ever Works** post-paid pool — the mirrored `hourly_minor` of the linked profile at the hour bucket start (for a
   team: the team rate, or each member's rate in `per_member`);
3. a **trial**, **staff credit** or **direct** pool — no value.

Display rule: a price is shown only with the label "price on Ever Now" and the mirror's `read_at`; with no mirror row
the surface shows hours only. Seed fixtures (tests and demo) — **Sample Agency's listed rates on Ever Now** (examples):
agents engineer 1 900, senior 2 900, lead 3 900, specialists at their tier (no other agent rates; e.g. QA 1 900 at
Engineer, PM and designer 2 900 at Senior); humans engineer 2 900, senior_engineer 3 900, lead_engineer 4 900, designer
4 900, project_manager 3 900, qa_engineer 1 900; teams billed as a team Jigsaw Squad 8
500, Lattice Pod 6 900, Mosaic Unit 6 900, Outpost Crew 5 900; block discounts 0 %.

### 7.3 Currency

USD only, as Ever Now sends it. The portal may show an indicative EUR amount (`≈ €26.70`) computed with the ECB
reference rate of the previous business day (job `fx.fetch_ecb`, table `fx_rates`), rounded half-even to cents,
labelled "indicative". Charging in another currency is an Ever Now matter.

### 7.4 Taxes

| Path | Mechanism |
|---|---|
| Ever Now purchases of Ever Ops profiles | **Ever Now** charges the buyer and handles tax on its receipt/invoice; Ever Co. LTD is the **seller of record** named on it. Ever Ops's books record the settled minutes, the receivable and Ever Now's fee (§6.2, §11.1), no tax; the tax treatment of a marketplace sale with Ever Ops as seller is confirmed by the accountant. |
| Ever Works usage | Ever Works charges its customer and handles tax; Ever Ops records gross value through the pass-through accounts and the remittance as receivable (§11.2), no tax. |
| Direct engagements | the provider's own invoice and tax rules; nothing enters Ever Ops's books. |
| Provider payouts | Stripe Connect transfers are not taxable supplies by Ever Ops; the payout statement is the record (accountant to confirm per entity). |
| At-cost Ever One usage invoices to providers (§11A.4) | B2B service by the platform entity to the provider: reverse charge for EU providers with a VAT id, domestic VAT where applicable, outside scope otherwise (accountant to confirm); the tax is posted to `liab:tax:<jurisdiction>`. |

### 7.5 Money rounding

- Purchase pools: consumed minutes are valued by **cumulative apportionment** (§5.2) — integer cents, and the values of
  a pool sum exactly to its gross. Ever Now's fee is credited back with the same apportionment (§6.2).
- Ever Works: `increments × price_per_increment` — exact integer cents (A2). Quantity shown in hours with one decimal (6
  min = 0.1 h), never more.
- Proportional splits (partial refunds, revocations, clawbacks) use the largest-remainder method so the parts sum
  exactly to the whole.
- EUR display: half-even.

---

## 8. Purchases from Ever Now: import, money-back, expiry

### 8.1 Import (Ever Now's `time.slot_won`)

Ever Ops never runs a checkout. A buyer purchases on Ever Now — the next slot, an hour block (size and discount listed by
the provider) or an auction win — and Ever Now sends a webhook for every purchase of a profile with `managed_by =
ever-ops`:

1. **Receive.** `time.slot_won` (schema version 2 — the only purchase event) → inbox (§6.4) → the handler **reads the slot back** (`GET /v1/seller-workspace/slots/{id}`;
   a delivery is a hint) and verifies the Standard Webhooks signature; it dedupes on the body's `id`. Fields used:
   `slot_id`, `sale`, `sale_type ∈ {auction, buy_now, trial}`, `buyer`, `buyer_email`, `buyer_name?`, `buyer_company?`,
   `seller_handle`, `workspace_id`, `kind ∈ {agent, human, team}`, `managed_by`, `provider_id`, `ever_ops_link`, `team_id?`,
   `members[]`, `billing_mode?`, `engagement_ref?` (set when the buyer came from an Ever Ops "Buy more hours" link),
   `pricing_mode`, `block_hours?`, `pool_id`, `pool_minutes`, **`price_paid {amount_minor, buyer_fee_minor,
   total_charge_minor, seller_fee_minor, net_minor, list_price_minor?, discount_bps?, currency}`**, `scheduled_start`
   (the next free operator slot Ever Now sold), `starts_kind`, `expires_at`, `first_purchase` (first purchase of this
   buyer from this workspace), and for trials `trial_application_id` + `risk` (§9).
2. **Engagement.** Find the engagement by `engagement_ref`, else by (buyer organization, provider, profile) of an
   active `ever_now` engagement, else create one (`channel = 'ever_now'`) and the customer organization if needed; e-mail
   the buyer the activation link `ops-app.ever.co/activate/<token>` (onboarding Door B).
3. **Pool and entries**, one transaction: `entitlement_pools` row mirroring Ever Now's pool (kind `ever_now_slot`, scope
   engagement, subject of the profile, `minutes_total = pool_minutes`, `valid_from = scheduled_start`, `valid_until =
   expires_at` exactly as Ever Now sent it — Ever Ops never defaults or extends it — `gross_minor =
   price_paid.amount_minor`, `channel_fee_minor = price_paid.seller_fee_minor`, `net_minor`, `discount_bps`,
   `first_purchase`, `ever_now_slot_id`); post `ever.import_min` (no money entry, §6.2 settlement per report); resume instances suspended for
   `balance_exhausted` on that subject; append outbox `billing.purchase_imported`.
4. **Start.** For a new engagement the operator slot scheduler books the start at `starts_at` (operated agents and
   teams — the next free operator slot Ever Now sold) or at activation (automated agents) (architecture §4.3 step
   0).
5. **Missed webhooks.** Job `ever_now.sweep_orders` every `EVER_NOW_SWEEP_EVERY` reads Ever Now's slots and payouts
   (`GET /v1/seller-workspace/slots`, `…/payouts?since=`) for the workspace since the last cursor and imports anything the
   inbox has not seen (idempotent on `ever:<slot_id>`).
6. **Nothing is owed for unconsumed minutes** — Ever Now settles each accepted usage report; the provider's payable
   grows only at day close through `usage.split`.

### 8.2 Usage and "buy more"

Purchases are consumed by §5.2. The customer app shows per purchase: hours bought, used, remaining, valid until,
"money-back available until" (first purchase only, mirrored from Ever Now), and the Ever Now slot reference (`slot_id`). A **"Buy
more hours on Ever Now"** button opens the linked profile's Ever Now checkout with `engagement_ref` so the purchase tops
up the same engagement. The buyer never pays inside Ever Ops.

### 8.3 Money-back (executed in Ever Now)

The 30-day money-back covers **unused hours of the first block only**; worked hours are never refunded. Ever Now
executes it and **owns the pool state**; Ever Ops does not freeze the pool:

1. The customer asks for money back **on Ever Now** (the customer app links there). Ever Now emits
   `money.refund_started` (with `slot_id`) and decides from the minutes acknowledged so far — Ever Ops sends provisional
   usage reports hourly anyway, and Ever Now waits up to `EVER_REFUND_REPORT_WAIT` (1 h) for one.
2. Ever Now refunds the unused minutes (first purchase, within 30 days) and emits `money.refund_settled {slot_id,
   minutes_refunded, …}` (or `money.refund_failed`; a refused request moves no money and has no event).
3. Ever Ops posts `ever.refund_min` (MIN only — the refunded minutes were never settled, §6.2) and mirrors the pool's new
   state (`refunded`, or `active` with fewer minutes); instances drawing on it move to the next pool or suspend
   (`balance_exhausted`).

Example: a first 20 h Senior block bought on 1 Oct for $580 (+ Ever Now's 5 %), 11 h used and reported, money-back
requested on 20 Oct → Ever Now refunds 9 h = 540 min to the buyer from the unsettled part of its capture. **No money entry
in Ever Ops and no provider effect** — the refunded minutes were never reported, settled or paid out. The same flow serves a provider
exit (unused minutes refunded regardless of the window, per the operations terms).

### 8.4 Expiry

Validity is **Ever Now's** (`expires_at`, a listing attribute: blocks per listing, trials scheduled start + 30 days) — Ever Ops only mirrors it and never defines a validity of its own. Job `billing.expire_pools` daily 00:30 UTC: pools
whose mirrored `expires_at ≤ now()` and `minutes_remaining > 0` → status `expired`, post `purchase.expire_min` (MIN only)
and report the expiry in the next usage report (`expired[]` by `slot_id`) so Ever Now's view matches. What happens to
the money of expired minutes is the listing's **expiry rule** in Ever Now (by default: settled to the seller of
record after the money-back window); Ever Ops books only the settlement line Ever Now pays (`ever.expiry_settle`, passed
through to the provider) and never computes breakage. Refunds after the money-back window are Ever Now's decision
(flowing back as `money.refund_settled`).

---

## 9. Trial grants (an Ever Now trial slot)

**Rule.** A trial is always possible, but gated, and it is an **Ever Now trial slot**:
**application** (what the buyer wants to do) → **approval** by the seller → a nominal **non-refundable $9 onboarding /
verification / anti-spam fee** charged by Ever Now (flat, configurable per instance; it doubles as Stripe customer
verification) — **no platform fees on it, and the provider keeps it**; the platform absorbs Stripe's processing cost →
**trial grant**: up to **240 minutes**, on **every tier — Engineer, Senior, Lead — and on teams** (a team's 240 minutes
are the team pool), **one per company per provider**, valid **30 days from the scheduled start**,
**scheduled at the next free operator slot** for operated agents and teams and **instant for automated agents**.

### 9.1 Creation

1. **Application** on Ever Now's trial slot. For Ever Ops profiles Ever Now sends `trial.applied` (`trial.events.v1`:
   `application_id, buyer, buyer_email, work_email, company, company_key, website, repo_urls, tools, kind,
   requested_members, what_they_want_to_do, proposed_start`); Ever Ops stores a `trial_applications` row
   (provider-scoped) and a `leads` row, computes the **next free operator slot** for the profile from the assigned
   operators' availability (operated agents and teams; "at activation" for automated agents) and publishes it back so
   the applicant sees when the trial can start.
2. **Approval.** The seller approves in Ever Now's seller console, or the provider's lead operator approves in Ever Ops's
   provider portal (`POST /v1/provider/trial-applications/{id}/approve` `{agent_profile_id | team_id + member,
   scoped_task}`), which Ever Ops relays through the seller-workspace API; Ever Now emits `trial.approved` (with `scheduled_start`, the
   fee and `pay_by`). Ever Ops staff may approve or reject through `/v1/staff/…`. A decline (`trial.declined`) or an
   unpaid approval (`trial.expired`) closes the application and releases the held slot; no fee is ever taken.
3. **Verification fee.** Ever Now charges the card the fee (`verification_fee_minor`, default 900) under its trial-slot
   terms and sends `time.slot_won` with `sale_type = trial` (+ `risk`). Ever Ops posts `trial.verification_fee`: Dr
   `asset:recv:ever` 900 · Cr `provider:payable:<p>` 900 — the whole fee to the provider, with no channel fee, no split
   and no holdback; it is **non-refundable** (declined applications are never charged, so there is nothing to
   refund). The payout statement shows it as the line "trial verification fee" (`payout.paid` line `kind = trial_fee`).
4. **Grant.** In the same transaction: `trial_grants` row (`provider_id`, `company_key`, `email_domain`, `source =
   'ever_now_trial_slot'`, `ever_now_slot_id`, `verification_fee_minor`, `status = 'scheduled'`, `starts_at` = the
   `scheduled_start` (the booked operator slot, or activation for automated agents), `expires_at` mirrored from Ever
   Now = scheduled start + 30 days), pool kind `trial` with 240 minutes, subject the profile at any tier (or the team),
   post `trial.grant`. The operator slot scheduler books
   the start; the grant turns `active` at `starts_at`. A grant from Ever Now without a paid fee is refused
   (`verification_required`).
5. **Provider-granted trials on direct engagements.** A provider may grant a trial pool on a direct engagement (`source
   = 'provider_direct'`): no fee entry, no money, same 240-minute cap and one-per-company rule.
6. The machine for the trial is requested from **Ever One** under the tenant's target policy (there is no fixed
   "Proxmox trial pool"). Its
   Ever One usage is the provider's cost, recharged by `usage.recharge` (§6.3).

**While Ever Now sells no trial slots,** the agency's own trial form is the application; the agency approves, charges the
$9 itself and keeps it. Nothing of that money reaches Ever Ops; if Ever Ops runs the trial, the provider records it as a
provider-granted trial (step 5).

### 9.2 One per company

`company_key` = registrable domain of the work e-mail (public-suffix list, lowercased, IDN → punycode),
e.g. `jane@eng.acme.co.uk` → `acme.co.uk`. Enforcement:

- `UNIQUE (provider_id, company_key) WHERE status IN ('scheduled','active','consumed','expired','converted')` on
  `trial_grants` — a second grant **from the same provider** for the same domain fails (one trial per company per
  provider); Ever Ops answers the application webhook with `duplicate_company` so
  Ever Now can decline before any fee is charged. Grants from other providers for the same `company_key` are shown to
  the approving operator as a risk flag (`other_provider_trials`), not blocked.
- Free-mail domains (`trial_blocked_domains`: gmail.com, outlook.com, proton.me, …) cannot get a trial without staff
  override (`override_reason` required, audited).
- The **verification payment** is Ever Now's: Ever Now passes its risk signals with the trial purchase (`risk
  {radar_outcome, card_country, card_fingerprint_hash}`); Ever Ops compares the fingerprint hash against previous trials
  of the same provider — a match on another `company_key` blocks the grant pending staff review.
- Secondary signals checked before the grant and flagged (not blocking) in `trial_grants.risk_flags`: the connected
  GitHub org id already used by another trial; the website domain differs from the e-mail domain but matches a previous
  trial; the same Ever ID user owns another org with a trial.
- Revoking a grant (`status = 'revoked'`) is a staff action; remaining minutes expire via `trial.expire`.

### 9.3 Consumption and end

The trial pool is first in consumption order. At 100 % the instance is suspended with `balance_exhausted` unless the
customer has an Ever Now purchase for that provider; the operator's "trial delivered" message includes the Ever Now
checkout link of the profile. Unused minutes expire at `expires_at`.

### 9.4 Conversion tracking

`trial_grants.converted_at`, `converted_via ∈ {ever_now, everworks, direct}`, `first_paid_amount_minor`, set by the
transaction that imports the org's first Ever Now purchase **with the same provider** (or activates an Ever Works pool,
or the provider marks a direct engagement as converted). Report §13.4 (per provider).

---

## 10. Usage statements and usage reports (no buyer invoices)

### 10.1 Who issues what (decision)

**Ever Ops issues no invoices or receipts to buyers.** Money documents come from whoever took the money:

| Document | Issuer | To | Content |
|---|---|---|---|
| Purchase receipt / invoice for an Ever Ops profile | **Ever Now** (Ever Ops's entity named as seller of record) | buyer | the purchase, Ever Now's 5 % buyer fee, tax |
| Refund / money-back document | **Ever Now** | buyer | refunded unused hours (§8.3) |
| **Usage report** | **Ever Ops** (machine-to-machine, §10.2) | Ever Now's usage-report API | used, expired and revoked minutes per engagement per day, versioned |
| **Usage statement** | **Ever Ops** (§10.4) | customer (and the provider for its engagements) | hours per instance / team / human per day, the Ever Now slots drawn from, balances; hours only on direct engagements |
| Ever Works invoice | Ever Works | its customer | agent-hours line at the mirrored price |
| Direct engagement invoice | **the provider**, outside Ever Ops (its own tools, its Gauzy) | its client | whatever the provider bills — Ever Ops supplies the usage statement and CSV (§10.5) |
| **Payout statement** | **Ever Ops** (§13.6) | provider | accrued payables, Ever One usage, holdbacks, clawbacks, the transfer |
| At-cost Ever One usage invoice | **Ever Ops** (platform entity; prefix `CMU-`) | provider whose balance stayed negative (§11A.4) | Ever One usage at cost, tax per §7.4 |

Ever Ops keeps `usage_statements`, `usage_reports`, `payout_statements` and `provider_usage_invoices` (data model)
and no `invoices` table. Stripe Billing, Subscriptions and Meters are not used anywhere in Ever Ops.

### 10.2 Usage report to Ever Now (per engagement per day)

Job `usage.report(engagement_id, billing_day, version)` runs `USAGE_REPORT_DELAY` after the engagement's day close
(every member instance, the team rollup and the human rollup closed), for every `ever_now` engagement with any
consumption, expiry or revocation that day; provisional reports of the open day go every
`USAGE_REPORT_PROVISIONAL_EVERY` (and on demand during a money-back request, §8.3) so Ever Now's live balance is current.
Request — `POST <ever-now>/v1/seller-workspace/usage-reports` (the usage-report API):

```json
{
  "idempotency_key": "ops-usage:0192f3b0-…:2026-11-02:v1",
  "workspace_id": "0192f3a0-…",
  "engagement_ref": "0192f3b0-…",
  "profile_handle": "jolt-crane",
  "billing_day": "2026-11-02",
  "billing_tz": "Europe/Sofia",
  "status": "final",
  "version": 1,
  "previous_minutes": 0,
  "minutes": 384,
  "unit": "instance_minutes",
  "by_instance": [{ "instance_ref": "0192f3a4-…", "minutes": 384 }],
  "by_member": [],
  "drawn_from": [{ "slot_id": "0192f3b8-…", "minutes": 384 }],
  "trial_minutes": 0,
  "expired": [{ "slot_id": "0192f3b8-…", "minutes": 0 }],
  "revoked_minutes": 0,
  "overage_minutes": 0,
  "work_summary": "3 tasks, 5 commits, 2 PRs"
}
```

Rules:

- Minutes are rounded **per instance per day** (§4.8) and summed per engagement; a team billed as a team reports
  team-minutes (`unit = team_minutes`: the union of members' activity, nearest 6 minutes), a team billed per member
  reports its member lines (`unit = member_minutes`, `by_member[] {member_handle, minutes}`), a human engagement reports
  approved human minutes (`unit = human_minutes`). Pools are referenced by **`slot_id`** (never an order id).
- **Acknowledgement and settlement**: `202 {report_id, version, status:
  accepted | provisional_recorded, acknowledged_at, pools: [{slot_id, minutes_used, minutes_remaining, expires_at}],
  settlement: {amount_minor, seller_fee_minor, currency} | null}`; Ever Now settles each accepted final report against
  the pool and transfers it in tranches (`payout.paid` lines by `slot_id`). Rejections: `409 version_conflict`,
  `409 idempotency_mismatch`, `422 pool_exhausted` (the excess belongs in `overage_minutes`), `422 pool_expired`,
  `422 unknown_slot`, `422 not_per_minute`, `403 workspace_scope` — each parks the report for staff.
- `status = provisional` reports carry the open day's provisional minutes and never close anything; `final` reports
  carry the closed day. The covered `billing_days.status` becomes `reported` when Ever Now acknowledges the final
  report.
- **Late events → adjustment reports.** A closed-day correction (§4.10) is sent as **version n** with
  `previous_minutes` of version n−1 (golden rows G11, G16, G20); Ever Now applies the difference to the buyer's balance
  and its Gauzy feed. Versions are idempotent (`idempotency_key` includes the version) and never reused.
- Failures retry with backoff for 24 h, then raise a staff item; reconciliation R6 (§6.7) finds any closed day without
  an acknowledged final report. The report never carries prices: Ever Now values minutes itself from its own order
  data.
- A self-hosted Ever Ops listing on Ever Now sends the same reports with its own workspace credentials. Direct and
  Ever Works engagements are not reported to Ever Now (Ever Works gets its own usage push, §11.2).

### 10.3 Gauzy time logs for direct engagements

For Ever Now engagements Gauzy is fed by **Ever Now's** connector from the usage reports. Ever Ops → Gauzy
for direct engagements is an **option, off by default** (`gauzy.sync`), using the same connector crate (§12).

### 10.4 Weekly usage statement (customer)

Job `statement.weekly(org_id, week_start)` at **Monday 06:00 `billing_tz`** for every org with activity, after Sunday's
day close (02:00) — one statement per provider the org works with:

1. Collect, for the week `[Mon 00:00, next Mon 00:00)` local: posted `pool_consumptions` of every pool kind, approved
   `human_time_entries`, adjustments for earlier days (§4.10 step 5), credits (`billing_adjustments.kind =
   'minutes_credit'`).
2. Build lines (`usage_statement_lines`), sorted by date then subject:
   - **per instance per day**: `"Jolt Crane — Virtual Senior Engineer (instance 2) — Mon 2 Nov 2026"`, 6.4 h, drawn
     from Ever Now slot `0192f3b8-…` (value $185.60 at the price paid) or "trial" / "credit" / "direct — billed by Sample Agency",
     link `diary_url = https://ops-app.ever.co/instances/<id>/diary/2026-11-02`;
   - **per team per day** (§4A): `"Jigsaw Squad — team-hours — Mon 2 Nov 2026"`, 5.2 team-hours (billed as a team) with
     the member breakdown;
   - **per human per day**: `"Ada L. — Senior Engineer — Tue 3 Nov 2026"`, 2.0 h;
   - **extra human hours** (pre-agreed operator pairing, `human_time_entries.kind = 'extra_operator'`): `"Operator
     session — architecture pairing (approved 2 Nov by J. Doe) — Mara V., Lead — 2.0 h"`;
   - **adjustments**: `"Adjustment — Jolt Crane (instance 2) — Mon 26 Oct 2026 — late meter data — −0.2 h"`;
   - **balances**: per Ever Now slot, hours remaining and `expires_at`; the "Buy more hours on Ever Now" link.
3. The statement is sent by e-mail (PDF + portal link) and kept in `usage_statements`. It is not a tax document and
   asks for no payment.

### 10.5 Direct engagements: billed by the provider outside Ever Ops

For a direct engagement the provider gets the same weekly statement plus `usage-<engagement>-<week>.csv` (`date,
instance, subject, minutes, task_ids, diary_url`) and — only once the Gauzy option is enabled — the time logs in
its Gauzy (§12). The provider invoices its client with its own tools. Ever Ops records no money
for it; the provider's Ever One usage for the engagement is recharged at cost (§11A.5).

### 10.6 Corrections

A correction of metered minutes is always a new version of the day (§4.10) and an adjustment report to Ever Now; a
goodwill correction is a `staff_credit` pool (minutes). Ever Ops issues no credit notes; any money returned to a buyer is
Ever Now's decision (refund, dispute) and flows back as a webhook (§8.3, §11.1).

### 10.7 Payment problems

Ever Ops runs no dunning towards buyers — it bills none. An Ever Now dispute on an order puts a hold on the engagement's
instances drawing on it (`payment_overdue`, §5.5) until Ever Now resolves it; an Ever Works non-payment notice does the
same for Ever Works engagements; the provider of a direct engagement may request a hold for its own client. Towards
providers, an at-cost usage invoice (§11A.4) follows: D+0 issued, D+15 due, D+30 the provider's listings are paused and
a staff item opens, D+60 the provider may be suspended (provider agreement).

---

## 11. Channel settlement

Money map per channel. **One take, once:** the platform take is
Ever Now's 5 % + 10 % on Ever Now sales; the provider's payable is gross − 10 % − Ever One usage at cost on every paid
channel; Ever Ops adds no fee anywhere.

| Channel | Customer pays | Documents | Money reaches the provider | Ever Ops's fee | Section |
|---|---|---|---|---|---|
| **Ever Now** (Ever Ops profiles of the hosted Ever Ops) | Ever Now checkout (list + Ever Now's 5 %) | Ever Now receipt, **Ever Ops = seller of record** + Ever Ops usage statement | **Ever Now pays Ever Ops**; Ever Ops payout run → provider (§11A) | **none** (Ever Now keeps its 5 % + 10 %; the provider bears the 10 % via the split) | §8, §11.1 |
| **Ever Now, self-hosted Ever Ops listing** | Ever Now checkout | Ever Now receipt naming the workspace owner | Ever Now pays the **workspace owner** directly | none | §11.5 |
| **Ever Works** | Ever Works invoice (its Stripe meter) at the mirrored price + 5 % | Ever Works | EW → Ever Ops (seller of record) monthly settlement of list − 10 % → Ever Ops payout run | none (the same 5 % + 10 % once, collected by Ever Works' billing; the take goes to Ever Co. LTD by partner settlement) | §11.2 |
| **Direct** (the provider bills its client) | the provider, outside Ever Ops | the provider's own | already with the provider | none | §11.4 |

### 11.1 Ever Now (humans, agents, teams)

**Ever Now pays Ever Ops, which pays the provider.** Ever Now is the commerce master; for every Ever Ops
profile of the hosted instance **Ever Ops is the seller of record**. The profile's Ever Now account (one account = one
handle) sits in the provider's **seller workspace**, created and managed by Ever Ops through the seller-workspace API;
its payout destination is **Ever Ops's** connected account on Ever Now's Stripe platform (or a per-profile
connected account owned by Ever Ops, `EVER_OPS_EVER_NOW_PAYOUT_ACCOUNT`; default: one account). Ever Now charges the buyer list (or the discounted block
price) + 5 %, keeps its 5 % + 10 %, and pays Ever Ops the rest. **Ever Ops charges no fee**; the provider bears Ever Now's
10 % seller fee through the split, so its payable is list − 10 % on every sale.

- **Inbound (Ever Now's real names):** `time.slot_won` (`sale_type` `auction` / `buy_now` / `trial`, §8.1),
  `time.slot_started`, `time.slot_ended`, `time.slot_cancelled` (release the operator slot; the pool is dropped),
  `trial.applied` / `trial.approved` / `trial.declined` / `trial.expired` (§9.1), `money.refund_started` /
  `money.refund_settled` / `money.refund_failed` (§8.3), `escrow.disputed` / `escrow.resolved` (below), the outbound
  `payout.paid` (below), `listing.updated` (the price mirror, §7.1), `feedback.revealed`; Standard Webhooks signatures,
  dedupe on the body `id`, each event read back from Ever Now's API before it changes anything.
- **Agent purchase:** §8.1. Example: 20 h × $29 = $580 gross; no money entry at import; each day's final report of, say,
  5 h settles $145 − Ever Now's 10 % = $130.50 into `asset:recv:ever` (§6.2). The buyer's +5 % is Ever Now's revenue
  and never enters Ever Ops's books.
- **Human purchase** (a human profile linked to Ever Ops): a human engagement (§4B) with a `ever_now_slot` pool of
  the human's subject; approved `human_time_entries` (Ever Ops timer, or the provider's tracker plugin) consume it; same
  import entry, `rev:provider_services:<p>:human:<role>` on consumption.
- **Team purchase:** one engagement; pool subject `team:<team_id>`; consumption per the team's mirrored `billing_mode`
  (§4A). For `per_member` teams Ever Now sells at the team's reference rate (sum of member rates) and the usage report
  carries the member lines.
- **Payouts (settlement per report):** Ever Now settles each accepted usage report and transfers the settlements in
  tranches on the seller's payout cadence (its existing tranche transfers) — for Ever Ops profiles the seller of record is
  Ever Ops (Ever Co. LTD). Each transfer publishes `payout.paid {payout_id, workspace_id, amount_minor, lines: [{slot_id,
  report_id?, kind: usage | trial_fee | adjustment | refund_clawback, minutes?, amount_minor}]}` (or is swept from
  `GET /v1/seller-workspace/payouts`, into `ever_now_payout_import`) → `ever.payout` (rail `ever_now`) for the listed
  lines; an unmatched remainder → staff item (R4).
- **Refunds / money-back:** §8.3; no provider effect for unused minutes.
- **Disputes and chargebacks on Ever Now:** `escrow.disputed` (Ever Now freezes the pool's further settlement slices)
  holds instances drawing on it (§5.5); `escrow.resolved` `released` → resume; `refunded` → `purchase.revoke_min` for the
  unused minutes and,
  for minutes already consumed, `ever.clawback` (what Ever Now withholds from Ever Ops) and `provider.clawback` (the
  provider's share, §11A.3).
- **Consumption** of a `ever_now_slot` pool posts `usage.recognize` against the pass-through account and `usage.split`
  (§6.2): Ever Now's fee share back from `exp:channel_fee:ever`, the rest to the provider's payable. Ever One usage is
  recharged at cost monthly (§11A.5).
- **Unused minutes** stay usable with the same provider until the pool's `expires_at` (Ever Now's); refunds and the expiry
  rule are Ever Now's (§8.4).

### 11.2 Ever Works (agents)

- Enable webhook creates the engagement (`channel = 'ever_works'`, `everworks_workspace_id`) and an `everworks_postpaid`
  pool bound to the instance; caps come from Ever Works (`billing_caps` rows created by the webhook).
- **Usage push:** job `everworks.usage_push` hourly at :10 sends, for every Ever Works instance, the billable minutes of
  each hour bucket whose value changed since the last push: `POST <ever-works>/v1/marketplace/usage` with
  `{ "idempotency_key": "cm:<instance>:<hour_bucket>:v<version>", "workspace_id", "listing": "agent:<provider>/<slug>",
  "hour_bucket": "2026-11-02T09:00:00Z", "billable_minutes": 54, "previous_billable_minutes": 48,
  "unit_price_minor_per_hour": 2900, "currency": "USD", "instance_id" }` — the unit price is the **mirrored Ever Now
  price** (§7.2). Ever Works turns it into Stripe meter events on its own account (set semantics: they meter
  `billable_minutes − previous`). Provisional values are sent (live usage for their UI); a closed-day correction is
  sent as a new version. Team engagements push team-minutes with `listing: "team:<provider>/<team-slug>"`.
- **Partner settlement:** Ever Works bills its customer the mirrored price + the 5 % buyer fee and retains the
  **same 10 % seller fee once** — Ever Works' billing collects the take and passes it to Ever Co. LTD by partner settlement,
  and settles the seller amount to Ever Ops as seller of record; day close posts
  `everworks.accrue` (gross through the pass-through account, the take to `exp:channel_fee:everworks`, the remittance
  to `asset:recv:everworks`) followed by `usage.split` (provider payable = gross − 10 %). Monthly, on the 5th, job
  `everworks.settlement_statement` produces `settlement_statements` (period, minutes, gross, EW take, net, per workspace
  **and per provider**) and sends it to Ever Works; when Ever Works transfers, staff (or the bank-feed job) records
  `everworks.settle` (rail `everworks`). Ever Works ↔ Ever Ops is a partner relationship under a written agreement.
- If Ever Works reports a customer non-payment, the loss is Ever Works' unless the partner agreement says otherwise;
 Ever Ops never suspends on their behalf except via their disable webhook or a non-payment hold (§5.5).
  Provider payouts for Ever Works usage are released only for periods Ever Works has settled (§11A.2 eligibility), so a
  late EW transfer delays, but never reverses, a provider payout.

### 11.3 Contracts on an outside marketplace (Upwork)

Ever Ops charges nothing for a contract a person holds on Upwork; that marketplace bills it. A provider that wants the
contract visible in Ever Ops opens an engagement with `channel = 'direct'`, source `upwork`, which records the contract
(`external_contract_ref`, people assigned). Hours tracked there can be recorded as weekly totals in
`external_hours(engagement_id, person_id, week_start, minutes, source = 'upwork')`, for the provider's utilization and
margin reports. No money entries.

### 11.4 Direct engagements (no money inside Ever Ops)

The provider opens an engagement through the direct door (onboarding §3) with `channel = 'direct'` (source
`provider_site`, `upwork` or `offline`). Ever Ops:

1. creates a `direct` pool (unbounded, no value) and meters as usual (§4, §4A, §4B); caps (§5.4) apply if the provider or
   customer sets them; provider-granted trials are possible (§9.1 step 5);
2. posts at day close only the MIN entry `direct.consume` — **no money entry**, no usage report to Ever Now;
3. produces the weekly usage statement + CSV (§10.5) and, with the Gauzy connector enabled, the provider's time logs
   (§12);
4. recharges the engagement's Ever One usage to the provider at cost (§11A.5), netted against the provider's payouts or
   invoiced (§11A.4).

Typical use: an agency's existing clients. The customer still
accepts the Ever Ops operations terms for the platform part.

### 11.5 Self-hosted Ever Ops (metering + statements only)

A self-hosted instance runs `EVER_OPS_MONEY_MODE = statements_only` (A14): pools, MIN entries,
usage statements and — if it lists on Ever Now — usage reports are produced exactly as on the hosted service, but Ever
Ops records no money movement and runs no payout run. If the instance lists on **Ever Now** (hosted or self-hosted)
through the seller-workspace API with its own credentials, its **workspace owner is the seller of record** and
Ever Now pays it directly; the purchase values Ever Now sends are kept on the pools and shown on the statements so the
operator can reconcile them with its Ever Now payouts. Ever One usage is shown per instance and billed by whoever runs
that Ever One under its own terms. Selling and payments for a self-hosted operator are Ever Now's — hosted, or
self-hosted.

---

## 11A. Provider payouts (Stripe Connect)

### 11A.1 Accounts

Each provider with Ever Now or Ever Works sales has one Stripe **connected account** on Ever Ops's platform account
(`providers.stripe_account_id`, created during provider onboarding; account
type **Express** by default for third-party providers, **Standard** allowed for providers that already run Stripe — e.g. Sample
Agency's existing account can be connected as Standard). Onboarding is done by the provider admin from the provider
portal (Stripe-hosted onboarding link); `account.updated` webhooks keep `payouts_enabled` / `requirements` mirrored. A
provider whose account is not `payouts_enabled` accrues payables but is never paid. A provider with only direct
engagements needs no account.

### 11A.2 Payout run

Job `payouts.run(period)` on `PAYOUT_DAY` (15th, 06:00 UTC) for the previous calendar month (`PAYOUT_SCHEDULE` monthly,
net 15), per provider, in one transaction per provider:

1. **Eligibility:** all billing days of the period closed (§6.6 step 2); payables from Ever Now minutes eligible once the
   matching `ever.payout` is posted (a late Ever Now payout delays, never reverses, a provider payout); Ever Works periods
   included only once `everworks.settle` for that period is posted; holdbacks matured up to today released
   (`holdback.release`).
2. **Netting** (§11A.4): receivables (Ever One usage at cost not covered by the payable, clawback remainders, negative
   balances) are netted against the payable (`receivable.net`).
3. **Amount** = `provider:payable:<p>` balance after netting, including trial verification fees in full. If
   `< PAYOUT_MIN_MINOR`, roll over (statement says so). If negative: no transfer; the negative balance stays in
   `provider:receivable` and is invoiced at cost after `NEGATIVE_BALANCE_INVOICE_DAYS`.
4. **Transfer:** Stripe `POST /v1/transfers {amount, currency: usd, destination: <stripe_account_id>, transfer_group:
   "payout:<provider>:<YYYY-MM>", metadata: {payout_run_id, provider_id}}`, idempotency key `po:<provider>:<YYYY-MM>`.
   The Stripe platform balance must cover it (Ever Ops keeps a float equal to the sum of eligible payables, funded by Ever
   Now's and Ever Works' remittances; a shortfall parks the job and pages finance).
5. On `transfer.created` (and the transfer object retrieved, a delivery is a hint): post `provider.payout`;
   `transfer.reversed` → `provider.payout_reversal` + finance item. Job `stripe.transfer_import` fills
   `stripe_transfer_import` daily (R10).
6. Generate the **payout statement** (§13.6) for the period and e-mail it to the provider's finance contacts.

Sample Agency gets the same terms as every provider: the standard holdback, the same run.

### 11A.3 Holdbacks, refunds, disputes and clawbacks

- **Holdback:** `HOLDBACK_BPS` of every split's payable is withheld (`holdback.withhold`) and released after
  `HOLDBACK_DAYS` (60 days rolling, covering the 14-day dispute window of §15.3 and typical card chargeback windows for
  B2B on Ever Now). One value for every provider, Sample Agency included: 10 % / 60 days, staff-editable
  with an audit row, never retroactive. Trial verification fees are not held back.
- **Money-back of unused hours** (§8.3): no provider effect (never split).
- **Customer dispute of metered hours** (§15.3) resolved with a credit: a `staff_credit` pool and, where the minutes
  were drawn from an Ever Now purchase, a negative `usage.adjust` → negative `usage.split` (reduces payable or holdback;
  Ever Now's fee share is reversed through `exp:channel_fee:ever`) plus an adjustment report so Ever Now restores the
  buyer's balance.
- **Chargeback lost on Ever Now** on a slot whose minutes were reported and settled: Ever Now claws the net back from Ever Ops
  (`ever.clawback`); Ever Ops recovers the provider's share with `provider.clawback` — from its holdback first, then its
  payable, then as a receivable; Ever Now's fee share is Ever Now's matter. Unused minutes of that order are revoked
  (`purchase.revoke_min`).
- **Provider offboarding:** unused minutes are reported to Ever Now for refund; payouts continue until the last holdback
  matures; a negative balance at exit is invoiced immediately at cost (provider agreement).

### 11A.4 Receivables from providers

A provider owes Ever Ops only **Ever One usage at cost** not covered by its payables (typically a provider with only
direct engagements, or a month of trials) and **clawback remainders**. Monthly, job `receivables.provider_statement` (on
the 5th) totals them per provider:

1. if the provider's payable at the next payout run covers them → netted (`receivable.net`), shown on the statement;
2. else, once the balance has been negative for `NEGATIVE_BALANCE_INVOICE_DAYS` (or immediately at provider exit) → Ever
   Ops issues an **at-cost Ever One usage invoice** (prefix `CMU-`, net 15, tax per §7.4), paid by bank transfer or card →
   `receivable.settle`; dunning per §10.7.

### 11A.5 Ever One usage recharge (at cost)

Monthly, from Ever One's signed **`CostStatement`** only (Ever One's provisioning spec §9.3; the inference-gateway
statement is evidence, never booked twice), job `billing.platform_usage_recharge` posts `usage.recharge` per provider (kinds
`machine`, `storage`, `egress`, `inference` of its instances — `ai_credits` is not a kind — incl. trials, eval runs and direct engagements) **at cost**. The statement lists it
per instance and per engagement. Always passed through at cost, no margin, for every provider. Human engagements
have no usage.

---

## 12. Gauzy / Ever Teams sync (shared connector crate, direct engagements)

**Where Gauzy is fed from.** The **Gauzy connector lives in Ever Now**: a seller-level
integration that turns sold slots and delivered hours into Gauzy time logs and invoices for any seller, including
sellers without Ever Ops. For Ever Ops profiles, Ever Ops **reports its metered minutes to Ever Now** (the usage reports of §10.2),
so Gauzy gets one feed per seller. Ever Ops runs the **same connector crate** itself only for engagements that never
touched Ever Now — **direct engagements** (§11.4) and self-hosted instances without Ever Now — as an **option,
off by default** (`gauzy.sync`), for providers that enable it, with that provider's credentials, mirroring only
that provider's engagements. Ever Ops's own ledger, statements and payouts never depend on it. The rules below are the
crate's behaviour wherever it runs.

### 12.1 Model mapping

| Ever Ops (for one provider) | Gauzy entity | Endpoint (prefix `/api`) | Key fields we set |
|---|---|---|---|
| (vendor) the provider, e.g. Sample Agency | `Organization` | none — configured per provider in `provider_integrations` (organization id, tenant id) | — |
| `organizations` (customer of this provider) | `OrganizationContact` | `POST /organization-contact`, `PUT /organization-contact/:id` | `name`, `contactType: "CLIENT"`, `primaryEmail` (billing e-mail), `primaryPhone`, `notes: "ever-ops org <uuid>"`, `tenantId`, `organizationId` |
| `engagements` | `OrganizationProject` | `POST /organization-projects`, `PUT /organization-projects/:id` | `name: "<client> — <engagement code>"`, `organizationContactId`, `billing: "RATE"`, `billable: true`, `currency: "USD"`, `owner: "CLIENT"`, `public: false`, `startDate`, `endDate`, `code: <engagement code>` |
| `agent_instances` | `Employee` (+ its `User`) | `POST /employee`, `PUT /employee/:id` | user `{firstName: <agent first name>, lastName: "<last name> #<n>", email: "instance-<short id>@agents.sample-agency.example.com"}`, `startedWorkOn`, `short_description: "Virtual Senior Engineer — AI agent operated by <operator> via Ever"`, `billRateValue` (the provider's own rate for the direct engagement, entered by the provider in the connector settings — Ever Ops holds no price), `billRateCurrency: "USD"`, `employeeLevel: "AI Agent"`, tags `["ai-agent", "tier:senior", "agent:jolt-crane"]`, `isTrackingEnabled: false`, `allowManualTime: true` |
| `people` (humans) | existing `Employee` | lookup by e-mail; no rate written by Ever Ops | — |
| `billable_minutes` (per instance per hour bucket) | `TimeLog` | `POST /timesheet/time-log`, `PUT /timesheet/time-log/:id` | below |
| weekly close | `Timesheet` | `PUT /timesheet/submit` `{ids, status: "submit"}`, `PUT /timesheet/status` `{ids, status: "APPROVED"}` | |

Gauzy has no native "AI agent" employee type and no time-log source for us; we mark agents with `employeeLevel` + tag
and use `logType: "MANUAL"`. Team engagements: one time log per member instance and hour
bucket (member billable minutes, §4A.3 item 4), plus the team-minute total in the project description of the week.
Invoices in Gauzy for a direct engagement are the provider's own act in Gauzy; the crate creates none.

### 12.2 Time logs

One Gauzy time log **per instance per hour bucket with billable minutes > 0**, synthetic but exact:

```json
POST /api/timesheet/time-log
{
  "tenantId": "…", "organizationId": "…",
  "employeeId": "<gauzy employee of the instance>",
  "projectId": "<gauzy project of the engagement>",
  "organizationContactId": "<gauzy contact of the org>",
  "logType": "MANUAL",
  "startedAt": "2026-11-02T09:00:00.000Z",
  "stoppedAt": "2026-11-02T09:54:00.000Z",
  "isBillable": true,
  "description": "Jolt Crane #2 — 54 min billable (56 min worked) — tasks: ENG-412, ENG-415 — diary https://ops-app.ever.co/instances/…/diary/2026-11-02#h09",
  "reason": "ever-ops meter cm:0192f3a4…:2026-11-02T09:00Z:v1"
}
```

- `stoppedAt − startedAt = billable minutes` of the bucket, so Gauzy's timesheet total equals what we meter
  (trial and credit minutes included: Gauzy shows work, the provider's invoice decides price; trial logs carry
  `isBillable: false`).
- Human hours flow the other way: humans track time in Ever Teams; job `timesheets.import_gauzy_humans`
  (hourly) reads `GET /api/timesheet/time-log?…` for engagement projects and writes `human_time_entries`
  (source `gauzy`, `gauzy_time_log_id`), which then go through the same rounding (§4.8) and allocation.

### 12.3 Idempotency

Gauzy has no idempotency keys and `/integration-map` exposes no routes (`IntegrationMapController` is
empty), so we keep the map ourselves: `gauzy_links(local_kind, local_id, gauzy_entity, gauzy_id,
payload_hash, version, status, last_error, synced_at)` with `UNIQUE(local_kind, local_id)` (`local_id` of a
time log = `<instance>:<hour_bucket>`). Before every create:

1. look up `gauzy_links`; exists → `PUT` if `payload_hash` changed, else skip;
2. missing, but a previous attempt timed out (`status = 'unknown'`) → search Gauzy
   (`GET /api/timesheet/time-log?employeeIds[]=…&startDate=…&endDate=…`) for a log whose `reason` contains
   our key; found → adopt its id; not found → create;
3. store the returned id in the same transaction as `complete_job`.

### 12.4 Schedule

| Job | When | What |
|---|---|---|
| `timesheets.sync_gauzy` | hourly at :20 UTC | direct engagements only: entities changed since last run; time logs for buckets whose current version changed (provisional included, so Ever Teams shows today) |
| `timesheets.sync_gauzy_weekly` | Monday 07:00 `billing_tz` | submit + approve the previous week's timesheets of agent employees (`CAN_APPROVE_TIMESHEET` on the service user) |
| `timesheets.reconcile_gauzy` | nightly 03:00 UTC | R5 for the last 35 days; fixes drift by re-pushing |

### 12.5 Corrections

- Before the Gauzy timesheet is approved: `PUT /api/timesheet/time-log/:id` with the new `stoppedAt`.
- Bucket value becomes 0: `PUT` with `stoppedAt = startedAt` is refused by Gauzy validation, so the log is
  soft-deleted with `DELETE /api/timesheet/time-log?logIds[]=<id>` **without** `forceDelete` (Gauzy soft
  delete keeps the row, so nothing is removed) and `gauzy_links.status = 'zeroed'`.
- After approval: never edit; push the delta as an extra log in the next open week (`description: "Adjustment for Mon
  26 Oct …"`, positive) or, for negative deltas, leave the correction to the provider's own invoice and record
  `gauzy_links.status = 'superseded_by_adjustment'`.

### 12.6 Service account and permissions

A dedicated Gauzy user per provider — for Sample Agency `svc-sample-agency-billing@sample-agency.example.com` in the
Sample Agency organization — with a role holding `ALLOW_MANUAL_TIME`, `ALLOW_MODIFY_TIME`, `ALLOW_DELETE_TIME`,
`TIMESHEET_EDIT_TIME`, `CAN_APPROVE_TIMESHEET`, `ORG_EMPLOYEES_EDIT`, `ORG_CONTACT_EDIT`, `ORG_PROJECT_ADD`. Its token
lives in the secret store, written by the provider through the provider
portal's secret form, synced by ESO; never in Git.

### 12.7 Rate limiting and failures

At most 5 requests/s to Gauzy, one in-flight job per org. HTTP 5xx/timeouts → `Retry` with backoff;
HTTP 4xx validation → `Park` with the response body (secrets redacted) and a staff item. Gauzy unavailable does **not**
block metering, statements or payouts: time logs wait and are pushed when Gauzy returns.

### 12.8 Production guard

`api.gauzy.co` is Gauzy's production API. Only Ever Ops's **prod** environment may point a provider's
Gauzy connector (`provider_integrations.base_url`) at it; dev/stage use the Gauzy stage API and
a stage tenant. The worker refuses to run the connector if `EVER_OPS_ENV != prod` and any configured Gauzy URL host is
`api.gauzy.co`.

---

## 13. Reports

All reports are SQL views or materialized views refreshed nightly (`REFRESH MATERIALIZED VIEW
CONCURRENTLY`) and exposed in admin (scope `platform.billing.read`) and as CSV. Every report carries `provider_id`; the
provider portal exposes the same views filtered by RLS to the viewer's provider (scope `provider.billing.read`),
Ever Ops staff see all providers.

### 13.1 Gross margin per agent-hour by tier, client and provider

Value per instance-hour bucket = Σ `pool_consumptions.amount_minor` (posted; the gross value at the price paid on Ever
Now or the mirrored Ever Works price; for a team engagement apportioned to member instances by their share of the team
slots they worked in). Costs: `llm_usage_hourly.cost_micro_usd` (from Ever One's **inference gateway**), machine cost
apportioned per hour of the machine's life (Ever One cost report), operator share = operator loaded cost per hour ÷
number of instances that operator had working in that hour (operator costs are the provider's and are entered by the
provider), and Ever Now's 10 % channel fee (the provider bears it). The Ever Ops staff view has no platform margin to
show — Ever Ops takes no fee and the at-cost recharge nets to zero; it shows volumes and the Stripe Connect costs the
platform bears. Direct engagements have no value and appear in the cost columns only. Group the final query also by
`provider_id` (join `engagements`).

```sql
CREATE MATERIALIZED VIEW margin_instance_hour AS
WITH rev AS (
  SELECT instance_id, hour_bucket, SUM(minutes) AS minutes, SUM(amount_minor) AS revenue_minor
  FROM pool_consumptions WHERE status = 'posted' AND pool_id IS NOT NULL
  GROUP BY 1, 2),
llm AS (
  SELECT instance_id, hour_bucket, SUM(cost_micro_usd) / 10000.0 AS llm_minor,
         SUM(input_tokens + cache_read_tokens + cache_write_tokens + output_tokens) AS tokens
  FROM llm_usage_hourly GROUP BY 1, 2),
mach AS (
  SELECT ai.id AS instance_id, mc.hour_bucket, mc.cost_minor_per_hour AS machine_minor
  FROM machine_cost_hourly mc JOIN agent_instances ai ON ai.machine_id = mc.machine_id),
op AS (
  SELECT a.instance_id, b.hour_bucket,
         ocr.loaded_cost_minor_per_hour::numeric
           / COUNT(*) OVER (PARTITION BY a.operator_person_id, b.hour_bucket) AS operator_minor
  FROM assignments a
  JOIN billable_minutes b ON b.instance_id = a.instance_id AND b.is_current AND b.billable_minutes > 0
       AND b.hour_bucket <@ a.active_during
  JOIN operator_cost_rates ocr ON ocr.person_id = a.operator_person_id
       AND b.hour_bucket <@ tstzrange(ocr.valid_from, ocr.valid_until)
  WHERE a.role = 'lead_operator')
SELECT ai.org_id, ap.tier, rev.instance_id, rev.hour_bucket, rev.minutes, rev.revenue_minor,
       COALESCE(llm.llm_minor, 0) AS llm_minor, COALESCE(mach.machine_minor, 0) AS machine_minor,
       COALESCE(op.operator_minor, 0) AS operator_minor, COALESCE(llm.tokens, 0) AS tokens
FROM rev
JOIN agent_instances ai ON ai.id = rev.instance_id
JOIN agent_profiles ap ON ap.id = ai.agent_profile_id
LEFT JOIN llm  USING (instance_id, hour_bucket)
LEFT JOIN mach USING (instance_id, hour_bucket)
LEFT JOIN op   USING (instance_id, hour_bucket);

-- margin per agent-hour by tier and client, per month (revenue_minor is gross value; subtract 10 % channel fee for Ever Now pools)
SELECT date_trunc('month', hour_bucket) AS month, tier, org_id,
       SUM(minutes) / 60.0 AS agent_hours,
       SUM(revenue_minor) / 100.0 AS revenue_usd,
       SUM(llm_minor + machine_minor + operator_minor) / 100.0 AS cost_usd,
       (SUM(revenue_minor) - SUM(llm_minor + machine_minor + operator_minor))
         / NULLIF(SUM(minutes) / 60.0, 0) / 100.0 AS margin_usd_per_agent_hour,
       1 - SUM(llm_minor + machine_minor + operator_minor) / NULLIF(SUM(revenue_minor), 0) AS gross_margin_pct
FROM margin_instance_hour GROUP BY 1, 2, 3 ORDER BY 1 DESC, 2, 3;
```

Trial and credit hours carry cost and zero value; they are reported in a separate column (`promo_cost_usd`) from the
same view filtered on pool kind.

### 13.2 Tokens per working hour per release

```sql
SELECT me.release, ap.tier,
       SUM(l.input_tokens + l.cache_read_tokens + l.cache_write_tokens + l.output_tokens)
         / NULLIF(SUM(b.working_seconds) / 3600.0, 0) AS tokens_per_working_hour,
       SUM(l.cost_micro_usd) / 1e6 / NULLIF(SUM(b.working_seconds) / 3600.0, 0) AS model_usd_per_working_hour
FROM billable_minutes b
JOIN LATERAL (SELECT release FROM meter_events m
              WHERE m.instance_id = b.instance_id AND m.effective_at < b.hour_bucket + interval '1 hour'
              ORDER BY m.effective_at DESC LIMIT 1) me ON true
JOIN llm_usage_hourly l ON l.instance_id = b.instance_id AND l.hour_bucket = b.hour_bucket
JOIN agent_instances ai ON ai.id = b.instance_id
JOIN agent_profiles ap ON ap.id = ai.agent_profile_id
WHERE b.is_current AND b.hour_bucket >= now() - interval '30 days'
GROUP BY 1, 2 ORDER BY 3 DESC;
```

### 13.3 Operator load

Instances per operator (active assignments), working hours supervised per day, needs-a-look items created/closed,
median and p90 review latency (`approvals.decided_at − approvals.created_at`), SLA breaches per tier (onboarding §7),
and **slot utilisation** (booked vs available operator slots — what drives the next-slot date Ever Now shows):

```sql
SELECT p.display_name AS operator,
       COUNT(DISTINCT a.instance_id) FILTER (WHERE upper_inf(a.active_during)) AS active_instances,
       percentile_cont(0.5) WITHIN GROUP (ORDER BY extract(epoch FROM ap.decided_at - ap.created_at)) / 60 AS median_review_min,
       percentile_cont(0.9) WITHIN GROUP (ORDER BY extract(epoch FROM ap.decided_at - ap.created_at)) / 60 AS p90_review_min
FROM assignments a
JOIN people p ON p.id = a.operator_person_id
LEFT JOIN approvals ap ON ap.instance_id = a.instance_id AND ap.decided_by_person_id = a.operator_person_id
     AND ap.created_at >= now() - interval '30 days'
WHERE a.role = 'lead_operator'
GROUP BY p.display_name ORDER BY active_instances DESC;
```

### 13.4 Trial conversion

```sql
SELECT date_trunc('month', granted_at) AS cohort,
       COUNT(*) AS trials,
       COUNT(*) FILTER (WHERE converted_at IS NOT NULL) AS converted,
       COUNT(*) FILTER (WHERE converted_at <= granted_at + interval '30 days') AS converted_30d,
       AVG(first_paid_amount_minor) FILTER (WHERE converted_at IS NOT NULL) / 100 AS avg_first_payment_usd,
       percentile_cont(0.5) WITHIN GROUP (ORDER BY extract(epoch FROM converted_at - granted_at) / 86400)
         FILTER (WHERE converted_at IS NOT NULL) AS median_days_to_convert
FROM trial_grants GROUP BY 1 ORDER BY 1 DESC;
```

### 13.5 Receivables aging (Ever Now, Ever Works, providers)

Ever Ops has no customer accounts receivable. It watches what is owed **to** it: Ever Now remittances for imported
purchases, Ever Works settlements, and provider receivables (at-cost usage, clawback remainders).

```sql
SELECT 'ever_now' AS debtor, ep.provider_id,
       SUM(ep.net_minor) FILTER (WHERE now() - ep.purchased_at <= interval '30 days')   AS d0_30,
       SUM(ep.net_minor) FILTER (WHERE now() - ep.purchased_at >  interval '30 days'
                                   AND now() - ep.purchased_at <= interval '60 days')  AS d31_60,
       SUM(ep.net_minor) FILTER (WHERE now() - ep.purchased_at >  interval '60 days')   AS d60_plus
FROM entitlement_pools ep
WHERE ep.kind = 'ever_now_slot'
  AND NOT EXISTS (SELECT 1 FROM ever_now_payout_lines l WHERE l.slot_id = ep.ever_now_slot_id)
GROUP BY ep.provider_id
UNION ALL
SELECT 'provider', i.provider_id,
       SUM(i.amount_due_minor) FILTER (WHERE now() <= i.due_date),                               -- not yet due
       SUM(i.amount_due_minor) FILTER (WHERE now() >  i.due_date AND now() <= i.due_date + 30),  -- 1–30 days overdue
       SUM(i.amount_due_minor) FILTER (WHERE now() >  i.due_date + 30)                           -- over 30 days overdue
FROM provider_usage_invoices i WHERE i.status IN ('issued', 'partially_paid')
GROUP BY i.provider_id;
```

(`ever_now_payout_lines` lists the `slot_id` lines each Ever Now payout covered; `due_date` is a `date`; for Ever Now rows the
columns are days since purchase, for provider rows days past due.) An Ever Now remittance
older than 30 days raises a finance item (it holds back the provider's payout, §11A.2).

### 13.6 Payout statement (per provider per period)

Generated by the payout run (§11A.2) and on demand in the provider portal; PDF + CSV; the numbers come only from the
ledger (`provider_id` dimension):

| Section | Content |
|---|---|
| Summary | opening payable, gross value by channel (Ever Now, Ever Works), Ever Now's 10 % seller fee (and Ever Works' take) borne by the provider, **trial verification fees** received in full, Ever One usage recharged at cost, holdback withheld / released, clawbacks, receivables netted, payout amount and Stripe transfer id, closing payable / receivable. Ever Now's buyer fees are not shown (paid by buyers to Ever Now). Ever Ops fee: none. |
| Ever Now | minutes consumed per Ever Now slot (`slot_id`), gross at the price paid (incl. the provider's block discounts), Ever Now's seller fee share, net to the provider; Ever Now payouts to Ever Ops the period relied on; money-back refunds (unused minutes, no effect on the payable) |
| Trials | each trial: the Ever Now slot, the $9 line, the trial's Ever One usage |
| Direct engagements | metered hours per engagement (no money), their Ever One usage at cost |
| By engagement / team / agent / human | hours (team-hours for `team_rate` teams, member hours for `per_member` teams, human hours for human engagements), gross, channel fee, net; credits (cost, zero value) |
| Disputes and clawbacks | open disputes on Ever Now orders, outcomes, metered-hour credits issued, holdback movements |
| Ever One usage | `machine`, `storage`, `egress` and `inference` per instance (from Ever One's `CostStatement`), at cost |

In `statements_only` mode (self-hosted, §11.5) the same statement is produced from the pools' purchase values, labelled
"for reconciliation with your Ever Now payouts — not a payment".

### 13.7 Platform view (Ever Ops staff)

Per provider and month: minutes and gross value by channel, Ever Now remittances received vs outstanding (§13.5),
`rev:platform_usage` vs `exp:ever_one_usage` (equal: at cost), Stripe Connect costs borne by the platform, Ever Now expiry settlements passed
to providers, chargeback losses not recovered, payout volume, average holdback, days-to-payout, usage reports
acknowledged vs closed days (R6). Trial conversion (§13.4), operator slot utilisation (§13.3) and engagement counts per
channel (incl. direct) are also shown per provider.

---

## 14. Surfaces

### 14.1 Customer (ops-app.ever.co, `/v1/client/*`, Ever Ops session — e-mail link or a configured issuer such as Ever ID; roles from onboarding §6)

| Endpoint | Roles | Shows / does |
|---|---|---|
| `GET /orgs/{org}/hours/summary` | owner, member, viewer | balance per engagement and subject (hours, 1 decimal), trial remaining and its start date, caps, the next usage statement date, holds |
| `GET /orgs/{org}/usage?from=&to=&group=instance,day` | all | per instance per day: worked h:mm, billable h (1 decimal), excluded minutes with incident ids, pool used (Ever Now order, trial, credit, direct), value at the price paid where one exists; CSV export |
| `GET /instances/{id}/usage/{date}` | all | 24/23/25 hour rows: worked, billable, pool, task ids, link to diary hour `…/diary/{date}#h{HH}` |
| `GET /orgs/{org}/purchases` | owner, viewer | the Ever Now purchases per provider with used / remaining / `expires_at` / money-back until, the Ever Now slot references |
| `GET /engagements/{id}/buy-more` | owner | the linked profile's Ever Now checkout URL with `engagement_ref` (§8.2); no payment happens in Ever Ops |
| `GET /orgs/{org}/engagements/{id}/team-usage?from=&to=` | all | per team per day: team-hours (union, nearest 6 min), member breakdown (worked minutes per member) (§4A) |
| `PUT /orgs/{org}/caps` | owner | set/remove day/week caps per org/instance; takes effect immediately |
| `PUT /pools/{id}/pins` | owner | §5.7 |
| `GET /orgs/{org}/usage-statements`, `GET /usage-statements/{id}`, `GET /usage-statements/{id}/pdf` | owner, viewer | weekly usage statements (§10.4); receipts and refunds are on Ever Now |
| `POST /orgs/{org}/billing-disputes` | owner | dispute the metered minutes of a day or an hour (§15.3); money refunds are requested on Ever Now |
| `PUT /orgs/{org}/billing-profile` | owner | billing e-mail for statements, billing time zone (§4.6) |

### 14.2 Ever Ops staff (ops-admin.ever.co, `/v1/staff/*`, scopes + TOTP/WebAuthn)

Scopes in the closed vocabulary (Ever Now `crates/auth/src/scopes.rs` pattern): `BillingRead`, `BillingAdjust`,
`LedgerRead`, `LedgerClose`, `PayoutRun`, `ProviderHoldbackEdit`, `ProviderStatementRead`, `ReceivableRecord`,
`ReceivableWriteOff`.

| Endpoint | Scope | Rules |
|---|---|---|
| `POST /billing-adjustments` `{org_id, instance_id?, billing_day?, kind: minutes_credit \| minutes_debit, minutes, reason_code, reason_text, evidence_refs[]}` | `BillingAdjust` | `reason_text` ≥ 20 chars; `evidence_refs` (diary entry ids, ticket links) required for `minutes_debit`; above 10 h a second staff member approves (`approved_by ≠ created_by`); produces an adjustment report for Ever Now engagements |
| `POST /orgs/{org}/credits` | `BillingAdjust` | creates a `staff_credit` pool (minutes) |
| `POST /incidents` / `PUT /incidents/{id}` | `BillingAdjust` | §4.7 |
| `GET /ledger/accounts/{key}`, `GET /ledger/entries?reference=` | `LedgerRead` | read-only |
| `POST /accounting-periods/{p}/close` | `LedgerClose` | §6.6 |
| `PUT /providers/{p}/holdback` `{holdback_bps, holdback_days, reason}` | `ProviderHoldbackEdit` | effective-dated, never retroactive; two-person approval; providers notified 30 days ahead (provider agreement) |
| `POST /payout-runs/{period}` · `POST /payout-runs/{id}/hold` | `PayoutRun` | manual run or hold per provider (e.g. during a provider investigation); release needs a second person |
| `GET /providers/{p}/statement?period=` | `ProviderStatementRead` | §13.6 |
| `POST /provider-usage-invoices/{id}/payments` · `POST /provider-usage-invoices/{id}/write-off` | `ReceivableRecord` · `ReceivableWriteOff` | bank-transfer recording; write-off after 90 days with reason (§11A.4) |
| `POST /ever-now/sweep` | `BillingAdjust` | run the Ever Now order/refund/payout sweep now (§8.1 step 5) |

There is no fee-schedule or pricing endpoint: Ever Ops sets no prices and takes no fee. Every staff write appends an
`audit_events` row (`actor`, `scope`, `action`, `target`, `before`, `after`, `reason`, `provider_id`) in the same
transaction (Ever Now `staff.rs` `AuthorisedAction` pattern). Adjustments never edit meter data: they create pools,
adjustment versions or ledger entries.

### 14.3 Provider portal (ops-app.ever.co/provider, `/v1/provider/*`, provider roles; RLS by `provider_id`)

| Endpoint | Provider scope | Shows / does |
|---|---|---|
| `GET /listings`, `POST /listings/{id}/push` | `catalogue.edit` | the linked Ever Now profiles with their mirrored listing attributes (§7.1); "List on Ever Now" pushes operational facts and, on request, price / discounts / billing mode / availability through the seller-workspace API — Ever Now stores them and the mirror reflects the result |
| `GET /trial-applications`, `POST /trial-applications/{id}/approve` · `/reject` | `trials.decide` | mirrored Ever Now trial applications with the computed start slot; decisions relayed to Ever Now (§9.1) |
| `POST /engagements` `{customer, kind, channel: direct, …}` | `engagements.create` | open a **direct** engagement and invite the client (onboarding §3); no price or payment fields |
| `POST /orgs/{org}/credits`, `POST /billing-adjustments` | `billing.credit` | minutes credits on this provider's engagements (above 10 h a second provider user approves; Ever Ops staff see every one) |
| `POST /engagements/{id}/hold` | `billing.suspend` | hold a **direct** engagement's instances when its client has not paid the provider (§5.5) |
| `GET /statements?period=`, `GET /payouts` | `provider.billing.read` | §13.6, payout history with Stripe transfer ids |
| `GET /reports/*` | `provider.billing.read` | §13.1–13.4 filtered to the provider |
| `POST /stripe/onboarding-link` | `provider.admin` | Stripe Connect onboarding for payouts (§11A.1) |
| `GET /disputes`, `POST /disputes/{id}/response` | `billing.disputes` | the lead operator's response to a metered-hours dispute (§15.3 step 3) |

A provider never sees another provider's customers' data, even for a customer they share (a customer with two providers
appears to each provider with only that provider's engagements, pools and statement lines).

---

## 15. Edge cases

| # | Case | Handling |
|---|---|---|
| 1 | **Clock drift / NTP step on the VM** | durations from `mono_ms`; anchor algorithm §4.4; skew alarm; metering unaffected |
| 2 | **Instance crash mid-task** | interval closed at the last heartbeat (§4.5 W10); the task is resumed after reboot under a new `boot_id`; crash recovery time is `recovery`, not metered; repeated crashes (> 3/day) raise a needs-a-look |
| 3 | **Network partition, agent keeps working** | events spool locally and arrive later; open days re-roll; closed days adjust (§4.10) and produce adjustment reports; cap/balance enforcement is delayed by the partition — minutes beyond entitlement become overage and are written off |
| 4 | **Duplicate / replayed events** | `event_id` unique + `(instance, boot, seq)` unique; replays are counted as duplicates |
| 5 | **Event from another instance's certificate** | rejected `identity_mismatch`, high-severity audit |
| 6 | **Operator take-over** | the agent is `waiting/operator_takeover` while the operator's session is attached (the Fleet session daemon tells the instance agent); never metered as agent time |
| 7 | **Token budget exceeded** | `waiting/budget_stop`; the hour already worked stays metered |
| 8 | **Price change on Ever Now mid-day** | pools keep the price they were bought at (§5.2); the mirror updates for display and for the next purchase; Ever Works usage uses the mirrored price per hour bucket (§7.2), so a day may show two values |
| 9 | **Purchase on Ever Now while suspended** | the import transaction enqueues resume; work continues within ~2 minutes |
| 10 | **Money-back requested while an instance is working on that purchase** | Ever Now owns the pool state and decides from the minutes acknowledged so far (hourly provisional reports, §8.3); after `money.refund_settled` the instance moves to the next pool or is suspended `balance_exhausted`; only unused minutes are refunded |
| 11 | **Chargeback on Ever Now** | `escrow.disputed` → instances held; `escrow.resolved` `released` → resume; `refunded` → `purchase.revoke_min` of unused minutes and `ever.clawback` + `provider.clawback` for settled minutes (§11.1, §11A.3) |
| 12 | **Disputed hours** | §15.3 |
| 13 | **Currency rounding** | integers everywhere; cumulative apportionment for discounted purchases; EUR display half-even; largest remainder for splits (§7.5) |
| 14 | **DST** | UTC buckets, local billing days of 23/24/25 buckets (W9); weekly caps/statements count real days |
| 15 | **Leap day** | `expires_at` is Ever Now's and mirrored as a timestamp, so 29 Feb needs no special case in Ever Ops; reports by month use `date_trunc` |
| 16 | **Leap second** | not representable in Postgres timestamps; ignored |
| 17 | **Billing time zone change** | effective after the current week ends (§4.6) |
| 18 | **Instance moved to another engagement or org** | not allowed; a new instance is provisioned (keeps billing days unambiguous) |
| 19 | **Agent release upgrade mid-day** | `upgrade` reason → `ready`, not metered; tokens-per-release report splits at the switch |
| 20 | **Gauzy down** | direct-engagement time logs wait and are pushed later (§12.7); nothing else depends on Gauzy |
| 21 | **Ever Now webhook lost** | `ever_now.sweep_orders` every 15 min reads slots, refunds, disputes and payouts back from Ever Now's API (§8.1 step 5) |
| 22 | **Client deletes their account** | not a delete: org `archived_at`; ledger, statements, usage reports and meter data retained (legal retention, data model §11); personal data of users pseudonymised per DPA |
| 23 | **Human and agent both from one purchase?** | no: a purchase covers one Ever Now profile; human, agent and team profiles are distinct subjects |
| 24 | **Customer with two providers** | separate engagements, pools, caps per org or per instance (an org cap counts both providers' minutes; the portal says so), one usage statement per provider, separate payout statements |
| 25 | **Ever Now changes its fee rates** | each purchase carries the fee amounts Ever Now applied (`channel_fee_minor`); Ever Ops stores and passes them through; nothing to configure in Ever Ops |
| 26 | **Provider suspended or offboarded with open purchases** | customers keep using minutes with the provider's instances until the provider's end date; after it, unused minutes are reported to Ever Now and refunded there regardless of the money-back window (§8.3), and the provider's holdback covers any clawback; agency kill switch (security §7.4.3) freezes work but not metering history |
| 27 | **Team member replaced mid-day** | the team-minute union is computed over whichever members worked; the replaced member's instance minutes stay in its own `billable_minutes` for cost/diary |
| 28 | **Team engagement and a member sold alone to the same customer** | two engagements, two pools; a member instance belongs to exactly one engagement, so its minutes never count twice |
| 29 | **Ever Now channel (no Ever Ops fee)** | import, recognize and split as §11.1; the split posts no Ever Ops fee line (there is none) and credits `exp:channel_fee:ever` with Ever Now's share |
| 29a | **Human engagement with no time logged in a day** | no line, no entry (§4B) |
| 29b | **Automated agent member** | metered exactly like an operated one; only the console and the gate differ |
| 29c | **Direct engagement** | no balance, no money entries, no usage report; caps are the only stop; the provider bills from the statement (§11.4) |
| 29d | **Self-hosted instance** | `statements_only`: no rail entries, no payout run; statements carry purchase values for reconciliation (§11.5) |
| 30 | **Stripe platform balance insufficient on payout day** | job parks per provider, finance paged; payouts never partially transferred; retried when funds arrive (§11A.2) |
| 31 | **Connected account restricted** (`payouts_enabled = false`) | payable accrues; statement shows "payout pending — complete Stripe onboarding"; after 90 days Ever Ops staff contact the provider |

### 15.3 Disputed hours process

1. Within `DISPUTE_WINDOW_DAYS` the owner opens a dispute on a day or an hour (`billing_disputes`:
   `org_id, instance_id, billing_day, hour_bucket?, minutes_disputed, statement`). Money disputes (a charge, a refund)
   are Ever Now's and are raised there.
2. Evidence pack generated automatically: diary entries of the disputed range (tasks, commits with sha,
   PRs, messages, files touched, operator notes, screenshots if enabled), the raw state timeline from
   `working_intervals`, incidents, token usage per hour (as activity, not cost).
3. The **provider's** lead operator (team: the team lead) responds within 2 business days with `uphold` or
   `credit (minutes)` from the provider portal; a provider user with `billing.credit` confirms (Ever Ops staff with
   `BillingAdjust` may confirm instead and always see the case). Credit → `minutes_credit` adjustment: the minutes go
   back to the customer through a `staff_credit` pool of equal subject (or, for minutes drawn from an Ever Now purchase, a
   negative adjustment version that returns them to that purchase and an **adjustment report** to Ever Now); the money
   value reduces the provider's payable/holdback through a negative split (§11A.3).
4. The customer sees the decision and the evidence summary in the customer app; second-level escalation goes to the
   provider's account owner and, if still disputed, to **Ever Ops staff** as the platform's final instance for metered
   hours (provider agreement); a refund of money, if any, is then
   executed through Ever Now's dispute flow.
5. Disputes and outcomes feed a monthly quality review (repeated disputes on one agent release = release
   regression signal).

---

## 16. Jobs summary

| Job kind | Trigger | Dedupe key |
|---|---|---|
| `meter.fold` | ingestion | `meter.fold:<instance>` |
| `meter.rollup` | fold | `meter.rollup:<instance>` |
| `entitlement.allocate` | rollup | `alloc:<instance>:<day>` |
| `caps.resume` | cap hit | `caps.resume:<cap>:<period>` |
| `billing.day_close` | daily per org at local 02:00 | `day_close:<org>:<date>` |
| `meter.adjust` | late data, incident, staff | `adjust:<instance>:<date>` |
| `usage.report` | engagement day close + `USAGE_REPORT_DELAY`; provisional every hour; adjustments | `usage:<engagement>:<date>:v<n>` |
| `statement.weekly` | Monday local 06:00 | `stmt:<org>:<provider>:<week>` |
| `billing.expire_pools` | daily 00:30 UTC | `expire:<date>` |
| `ever_now.sweep_orders` | every 15 min | `cnsweep:<cursor>` |
| `pricemirror.refresh` | Ever Now listing webhook; nightly sweep | `mirror:<profile>:<version>` |
| `trial.schedule` | approved trial application / trial-slot purchase | `trialsched:<application>` |
| `timesheets.sync_gauzy`, `timesheets.sync_gauzy_weekly`, `timesheets.reconcile_gauzy`, `timesheets.import_gauzy_humans` | §12.4 (direct engagements) | per run |
| `everworks.usage_push`, `everworks.settlement_statement` | hourly :10 / monthly 5th | per hour / month |
| `reconcile.nightly` | 03:30 UTC | `reconcile:<date>` |
| `ledger.month_close` | 1st 04:00 UTC | `month_close:<period>` |
| `fx.fetch_ecb` | daily | per day |
| `team.rollup` | member rollup, lead team-time entry | `team.rollup:<engagement>:<day>` |
| `human.rollup` | human time entry approved | `human.rollup:<engagement>:<person>:<day>` |
| `payouts.release_holdbacks` | daily 05:00 UTC | `hbrel:<date>` |
| `payouts.run` | monthly, `PAYOUT_DAY` 06:00 UTC | `payout:<provider>:<YYYY-MM>` |
| `receivables.provider_statement` | monthly 5th | `recstmt:<provider>:<YYYY-MM>` |
| `billing.platform_usage_recharge` | monthly 3rd (after Ever One's cost report) | `recharge:<provider>:<YYYY-MM>` |
| `stripe.transfer_import` | daily | `trimp:<date>` (feeds R10) |

---

## 17. Test plan

### 17.1 Property tests (`proptest`, `crates/domain/meter/tests/rounding_props.rs`, `allocate_props.rs`)

1. For random interval sets within a day: Σ bucket billable = `R(Σ working)`; each bucket ∈ 6ℕ;
   `|R(x) − x| ≤ 180 s`.
2. Split invariance: randomly splitting/merging intervals (same total per bucket) gives identical output.
3. Permutation invariance: shuffling event arrival order (same seqs) gives identical intervals.
4. Idempotence: ingesting the same batch twice gives identical tables and ledger.
5. Allocation: Σ consumption + overage = billable minutes; no pool goes below 0; FIFO order respected;
   trial always first; pinned before unpinned.
6. Money: for random purchases (gross, minutes, discount) and random consumption sequences, the cumulative
   apportionment of §5.2 gives integer amounts that sum to the pool's gross when fully consumed, and Ever Now's fee
   credited back sums to `channel_fee_minor`; largest-remainder splits sum to the whole.
7. Anchor: for random latencies ≥ 0, effective times never precede true times and converge within the
   minimum latency.
8. Team-hours (`team_props.rs`): §4A.3 properties 1–4 for random member interval sets under `team_rate` (the union,
   nearest 6 minutes); under `per_member`, team value = Σ member
   value for every interval set, and an idle member contributes 0.
9. Split: for random gross amounts and fee shares, channel fee + payable = gross exactly; the payable is the same
   whether the minutes came from Ever Now or Ever Works at the same price; holdback ≤ payable; a negative delta split
   followed by its positive re-split restores the original balances.
10. Usage reports: for random late-event sequences, the last acknowledged version of every engagement-day equals the
    current closed minutes, and the Σ of version deltas equals the final value.

### 17.2 Golden scenarios (`crates/integration-tests/tests/billing_golden.rs`, real Postgres, fake clock, Ever Now fake)

| ID | Scenario | Expected |
|---|---|---|
| G1 | W1 (3 h 10 + wait 2 h + 50 min) | 4.0 h, $116.00 Senior drawn from the purchase |
| G2 | paused a week | 0 lines, $0, no ledger usage entries |
| G3 | operator reviews 20 min (`waiting/operator_review`) | review minutes not metered |
| G4 | operator pairs 2 h, Lead | human line 2.0 h on the weekly usage statement (drawn from a human purchase, or listed for the provider to bill on a direct engagement) |
| G5 | 2 instances × 8 h | 16.0 agent-hours, two lines, one usage report with two `by_instance` rows |
| G6 | trial task 3.5 h after an Ever Now trial slot ($9 fee) | `trial.verification_fee` 900 credited to the provider's payable; $0 drawn for the hours; trial pool 30 min left; `usage.trial` 210 |
| G7 | W2 hour crossing | 6 min in the 10:00 bucket, 0 in 11:00 |
| G8 | W3 local midnight crossing (Europe/Sofia) | 12 + 18 min on two days, two usage reports |
| G9 | W9 DST end day | 25 buckets, 300 min |
| G10 | W10 crash | 36 min |
| G11 | W6 incident exclusion, incident declared after day close | v2 of the day, `usage.adjust` −12 min delta, **adjustment usage report v2** with `previous_minutes`, adjustment line on the next statement |
| G12 | E1 purchase exhaustion → next purchase → suspension | consumption rows and ledger as §5.2; `balance_exhausted` with the "Buy more hours on Ever Now" notice |
| G13 | daily cap 4.0 h, agent works on | suspended at 240 min, overage `cap_lag` ≤ 2 min not counted, resume at next local midnight |
| G14 | money-back on Ever Now: first block 20 h, 11 h used and reported, requested on day 19 | `money.refund_started` → `money.refund_settled` 540 min (`slot_id`) → `ever.refund_min` 540 only, no money entry; provider payable unchanged |
| G15 | Ever Now 20 h purchase (Ever Ops seller of record), 12 h used and reported, Ever Now settles the reports | no import money entry; `usage.recognize` receivable 313.20 + channel fee 34.80 (credited back in the splits), gross 348.00, provider payable 313.20; `payout.paid` lines (usage, by `slot_id`) clear the receivable; no Ever Ops fee posting, no prepaid liability |
| G16 | Ever Works instance 5.0 h, late correction +0.2 h | usage push v1 300 min, v2 312 min with previous 300; payable 13 050 → 13 572 at $29 |
| G17 | trial → first Ever Now purchase on day 5 | `converted_at` set, `converted_via = ever_now` |
| G18 | discounted block (40 h at $29 with 10 %, gross 104 400), 300 min consumed, then the rest | first day 13 050; all 2 400 minutes consumed → Σ amounts = 104 400 exactly; channel fee credited back = 10 440 exactly (R9) |
| G19 | Ever Now dispute on an order: opened (instances held), then lost with 6 h consumed and 14 h unused | `purchase.revoke` for 14 h, `ever.clawback` + `provider.clawback` for the consumed share (holdback first); instances stay suspended until a new purchase |
| G20 | late event older than 60 days | `pending_review` adjustment, no automatic delta, **no adjustment report** until staff approve |
| G21 | third-party provider (holdback 1000 bps), Senior day 5.0 h from an Ever Now purchase | `usage.split`: channel fee 1 450, payable 13 050; holdback 1 305; `rev:provider_services` back to 0 (R8) |
| G22 | same day for Sample Agency | channel fee 1 450, payable 13 050, holdback 1 305 — identical to G21 (one holdback for every provider) |
| G23 | team WT1 billed as a team (Lattice Pod, Jolt 09–13, Keel 11–15) | union → 6.0 team-hours, $414.00 drawn, one statement line, usage report `unit = team_minutes` 360; member billable minutes 240 + 240 not allocated |
| G23a | team WT1-PM billed per member | Jolt $116.00 + Keel $116.00 = $232.00, two member lines under one team line; Marble $0 |
| G24 | team WT2 (one member, 40 s) and WT3 (overlapping 4 + 5 min) | WT2: `team_rate` $0 and `per_member` $0; WT3: `team_rate` 6 min ($6.90) — the union rounded to nearest, never touched slots summed up |
| G25 | direct engagement (a Sample Agency client billed by Sample Agency outside Ever Ops), 10 h Senior | `direct.consume` 600, **no money entries, no usage report**; weekly statement + CSV for the provider; Ever One usage recharged at cost to Sample Agency |
| G26 | monthly payout run: payable 11 745 (G21 after withholding), that holdback 1 305 matured, a $9 trial fee, Ever One usage 4 000 at cost | `holdback.release` 1 305 → payable 13 050 + 900 = 13 950; `usage.recharge` 4 000 → 9 950; transfer 9 950; `provider.payout` posted on `transfer.created`; R10 zero |
| G26a | human engagement on an Ever Now human purchase, 2 h 10 min approved time at $39 (Senior) | R → 2.2 h = $85.80 gross drawn; split channel fee 8.58, payable 77.22 |
| G27 | provider with only direct engagements, Ever One usage 6 000 in a month | receivable 6 000 carried; after 60 days a `CMU-` at-cost usage invoice; `receivable.settle` on payment |
| G28 | self-hosted instance (`statements_only`) listing on Ever Now: 20 h purchase, 5 h used | pool + MIN entries + usage report; **no** money entry, no payout run; the statement shows gross 58 000 / used 14 500 "for reconciliation" |
| G29 | customer with two providers | two engagements, two usage statements, two payout statements; R11 zero |
| G30 | Ever Works usage for a third-party provider, settled by EW on the 5th | `everworks.accrue` + split; payout of that period only after `everworks.settle` |

### 17.3 Reconciliation tests

R1–R12 run after every golden scenario and must return zero rows; a seeded "known-dirty" control (a deliberately
unbalanced fixture in a scratch schema) must make each query return rows, proving the query can fail.

### 17.4 End-to-end (Ever Now TEST, Stripe test mode, Playwright, `apps/app/e2e/billing.spec.ts`)

Against stage with an Ever Now stage workspace (Stripe TEST keys on the Ever Now side) and Gauzy stage: buy 20 h of a test
Ever Ops profile on Ever Now with `4242 4242 4242 4242` → `time.slot_won` → the pool is active in the Ever Ops portal within 10 s and
the buyer receives the activation mail; a trial slot with the $9 fee → trial grant scheduled at the test operator's
next free slot, $9 on the provider's payout preview; declined card on Ever Now → no pool; a money-back request on Ever
Now → provisional usage report → `money.refund_settled` → unused minutes removed; a dispute card `4000 0000 0000 0259` → hold
and dispute flow; a day of fake meter events (agent-runtime simulator) → final usage report acknowledged by Ever Now,
then a late event → adjustment report v2 (Ever Now settles the delta); a direct engagement shows hours only, no money
entry (Gauzy push only once the Gauzy option is enabled); a Stripe Connect **test** connected account for a test provider receives the payout run's
transfer (`transfer.created` webhook).
