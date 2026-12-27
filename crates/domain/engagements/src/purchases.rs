// SPDX-License-Identifier: Apache-2.0
//! Purchases in (`docs/specs/now-sync-spec.md`): a sale on Ever Now becomes a running engagement.
//!
//! Ever Now is the commerce side; Ever Ops sells nothing and sets no price. What arrives is a signed event of
//! the provider's seller workspace (`hooks` role → `webhook_inbox` → the worker job `ever_now.handle_event`), or
//! the same event read back by the catch-up ([`catch_up`]). This module applies the five events a purchase is
//! made of, as Ever Now really sends them (`ever_ops_evernow_api::events`):
//!
//! | Event | What it does here |
//! |---|---|
//! | `time.slot_won` | finds the sold profile, creates the buyer's placeholder organization if the buyer is new, creates the engagement or tops it up, and adds the purchased minutes as a pool keyed by the slot id |
//! | `slot.contact_exchange_ready` | the payment was captured and the buyer is named: the activation e-mail goes out ([`send_activation`]) |
//! | `time.slot_started` | the engagement is running (`draft` → `active`) |
//! | `time.slot_ended` | Ever Now's window closed; the hours stay the engagement's until they are used |
//! | `time.slot_cancelled` | the pool is revoked; an engagement that never started and has no other hours ends |
//!
//! Rules that hold for every event:
//!
//! - **Once.** A delivery is deduplicated by the event id (`webhook_inbox`), a sale by its slot id
//!   (`ever_now_sales`, and the pool's unique `ever_now_slot_id`): a redelivery, a replay and the catch-up change
//!   nothing a second time.
//! - **In any order.** Every event locks the slot's row in `ever_now_sales` and records its fact there. A fact
//!   that arrives before the sale (`state = 'pending'`) is applied when the sale arrives.
//! - **Nothing is dropped.** A sale that names no profile of the provider is kept as `unmatched` with its reason
//!   and raised on the provider's queue (`needs_a_look_items`); a profile Ever Ops does not operate is kept as
//!   `ignored`; a body that does not read is raised too. The raw event stays in `webhook_inbox`.
//! - **No commerce.** The pool stores what Ever Now reported about the purchase (gross; fee and net only when
//!   Ever Now states them) and nothing is computed from it.

use ever_ops_domain_catalog::evernow::{Connect, EverNowSettings, SyncError};
use ever_ops_evernow_api::EverNowError;
use ever_ops_evernow_api::events::{
    CONTACT_EXCHANGE_READY, ContactExchangeReady, SALE_EVENTS, SLOT_CANCELLED, SLOT_ENDED,
    SLOT_STARTED, SLOT_WON, SlotCancelled, SlotEnded, SlotStarted, SlotWon,
};
use ever_ops_notifier_api::{Mail, MailSender};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// The worker job that sends a sale's activation e-mail (`{"slot": "<slot id>"}`).
pub const JOB_ACTIVATION: &str = "ever_now.send_activation";

/// How long an activation link works (integrations-spec §1.7).
pub const ACTIVATION_TTL_DAYS: i32 = 14;

/// Prefix of activation tokens (256 random bits follow; only the SHA-256 is stored).
pub const ACTIVATION_PREFIX: &str = "ops_act_";

/// `organizations.created_via` of a placeholder made by an Ever Now sale (the activation door).
pub(crate) const CREATED_VIA_ACTIVATION: &str = "ever_now_activation";

/// Attempts after which a missing buyer contact stops being "not exchanged yet" and becomes the provider's item.
const CONTACT_ATTEMPTS: i32 = 8;
/// After this many tries the activation e-mail stops retrying: the provider is told and the job is parked.
const SEND_ATTEMPTS: i32 = 12;

/// What the activation e-mail needs from the instance.
#[derive(Clone)]
pub struct ActivationSettings {
    /// How Ever Now is reached (the workspace credential's key, this instance's public URL).
    pub ever_now: EverNowSettings,
    /// "Ever Ops", or a self-hosted instance's name.
    pub brand: String,
}

impl std::fmt::Debug for ActivationSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivationSettings")
            .field("brand", &self.brand)
            .finish_non_exhaustive()
    }
}

/// One event's context: whose workspace it came from and when Ever Now committed it.
struct Ctx<'a> {
    provider: Uuid,
    workspace: &'a str,
    event_id: &'a str,
    at: OffsetDateTime,
}

/// A sale's row, locked.
struct Sale {
    state: String,
    org: Option<Uuid>,
    engagement: Option<Uuid>,
    pool: Option<Uuid>,
    started_at: Option<OffsetDateTime>,
    ended_at: Option<OffsetDateTime>,
    cancelled_at: Option<OffsetDateTime>,
    captured_at: Option<OffsetDateTime>,
    activation_sent_at: Option<OffsetDateTime>,
    window_start: Option<OffsetDateTime>,
    /// The buyer's public handle, once `slot.contact_exchange_ready` named them.
    buyer_handle: Option<String>,
}

fn park(e: impl std::fmt::Display) -> SyncError {
    SyncError::Park(e.to_string())
}

/// The placeholder organization takes the buyer's handle as its name — only while nobody claimed it, and never
/// a handle another organization carries.
async fn name_buyer(conn: &mut PgConnection, org: Uuid, handle: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "/* tenancy: the sale's own placeholder, by id (worker, system pool) */ \
         UPDATE organizations o SET ever_now_buyer_handle = $2::citext, name = $2 \
         WHERE o.id = $1 AND o.status = 'pending_claim' AND o.ever_now_buyer_handle IS NULL \
           AND NOT EXISTS (SELECT 1 FROM organizations x WHERE x.ever_now_buyer_handle = $2::citext)",
    )
    .bind(org)
    .bind(handle)
    .execute(conn)
    .await?;
    Ok(())
}

/// Locks the slot (two events of one slot never interleave) and returns its row, creating it when this is the
/// first fact Ever Ops hears of the slot. `None` when the slot id is already another provider's.
async fn lock_sale(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    slot_id: &str,
) -> Result<Option<Sale>, sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('ever-now-slot:' || $1, 0))")
        .bind(slot_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO ever_now_sales (slot_id, provider_id, workspace_ref) VALUES ($1, $2, $3) \
         ON CONFLICT (slot_id) DO NOTHING",
    )
    .bind(slot_id)
    .bind(ctx.provider)
    .bind(ctx.workspace)
    .execute(&mut *conn)
    .await?;
    let row = sqlx::query(
        "SELECT state, org_id, engagement_id, pool_id, started_at, ended_at, cancelled_at, captured_at, \
           activation_sent_at, window_start, buyer_handle::text AS buyer_handle \
         FROM ever_now_sales WHERE slot_id = $1 AND provider_id = $2 FOR UPDATE",
    )
    .bind(slot_id)
    .bind(ctx.provider)
    .fetch_optional(&mut *conn)
    .await?;
    row.map(|r| {
        Ok(Sale {
            state: r.try_get("state")?,
            org: r.try_get("org_id")?,
            engagement: r.try_get("engagement_id")?,
            pool: r.try_get("pool_id")?,
            started_at: r.try_get("started_at")?,
            ended_at: r.try_get("ended_at")?,
            cancelled_at: r.try_get("cancelled_at")?,
            captured_at: r.try_get("captured_at")?,
            activation_sent_at: r.try_get("activation_sent_at")?,
            window_start: r.try_get("window_start")?,
            buyer_handle: r.try_get("buyer_handle")?,
        })
    })
    .transpose()
}

/// Raises (or refreshes) an item on the provider's queue.
#[allow(clippy::too_many_arguments)]
async fn needs_a_look(
    conn: &mut PgConnection,
    provider: Uuid,
    kind: &str,
    dedupe: &str,
    severity: &str,
    title: &str,
    detail: &str,
    engagement: Option<Uuid>,
    org: Option<Uuid>,
    payload: Value,
    event_id: Option<&str>,
) -> Result<(), sqlx::Error> {
    let priority = match severity {
        "critical" => "P1",
        "warn" => "P2",
        _ => "P3",
    };
    sqlx::query(
        "INSERT INTO needs_a_look_items (provider_id, kind, dedupe_key, engagement_id, org_id, priority, severity, \
           title, detail, payload, source_event_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, left($8, 120), left($9, 600), $10, $11) \
         ON CONFLICT (provider_id, dedupe_key) \
           WHERE state IN ('open','in_progress','pending_cosign','waiting_client','snoozed') \
         DO UPDATE SET last_seen_at = now(), payload = EXCLUDED.payload, detail = EXCLUDED.detail",
    )
    .bind(provider)
    .bind(kind)
    .bind(format!("{kind}:{dedupe}"))
    .bind(engagement)
    .bind(org)
    .bind(priority)
    .bind(severity)
    .bind(title)
    .bind(detail)
    .bind(payload)
    .bind(event_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// The profile a sale names: its link, and the agent, team or person behind it.
struct Matched {
    link: Uuid,
    /// `agent` | `person` | `team`.
    subject_kind: String,
    subject: Uuid,
    /// `agent` | `team` | `human` (the engagement's kind).
    kind: String,
    handle: String,
    by: &'static str,
}

fn matched(r: &sqlx::postgres::PgRow, by: &'static str) -> Result<Matched, sqlx::Error> {
    Ok(Matched {
        link: r.try_get("id")?,
        subject_kind: r.try_get("subject_kind")?,
        subject: r.try_get("subject_id")?,
        kind: r.try_get("kind")?,
        handle: r.try_get("handle")?,
        by,
    })
}

/// Finds the sold profile among the provider's Ever Now links: by the seller's handle, else by the profile's
/// own link back to Ever Ops (`ever_ops_link.ref` is Ever Ops's id of the agent, team or person).
async fn find_profile(
    conn: &mut PgConnection,
    provider: Uuid,
    won: &SlotWon,
) -> Result<Option<Matched>, sqlx::Error> {
    const COLUMNS: &str = "id, subject_kind, subject_id, kind, handle::text AS handle";
    let by_handle = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM ever_now_profile_links \
         WHERE provider_id = $1 AND handle = $2::citext AND archived_at IS NULL"
    )))
    .bind(provider)
    .bind(&won.seller_handle)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(r) = by_handle {
        return matched(&r, "handle").map(Some);
    }
    let Some(link) = &won.ever_ops_link else {
        return Ok(None);
    };
    let subject_kind = match link.kind.as_str() {
        "agent" => "agent",
        "team" => "team",
        "human" => "person",
        _ => return Ok(None),
    };
    let Ok(subject) = Uuid::parse_str(&link.reference) else {
        return Ok(None);
    };
    // the link's own provider_ref is not trusted: the row must be this provider's
    let by_ref = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM ever_now_profile_links \
         WHERE provider_id = $1 AND subject_kind = $2 AND subject_id = $3 AND archived_at IS NULL"
    )))
    .bind(provider)
    .bind(subject_kind)
    .bind(subject)
    .fetch_optional(&mut *conn)
    .await?;
    by_ref.map(|r| matched(&r, "ever_ops_link")).transpose()
}

