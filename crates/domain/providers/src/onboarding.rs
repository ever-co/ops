// SPDX-License-Identifier: Apache-2.0
//! Provider onboarding (onboarding §10A; api-spec §5A.1, §5A.3, §5A.6, §6.9;
//! testing-strategy T14): the public **application** (honeypot, per-IP limit, e-mail verification)
//! → Ever Ops staff **review** (decline, or "invite to onboard" = `POST /v1/staff/providers` with the
//! application) → the provider **agreement** (Ever Ops's operations terms; placeholder text until the final
//! terms are published) → a **payout account** (a stub record: Ever Ops pays providers what Ever Now remits;
//! Stripe Connect is not built yet) → **operators** (invited members, certified per agent) →
//! **agent repos** (a release registered from `agent.lock.json`) → catalogue entries published and
//! moderated → staff **activation** against the [`checklist`].
//!
//! No price is entered anywhere here (Now-vs-Ops): the agreement covers operations; selling terms,
//! prices and fees are Ever Now's.

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// Onboarding errors.
#[derive(Debug, thiserror::Error)]
pub enum OnboardingError {
    /// A field is invalid (`field`, `code`, message).
    #[error("invalid {0}: {2}")]
    Invalid(&'static str, &'static str, String),
    /// Not found (in the caller's scope).
    #[error("not found")]
    NotFound,
    /// A verification link that is unknown, used or expired.
    #[error("the link is invalid or expired")]
    TokenInvalid,
    /// A state refusal.
    #[error("{0}")]
    State(String),
    /// Activation refused: the open checklist items.
    #[error("onboarding is not complete")]
    Incomplete(Vec<String>),
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

fn invalid(field: &'static str, code: &'static str, msg: &str) -> OnboardingError {
    OnboardingError::Invalid(field, code, msg.to_owned())
}

// ── the public application ─────────────────────────────────────────────────────────────────────

/// What a provider declares it sells.
pub const SELLS: [&str; 3] = ["agents", "humans", "teams"];
/// How it integrates.
pub const INTEGRATES: [&str; 3] = ["ever_now_only", "direct_only", "ever_now_and_direct"];
/// How long an application's verification link works.
pub const VERIFY_HOURS: i64 = 48;

/// The applicant's consent (stored as given).
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Consent {
    /// Agrees to be contacted about the application.
    pub contact: bool,
    /// Has read the privacy notice.
    pub privacy: bool,
}

/// `POST /v1/public/provider-applications` — no price, no fee: an agency asks to operate on Ever Ops.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Application {
    /// The agency's name.
    pub agency_name: String,
    /// Its website (https).
    pub website_url: String,
    /// ISO country code.
    pub country: String,
    /// Who applies.
    pub contact_name: String,
    /// Their work e-mail (verified by a link).
    pub work_email: String,
    /// Team size (free text, e.g. "10–20").
    #[serde(default)]
    pub team_size: Option<String>,
    /// `agents` | `humans` | `teams` (at least one).
    pub what_you_sell: Vec<String>,
    /// `ever_now_only` | `direct_only` | `ever_now_and_direct`.
    pub integrates_via: String,
    /// Consent.
    pub consent: Consent,
    /// Honeypot: humans leave it empty (no captcha).
    #[serde(default)]
    pub contact_fax: Option<String>,
}

impl Application {
    /// Whether a bot filled the honeypot.
    #[must_use]
    pub fn is_bot(&self) -> bool {
        self.contact_fax
            .as_deref()
            .is_some_and(|f| !f.trim().is_empty())
    }

    /// The rules no database is needed for.
    ///
    /// # Errors
    /// [`OnboardingError::Invalid`].
    pub fn check(&self) -> Result<(), OnboardingError> {
        let len = |s: &str| s.trim().chars().count();
        if !(2..=120).contains(&len(&self.agency_name)) {
            return Err(invalid(
                "agency_name",
                "out_of_range",
                "agency_name is 2–120 characters",
            ));
        }
        if !self.website_url.starts_with("https://") || self.website_url.len() > 300 {
            return Err(invalid(
                "website_url",
                "url_invalid",
                "website_url is an https URL",
            ));
        }
        if self.country.len() != 2 || !self.country.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err(invalid(
                "country",
                "enum_invalid",
                "country is a two-letter ISO code",
            ));
        }
        if !(2..=120).contains(&len(&self.contact_name)) {
            return Err(invalid(
                "contact_name",
                "out_of_range",
                "contact_name is 2–120 characters",
            ));
        }
        if self.what_you_sell.is_empty()
            || self
                .what_you_sell
                .iter()
                .any(|w| !SELLS.contains(&w.as_str()))
        {
            return Err(invalid(
                "what_you_sell",
                "enum_invalid",
                "what_you_sell lists agents, humans and/or teams",
            ));
        }
        if !INTEGRATES.contains(&self.integrates_via.as_str()) {
            return Err(invalid(
                "integrates_via",
                "enum_invalid",
                "integrates_via is ever_now_only, direct_only or ever_now_and_direct",
            ));
        }
        if !(self.consent.contact && self.consent.privacy) {
            return Err(invalid(
                "consent",
                "required",
                "the applicant consents to contact and has read the privacy notice",
            ));
        }
        if self
            .team_size
            .as_ref()
            .is_some_and(|t| t.chars().count() > 40)
        {
            return Err(invalid(
                "team_size",
                "out_of_range",
                "team_size is at most 40 characters",
            ));
        }
        Ok(())
    }
}