/// Minutes a pool holds for `sold` minutes: whole multiples of six (a pool's unit), never more than sold.
#[must_use]
pub fn pool_minutes(sold: i64) -> i32 {
    i32::try_from((sold.max(0) / 6) * 6).unwrap_or(i32::MAX - (i32::MAX % 6))
}

/// A slug for a buyer's placeholder organization (`now-<the account id's letters and digits>`).
fn placeholder_slug(buyer: &str, salt: Option<&str>) -> String {
    let clean = |s: &str, n: usize| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .take(n)
            .collect()
    };
    let mut slug = format!("now-{}", clean(buyer, 40));
    if let Some(salt) = salt {
        slug.push('-');
        slug.push_str(&clean(salt, 12));
    }
    if slug.len() < 6 {
        slug.push_str("-buyer");
    }
    slug
}

/// The placeholder's name until the buyer is named or signs in.
fn placeholder_name(buyer: &str) -> String {
    let tail: String = buyer
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("Ever Now buyer {}", tail.to_ascii_uppercase())
}

/// The buyer's organization: the one that already carries the buyer's Ever Now account id, else a new
/// placeholder (`pending_claim`) the buyer claims at activation.
async fn buyer_org(
    conn: &mut PgConnection,
    buyer: &str,
    slot_id: &str,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('ever-now-buyer:' || $1, 0))")
        .bind(buyer)
        .execute(&mut *conn)
        .await?;
    let found: Option<Uuid> = sqlx::query_scalar(
        "/* tenancy: the buyer's org is found by its Ever Now account id (worker, system pool) */ \
         SELECT id FROM organizations WHERE ever_now_buyer_ref = $1",
    )
    .bind(buyer)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = found {
        return Ok(id);
    }
    for salt in [None, Some(slot_id)] {
        let id: Option<Uuid> = sqlx::query_scalar(
            "/* tenancy: creates the tenant (worker, system pool) */ \
             INSERT INTO organizations (slug, name, status, created_via, ever_now_buyer_ref) \
             VALUES ($1, $2, 'pending_claim', $3, $4) ON CONFLICT (slug) DO NOTHING RETURNING id",
        )
        .bind(placeholder_slug(buyer, salt))
        .bind(placeholder_name(buyer))
        .bind(CREATED_VIA_ACTIVATION)
        .bind(buyer)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(id) = id {
            return Ok(id);
        }
    }
    Err(sqlx::Error::Protocol(format!(
        "no free slug for the organization of Ever Now buyer of slot {slot_id}"
    )))
}

/// Keeps a sale Ever Ops could not turn into an engagement: `unmatched` (raised on the provider's queue) or
/// `ignored` (a profile Ever Ops does not operate).
async fn keep_unmatched(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    won: &SlotWon,
    state: &'static str,
    problem: &str,
) -> Result<&'static str, sqlx::Error> {
    sqlx::query(
        "UPDATE ever_now_sales SET state = $3, problem = left($4, 600) WHERE slot_id = $1 AND provider_id = $2",
    )
    .bind(&won.slot_id)
    .bind(ctx.provider)
    .bind(state)
    .bind(problem)
    .execute(&mut *conn)
    .await?;
    if state == "unmatched" {
        needs_a_look(
            conn,
            ctx.provider,
            "ever-now-sale-unmatched",
            &won.slot_id,
            "warn",
            &format!("Ever Now sale not matched: {}", won.seller_handle),
            problem,
            None,
            None,
            json!({ "slot_id": won.slot_id, "seller_handle": won.seller_handle, "sale_type": won.sale_type,
                    "workspace_id": won.workspace_id, "scheduled_start": fmt(won.scheduled_start) }),
            Some(ctx.event_id),
        )
        .await?;
    }
    Ok(state)
}

/// `2026-12-09 05:15 UTC`: an instant as a person reads it (the queue's detail, the activation e-mail).
fn utc_minute(at: OffsetDateTime) -> String {
    let d = at.to_offset(time::UtcOffset::UTC);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02} UTC",
        d.year(),
        u8::from(d.month()),
        d.day(),
        d.hour(),
        d.minute()
    )
}

fn fmt(at: OffsetDateTime) -> String {
    at.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// The engagement a sale tops up, if any: the one a "Buy more hours" link named (`engagement_ref`), else the
/// buyer's running engagement for the same profile.
///
/// `engagement_ref` is a checkout parameter, so whoever buys chooses it: it is honoured only when the named
/// engagement belongs to **this buyer's** organization. Anybody else's purchase falls through to the buyer's own
/// organization — otherwise a stranger who knows an engagement's id could land a six-minute sale on a
/// placeholder organization that is not theirs and be mailed its claim link.
async fn open_engagement(
    conn: &mut PgConnection,
    provider: Uuid,
    link: Uuid,
    org: Option<Uuid>,
    named: Option<(&str, &str)>,
) -> Result<Option<(Uuid, Uuid)>, sqlx::Error> {
    if let Some((id, buyer)) =
        named.and_then(|(r, buyer)| Uuid::parse_str(r).ok().map(|id| (id, buyer)))
    {
        let named: Option<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT e.id, e.org_id FROM engagements e JOIN organizations o ON o.id = e.org_id \
             WHERE e.id = $1 AND e.provider_id = $2 AND e.channel = 'ever_now' \
               AND e.ever_now_profile_link_id = $3 AND e.state <> 'ended' AND e.archived_at IS NULL \
               AND o.ever_now_buyer_ref = $4 FOR UPDATE OF e",
        )
        .bind(id)
        .bind(provider)
        .bind(link)
        .bind(buyer)
        .fetch_optional(&mut *conn)
        .await?;
        if named.is_some() {
            return Ok(named);
        }
    }
    let Some(org) = org else {
        return Ok(None);
    };
    sqlx::query_as(
        "SELECT id, org_id FROM engagements WHERE org_id = $1 AND provider_id = $2 AND channel = 'ever_now' \
           AND ever_now_profile_link_id = $3 AND state <> 'ended' AND archived_at IS NULL \
         ORDER BY created_at, id LIMIT 1 FOR UPDATE",
    )
    .bind(org)
    .bind(provider)
    .bind(link)
    .fetch_optional(&mut *conn)
    .await
}

/// Creates the engagement of a first purchase (`draft` until the slot starts).
async fn create_engagement(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    won: &SlotWon,
    m: &Matched,
    org: Uuid,
) -> Result<Uuid, SyncError> {
    let team_mode: Option<String> = if m.kind == "team" {
        let listed: Option<String> = sqlx::query_scalar(
            "SELECT billing_mode::text FROM teams WHERE id = $1 AND provider_id = $2",
        )
        .bind(m.subject)
        .bind(ctx.provider)
        .fetch_optional(&mut *conn)
        .await?;
        // the mode of this purchase as Ever Now sold it, else the mirrored one
        won.billing_mode
            .clone()
            .filter(|b| b == "team_rate" || b == "per_member")
            .or(listed)
            .or_else(|| Some("team_rate".to_owned()))
    } else {
        None
    };
    let code = crate::code_for(conn, org, &m.handle).await.map_err(park)?;
    let plan = json!({ "via": "ever_now", "slot_id": won.slot_id, "sale_type": won.sale_type,
        "starts_kind": won.starts_kind, "engagement_ref": won.engagement_ref });
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO engagements (org_id, provider_id, team_id, kind, team_billing_mode, code, channel, state, plan, \
           ever_now_profile_link_id, external_ref, external_buyer_ref, starts_at) \
         VALUES ($1, $2, $3, $4::engagement_kind, $5::team_billing_mode, $6, 'ever_now', 'draft', $7, $8, $9, $10, $11) \
         RETURNING id",
    )
    .bind(org)
    .bind(ctx.provider)
    .bind((m.kind == "team").then_some(m.subject))
    .bind(&m.kind)
    .bind(team_mode)
    .bind(&code)
    .bind(plan)
    .bind(m.link)
    .bind(&won.slot_id)
    .bind(&won.buyer)
    .bind(won.scheduled_start)
    .fetch_one(&mut *conn)
    .await?;
    if m.kind == "human" {
        // the person sold is the engagement's contracted human (no machine; time logs follow)
        sqlx::query(
            "INSERT INTO engagement_members (engagement_id, person_id, org_id, provider_id, human_role, billing, started_at) \
             SELECT $1, p.id, $2, $3, p.human_role, 'human_hours', $5 FROM people p \
             WHERE p.id = $4 AND p.provider_id = $3 AND p.human_role IS NOT NULL",
        )
        .bind(id)
        .bind(org)
        .bind(ctx.provider)
        .bind(m.subject)
        .bind(won.scheduled_start)
        .execute(&mut *conn)
        .await?;
    }
    let after = json!({ "engagement_id": id, "code": code, "kind": m.kind, "state": "draft", "via": "ever_now",
        "slot_id": won.slot_id, "handle": m.handle });
    ever_ops_db::events::audit(
        conn,
        &ever_ops_db::events::Audit {
            org_id: Some(org),
            provider_id: Some(ctx.provider),
            actor_kind: ever_ops_db::events::ActorKind::Worker,
            actor_id: "job:ever_now.handle_event".to_owned(),
            scope: None,
            action: "engagement.created",
            target_kind: "engagement",
            target_id: id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: None,
        },
    )
    .await?;
    ever_ops_db::events::emit(
        conn,
        &format!("provider:{}", ctx.provider),
        "engagement.created",
        &after,
    )
    .await?;
    ever_ops_db::events::webhook(
        conn,
        ever_ops_db::events::WebhookOwner::Provider(ctx.provider),
        Some(ctx.provider),
        "engagement.created",
        &json!({ "engagement_id": id, "code": code, "kind": m.kind, "state": "draft", "via": "ever_now" }),
    )
    .await?;
    Ok(id)
}