/// Stores an application (system pool) with the SHA-256 of its verification token; the caller mails
/// the token. `work_email` must be normalised already.
///
/// # Errors
/// Database failures.
pub async fn submit(
    sys: &mut PgConnection,
    a: &Application,
    work_email: &str,
    token_hash: &[u8],
    ip_hash: &[u8],
) -> Result<Uuid, OnboardingError> {
    let mut sells = a.what_you_sell.clone();
    sells.sort();
    sells.dedup();
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO provider_applications (agency_name, website_url, country, contact_name, work_email, team_size, \
           what_they_sell, integrates_via, consent, verify_token_hash, verify_expires_at, request_ip_hash) \
         VALUES ($1, $2, upper($3), $4, $5, $6, $7, $8, $9, $10, now() + make_interval(hours => $11), $12) RETURNING id",
    )
    .bind(a.agency_name.trim())
    .bind(&a.website_url)
    .bind(&a.country)
    .bind(a.contact_name.trim())
    .bind(work_email)
    .bind(&a.team_size)
    .bind(&sells)
    .bind(&a.integrates_via)
    .bind(json!({ "contact": a.consent.contact, "privacy": a.consent.privacy, "at": "application" }))
    .bind(token_hash)
    .bind(i32::try_from(VERIFY_HOURS).unwrap_or(48))
    .bind(ip_hash)
    .fetch_one(sys)
    .await?;
    Ok(id)
}

/// Confirms an application's e-mail by its link's token hash (once; the link expires).
///
/// # Errors
/// [`OnboardingError::TokenInvalid`].
pub async fn verify(sys: &mut PgConnection, token_hash: &[u8]) -> Result<Uuid, OnboardingError> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "UPDATE provider_applications SET email_verified_at = now(), verify_token_hash = NULL, updated_at = now() \
         WHERE verify_token_hash = $1 AND verify_expires_at > now() AND email_verified_at IS NULL AND status = 'new' \
         RETURNING id",
    )
    .bind(token_hash)
    .fetch_optional(sys)
    .await?;
    id.ok_or(OnboardingError::TokenInvalid)
}

/// Purges unconfirmed applications whose confirmation link expired (and that were filed more than a day
/// ago): migration `20261101002600`'s definer function, run by the worker. Returns how many went.
///
/// # Errors
/// Database failures.
pub async fn purge_unconfirmed(sys: &mut PgConnection) -> Result<i64, sqlx::Error> {
    // a row lock held elsewhere never stalls the worker's tick: give up after 2 s, try next hour
    let mut tx = sqlx::Connection::begin(sys).await?;
    sqlx::query("SET LOCAL lock_timeout = '2s'")
        .execute(&mut *tx)
        .await?;
    let n = sqlx::query_scalar("SELECT purge_unconfirmed_provider_applications()")
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(n)
}

/// An application as Ever Ops staff see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ApplicationView {
    /// Id.
    pub id: Uuid,
    /// The agency.
    pub agency_name: String,
    /// Website.
    pub website_url: String,
    /// Country.
    pub country: String,
    /// Contact (absent once anonymised).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_name: Option<String>,
    /// Work e-mail (absent once anonymised).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_email: Option<String>,
    /// Team size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_size: Option<String>,
    /// What it sells.
    pub what_you_sell: Vec<String>,
    /// How it integrates.
    pub integrates_via: String,
    /// `new` | `invited` | `declined` | `withdrawn`.
    pub status: String,
    /// The e-mail was confirmed.
    pub email_verified: bool,
    /// The provider created from it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Decline reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decline_reason: Option<String>,
    /// Received.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
}

const APP_COLS: &str = "a.id, a.agency_name, a.website_url, a.country::text AS country, \
    CASE WHEN a.anonymised_at IS NULL THEN a.contact_name END AS contact_name, \
    CASE WHEN a.anonymised_at IS NULL THEN a.work_email::text END AS work_email, a.team_size, a.what_they_sell, \
    a.integrates_via, a.status, a.email_verified_at IS NOT NULL AS email_verified, p.slug::text AS provider, \
    a.decline_reason, a.created_at";

fn app_from(r: &sqlx::postgres::PgRow) -> Result<ApplicationView, sqlx::Error> {
    Ok(ApplicationView {
        id: r.try_get("id")?,
        agency_name: r.try_get("agency_name")?,
        website_url: r.try_get("website_url")?,
        country: r.try_get("country")?,
        contact_name: r.try_get("contact_name")?,
        work_email: r.try_get("work_email")?,
        team_size: r.try_get("team_size")?,
        what_you_sell: r.try_get("what_they_sell")?,
        integrates_via: r.try_get("integrates_via")?,
        status: r.try_get("status")?,
        email_verified: r.try_get("email_verified")?,
        provider: r.try_get("provider")?,
        decline_reason: r.try_get("decline_reason")?,
        created_at: r.try_get("created_at")?,
    })
}

/// Applications for the staff desk: verified ones only unless `include_unverified` (an unconfirmed
/// e-mail never reaches the desk, api-spec §6.9).
///
/// # Errors
/// Database failures.
pub async fn staff_applications(
    sys: &mut PgConnection,
    status: Option<&str>,
    include_unverified: bool,
) -> Result<Vec<ApplicationView>, OnboardingError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {APP_COLS} FROM provider_applications a LEFT JOIN providers p ON p.id = a.provider_id \
         WHERE ($1::text IS NULL OR a.status = $1) AND ($2 OR a.email_verified_at IS NOT NULL) \
         ORDER BY a.created_at DESC, a.id"
    )))
    .bind(status)
    .bind(include_unverified)
    .fetch_all(sys)
    .await?;
    Ok(rows.iter().map(app_from).collect::<Result<_, _>>()?)
}

/// One application.
///
/// # Errors
/// [`OnboardingError::NotFound`].
pub async fn staff_application(
    sys: &mut PgConnection,
    id: Uuid,
) -> Result<ApplicationView, OnboardingError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {APP_COLS} FROM provider_applications a LEFT JOIN providers p ON p.id = a.provider_id WHERE a.id = $1"
    )))
    .bind(id)
    .fetch_optional(sys)
    .await?;
    row.as_ref()
        .map(app_from)
        .transpose()?
        .ok_or(OnboardingError::NotFound)
}

/// Declines a new application (`reason` reaches the applicant).
///
/// # Errors
/// [`OnboardingError::State`] unless the application is `new`.
pub async fn staff_decline(
    sys: &mut PgConnection,
    id: Uuid,
    by: Uuid,
    reason: &str,
) -> Result<ApplicationView, OnboardingError> {
    if reason.trim().is_empty() || reason.chars().count() > 1000 {
        return Err(invalid(
            "reason",
            "out_of_range",
            "reason is 1–1 000 characters",
        ));
    }
    let n = sqlx::query(
        "UPDATE provider_applications SET status = 'declined', decided_by = $2, decided_at = now(), decline_reason = $3, \
           updated_at = now() WHERE id = $1 AND status = 'new'",
    )
    .bind(id)
    .bind(by)
    .bind(reason.trim())
    .execute(&mut *sys)
    .await?
    .rows_affected();
    if n == 0 {
        staff_application(sys, id).await?;
        return Err(OnboardingError::State(
            "only a new application can be declined".to_owned(),
        ));
    }
    staff_application(sys, id).await
}

/// "Invite to onboard": the application a new provider answers (verified, still `new`) → `invited`.
///
/// # Errors
/// [`OnboardingError::State`] for an unverified or decided application.
pub async fn mark_invited(
    sys: &mut PgConnection,
    application: Uuid,
    provider: Uuid,
    by: Uuid,
) -> Result<(), OnboardingError> {
    let n = sqlx::query(
        "UPDATE provider_applications SET status = 'invited', provider_id = $2, decided_by = $3, decided_at = now(), \
           updated_at = now() WHERE id = $1 AND status = 'new' AND email_verified_at IS NOT NULL",
    )
    .bind(application)
    .bind(provider)
    .bind(by)
    .execute(sys)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(OnboardingError::State(
            "the application is unknown, unverified or already decided".to_owned(),
        ));
    }
    Ok(())
}

// ── the agreement ──────────────────────────────────────────────────────────────────────────────

/// The documents a provider accepts before it is activated (operations terms; commerce terms are
/// Ever Now's seller terms).
pub const PROVIDER_DOCUMENTS: [&str; 1] = ["provider_agreement"];

/// A document a provider must accept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LegalRequirement {
    /// `provider_agreement`.
    pub kind: String,
    /// The current version (`2026.11`).
    pub version: String,
    /// The legal package reference of the text.
    pub package_ref: String,
    /// A short summary of what is accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// `true` while the text is a placeholder pending the final provider agreement.
    pub placeholder: bool,
    /// When this provider accepted this version.
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub accepted_at: Option<OffsetDateTime>,
}