/// `time.slot_won`.
#[allow(clippy::too_many_lines)]
async fn apply_won(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    won: &SlotWon,
) -> Result<&'static str, SyncError> {
    let Some(sale) = lock_sale(conn, ctx, &won.slot_id).await? else {
        return Ok("foreign_slot");
    };
    if sale.state != "pending" {
        // imported, unmatched or ignored already: a replay changes nothing
        return Ok("duplicate");
    }
    let sold = won.minutes();
    sqlx::query(
        "UPDATE ever_now_sales SET sale_ref = $3, sale_type = $4, seller_handle = $5, buyer_ref = $6, \
           engagement_ref = $7, minutes = $8, window_start = $9, window_end = $10, won_at = $11 \
         WHERE slot_id = $1 AND provider_id = $2",
    )
    .bind(&won.slot_id)
    .bind(ctx.provider)
    .bind(&won.sale)
    .bind(&won.sale_type)
    .bind(&won.seller_handle)
    .bind(&won.buyer)
    .bind(&won.engagement_ref)
    .bind(i32::try_from(sold).unwrap_or(i32::MAX))
    .bind(won.slot.start)
    .bind(won.slot.end)
    .bind(ctx.at)
    .execute(&mut *conn)
    .await?;

    if won.workspace_id.as_deref() != Some(ctx.workspace) {
        let problem = format!(
            "the sale names seller workspace `{}`, the delivery was addressed to `{}`",
            won.workspace_id.as_deref().unwrap_or("none"),
            ctx.workspace
        );
        return Ok(keep_unmatched(conn, ctx, won, "unmatched", &problem).await?);
    }
    let Some(m) = find_profile(conn, ctx.provider, won).await? else {
        if won.managed_by.as_deref() == Some(ever_ops_evernow_api::MANAGED_BY) {
            let problem = format!(
                "Ever Now sold `{}` as a profile Ever Ops operates, but this provider lists no such profile on Ever Now",
                won.seller_handle
            );
            return Ok(keep_unmatched(conn, ctx, won, "unmatched", &problem).await?);
        }
        let problem = format!(
            "`{}` is not a profile Ever Ops operates (it carries no Ever Ops mark and no link here)",
            won.seller_handle
        );
        return Ok(keep_unmatched(conn, ctx, won, "ignored", &problem).await?);
    };
    if won.sale_type == "trial" {
        let problem = "a trial slot: trial grants are not imported yet, book this one by hand";
        return Ok(keep_unmatched(conn, ctx, won, "unmatched", problem).await?);
    }
    let minutes = pool_minutes(sold);
    if minutes < 6 {
        let problem =
            format!("the sale is {sold} minute(s) long; a pool holds at least six minutes");
        return Ok(keep_unmatched(conn, ctx, won, "unmatched", &problem).await?);
    }

    // the engagement: the one a "Buy more hours" link named or the buyer's running one, else a new one
    let named = open_engagement(
        conn,
        ctx.provider,
        m.link,
        None,
        won.engagement_ref
            .as_deref()
            .map(|r| (r, won.buyer.as_str())),
    )
    .await?;
    let (engagement, org, created) = if let Some((engagement, org)) = named {
        (engagement, org, false)
    } else {
        let org = buyer_org(conn, &won.buyer, &won.slot_id).await?;
        match open_engagement(conn, ctx.provider, m.link, Some(org), None).await? {
            Some((engagement, org)) => (engagement, org, false),
            None => (create_engagement(conn, ctx, won, &m, org).await?, org, true),
        }
    };

    // the purchased minutes: one pool per slot. The fee and the net are stated together or not at all.
    let (fee, net) = match (won.price.seller_fee_minor, won.price.net_minor) {
        (Some(fee), Some(net)) if net == won.price.amount_minor - fee && fee >= 0 => {
            (Some(fee), Some(net))
        }
        _ => (None, None),
    };
    let subject_key = match m.subject_kind.as_str() {
        "agent" => "agent_profile",
        "team" => "team",
        _ => "person",
    };
    let mut subject = serde_json::Map::new();
    subject.insert(subject_key.to_owned(), json!(m.subject));
    subject.insert("minutes_sold".to_owned(), json!(sold));
    subject.insert("currency".to_owned(), json!(won.price.currency));
    let pool: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO entitlement_pools (org_id, provider_id, kind, status, scope, engagement_id, subject, \
           minutes_total, minutes_remaining, valid_from, valid_until, ever_now_slot_id, ever_now_pool_id, \
           ever_now_profile_link_id, gross_minor, channel_fee_minor, net_minor, discount_bps, purchased_at, first_purchase) \
         VALUES ($1, $2, 'ever_now_slot', 'active', 'engagement', $3, $4, $5, $5, $6, $7, $8, $9, $10, $11, $12, $13, \
                 $14, $15, $16) \
         ON CONFLICT (ever_now_slot_id) DO NOTHING RETURNING id",
    )
    .bind(org)
    .bind(ctx.provider)
    .bind(engagement)
    .bind(Value::Object(subject))
    .bind(minutes)
    .bind(won.scheduled_start)
    .bind(won.expires_at.filter(|until| *until > won.scheduled_start))
    .bind(&won.slot_id)
    .bind(&won.pool_id)
    .bind(m.link)
    .bind(won.price.amount_minor)
    .bind(fee)
    .bind(net)
    .bind(
        won.price
            .discount_bps
            .and_then(|d| i32::try_from(d).ok())
            .filter(|d| (0..=10_000).contains(d)),
    )
    .bind(ctx.at)
    .bind(won.first_purchase)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(pool) = pool else {
        // the slot's pool exists without its sale row: never written by this module
        return Err(SyncError::Park(format!(
            "a pool for Ever Now slot {} exists already, without its sale",
            won.slot_id
        )));
    };
    sqlx::query(
        "UPDATE ever_now_sales SET state = 'imported', problem = NULL, matched_by = $3, profile_link_id = $4, \
           org_id = $5, engagement_id = $6, pool_id = $7 WHERE slot_id = $1 AND provider_id = $2",
    )
    .bind(&won.slot_id)
    .bind(ctx.provider)
    .bind(m.by)
    .bind(m.link)
    .bind(org)
    .bind(engagement)
    .bind(pool)
    .execute(&mut *conn)
    .await?;
    needs_a_look(
        conn,
        ctx.provider,
        "ever-now-new-buyer",
        &won.slot_id,
        "info",
        &if created {
            format!("New Ever Now purchase: {}", m.handle)
        } else {
            format!("More hours bought on Ever Now: {}", m.handle)
        },
        &format!(
            "{} h {:02} min of {}, starting {}",
            minutes / 60,
            minutes % 60,
            m.handle,
            utc_minute(won.scheduled_start)
        ),
        Some(engagement),
        Some(org),
        json!({ "slot_id": won.slot_id, "minutes": minutes, "scheduled_start": fmt(won.scheduled_start),
                "top_up": !created }),
        Some(ctx.event_id),
    )
    .await?;

    // facts of this slot that arrived before the sale itself
    let sale = Sale {
        state: "imported".to_owned(),
        org: Some(org),
        engagement: Some(engagement),
        pool: Some(pool),
        window_start: Some(won.slot.start),
        ..sale
    };
    if let Some(reason_at) = sale.cancelled_at {
        revoke(conn, ctx, &won.slot_id, &sale, reason_at).await?;
    } else {
        if sale.started_at.is_some() || sale.ended_at.is_some() {
            start(conn, ctx, &won.slot_id, &sale).await?;
        }
        if sale.captured_at.is_some() {
            if let Some(handle) = sale.buyer_handle.as_deref() {
                name_buyer(conn, org, handle).await?;
            }
            queue_activation(conn, &won.slot_id).await?;
        }
    }
    Ok(if created {
        "engagement_created"
    } else {
        "topped_up"
    })
}

async fn queue_activation(conn: &mut PgConnection, slot_id: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO ops_job (kind, payload) VALUES ($1, jsonb_build_object('slot', $2::text))",
    )
    .bind(JOB_ACTIVATION)
    .bind(slot_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// The engagement of a started slot runs: `draft` → `active`. A team at its concurrency stays `draft` and the
/// provider is told (the schema refuses a team more running engagements than its concurrency).
async fn start(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    slot_id: &str,
    sale: &Sale,
) -> Result<&'static str, sqlx::Error> {
    let (Some(engagement), Some(org)) = (sale.engagement, sale.org) else {
        return Ok("pending");
    };
    let row = sqlx::query(
        "SELECT e.state::text AS state, e.team_id, e.code, o.status AS org_status \
         FROM engagements e JOIN organizations o ON o.id = e.org_id \
         WHERE e.id = $1 AND e.provider_id = $2 AND e.org_id = $3 FOR UPDATE OF e",
    )
    .bind(engagement)
    .bind(ctx.provider)
    .bind(org)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Ok("pending");
    };
    let state: String = row.try_get("state")?;
    let code: String = row.try_get("code")?;
    if row.try_get::<String, _>("org_status")? == "pending_claim" {
        needs_a_look(
            conn,
            ctx.provider,
            "ever-now-not-activated",
            &engagement.to_string(),
            "warn",
            &format!("{code}: the Ever Now slot started, the buyer has not activated"),
            "The buyer has not opened the activation link yet. Reach them through Ever Now.",
            Some(engagement),
            Some(org),
            json!({ "slot_id": slot_id }),
            Some(ctx.event_id),
        )
        .await?;
    }
    if state == "draft" {
        let team: Option<Uuid> = row.try_get("team_id")?;
        if let Some(team) = team {
            let (running, cap): (i64, i32) = sqlx::query_as(
                "/* tenancy: a count across customers for the capacity rule, no row leaves */ \
                 SELECT (SELECT count(*) FROM engagements WHERE team_id = $1 AND state IN ('trial','active') \
                           AND archived_at IS NULL), \
                        (SELECT concurrency FROM teams WHERE id = $1)",
            )
            .bind(team)
            .fetch_one(&mut *conn)
            .await?;
            if running >= i64::from(cap) {
                needs_a_look(
                    conn,
                    ctx.provider,
                    "ever-now-team-at-capacity",
                    &engagement.to_string(),
                    "critical",
                    &format!("{code}: the slot started but the team is at capacity"),
                    &format!(
                        "The team runs {running} engagement(s), its concurrency is {cap}. Raise it or end one, \
                         then start {code} by hand."
                    ),
                    Some(engagement),
                    Some(org),
                    json!({ "slot_id": slot_id, "running": running, "concurrency": cap }),
                    Some(ctx.event_id),
                )
                .await?;
                return Ok("team_at_capacity");
            }
        }
        sqlx::query(
            "UPDATE engagements SET state = 'active', started_at = coalesce(started_at, $4) \
             WHERE id = $1 AND provider_id = $2 AND org_id = $3 AND state = 'draft'",
        )
        .bind(engagement)
        .bind(ctx.provider)
        .bind(org)
        .bind(sale.window_start.unwrap_or(ctx.at))
        .execute(&mut *conn)
        .await?;
        let after = json!({ "engagement_id": engagement, "code": code, "state": "active", "via": "ever_now",
            "slot_id": slot_id });
        ever_ops_db::events::emit(
            conn,
            &format!("org:{org}"),
            "engagement.state_changed",
            &after,
        )
        .await?;
        ever_ops_db::events::emit(
            conn,
            &format!("provider:{}", ctx.provider),
            "engagement.state_changed",
            &after,
        )
        .await?;
    }
    Ok("started")
}