/// The newest published version of each provider document (a version published for a later effective
/// date is accepted ahead of it) and whether `provider` accepted it.
///
/// # Errors
/// Database failures.
pub async fn requirements(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<Vec<LegalRequirement>, OnboardingError> {
    let rows = sqlx::query(
        "SELECT DISTINCT ON (v.kind) v.id, v.kind, v.version, v.package_ref, v.summary_md, \
           (SELECT max(a.accepted_at) FROM legal_acceptances a WHERE a.legal_version_id = v.id AND a.provider_id = $1) AS accepted_at \
         FROM legal_versions v WHERE v.kind = ANY ($2) AND v.publication = 'published' \
         ORDER BY v.kind, v.effective_at DESC, v.version DESC",
    )
    .bind(provider)
    .bind(&PROVIDER_DOCUMENTS[..])
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| {
            let summary: Option<String> = r.try_get("summary_md")?;
            Ok(LegalRequirement {
                kind: r.try_get("kind")?,
                version: r.try_get("version")?,
                package_ref: r.try_get("package_ref")?,
                placeholder: summary.as_deref().is_none_or(|s| s.contains("PLACEHOLDER")),
                summary,
                accepted_at: r.try_get("accepted_at")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(OnboardingError::from)
}

/// `POST …/legal/acceptances`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Acceptance {
    /// `provider_agreement`.
    pub kind: String,
    /// The version shown (must be the current one).
    pub version: String,
}

/// Records `user`'s acceptance of the current version of a provider document for `provider`
/// (append-only; accepting again is a no-op). The provider agreement also stamps the provider row.
///
/// # Errors
/// [`OnboardingError::Invalid`] for an unknown kind or a version that is not the current one.
pub async fn accept(
    conn: &mut PgConnection,
    provider: Uuid,
    user: Uuid,
    a: &Acceptance,
) -> Result<LegalRequirement, OnboardingError> {
    if !PROVIDER_DOCUMENTS.contains(&a.kind.as_str()) {
        return Err(invalid(
            "kind",
            "enum_invalid",
            "kind is provider_agreement",
        ));
    }
    let current = requirements(conn, provider)
        .await?
        .into_iter()
        .find(|r| r.kind == a.kind)
        .ok_or_else(|| OnboardingError::State(format!("no published {} exists", a.kind)))?;
    if current.version != a.version {
        return Err(invalid(
            "version",
            "stale",
            &format!("the current {} is version {}", a.kind, current.version),
        ));
    }
    if current.accepted_at.is_none() {
        sqlx::query(
            "INSERT INTO legal_acceptances (legal_version_id, provider_id, user_id) \
             SELECT id, $1, $2 FROM legal_versions WHERE kind = $3 AND version = $4",
        )
        .bind(provider)
        .bind(user)
        .bind(&a.kind)
        .bind(&a.version)
        .execute(&mut *conn)
        .await?;
    }
    if a.kind == "provider_agreement" {
        // stamped on every call (idempotent): the provider row never lags behind an acceptance
        sqlx::query(
            "UPDATE providers SET agreement_version = $2, agreement_accepted_at = now(), agreement_accepted_by = $3 \
             WHERE id = $1 AND id = ANY (app_provider_ids()) AND agreement_version IS DISTINCT FROM $2",
        )
        .bind(provider)
        .bind(&a.version)
        .bind(user)
        .execute(&mut *conn)
        .await?;
    }
    requirements(conn, provider)
        .await?
        .into_iter()
        .find(|r| r.kind == a.kind)
        .ok_or(OnboardingError::NotFound)
}

// ── the payout account (stub) ──────────────────────────────────────────────────────────────────

/// A payout account as its provider sees it (status only: bank details never come back).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PayoutAccount {
    /// Id.
    pub id: Uuid,
    /// `bank` (Stripe Connect is not built yet).
    pub rail: String,
    /// The account holder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub holder_name: Option<String>,
    /// Currency of payouts.
    pub currency: String,
    /// `pending` | `verified` | `restricted` | `disabled`.
    pub status: String,
    /// The default account.
    pub is_default: bool,
    /// `true` while it is a stub record (no bank details collected, no Stripe).
    pub stub: bool,
}

/// `POST …/payout-accounts` — where Ever Ops pays the provider what Ever Now remits for its sales.
/// The account is a **stub** (`rail = bank`, no bank details): Ever Ops staff verify it by hand; Stripe
/// Connect onboarding and write-only bank details (OpenBao) are not built yet.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPayoutAccount {
    /// `bank`.
    pub rail: String,
    /// The account holder (the provider's legal entity).
    pub holder_name: String,
}

const PAYOUT_COLS: &str =
    "id, rail::text AS rail, bank_details_ref, currency::text AS currency, status, is_default";

fn payout_from(r: &sqlx::postgres::PgRow) -> Result<PayoutAccount, sqlx::Error> {
    let reference: Option<String> = r.try_get("bank_details_ref")?;
    let holder = reference
        .as_deref()
        .and_then(|x| x.strip_prefix("stub:"))
        .map(ToOwned::to_owned);
    Ok(PayoutAccount {
        id: r.try_get("id")?,
        rail: r.try_get("rail")?,
        stub: holder.is_some(),
        holder_name: holder,
        currency: r.try_get("currency")?,
        status: r.try_get("status")?,
        is_default: r.try_get("is_default")?,
    })
}

/// The provider's payout accounts (provider-scoped transaction or system pool).
///
/// # Errors
/// Database failures.
pub async fn payout_accounts(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<Vec<PayoutAccount>, OnboardingError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PAYOUT_COLS} FROM provider_payout_accounts WHERE provider_id = $1 ORDER BY created_at, id"
    )))
    .bind(provider)
    .fetch_all(conn)
    .await?;
    Ok(rows.iter().map(payout_from).collect::<Result<_, _>>()?)
}