/// A cancelled slot: its pool's remaining minutes are revoked; an engagement that never started and has no other
/// hours ends. Activation links of the sale stop working (the redemption checks the sale).
async fn revoke(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    slot_id: &str,
    sale: &Sale,
    at: OffsetDateTime,
) -> Result<&'static str, sqlx::Error> {
    let (Some(engagement), Some(org), Some(pool)) = (sale.engagement, sale.org, sale.pool) else {
        return Ok("pending");
    };
    sqlx::query(
        "UPDATE entitlement_pools SET minutes_revoked = minutes_revoked + coalesce(minutes_remaining, 0), \
           minutes_remaining = 0, status = 'revoked' \
         WHERE id = $1 AND org_id = $2 AND provider_id = $3 AND status NOT IN ('revoked','refunded','closed')",
    )
    .bind(pool)
    .bind(org)
    .bind(ctx.provider)
    .execute(&mut *conn)
    .await?;
    // other hours on the engagement keep it; with none, a draft never happened
    let ended: Option<String> = sqlx::query_scalar(
        "UPDATE engagements e SET state = 'ended', ended_at = greatest($4, coalesce(e.started_at, $4)) \
         WHERE e.id = $1 AND e.provider_id = $2 AND e.org_id = $3 AND e.state = 'draft' \
           AND NOT EXISTS (SELECT 1 FROM entitlement_pools p WHERE p.engagement_id = e.id AND p.org_id = e.org_id \
                             AND p.status IN ('pending','active')) \
         RETURNING e.code",
    )
    .bind(engagement)
    .bind(ctx.provider)
    .bind(org)
    .bind(at)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(code) = ended {
        let after = json!({ "engagement_id": engagement, "code": code, "state": "ended", "via": "ever_now",
            "slot_id": slot_id, "reason": "slot_cancelled" });
        ever_ops_db::events::emit(
            conn,
            &format!("org:{org}"),
            "engagement.state_changed",
            &after,
        )
        .await?;
        ever_ops_db::events::emit(
            conn,
            &format!("provider:{}", ctx.provider),
            "engagement.state_changed",
            &after,
        )
        .await?;
    }
    Ok("cancelled")
}

/// `time.slot_started`.
async fn apply_started(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    e: &SlotStarted,
) -> Result<&'static str, SyncError> {
    let Some(sale) = lock_sale(conn, ctx, &e.slot_id).await? else {
        return Ok("foreign_slot");
    };
    sqlx::query(
        "UPDATE ever_now_sales SET started_at = coalesce(started_at, $3), window_start = coalesce(window_start, $4), \
           window_end = coalesce(window_end, $5) WHERE slot_id = $1 AND provider_id = $2",
    )
    .bind(&e.slot_id)
    .bind(ctx.provider)
    .bind(ctx.at)
    .bind(e.slot.start)
    .bind(e.slot.end)
    .execute(&mut *conn)
    .await?;
    if sale.state != "imported" || sale.cancelled_at.is_some() {
        return Ok(if sale.state == "pending" {
            "pending"
        } else {
            "recorded"
        });
    }
    let sale = Sale {
        window_start: sale.window_start.or(Some(e.slot.start)),
        ..sale
    };
    Ok(start(conn, ctx, &e.slot_id, &sale).await?)
}

/// `time.slot_ended`: Ever Now's window closed (it settles the block on its own books). The engagement keeps its
/// hours; an engagement whose start was never heard is running by now.
async fn apply_ended(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    e: &SlotEnded,
) -> Result<&'static str, SyncError> {
    let Some(sale) = lock_sale(conn, ctx, &e.slot_id).await? else {
        return Ok("foreign_slot");
    };
    sqlx::query(
        "UPDATE ever_now_sales SET ended_at = coalesce(ended_at, $3), window_start = coalesce(window_start, $4), \
           window_end = coalesce(window_end, $5) WHERE slot_id = $1 AND provider_id = $2",
    )
    .bind(&e.slot_id)
    .bind(ctx.provider)
    .bind(ctx.at)
    .bind(e.slot.start)
    .bind(e.slot.end)
    .execute(&mut *conn)
    .await?;
    if sale.state != "imported" || sale.cancelled_at.is_some() {
        return Ok(if sale.state == "pending" {
            "pending"
        } else {
            "recorded"
        });
    }
    let sale = Sale {
        window_start: sale.window_start.or(Some(e.slot.start)),
        ..sale
    };
    start(conn, ctx, &e.slot_id, &sale).await?;
    Ok("ended")
}

/// `time.slot_cancelled`.
async fn apply_cancelled(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    e: &SlotCancelled,
) -> Result<&'static str, SyncError> {
    let Some(sale) = lock_sale(conn, ctx, &e.slot_id).await? else {
        return Ok("foreign_slot");
    };
    if sale.cancelled_at.is_some() {
        return Ok("duplicate");
    }
    let reason = if e.reason() == "capture_declined" {
        "capture_declined"
    } else {
        "buyer_cancelled"
    };
    sqlx::query(
        "UPDATE ever_now_sales SET cancelled_at = $3, cancel_reason = $4 WHERE slot_id = $1 AND provider_id = $2",
    )
    .bind(&e.slot_id)
    .bind(ctx.provider)
    .bind(ctx.at)
    .bind(reason)
    .execute(&mut *conn)
    .await?;
    if sale.state != "imported" {
        return Ok(if sale.state == "pending" {
            "pending"
        } else {
            "recorded"
        });
    }
    Ok(revoke(conn, ctx, &e.slot_id, &sale, ctx.at).await?)
}

/// `slot.contact_exchange_ready`: the payment was captured; the buyer is named. The placeholder takes the buyer's
/// handle as its name, and the activation e-mail is queued (its address is read back from Ever Now by the job).
async fn apply_contact_ready(
    conn: &mut PgConnection,
    ctx: &Ctx<'_>,
    e: &ContactExchangeReady,
) -> Result<&'static str, SyncError> {
    let Some(sale) = lock_sale(conn, ctx, &e.slot_id).await? else {
        return Ok("foreign_slot");
    };
    if sale.captured_at.is_some() {
        return Ok("duplicate");
    }
    // the handle is kept on the sale: when this event arrives before the sale itself, the sale applies it
    let handle = e
        .buyer_handle
        .as_deref()
        .filter(|h| !h.is_empty() && h.len() <= 64);
    sqlx::query(
        "UPDATE ever_now_sales SET captured_at = $3, buyer_handle = $4::citext WHERE slot_id = $1 AND provider_id = $2",
    )
    .bind(&e.slot_id)
    .bind(ctx.provider)
    .bind(ctx.at)
    .bind(handle)
    .execute(&mut *conn)
    .await?;
    if sale.state != "imported" {
        return Ok(if sale.state == "pending" {
            "pending"
        } else {
            "recorded"
        });
    }
    if let (Some(org), Some(handle)) = (sale.org, handle) {
        name_buyer(conn, org, handle).await?;
    }
    if sale.cancelled_at.is_none() && sale.activation_sent_at.is_none() {
        queue_activation(conn, &e.slot_id).await?;
    }
    Ok("captured")
}

/// The worker job `ever_now.handle_event`: one stored inbound event. The five sale events are applied here;
/// every other event goes to the catalogue's handler (`listing.updated` → the mirror).
///
/// # Errors
/// [`SyncError::Retry`] on a database failure (the whole event is applied in one transaction, or not at all).
pub async fn handle_event(sys: &PgPool, inbox_id: i64) -> Result<&'static str, SyncError> {
    let mut tx = sys.begin().await?;
    let row = sqlx::query(
        "SELECT provider_id, event_type, raw, source_event FROM webhook_inbox \
         WHERE id = $1 AND source = 'ever_now' AND acknowledged_at IS NULL FOR UPDATE",
    )
    .bind(inbox_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Ok("done");
    };
    let event_type: String = row.try_get("event_type")?;
    if !SALE_EVENTS.contains(&event_type.as_str()) {
        drop(tx);
        return ever_ops_domain_catalog::evernow::handle_event(sys, inbox_id).await;
    }
    let provider: Option<Uuid> = row.try_get("provider_id")?;
    let raw: Value = row.try_get("raw")?;
    let source_event: String = row.try_get("source_event")?;
    // `ever_now:<workspace>:<event id>` (the hooks role and the catch-up write the same key)
    let mut parts = source_event.splitn(3, ':');
    let (workspace, event_id) = match (parts.next(), parts.next(), parts.next()) {
        (_, Some(ws), Some(id)) => (ws.to_owned(), id.to_owned()),
        _ => (String::new(), source_event.clone()),
    };
    let at = raw["timestamp"]
        .as_i64()
        .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok())
        .unwrap_or_else(OffsetDateTime::now_utc);
    let outcome = match provider {
        None => "no_provider",
        Some(provider) => {
            let ctx = Ctx {
                provider,
                workspace: &workspace,
                event_id: &event_id,
                at,
            };
            let data = raw["data"].clone();
            let applied = match event_type.as_str() {
                SLOT_WON => match serde_json::from_value::<SlotWon>(data) {
                    Ok(e) => Ok(apply_won(&mut tx, &ctx, &e).await?),
                    Err(e) => Err(e),
                },
                SLOT_STARTED => match serde_json::from_value::<SlotStarted>(data) {
                    Ok(e) => Ok(apply_started(&mut tx, &ctx, &e).await?),
                    Err(e) => Err(e),
                },
                SLOT_ENDED => match serde_json::from_value::<SlotEnded>(data) {
                    Ok(e) => Ok(apply_ended(&mut tx, &ctx, &e).await?),
                    Err(e) => Err(e),
                },
                SLOT_CANCELLED => match serde_json::from_value::<SlotCancelled>(data) {
                    Ok(e) => Ok(apply_cancelled(&mut tx, &ctx, &e).await?),
                    Err(e) => Err(e),
                },
                CONTACT_EXCHANGE_READY => {
                    match serde_json::from_value::<ContactExchangeReady>(data) {
                        Ok(e) => Ok(apply_contact_ready(&mut tx, &ctx, &e).await?),
                        Err(e) => Err(e),
                    }
                }
                _ => Ok("ignored"),
            };
            match applied {
                Ok(outcome) => outcome,
                Err(e) => {
                    // a body Ever Ops cannot read is never dropped: it stays in the inbox and is raised
                    needs_a_look(
                        &mut tx,
                        provider,
                        "ever-now-event-unreadable",
                        &event_id,
                        "warn",
                        &format!("An Ever Now {event_type} event could not be read"),
                        &format!("{e}"),
                        None,
                        None,
                        json!({ "event_id": event_id, "event_type": event_type, "inbox": inbox_id }),
                        Some(&event_id),
                    )
                    .await?;
                    "unreadable"
                }
            }
        }
    };
    let clean = matches!(
        outcome,
        "engagement_created" | "topped_up" | "started" | "ended" | "cancelled" | "captured"
    );
    sqlx::query(
        "UPDATE webhook_inbox SET acknowledged_at = now(), attempts = attempts + 1, last_error = $2 WHERE id = $1",
    )
    .bind(inbox_id)
    .bind((!clean).then_some(outcome))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(outcome)
}