/// Records a stub payout account (the first one becomes the default).
///
/// # Errors
/// [`OnboardingError::Invalid`] for another rail or an empty holder.
pub async fn add_payout_account(
    conn: &mut PgConnection,
    provider: Uuid,
    a: &NewPayoutAccount,
) -> Result<PayoutAccount, OnboardingError> {
    if a.rail != "bank" {
        return Err(invalid(
            "rail",
            "enum_invalid",
            "rail must be bank (Stripe Connect onboarding is not built yet)",
        ));
    }
    let holder = a.holder_name.trim();
    if !(2..=140).contains(&holder.chars().count()) {
        return Err(invalid(
            "holder_name",
            "out_of_range",
            "holder_name is 2–140 characters",
        ));
    }
    // two concurrent adds would both see "no default yet": serialise them on the provider row
    sqlx::query(
        "SELECT id FROM providers WHERE id = $1 AND id = ANY (app_provider_ids()) FOR UPDATE",
    )
    .bind(provider)
    .execute(&mut *conn)
    .await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO provider_payout_accounts (provider_id, rail, bank_details_ref, status, is_default) \
         VALUES ($1, 'bank', 'stub:' || $2, 'pending', NOT EXISTS (SELECT 1 FROM provider_payout_accounts \
           WHERE provider_id = $1 AND is_default AND status <> 'disabled')) RETURNING {PAYOUT_COLS}"
    )))
    .bind(provider)
    .bind(holder)
    .fetch_one(conn)
    .await?;
    Ok(payout_from(&row)?)
}

/// Staff verify a provider's payout account (system pool; the bank check is a staff step).
///
/// # Errors
/// [`OnboardingError::NotFound`].
pub async fn staff_verify_payout_account(
    sys: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
) -> Result<PayoutAccount, OnboardingError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE provider_payout_accounts SET status = 'verified', updated_at = now() \
         WHERE id = $1 AND provider_id = $2 AND status IN ('pending', 'verified', 'restricted') RETURNING {PAYOUT_COLS}"
    )))
    .bind(id)
    .bind(provider)
    .fetch_optional(sys)
    .await?;
    row.as_ref()
        .map(payout_from)
        .transpose()?
        .ok_or(OnboardingError::NotFound)
}

// ── the checklist and activation ───────────────────────────────────────────────────────────────

/// One onboarding step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Step {
    /// `agreement` | `payout_account` | `operators` | `agent_release` | `catalogue_entry` | `ever_now_workspace`.
    pub key: String,
    /// Done.
    pub done: bool,
    /// Required for activation.
    pub required: bool,
    /// What is missing, or what is there.
    pub detail: String,
}

/// The onboarding checklist of a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Checklist {
    /// `onboarding` | `active` | `suspended` | `offboarded`.
    pub status: String,
    /// The steps, in order.
    pub steps: Vec<Step>,
    /// Every required step is done.
    pub ready: bool,
}