// ── reading the sales ─────────────────────────────────────────────────────────────────────────────

/// One Ever Now sale as the provider and staff read it: what was sold, what became of it in Ever Ops, and why
/// when nothing did. It carries hours and states — never a price.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EverNowSale {
    /// Ever Now's slot id.
    pub slot_id: String,
    /// `pending` (a later fact arrived before the sale) | `imported` | `unmatched` | `ignored`.
    pub state: String,
    /// Why an `unmatched` or `ignored` sale became no engagement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The seller's handle on Ever Now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seller_handle: Option<String>,
    /// `buy_now` | `auction` | `trial`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sale_type: Option<String>,
    /// The engagement the sale created or topped up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engagement_id: Option<Uuid>,
    /// Its code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engagement_code: Option<String>,
    /// Minutes sold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<i32>,
    /// The purchased window's start.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub window_start: Option<OffsetDateTime>,
    /// When Ever Now sold it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub won_at: Option<OffsetDateTime>,
    /// When the payment was captured (the buyer named).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub captured_at: Option<OffsetDateTime>,
    /// When the slot started.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub started_at: Option<OffsetDateTime>,
    /// When Ever Now's window closed.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub ended_at: Option<OffsetDateTime>,
    /// When it was cancelled.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub cancelled_at: Option<OffsetDateTime>,
    /// `buyer_cancelled` | `capture_declined`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_reason: Option<String>,
    /// When the activation e-mail left.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub activation_sent_at: Option<OffsetDateTime>,
}

/// `?state` of the sales lists.
#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SaleFilter {
    /// `pending` | `imported` | `unmatched` | `ignored`.
    pub state: Option<String>,
}

/// The newest 200 sales of one provider (`Some`, in the provider's tenant transaction — row-level security
/// decides too) or of every provider (`None`, staff on the system pool).
///
/// # Errors
/// An unknown `state`, or the database.
pub async fn sales(
    conn: &mut PgConnection,
    provider: Option<Uuid>,
    f: &SaleFilter,
) -> Result<Vec<EverNowSale>, crate::EngagementError> {
    if f.state
        .as_deref()
        .is_some_and(|s| !["pending", "imported", "unmatched", "ignored"].contains(&s))
    {
        return Err(crate::invalid(
            "state",
            "enum_invalid",
            "state is pending, imported, unmatched or ignored",
        ));
    }
    let rows = sqlx::query(
        "SELECT s.slot_id, s.state, s.problem, s.seller_handle::text AS seller_handle, s.sale_type, s.engagement_id, \
                e.code AS engagement_code, s.minutes, s.window_start, s.won_at, s.captured_at, s.started_at, \
                s.ended_at, s.cancelled_at, s.cancel_reason, s.activation_sent_at \
         FROM ever_now_sales s LEFT JOIN engagements e ON e.id = s.engagement_id AND e.provider_id = s.provider_id \
         WHERE ($1::uuid IS NULL OR s.provider_id = $1) AND ($2::text IS NULL OR s.state = $2) \
         ORDER BY s.created_at DESC, s.slot_id LIMIT 200",
    )
    .bind(provider)
    .bind(&f.state)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(EverNowSale {
                slot_id: r.try_get("slot_id")?,
                state: r.try_get("state")?,
                problem: r.try_get("problem")?,
                seller_handle: r.try_get("seller_handle")?,
                sale_type: r.try_get("sale_type")?,
                engagement_id: r.try_get("engagement_id")?,
                engagement_code: r.try_get("engagement_code")?,
                minutes: r.try_get("minutes")?,
                window_start: r.try_get("window_start")?,
                won_at: r.try_get("won_at")?,
                captured_at: r.try_get("captured_at")?,
                started_at: r.try_get("started_at")?,
                ended_at: r.try_get("ended_at")?,
                cancelled_at: r.try_get("cancelled_at")?,
                cancel_reason: r.try_get("cancel_reason")?,
                activation_sent_at: r.try_get("activation_sent_at")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(Into::into)
}

// ── the catch-up ──────────────────────────────────────────────────────────────────────────────────

/// What one provider's catch-up did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaughtUp {
    /// Events read from Ever Now.
    pub read: usize,
    /// Events that were new (stored and queued).
    pub stored: usize,
}

/// Keeps one page of the replay (one transaction, the caller's): every readable event goes into the inbox once
/// and gets its job; an item that is no readable envelope is raised once on the provider's queue and passed —
/// the same page must not be asked for again for ever because of it.
async fn keep_page(
    tx: &mut PgConnection,
    provider: Uuid,
    workspace: &str,
    page: &ever_ops_evernow_api::events::EventPage,
    after: Option<&str>,
    done: &mut CaughtUp,
) -> Result<(), sqlx::Error> {
    // an item that is no readable envelope is raised once on the provider's queue and passed: the same page
    // must not be asked for again for ever because of it
    for (n, item) in page.unreadable.iter().enumerate() {
        done.read += 1;
        let id = item
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map_or_else(
                || format!("{}+{n}", after.unwrap_or("start")),
                |s| s.chars().take(64).collect(),
            );
        tracing::warn!(%provider, event = %id, "Ever Now's replay holds an event Ever Ops cannot read");
        needs_a_look(
            &mut *tx,
            provider,
            "ever-now-event-unreadable",
            &id,
            "warn",
            "An event in Ever Now's replay could not be read",
            "The replay passed it and went on. Ask Ever Now's staff about this event; its id is in the item.",
            None,
            None,
            json!({ "event_id": id, "source": "replay" }),
            Some(&id),
        )
        .await?;
    }
    for event in &page.events {
        done.read += 1;
        let raw = serde_json::to_value(event).unwrap_or_default();
        let inbox: Option<i64> = sqlx::query_scalar(
            "INSERT INTO webhook_inbox (source, provider_id, source_event, event_type, reference, occurred_at, \
               signature_ok, raw) \
             VALUES ('ever_now', $1, 'ever_now:' || $2 || ':' || $3, $4, 'replay', to_timestamp($5::bigint::double precision), true, $6) \
             ON CONFLICT (source_event) DO NOTHING RETURNING id",
        )
        .bind(provider)
        .bind(workspace)
        .bind(&event.id)
        .bind(&event.kind)
        .bind(event.timestamp)
        .bind(&raw)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = inbox {
            done.stored += 1;
            sqlx::query(
                "INSERT INTO ops_job (kind, payload) VALUES ($1, jsonb_build_object('inbox', $2::bigint))",
            )
            .bind(ever_ops_domain_catalog::evernow::JOB_EVENT)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        }
    }
    Ok(())
}

/// Replays one provider's seller-workspace events from where the last replay stopped
/// (`GET /v1/seller-workspace/events?after`), storing each event exactly as a delivery stores it: an event the
/// webhook delivered already is a no-op (the same key), one it missed is handled now. At most `max_pages` pages
/// of 200 per call; the cursor is kept on the provider's Ever Now settings.
///
/// # Errors
/// [`SyncError::Park`] when the provider has no usable credential (or lacks the scope), [`SyncError::Retry`]
/// when Ever Now or the database is unavailable.
pub async fn catch_up(
    sys: &PgPool,
    settings: &EverNowSettings,
    connect: &Connect,
    provider: Uuid,
    max_pages: usize,
    hold: std::time::Duration,
) -> Result<CaughtUp, SyncError> {
    // The stored cursor trails the newest events by `hold`: Ever Now mints an event's id inside its business
    // transaction, so an event with a smaller id can still commit after one with a larger id was read here.
    // Whatever is younger than the hold is read again by the next pass (the inbox keeps one copy).
    let settled_before = OffsetDateTime::now_utc().unix_timestamp()
        - i64::try_from(hold.as_secs()).unwrap_or(i64::MAX);
    let mut conn = sys.acquire().await?;
    let row = sqlx::query(
        "SELECT p.ever_now_workspace_ref, i.settings->>'events_after' AS after \
         FROM providers p JOIN provider_integrations i ON i.provider_id = p.id AND i.kind = 'ever_now' AND i.enabled \
         WHERE p.id = $1",
    )
    .bind(provider)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Err(SyncError::Park(
            "the provider has not linked an Ever Now seller workspace".to_owned(),
        ));
    };
    let Some(workspace): Option<String> = row.try_get("ever_now_workspace_ref")? else {
        return Err(SyncError::Park(
            "the provider has no seller workspace".to_owned(),
        ));
    };
    let mut after: Option<String> = row.try_get("after")?;
    let api = ever_ops_domain_catalog::evernow::client_for(&mut conn, settings, connect, provider)
        .await?;
    drop(conn);
    let mut done = CaughtUp::default();
    for _ in 0..max_pages.max(1) {
        let page = match api.events(after.as_deref(), 200).await {
            Ok(p) => p,
            Err(EverNowError::Unavailable(m)) => return Err(SyncError::Retry(m)),
            Err(e) => return Err(SyncError::Park(format!("the events replay: {e}"))),
        };
        if page.events.is_empty() && page.unreadable.is_empty() {
            break;
        }
        let mut tx = sys.begin().await?;
        keep_page(
            &mut tx,
            provider,
            &workspace,
            &page,
            after.as_deref(),
            &mut done,
        )
        .await?;
        // an empty page answers no cursor: the previous one is kept
        let last_seen = |items: &[serde_json::Value]| {
            items
                .iter()
                .filter_map(|i| i.get("id").and_then(serde_json::Value::as_str))
                .max()
                .map(str::to_owned)
        };
        let next = page.next_after.or_else(|| {
            // the ids are ULIDs: the greatest of the page, readable or not
            page.events
                .iter()
                .map(|e| e.id.clone())
                .chain(last_seen(&page.unreadable))
                .max()
        });
        // events arrive oldest first: the cursor is stored up to the last one before the first young event
        let first_young = page
            .events
            .iter()
            .position(|e| e.timestamp > settled_before);
        let settled = match first_young {
            None => next.clone(),
            Some(0) => None,
            Some(n) => page.events.get(n - 1).map(|e| e.id.clone()),
        };
        if let Some(settled) = &settled {
            sqlx::query(
                "UPDATE provider_integrations SET settings = jsonb_set(settings, '{events_after}', to_jsonb($2::text))                  WHERE provider_id = $1 AND kind = 'ever_now'",
            )
            .bind(provider)
            .bind(settled)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        if next == after || first_young.is_some() {
            break;
        }
        after = next;
    }
    Ok(done)
}

/// The providers whose seller workspace is linked (the catch-up runs for each).
///
/// # Errors
/// Database failures.
pub async fn linked_providers(sys: &PgPool) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT p.id FROM providers p JOIN provider_integrations i ON i.provider_id = p.id AND i.kind = 'ever_now' \
           AND i.enabled \
         WHERE p.ever_now_workspace_ref IS NOT NULL AND p.archived_at IS NULL AND i.settings ? 'credential' \
         ORDER BY p.id",
    )
    .fetch_all(sys)
    .await
}

// ── activation ────────────────────────────────────────────────────────────────────────────────────

/// The activation e-mail of a sale (plain text and HTML). It names the provider and the profile, the start and
/// the link — never a price.
#[must_use]
pub fn activation_mail(
    to: &str,
    link: &str,
    brand: &str,
    profile: &str,
    provider: &str,
    starts_at: Option<OffsetDateTime>,
) -> Mail {
    let start = starts_at.map(utc_minute);
    let when = start.as_ref().map_or_else(
        || "Work starts once you have activated.".to_owned(),
        |s| format!("Your time starts on {s}."),
    );
    let subject = format!("Activate your time with {profile} ({provider})");
    let text = format!(
        "Thanks for buying time with {profile}, operated by {provider}.\n\n\
         Activate here:\n\n{link}\n\n\
         Sign in on {brand}, and you land on your engagement: the hours you bought, the team and the work. {when}\n\n\
         The link works once and is valid for {ACTIVATION_TTL_DAYS} days. If you did not buy this, ignore this e-mail.\n"
    );
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    let html = format!(
        "<!doctype html><html><body style=\"font-family:system-ui,sans-serif;background:#0f0f10;color:#ededed;padding:24px\">\
         <p>Thanks for buying time with <strong>{}</strong>, operated by {}.</p>\
         <p><a href=\"{}\" style=\"color:#ff5a4f\">Activate your engagement</a></p>\
         <p>Sign in on {}, and you land on your engagement: the hours you bought, the team and the work. {}</p>\
         <p style=\"color:#9a9a9a\">The link works once and is valid for {ACTIVATION_TTL_DAYS} days. \
         If you did not buy this, ignore this e-mail.</p></body></html>",
        esc(profile),
        esc(provider),
        esc(link),
        esc(brand),
        esc(&when)
    );
    Mail {
        to: to.to_owned(),
        subject,
        text,
        html: Some(html),
    }
}

/// What a sale's activation needs, read in one go.
struct ActivationFacts {
    provider: Uuid,
    org: Uuid,
    engagement: Uuid,
    profile: String,
    provider_name: String,
    starts_at: Option<OffsetDateTime>,
    team: Option<Uuid>,
    agent: Option<Uuid>,
    attempts: i32,
    /// When Ever Now sold it.
    won_at: OffsetDateTime,
}

/// Mints an activation token for a sale's placeholder organization and returns the raw token (shown once:
/// only its SHA-256 is stored). Valid [`ACTIVATION_TTL_DAYS`] days, single use.
async fn mint_token(
    conn: &mut PgConnection,
    f: &ActivationFacts,
    slot_id: &str,
    email_hint: Option<&str>,
) -> Result<String, sqlx::Error> {
    let token = ever_ops_auth::tokens::Token::new(ACTIVATION_PREFIX);
    sqlx::query(
        "INSERT INTO handoff_tokens (token_sha256, kind, provider_id, intent, agent_profile_id, team_id, org_id, \
           engagement_id, external_ref, email_hint, expires_at) \
         VALUES ($1, 'ever_now_activation', $2, 'activate', $3, $4, $5, $6, $7, $8::citext, now() + make_interval(days => $9))",
    )
    .bind(token.sha256.as_slice())
    .bind(f.provider)
    .bind(f.agent)
    .bind(f.team)
    .bind(f.org)
    .bind(f.engagement)
    .bind(slot_id)
    .bind(email_hint)
    .bind(ACTIVATION_TTL_DAYS)
    .execute(conn)
    .await?;
    Ok(token.raw)
}

/// The facts of a sale that still waits for its buyer; `None` when there is nothing to activate (not imported,
/// cancelled, already claimed).
async fn activation_facts(
    conn: &mut PgConnection,
    slot_id: &str,
    resend: bool,
) -> Result<Option<ActivationFacts>, sqlx::Error> {
    let row = sqlx::query(
        "/* tenancy: one sale by its slot id (worker / staff, system pool) */ \
         SELECT s.provider_id, s.org_id, s.engagement_id, s.activation_attempts, s.activation_sent_at, \
                coalesce(s.won_at, s.created_at) AS won_at, e.starts_at, e.team_id, l.subject_kind, l.subject_id, l.handle::text AS handle, \
                pr.display_name AS provider_name, t.name AS team_name, a.name AS agent_name, \
                pe.display_name AS person_name \
         FROM ever_now_sales s \
         JOIN organizations o ON o.id = s.org_id \
         JOIN engagements e ON e.id = s.engagement_id \
         JOIN providers pr ON pr.id = s.provider_id \
         LEFT JOIN teams t ON t.id = e.team_id \
         LEFT JOIN ever_now_profile_links l ON l.id = s.profile_link_id \
         LEFT JOIN agent_profiles a ON l.subject_kind = 'agent' AND a.id = l.subject_id \
         LEFT JOIN people pe ON l.subject_kind = 'person' AND pe.id = l.subject_id \
         WHERE s.slot_id = $1 AND s.state = 'imported' AND s.cancelled_at IS NULL AND o.status = 'pending_claim' \
           AND o.ever_now_buyer_ref = s.buyer_ref AND e.state <> 'ended'",
    )
    .bind(slot_id)
    .fetch_optional(conn)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    if !resend
        && r.try_get::<Option<OffsetDateTime>, _>("activation_sent_at")?
            .is_some()
    {
        return Ok(None);
    }
    let subject_kind: Option<String> = r.try_get("subject_kind")?;
    let subject: Option<Uuid> = r.try_get("subject_id")?;
    let profile = [
        r.try_get::<Option<String>, _>("team_name")?,
        r.try_get::<Option<String>, _>("agent_name")?,
        r.try_get::<Option<String>, _>("person_name")?,
        r.try_get::<Option<String>, _>("handle")?,
    ]
    .into_iter()
    .flatten()
    .find(|s| !s.is_empty())
    .unwrap_or_else(|| "your team".to_owned());
    Ok(Some(ActivationFacts {
        provider: r.try_get("provider_id")?,
        org: r.try_get("org_id")?,
        engagement: r.try_get("engagement_id")?,
        profile,
        provider_name: r
            .try_get::<Option<String>, _>("provider_name")?
            .unwrap_or_default(),
        starts_at: r.try_get("starts_at")?,
        team: r.try_get("team_id")?,
        agent: subject.filter(|_| subject_kind.as_deref() == Some("agent")),
        attempts: r.try_get("activation_attempts")?,
        won_at: r.try_get("won_at")?,
    }))
}

/// Tells the provider that a sale's activation e-mail did not go out, and why.
async fn unsent(
    conn: &mut PgConnection,
    f: &ActivationFacts,
    slot_id: &str,
    why: &str,
) -> Result<(), sqlx::Error> {
    needs_a_look(
        conn,
        f.provider,
        "ever-now-activation-unsent",
        slot_id,
        "warn",
        "The activation e-mail of an Ever Now purchase was not sent",
        why,
        Some(f.engagement),
        Some(f.org),
        json!({ "slot_id": slot_id }),
        None,
    )
    .await
}

/// The activation link of a raw token on this instance.
#[must_use]
pub fn activation_link(public_url: &str, raw_token: &str) -> String {
    format!("{}/activate/{raw_token}", public_url.trim_end_matches('/'))
}