/// Computes the checklist (api-spec §6.9 activation rules: agreement accepted, payout account verified
/// — or `kind = internal` —, ≥ 1 certified operator, one approved catalogue entry; plus the steps the
/// provider portal shows: an agent release, the Ever Now workspace).
///
/// # Errors
/// Database failures.
pub async fn checklist(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<Checklist, OnboardingError> {
    let r = sqlx::query(
        "SELECT p.status::text AS status, p.kind, p.integrates_via, p.agreement_version, \
           (SELECT v.version FROM legal_versions v WHERE v.kind = 'provider_agreement' AND v.publication = 'published' \
              ORDER BY v.effective_at DESC, v.version DESC LIMIT 1) AS agreement_current, \
           EXISTS (SELECT 1 FROM provider_payout_accounts a WHERE a.provider_id = p.id AND a.status = 'verified') AS payout_verified, \
           EXISTS (SELECT 1 FROM provider_payout_accounts a WHERE a.provider_id = p.id AND a.status <> 'disabled') AS payout_any, \
           (SELECT count(DISTINCT c.person_id) FROM operator_certifications c JOIN people h ON h.id = c.person_id \
              JOIN agent_profiles ag ON ag.id = c.agent_profile_id WHERE c.provider_id = p.id AND c.revoked_at IS NULL \
              AND h.is_operator AND h.archived_at IS NULL AND ag.archived_at IS NULL) AS certified, \
           (SELECT count(*) FROM provider_members m WHERE m.provider_id = p.id AND m.role = 'operator' AND m.archived_at IS NULL) AS operators, \
           (SELECT count(*) FROM agent_profiles a JOIN agent_releases r ON r.id = a.current_release_id \
              WHERE a.provider_id = p.id AND r.status = 'available' AND a.archived_at IS NULL) AS released, \
           (SELECT count(*) FROM agent_profiles a WHERE a.provider_id = p.id AND a.publication = 'published' AND a.moderation = 'approved' AND a.archived_at IS NULL) \
           + (SELECT count(*) FROM teams t WHERE t.provider_id = p.id AND t.publication = 'published' AND t.moderation = 'approved' AND t.archived_at IS NULL) \
           + (SELECT count(*) FROM people h WHERE h.provider_id = p.id AND h.publication = 'published' AND h.moderation = 'approved' AND h.archived_at IS NULL) AS approved, \
           p.ever_now_workspace_ref \
         FROM providers p WHERE p.id = $1",
    )
    .bind(provider)
    .fetch_optional(conn)
    .await?
    .ok_or(OnboardingError::NotFound)?;
    let internal = r.try_get::<String, _>("kind")? == "internal";
    let accepted: Option<String> = r.try_get("agreement_version")?;
    let current: Option<String> = r.try_get("agreement_current")?;
    let payout_verified: bool = r.try_get("payout_verified")?;
    let payout_any: bool = r.try_get("payout_any")?;
    let certified: i64 = r.try_get("certified")?;
    let operators: i64 = r.try_get("operators")?;
    let released: i64 = r.try_get("released")?;
    let approved: i64 = r.try_get("approved")?;
    let workspace: Option<String> = r.try_get("ever_now_workspace_ref")?;
    let via: String = r.try_get("integrates_via")?;
    let agreement_ok = accepted.is_some() && accepted == current;
    let steps = vec![
        Step {
            key: "agreement".into(),
            done: agreement_ok,
            required: true,
            detail: match (&accepted, &current) {
                (Some(a), Some(c)) if a == c => format!("provider agreement {a} accepted"),
                (_, Some(c)) => format!("accept the provider agreement {c}"),
                _ => "no provider agreement is published".into(),
            },
        },
        Step {
            key: "payout_account".into(),
            done: payout_verified || internal,
            required: true,
            detail: if internal {
                "internal provider".into()
            } else if payout_verified {
                "payout account verified".into()
            } else if payout_any {
                "payout account waiting for Ever Ops's verification".into()
            } else {
                "add a payout account".into()
            },
        },
        Step {
            key: "operators".into(),
            done: certified > 0,
            required: true,
            detail: format!("{operators} operator member(s), {certified} certified operator(s)"),
        },
        Step {
            key: "agent_release".into(),
            done: released > 0,
            required: false,
            detail: format!("{released} agent(s) with an available release"),
        },
        Step {
            key: "catalogue_entry".into(),
            done: approved > 0,
            required: true,
            detail: format!("{approved} published and approved catalogue entr(ies)"),
        },
        Step {
            key: "ever_now_workspace".into(),
            done: workspace.is_some() || via == "direct_only",
            required: false,
            detail: match (&workspace, via.as_str()) {
                (Some(w), _) => format!("seller workspace {w} linked"),
                (None, "direct_only") => "direct door only: no Ever Now workspace needed".into(),
                (None, _) => "link your Ever Now seller workspace to list on Ever Now".into(),
            },
        },
    ];
    let ready = steps.iter().all(|s| s.done || !s.required);
    Ok(Checklist {
        status: r.try_get("status")?,
        steps,
        ready,
    })
}

/// Staff activation (system pool): every required step done, then `onboarding → active`.
///
/// # Errors
/// [`OnboardingError::Incomplete`] naming the open steps; [`OnboardingError::State`] unless onboarding.
pub async fn staff_activate(
    sys: &mut PgConnection,
    provider: Uuid,
) -> Result<Checklist, OnboardingError> {
    let status: Option<String> = sqlx::query_scalar(
        "/* tenancy: staff activation — system pool */ SELECT status::text FROM providers WHERE id = $1 FOR UPDATE",
    )
    .bind(provider)
    .fetch_optional(&mut *sys)
    .await?;
    match status.as_deref() {
        None => return Err(OnboardingError::NotFound),
        Some("onboarding") => {}
        Some(other) => {
            return Err(OnboardingError::State(format!(
                "the provider is {other}, not onboarding"
            )));
        }
    }
    let list = checklist(sys, provider).await?;
    if !list.ready {
        return Err(OnboardingError::Incomplete(
            list.steps
                .iter()
                .filter(|s| s.required && !s.done)
                .map(|s| format!("{}: {}", s.key, s.detail))
                .collect(),
        ));
    }
    sqlx::query(
        "/* tenancy: staff activation — system pool */ UPDATE providers SET status = 'active', onboarded_at = now() WHERE id = $1",
    )
    .bind(provider)
    .execute(&mut *sys)
    .await?;
    checklist(sys, provider).await
}
// ── members: invitations (api-spec §5A.1 `/invitations`) ────────────────────────────────────────
//
// An invitation is a token mailed to the invitee; nothing changes for that account until the invitee
// accepts it **in their own session** with the same e-mail address — then the memberships are created and,
// when the invitation names a catalogue person, the account is linked to it (an operator drives agents as
// that person). The answer to the inviter is the same whether or not the address has an account.

/// Roles a provider may grant by invitation (owners are made by staff or by an owner's transfer).
pub const INVITABLE_ROLES: [&str; 3] = ["provider_admin", "operator", "provider_billing"];
/// How long an invitation works.
pub const INVITATION_DAYS: i32 = 7;

/// `POST /v1/provider/{provider}/invitations`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Invitation {
    /// The invitee's e-mail (they accept in their own session, signed in with this address).
    pub email: String,
    /// `provider_admin` | `operator` | `provider_billing` (one or more).
    pub roles: Vec<String>,
    /// The catalogue person this member becomes (an operator drives agents as this person).
    #[serde(default)]
    pub person: Option<String>,
}