/// A mail provider's error with every address in it masked (an SMTP refusal usually quotes the recipient, and
/// the reason is kept in the job's row and in the logs).
fn without_addresses(reason: &str) -> String {
    reason
        .split(' ')
        .map(|word| {
            if word.contains('@') {
                "<address>"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A minted token that never reached anybody is ended at once (it would otherwise stay valid for 14 days).
async fn void_token(
    conn: &mut PgConnection,
    f: &ActivationFacts,
    raw: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE handoff_tokens SET expires_at = now() \
         WHERE token_sha256 = $1 AND provider_id = $2 AND org_id = $3 AND redeemed_at IS NULL",
    )
    .bind(ever_ops_auth::tokens::sha256(raw).as_slice())
    .bind(f.provider)
    .bind(f.org)
    .execute(conn)
    .await?;
    Ok(())
}

/// The worker job `ever_now.send_activation`: reads the buyer's contact back from Ever Now (it is revealed once
/// the payment is captured), mints the sale's one-time activation token and mails the link.
///
/// No database connection is held while Ever Now or the mail server is asked. The provider is told on its queue
/// (and the job stops) when a person must act: no contact after several attempts, a credential without
/// `payouts.read`, no e-mail on the buyer's account, a mail that keeps failing, a deployment that sends no mail,
/// or a sale older than the link's lifetime (a first link replays the workspace's history: nobody is mailed
/// about a purchase of months ago without a person deciding it).
///
/// # Errors
/// [`SyncError::Retry`] while the contact is not exchanged yet, Ever Now is unavailable or the mail fails;
/// [`SyncError::Park`] (with an item on the provider's queue) when a person must act.
#[allow(
    clippy::too_many_lines,
    reason = "the job's steps in order, each releasing the connection before the next remote call"
)]
pub async fn send_activation(
    sys: &PgPool,
    settings: &ActivationSettings,
    connect: &Connect,
    mail: &dyn MailSender,
    slot_id: &str,
) -> Result<&'static str, SyncError> {
    // 1. the sale, and the client (the connection goes back before Ever Now is asked)
    let (f, api) = {
        let mut conn = sys.acquire().await?;
        let Some(f) = activation_facts(&mut conn, slot_id, false).await? else {
            return Ok("nothing_to_send");
        };
        if !mail.delivers() {
            let why = format!(
                "This deployment sends no mail. Issue the link (`ever-ops-admin ever-now activation-link --slot \
                 {slot_id}`) and pass it to the buyer through Ever Now."
            );
            unsent(&mut conn, &f, slot_id, &why).await?;
            return Ok("mail_off");
        }
        if f.won_at
            < OffsetDateTime::now_utc() - time::Duration::days(i64::from(ACTIVATION_TTL_DAYS))
        {
            let why = format!(
                "This purchase is from {} — older than an activation link lives ({ACTIVATION_TTL_DAYS} days) — so \
                 no e-mail was sent by itself. If the buyer should still activate, issue a link (`ever-ops-admin \
                 ever-now activation-link --slot {slot_id}`) and pass it on through Ever Now.",
                utc_minute(f.won_at)
            );
            unsent(&mut conn, &f, slot_id, &why).await?;
            return Ok("too_old");
        }
        if f.attempts >= SEND_ATTEMPTS + CONTACT_ATTEMPTS {
            // whatever kept failing (a remote side that never answers in time included), it stops here
            let why = format!(
                "The activation e-mail was not sent after {} tries. Issue a link by hand (`ever-ops-admin ever-now                  activation-link --slot {slot_id}`) and pass it to the buyer through Ever Now.",
                f.attempts
            );
            unsent(&mut conn, &f, slot_id, &why).await?;
            return Err(SyncError::Park(why));
        }
        sqlx::query(
            "UPDATE ever_now_sales SET activation_attempts = activation_attempts + 1 WHERE slot_id = $1 AND provider_id = $2",
        )
        .bind(slot_id)
        .bind(f.provider)
        .execute(&mut *conn)
        .await?;
        let api = match ever_ops_domain_catalog::evernow::client_for(
            &mut conn,
            &settings.ever_now,
            connect,
            f.provider,
        )
        .await
        {
            Ok(api) => api,
            Err(SyncError::Park(why)) => {
                unsent(&mut conn, &f, slot_id, &why).await?;
                return Err(SyncError::Park(why));
            }
            Err(e) => return Err(e),
        };
        (f, api)
    };
    let park = |why: String| async {
        let mut conn = sys.acquire().await?;
        unsent(&mut conn, &f, slot_id, &why).await?;
        Err::<&'static str, SyncError>(SyncError::Park(why))
    };

    // 2. the buyer's contact, from Ever Now
    let slot = match api.slot(slot_id).await {
        Ok(s) => s,
        Err(EverNowError::Unavailable(m)) => return Err(SyncError::Retry(m)),
        Err(e) => {
            return park(format!("Ever Now did not answer the sale's read-back: {e}")).await;
        }
    };
    let contact = slot.buyer_contact.and_then(|c| c.email);
    let Some(email) = contact.and_then(|e| ever_ops_auth::normalise_email(&e).ok()) else {
        if f.attempts + 1 < CONTACT_ATTEMPTS {
            return Err(SyncError::Retry(
                "the buyer's contact is not exchanged yet".to_owned(),
            ));
        }
        return park(
            "Ever Now names no e-mail for the buyer of this sale. Send the activation link through Ever Now \
             (staff can issue one)."
                .to_owned(),
        )
        .await;
    };

    // 3. the token and the mail
    let raw = {
        let mut conn = sys.acquire().await?;
        mint_token(&mut conn, &f, slot_id, Some(&email)).await?
    };
    let link = activation_link(&settings.ever_now.instance_url, &raw);
    let message = activation_mail(
        &email,
        &link,
        &settings.brand,
        &f.profile,
        &f.provider_name,
        f.starts_at,
    );
    let sent = mail.send(&message).await;
    let mut conn = sys.acquire().await?;
    if let Err(e) = sent {
        // nobody holds the token of a mail that did not leave: it ends here, and the retry mails a fresh one
        void_token(&mut conn, &f, &raw).await?;
        let reason = without_addresses(&e.to_string());
        if f.attempts + 1 >= SEND_ATTEMPTS {
            let why = format!(
                "The activation e-mail was not sent after {} tries: {reason}. Issue a link by hand and pass it to \
                 the buyer through Ever Now.",
                f.attempts + 1
            );
            unsent(&mut conn, &f, slot_id, &why).await?;
            return Err(SyncError::Park(why));
        }
        return Err(SyncError::Retry(format!(
            "the activation e-mail was not sent: {reason}"
        )));
    }
    sqlx::query(
        "UPDATE ever_now_sales SET activation_sent_at = now() WHERE slot_id = $1 AND provider_id = $2",
    )
    .bind(slot_id)
    .bind(f.provider)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE needs_a_look_items SET state = 'resolved', resolution = 'auto_cleared', resolved_at = now() \
         WHERE provider_id = $1 AND dedupe_key = 'ever-now-activation-unsent:' || $2 \
           AND state IN ('open','in_progress','pending_cosign','waiting_client','snoozed')",
    )
    .bind(f.provider)
    .bind(slot_id)
    .execute(&mut *conn)
    .await?;
    Ok("sent")
}

/// Issues a fresh activation link for a sale by hand (staff / CLI): for an instance that delivers no mail, a
/// buyer whose mail bounced, or a provider that hands the link over itself. The earlier links of the sale keep
/// working until one is redeemed.
///
/// The link is a credential that claims an organization, so the mint and its audit row are one transaction:
/// `by` names who asked (`(actor id, request id)` of a staff member; `None` for the CLI, audited as the
/// system).
///
/// # Errors
/// `Ok(None)` when the sale has nothing to activate (unknown, cancelled, already claimed).
pub async fn issue_activation_link(
    sys: &PgPool,
    public_url: &str,
    slot_id: &str,
    by: Option<(&str, Option<&str>)>,
) -> Result<Option<String>, sqlx::Error> {
    let mut tx = sys.begin().await?;
    let Some(f) = activation_facts(&mut tx, slot_id, true).await? else {
        return Ok(None);
    };
    let raw = mint_token(&mut tx, &f, slot_id, None).await?;
    ever_ops_db::events::audit(
        &mut tx,
        &ever_ops_db::events::Audit {
            org_id: Some(f.org),
            provider_id: Some(f.provider),
            actor_kind: if by.is_some() {
                ever_ops_db::events::ActorKind::Staff
            } else {
                ever_ops_db::events::ActorKind::System
            },
            actor_id: by.map_or_else(
                || "cli:ever-now activation-link".to_owned(),
                |(id, _)| id.to_owned(),
            ),
            scope: by.map(|_| "platform.sync.run"),
            action: "ever_now.activation_link_issued",
            target_kind: "ever_now_sale",
            target_id: slot_id.to_owned(),
            before: None,
            after: Some(json!({ "engagement_id": f.engagement })),
            request_id: by.and_then(|(_, request)| request),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Some(activation_link(public_url, &raw)))
}

// ── activation: the page and the redemption ──────────────────────────────────────────────────────

/// What `/activate/<token>` shows before anybody signs in: who operates what, when it starts, how many hours.
/// Never a price, never the buyer's address in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ActivationPreview {
    /// `ready` (sign in and redeem) | `redeemed` (already used — sign in) | `expired` | `cancelled`.
    pub state: String,
    /// The provider ("operated by …").
    pub provider: crate::Party,
    /// `agent` | `team` | `human`.
    pub kind: String,
    /// The agent's, team's or person's name.
    pub profile: String,
    /// The booked start.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub starts_at: Option<OffsetDateTime>,
    /// Minutes bought so far on this engagement.
    pub minutes: i64,
    /// The address the link was mailed to, masked (`b***@example.com`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_hint: Option<String>,
    /// Until when the link works.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: OffsetDateTime,
    /// The provider's preferred sign-in for its clients (`ever_id`), when it set one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signin_hint: Option<String>,
}

/// Where a redeemed activation lands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Activated {
    /// The organization, now the caller's.
    pub org_id: Uuid,
    /// The engagement.
    pub engagement_id: Uuid,
    /// The page to open: `/engagements/<id>/overview`.
    pub next: String,
    /// `false` when this caller had redeemed the link before (the answer is the same).
    pub first_time: bool,
}

/// Why an activation is refused.
#[derive(Debug, thiserror::Error)]
pub enum ActivationError {
    /// No such token.
    #[error("unknown activation link")]
    Unknown,
    /// Past its 14 days.
    #[error("the activation link expired")]
    Expired,
    /// Redeemed by somebody else (or the organization was claimed through another link).
    #[error("the activation link was used already")]
    AlreadyRedeemed,
    /// The sale was cancelled on Ever Now.
    #[error("the purchase was cancelled")]
    Cancelled,
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// `b***@example.com`.
#[must_use]
pub fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) => {
            let first: String = local.chars().take(1).collect();
            format!("{first}***@{domain}")
        }
        None => "***".to_owned(),
    }
}

struct TokenRow {
    provider: Uuid,
    org: Uuid,
    engagement: Uuid,
    slot: Option<String>,
    email_hint: Option<String>,
    expires_at: OffsetDateTime,
    redeemed_by: Option<Uuid>,
    org_status: String,
    cancelled: bool,
    engagement_state: String,
}

async fn token_row(
    conn: &mut PgConnection,
    raw_token: &str,
    lock: bool,
) -> Result<Option<TokenRow>, sqlx::Error> {
    if !raw_token.starts_with(ACTIVATION_PREFIX) || raw_token.len() > 128 {
        return Ok(None);
    }
    let hash = ever_ops_auth::tokens::sha256(raw_token);
    let sql = format!(
        "/* tenancy: the token is the credential — one row by its hash (system pool) */ \
         SELECT t.provider_id, t.org_id, t.engagement_id, t.external_ref, t.email_hint::text AS email_hint, \
                t.expires_at, t.redeemed_by, o.status AS org_status, e.state::text AS engagement_state, \
                coalesce((SELECT s.cancelled_at IS NOT NULL FROM ever_now_sales s WHERE s.slot_id = t.external_ref \
                            AND s.provider_id = t.provider_id), false) AS cancelled \
         FROM handoff_tokens t JOIN organizations o ON o.id = t.org_id JOIN engagements e ON e.id = t.engagement_id \
         WHERE t.token_sha256 = $1 AND t.kind = 'ever_now_activation'{}",
        // NO KEY UPDATE on the organization: the worker's `start` holds the engagement and then inserts a queue
        // item, whose foreign key takes a key-share lock on the organization — a full row lock here, followed by
        // the engagement's update below, could deadlock with it
        if lock {
            " FOR UPDATE OF t FOR NO KEY UPDATE OF o"
        } else {
            ""
        }
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(hash.as_slice())
        .fetch_optional(conn)
        .await?;
    row.map(|r| {
        Ok(TokenRow {
            provider: r.try_get("provider_id")?,
            org: r.try_get("org_id")?,
            engagement: r.try_get("engagement_id")?,
            slot: r.try_get("external_ref")?,
            email_hint: r.try_get("email_hint")?,
            expires_at: r.try_get("expires_at")?,
            redeemed_by: r.try_get("redeemed_by")?,
            org_status: r.try_get("org_status")?,
            cancelled: r.try_get("cancelled")?,
            engagement_state: r.try_get("engagement_state")?,
        })
    })
    .transpose()
}

impl TokenRow {
    /// The link's state for somebody who is not `user`.
    fn state(&self, user: Option<Uuid>) -> &'static str {
        if self.redeemed_by.is_some() && (user.is_none() || self.redeemed_by == user) {
            return "redeemed";
        }
        if self.cancelled || self.engagement_state == "ended" {
            return "cancelled";
        }
        if self.redeemed_by.is_some() || self.org_status != "pending_claim" {
            return "redeemed";
        }
        if self.expires_at <= OffsetDateTime::now_utc() {
            return "expired";
        }
        "ready"
    }
}