/// An invitation as the inviter sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct InvitationView {
    /// Id.
    pub id: Uuid,
    /// The invitee's e-mail.
    pub email: String,
    /// Roles granted on acceptance.
    pub roles: Vec<String>,
    /// The catalogue person the account becomes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// Until when the link works.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: OffsetDateTime,
}

/// Records an invitation (provider-scoped transaction) and returns it with the raw token's SHA-256 the
/// caller mails. `email` must be normalised.
///
/// # Errors
/// [`OnboardingError::Invalid`] for a role that cannot be invited or a person outside the provider;
/// [`OnboardingError::State`] when the person is already another account.
pub async fn invite(
    conn: &mut PgConnection,
    provider: Uuid,
    by: Uuid,
    email: &str,
    token_sha256: &[u8],
    i: &Invitation,
) -> Result<InvitationView, OnboardingError> {
    let mut roles = i.roles.clone();
    roles.sort();
    roles.dedup();
    if roles.is_empty() || roles.iter().any(|r| !INVITABLE_ROLES.contains(&r.as_str())) {
        return Err(invalid(
            "roles",
            "enum_invalid",
            "roles are provider_admin, operator and/or provider_billing",
        ));
    }
    let person: Option<Uuid> = match &i.person {
        Some(slug) => {
            let p: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM people WHERE slug = $1 AND provider_id = $2 AND provider_id = ANY (app_provider_ids()) \
                   AND archived_at IS NULL",
            )
            .bind(slug)
            .bind(provider)
            .fetch_optional(&mut *conn)
            .await?;
            let p = p.ok_or_else(|| {
                invalid("person", "enum_invalid", "not a person of this provider")
            })?;
            // a person already signed in as another account cannot be handed to this one
            let other: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM provider_members WHERE provider_id = $1 AND person_id = $2 AND archived_at IS NULL \
                   AND user_id NOT IN (SELECT id FROM users WHERE email = $3::citext))",
            )
            .bind(provider)
            .bind(p)
            .bind(email)
            .fetch_one(&mut *conn)
            .await?;
            if other {
                return Err(OnboardingError::State(
                    "this person is already another member's account".to_owned(),
                ));
            }
            Some(p)
        }
        None => None,
    };
    let row = sqlx::query(
        "INSERT INTO provider_invitations (provider_id, email, role, roles, person_id, token_sha256, expires_at, invited_by) \
         VALUES ($1, $2, $3[1]::provider_role, $3::provider_role[], $4, $5, now() + make_interval(days => $6), $7) \
         RETURNING id, expires_at",
    )
    .bind(provider)
    .bind(email)
    .bind(&roles)
    .bind(person)
    .bind(token_sha256)
    .bind(INVITATION_DAYS)
    .bind(by)
    .fetch_one(&mut *conn)
    .await?;
    Ok(InvitationView {
        id: row.try_get("id")?,
        email: email.to_owned(),
        roles,
        person: i.person.clone(),
        expires_at: row.try_get("expires_at")?,
    })
}

/// What an accepted invitation granted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct InvitationAccepted {
    /// The provider joined.
    pub provider: String,
    /// The roles now held there.
    pub roles: Vec<String>,
    /// The catalogue person the account became.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
}

/// Accepts an invitation for the signed-in `user` whose address is `email` (system pool: the user is not
/// a member yet). Once; the address must be the invited one.
///
/// # Errors
/// [`OnboardingError::TokenInvalid`] for an unknown, used or expired token or another address;
/// [`OnboardingError::State`] when the account is already another catalogue person.
pub async fn accept_invitation(
    sys: &mut PgConnection,
    token_sha256: &[u8],
    user: Uuid,
    email: &str,
) -> Result<InvitationAccepted, OnboardingError> {
    let row = sqlx::query(
        "/* tenancy: the invitation names its provider — system pool */ \
         SELECT i.id, i.provider_id, i.email::text AS email, i.roles::text[] AS roles, i.person_id, p.slug::text AS provider, \
                h.slug::text AS person, p.status::text AS status \
         FROM provider_invitations i JOIN providers p ON p.id = i.provider_id LEFT JOIN people h ON h.id = i.person_id \
         WHERE i.token_sha256 = $1 AND i.accepted_at IS NULL AND i.expires_at > now() FOR UPDATE OF i",
    )
    .bind(token_sha256)
    .fetch_optional(&mut *sys)
    .await?
    .ok_or(OnboardingError::TokenInvalid)?;
    let invited: String = row.try_get("email")?;
    if !invited.eq_ignore_ascii_case(email) {
        return Err(OnboardingError::TokenInvalid);
    }
    let status: String = row.try_get("status")?;
    if matches!(status.as_str(), "suspended" | "offboarded") {
        return Err(OnboardingError::State(format!("the provider is {status}")));
    }
    let id: Uuid = row.try_get("id")?;
    let provider: Uuid = row.try_get("provider_id")?;
    let roles: Vec<String> = row.try_get("roles")?;
    let person: Option<Uuid> = row.try_get("person_id")?;
    if let Some(p) = person {
        let current: Option<Uuid> = sqlx::query_scalar("SELECT person_id FROM users WHERE id = $1")
            .bind(user)
            .fetch_one(&mut *sys)
            .await?;
        if current.is_some_and(|c| c != p) {
            return Err(OnboardingError::State(
                "your account is already another person of the catalogue".to_owned(),
            ));
        }
        sqlx::query("UPDATE users SET person_id = $2 WHERE id = $1 AND person_id IS NULL")
            .bind(user)
            .bind(p)
            .execute(&mut *sys)
            .await?;
    }
    for role in &roles {
        sqlx::query(
            "INSERT INTO provider_members (provider_id, user_id, role, person_id) VALUES ($1, $2, $3::provider_role, $4) \
             ON CONFLICT (provider_id, user_id, role) DO UPDATE SET archived_at = NULL, \
               person_id = coalesce(EXCLUDED.person_id, provider_members.person_id)",
        )
        .bind(provider)
        .bind(user)
        .bind(role)
        .bind(person)
        .execute(&mut *sys)
        .await?;
    }
    if let Some(p) = person
        && roles.iter().any(|r| r == "operator")
    {
        // the work e-mail is recorded on the person unless another person already holds it (people.email is unique)
        sqlx::query(
            "UPDATE people SET is_operator = true, \
               email = CASE WHEN email IS NULL AND NOT EXISTS (SELECT 1 FROM people o WHERE o.email = $3::citext) \
                            THEN $3::citext ELSE email END \
             WHERE id = $1 AND provider_id = $2",
        )
        .bind(p)
        .bind(provider)
        .bind(email)
        .execute(&mut *sys)
        .await?;
    }
    sqlx::query(
        "UPDATE provider_invitations SET accepted_at = now() WHERE id = $1 AND provider_id = $2",
    )
    .bind(id)
    .bind(provider)
    .execute(&mut *sys)
    .await?;
    let held: Vec<String> = sqlx::query_scalar(
        "SELECT role::text FROM provider_members WHERE provider_id = $1 AND user_id = $2 AND archived_at IS NULL ORDER BY role",
    )
    .bind(provider)
    .bind(user)
    .fetch_all(&mut *sys)
    .await?;
    Ok(InvitationAccepted {
        provider: row.try_get("provider")?,
        roles: held,
        person: row.try_get("person")?,
    })
}