/// The public face of an activation link (system pool: the visitor has no session yet).
///
/// # Errors
/// [`ActivationError::Unknown`] for a token that does not exist. An expired link answers its preview with
/// `state = expired` and raises the provider's item once.
pub async fn activation_preview(
    sys: &PgPool,
    raw_token: &str,
) -> Result<ActivationPreview, ActivationError> {
    let mut conn = sys.acquire().await?;
    let Some(t) = token_row(&mut conn, raw_token, false).await? else {
        return Err(ActivationError::Unknown);
    };
    let row = sqlx::query(
        "/* tenancy: the engagement the token names (system pool) */ \
         SELECT e.kind::text AS kind, e.starts_at, pr.slug::text AS provider_slug, \
                pr.display_name AS provider_name, t.name AS team_name, \
                l.handle::text AS handle, a.name AS agent_name, pe.display_name AS person_name, \
                (SELECT coalesce(sum(p.minutes_total), 0) FROM entitlement_pools p \
                  WHERE p.engagement_id = e.id AND p.org_id = e.org_id AND p.status IN ('pending','active')) AS minutes, \
                (SELECT i.settings->>'customer_signin_hint' FROM provider_integrations i \
                  WHERE i.provider_id = e.provider_id AND i.kind = 'ever_now') AS signin_hint \
         FROM engagements e JOIN providers pr ON pr.id = e.provider_id \
         LEFT JOIN teams t ON t.id = e.team_id \
         LEFT JOIN ever_now_profile_links l ON l.id = e.ever_now_profile_link_id \
         LEFT JOIN agent_profiles a ON l.subject_kind = 'agent' AND a.id = l.subject_id \
         LEFT JOIN people pe ON l.subject_kind = 'person' AND pe.id = l.subject_id \
         WHERE e.id = $1 AND e.org_id = $2",
    )
    .bind(t.engagement)
    .bind(t.org)
    .fetch_one(&mut *conn)
    .await?;
    let state = t.state(None);
    if state == "expired" {
        needs_a_look(
            &mut conn,
            t.provider,
            "ever-now-activation-expired",
            t.slot.as_deref().unwrap_or("unknown"),
            "warn",
            "A buyer opened an expired activation link",
            "The link is older than 14 days. Issue a new one and send it to the buyer through Ever Now.",
            Some(t.engagement),
            Some(t.org),
            json!({ "slot_id": t.slot }),
            None,
        )
        .await?;
    }
    let profile = [
        row.try_get::<Option<String>, _>("team_name")?,
        row.try_get::<Option<String>, _>("agent_name")?,
        row.try_get::<Option<String>, _>("person_name")?,
        row.try_get::<Option<String>, _>("handle")?,
    ]
    .into_iter()
    .flatten()
    .find(|s| !s.is_empty())
    .unwrap_or_default();
    Ok(ActivationPreview {
        state: state.to_owned(),
        provider: crate::Party {
            slug: row
                .try_get::<Option<String>, _>("provider_slug")?
                .unwrap_or_default(),
            name: row
                .try_get::<Option<String>, _>("provider_name")?
                .unwrap_or_default(),
        },
        kind: row.try_get("kind")?,
        profile,
        starts_at: row.try_get("starts_at")?,
        minutes: row.try_get("minutes")?,
        // only a link that can still be used says where it was sent
        email_hint: t
            .email_hint
            .as_deref()
            .filter(|_| state == "ready")
            .map(mask_email),
        expires_at: t.expires_at,
        signin_hint: row
            .try_get::<Option<String>, _>("signin_hint")?
            .filter(|h| h == "ever_id"),
    })
}

/// Redeems an activation link for a signed-in user (system pool, one transaction): the placeholder organization
/// becomes theirs (`pending_claim` → `active`, the user its owner) and the token is spent. The same user asking
/// again gets the same answer; anybody else is refused. One of an organization's links can ever be redeemed.
///
/// # Errors
/// [`ActivationError`].
#[allow(
    clippy::too_many_lines,
    reason = "one transaction, read top to bottom: lock, check, claim, record"
)]
pub async fn redeem_activation(
    sys: &PgPool,
    raw_token: &str,
    user: Uuid,
) -> Result<Activated, ActivationError> {
    let mut tx = sys.begin().await?;
    let Some(t) = token_row(&mut tx, raw_token, true).await? else {
        return Err(ActivationError::Unknown);
    };
    let landed = |first_time| Activated {
        org_id: t.org,
        engagement_id: t.engagement,
        next: format!("/engagements/{}/overview", t.engagement),
        first_time,
    };
    if t.redeemed_by == Some(user) {
        return Ok(landed(false));
    }
    match t.state(Some(user)) {
        "ready" => {}
        "expired" => return Err(ActivationError::Expired),
        "cancelled" => return Err(ActivationError::Cancelled),
        _ => {
            // claimed through another link of the same organization by this very user: the same landing
            let owner: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM memberships WHERE org_id = $1 AND user_id = $2 AND role = 'owner' \
                                  AND archived_at IS NULL)",
            )
            .bind(t.org)
            .bind(user)
            .fetch_one(&mut *tx)
            .await?;
            if owner && t.redeemed_by.is_none() {
                return Ok(landed(false));
            }
            return Err(ActivationError::AlreadyRedeemed);
        }
    }
    // the claim: only a placeholder nobody holds is taken (the row is locked above)
    let claimed = sqlx::query(
        "/* tenancy: the token's own placeholder, by id (system pool) */ \
         UPDATE organizations SET status = 'active' WHERE id = $1 AND status = 'pending_claim'",
    )
    .bind(t.org)
    .execute(&mut *tx)
    .await?;
    if claimed.rows_affected() != 1 {
        return Err(ActivationError::AlreadyRedeemed);
    }
    sqlx::query(
        "INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'owner') \
         ON CONFLICT (org_id, user_id) DO UPDATE SET role = 'owner', archived_at = NULL",
    )
    .bind(t.org)
    .bind(user)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE handoff_tokens SET redeemed_at = now(), redeemed_by = $2 WHERE token_sha256 = $1 AND provider_id = $3",
    )
    .bind(ever_ops_auth::tokens::sha256(raw_token).as_slice())
    .bind(user)
    .bind(t.provider)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE engagements SET account_lead_user_id = coalesce(account_lead_user_id, $3) \
         WHERE id = $1 AND org_id = $2",
    )
    .bind(t.engagement)
    .bind(t.org)
    .bind(user)
    .execute(&mut *tx)
    .await?;
    // the "buyer has not activated" items are done — of every provider this buyer bought from, not only the
    // one whose link was used
    sqlx::query(
        "UPDATE needs_a_look_items SET state = 'resolved', resolution = 'auto_cleared', resolved_at = now() \
         WHERE org_id = $1 \
           AND kind IN ('ever-now-not-activated','ever-now-activation-unsent','ever-now-activation-expired') \
           AND state IN ('open','in_progress','pending_cosign','waiting_client','snoozed')",
    )
    .bind(t.org)
    .execute(&mut *tx)
    .await?;
    let after = json!({ "org_id": t.org, "engagement_id": t.engagement, "via": "ever_now", "slot_id": t.slot });
    ever_ops_db::events::audit(
        &mut tx,
        &ever_ops_db::events::Audit {
            org_id: Some(t.org),
            provider_id: Some(t.provider),
            actor_kind: ever_ops_db::events::ActorKind::User,
            actor_id: format!("user:{user}"),
            scope: None,
            action: "handoff.redeemed",
            target_kind: "organization",
            target_id: t.org.to_string(),
            before: Some(json!({ "status": "pending_claim" })),
            after: Some(after.clone()),
            request_id: None,
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{}", t.provider),
        "handoff.redeemed",
        &after,
    )
    .await?;
    tx.commit().await?;
    Ok(landed(true))
}

#[cfg(test)]
mod tests {
    use super::{
        activation_link, activation_mail, mask_email, placeholder_name, placeholder_slug,
        pool_minutes,
    };

    #[test]
    fn a_pool_holds_whole_sixes_and_never_more_than_was_sold() {
        assert_eq!(pool_minutes(120), 120);
        assert_eq!(pool_minutes(125), 120);
        assert_eq!(pool_minutes(5), 0);
        assert_eq!(pool_minutes(-3), 0);
        assert_eq!(pool_minutes(i64::MAX) % 6, 0);
    }

    #[test]
    fn a_placeholder_has_a_valid_slug_and_names_no_one() {
        let slug = placeholder_slug("01M67GCNYG91CFC68S7X0JFTWB", None);
        assert_eq!(slug, "now-01m67gcnyg91cfc68s7x0jftwb");
        assert!(
            slug.len() <= 63
                && slug
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        );
        assert_eq!(
            placeholder_slug("acct_buyer_slot_00000002", Some("slot_00000002")),
            "now-acctbuyerslot00000002-slot00000002"
        );
        assert_eq!(placeholder_slug("!", None), "now--buyer");
        assert_eq!(
            placeholder_name("01M67GCNYG91CFC68S7X0JFTWB"),
            "Ever Now buyer 0JFTWB"
        );
    }

    #[test]
    fn the_activation_mail_carries_the_link_and_no_price() {
        let link = activation_link("https://ops-app.example/", "ops_act_x");
        assert_eq!(link, "https://ops-app.example/activate/ops_act_x");
        let start = time::macros::datetime!(2026-12-10 09:00 UTC);
        let mail = activation_mail(
            "buyer@example.test",
            &link,
            "Ever Ops",
            "Jigsaw <Squad>",
            "Sample Agency",
            Some(start),
        );
        assert!(mail.text.contains(&link) && mail.text.contains("2026-12-10 09:00 UTC"));
        assert!(mail.subject.contains("Jigsaw <Squad>") && mail.subject.contains("Sample Agency"));
        let html = mail.html.unwrap_or_default();
        assert!(html.contains("Jigsaw &lt;Squad&gt;") && !html.contains("<Squad>"));
        for word in ["$", "USD", "price", "fee"] {
            assert!(!mail.text.contains(word), "{word}");
        }
        assert_eq!(mask_email("buyer@example.test"), "b***@example.test");
        assert_eq!(mask_email("nonsense"), "***");
    }
}
