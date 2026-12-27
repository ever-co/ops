// SPDX-License-Identifier: Apache-2.0
//! `import-provider-roster` (docs/catalogue-implementation.md): a provider's humans, agents and teams
//! from one TOML file (`ever-ops.roster/1`), plus the agents' releases from the provider's agent
//! registry (`agent.lock.json` files, [`crate::lock`]).
//!
//! The import is how a provider moving an existing roster in with staff help lands in the catalogue
//! (the builtin `sample-agency` roster, 8 humans, 25 agents and 5 teams, is the made-up agency of
//! local and demo use). It runs in ONE transaction on the system pool and is **deterministic and
//! re-runnable**: rows are found by slug (new ones get the seed sets' md5-derived ids, so an import
//! and `seed --set sample-agency` describe the same rows), every update is guarded with
//! `IS DISTINCT FROM` (a second run touches no row and reports everything `unchanged`), team seats
//! that left the roster are closed (`active_during`), never deleted.
//!
//! **What the roster cannot carry (Now-vs-Ops):** no price, discount or availability — the TOML types
//! have no such field (`deny_unknown_fields`). A team's `billing_mode` is the *initial* value only: it
//! is an Ever Now listing attribute, and once Ever Now's listing is mirrored the database keeps it equal
//! to the newest mirror row; the import never changes it on an existing team.
//!
//! **What it never invents:** `experience_summary` and `track_record` stay empty unless the
//! roster (or the agent's own manifest, for `experience_summary` / `skills`) states them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use uuid::Uuid;

use crate::agents::{RUNTIMES, TrackRecord};
use crate::lock::{self, ParsedLock};
use crate::people::ever_now_url_ok;
use crate::valid_slug;

/// The roster format this importer reads.
pub const FORMAT: &str = "ever-ops.roster/1";

/// The agents-registry format (`ever-works/agents-registry` `registry.json`).
pub const REGISTRY_FORMAT: &str = "ever-agents.registry/1";

const HUMAN_ROLES: [&str; 6] = [
    "engineer",
    "senior_engineer",
    "lead_engineer",
    "designer",
    "project_manager",
    "qa_engineer",
];
const AGENT_TIERS: [&str; 3] = ["engineer", "senior", "lead"];
const MEMBER_ROLES: [&str; 6] = ["lead", "engineer", "qa", "pm", "design", "specialist"];

/// Import errors.
#[derive(Debug, thiserror::Error)]
pub enum RosterError {
    /// The file is not a roster (TOML or shape).
    #[error("roster: {0}")]
    Parse(String),
    /// The roster breaks catalogue rules (every problem listed).
    #[error("roster is invalid:\n  - {}", .0.join("\n  - "))]
    Invalid(Vec<String>),
    /// The registry or one of its lock files is refused.
    #[error("registry: {0}")]
    Registry(String),
    /// The database state does not allow the import (another provider's slug, missing reference data …).
    #[error("{0}")]
    Conflict(String),
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// A roster file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Roster {
    /// `ever-ops.roster/1`.
    pub format: String,
    /// The provider.
    pub provider: RosterProvider,
    /// Humans (operators, team leads, engineers sold on Ever Now).
    #[serde(default)]
    pub humans: Vec<RosterHuman>,
    /// Agent definitions.
    #[serde(default)]
    pub agents: Vec<RosterAgent>,
    /// Teams.
    #[serde(default)]
    pub teams: Vec<RosterTeam>,
}

/// The provider block.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterProvider {
    /// Slug (`sample-agency`).
    pub slug: String,
    /// Display name ("operated by …").
    pub display_name: String,
    /// Legal name.
    pub legal_name: String,
    /// ISO country code.
    pub country: String,
    /// `agency` | `internal` (the sample provider: auto-approved catalogue, same fees as everyone).
    #[serde(default = "agency")]
    pub kind: String,
    /// Public website.
    pub website_url: String,
    /// The GitHub org its agent repos live in.
    #[serde(default)]
    pub github_org: Option<String>,
    /// `ever_now_only` | `direct_only` | `ever_now_and_direct`.
    #[serde(default = "both")]
    pub integrates_via: String,
    /// One-line tagline.
    #[serde(default)]
    pub tagline: Option<String>,
    /// About text.
    #[serde(default)]
    pub about: Option<String>,
}

fn agency() -> String {
    "agency".to_owned()
}
fn both() -> String {
    "ever_now_and_direct".to_owned()
}
const fn yes() -> bool {
    true
}
const fn one() -> i32 {
    1
}

/// A human.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterHuman {
    /// Slug (`rhea-s`).
    pub slug: String,
    /// First name.
    pub first_name: String,
    /// Last name (or initial, "K.").
    pub last_name: String,
    /// Shown name; default "First L.".
    #[serde(default)]
    pub display_name: Option<String>,
    /// Title ("Senior Full Stack Engineer").
    pub title: String,
    /// `engineer` | `senior_engineer` | `lead_engineer` | `designer` | `project_manager` | `qa_engineer`.
    pub role: String,
    /// The Ever Now human profile (`https://now.ever.co/@<handle>`; the URL as Ever Now serves it).
    #[serde(default)]
    pub ever_now_url: Option<String>,
    /// The Upwork profile ("Hire Us on Upwork" stays).
    #[serde(default)]
    pub upwork_url: Option<String>,
    /// The provider owner (the CLI's `--owner-email` signs in as this person).
    #[serde(default)]
    pub owner: bool,
    /// A sign-in e-mail: makes the person an operator member now (never invented: others become
    /// operators when they first sign in).
    #[serde(default)]
    pub email: Option<String>,
    /// Sold alone through Ever Ops engagements bought on Ever Now (default true).
    #[serde(default = "yes")]
    pub sold_alone: bool,
    /// Sort position.
    #[serde(default)]
    pub position: i32,
    /// Published on the provider's feed.
    #[serde(default = "yes")]
    pub publish: bool,
}

/// An agent definition.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterAgent {
    /// Slug (`jolt-crane`).
    pub slug: String,
    /// Name ("Jolt Crane").
    pub name: String,
    /// "Virtual " + the human title with its seniority.
    pub title: String,
    /// `engineer` | `senior` | `lead` (specialists sit at a tier).
    pub tier: String,
    /// Category facet (`full-stack`, `design`, `qa` …).
    #[serde(default)]
    pub category: Option<String>,
    /// The tech line on cards.
    pub tech: String,
    /// The default operator (a human of this roster); required for an operated agent.
    #[serde(default)]
    pub operator: Option<String>,
    /// Further certified operators.
    #[serde(default)]
    pub also_certified: Vec<String>,
    /// `true` = operated (default), `false` = automated (needs the owner's acceptance).
    #[serde(default = "yes")]
    pub managed: bool,
    /// Featured on the provider's pages.
    #[serde(default)]
    pub featured: bool,
    /// Bio (≤ 320 characters).
    pub bio: String,
    /// Exactly 3 items.
    pub good_at: Vec<String>,
    /// Skills; default: the tech line split on commas (or the manifest's `agent.skills`).
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    /// Experience summary; default empty (or the manifest's `agent.experience_summary`).
    #[serde(default)]
    pub experience_summary: Option<String>,
    /// Track record; default empty — filled from real engagements, never invented.
    #[serde(default)]
    pub track_record: Vec<TrackRecord>,
    /// Runtimes; default `claude-code`, `codex` (or the manifest's).
    #[serde(default)]
    pub runtimes: Option<Vec<String>>,
    /// Default runtime; default the first runtime (or the manifest's).
    #[serde(default)]
    pub runtime_default: Option<String>,
    /// `owner/repo`; default `<github_org>/agent-<slug>`.
    #[serde(default)]
    pub repo: Option<String>,
    /// Public repo.
    #[serde(default)]
    pub repo_public: bool,
    /// Avatar (light); default `/assets/pages/about-us/agents/<slug>.png`.
    #[serde(default)]
    pub avatar: Option<String>,
    /// Avatar (dark).
    #[serde(default)]
    pub avatar_dark: Option<String>,
    /// Concurrent instances cap.
    #[serde(default)]
    pub max_instances: Option<i32>,
    /// Sort position.
    #[serde(default)]
    pub position: i32,
    /// Published on the provider's feed.
    #[serde(default = "yes")]
    pub publish: bool,
}

/// A team.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterTeam {
    /// Slug (`jigsaw-squad`).
    pub slug: String,
    /// Name.
    pub name: String,
    /// Category facet.
    #[serde(default)]
    pub category: Option<String>,
    /// Tagline (≤ 80).
    pub tagline: String,
    /// Description (≤ 1 200).
    #[serde(default)]
    pub description: String,
    /// What the team is good for.
    #[serde(default)]
    pub what_we_do: Vec<String>,
    /// The accountable lead (a human of this roster).
    pub lead: String,
    /// `team_rate` | `per_member` — the initial value only; Ever Now's listing is the master.
    #[serde(default = "team_rate")]
    pub billing_mode: String,
    /// Concurrent engagements.
    #[serde(default = "one")]
    pub concurrency: i32,
    /// Featured.
    #[serde(default)]
    pub featured: bool,
    /// Sort position.
    #[serde(default)]
    pub position: i32,
    /// Published on the provider's feed.
    #[serde(default = "yes")]
    pub publish: bool,
    /// Members besides the lead (the lead is a member with role `lead`).
    #[serde(default)]
    pub members: Vec<RosterMember>,
}

fn team_rate() -> String {
    "team_rate".to_owned()
}

/// A team member (exactly one of `agent` / `human`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RosterMember {
    /// An agent of this roster.
    #[serde(default)]
    pub agent: Option<String>,
    /// A human of this roster.
    #[serde(default)]
    pub human: Option<String>,
    /// `engineer` | `qa` | `pm` | `design` | `specialist` (`lead` is the team's lead).
    pub role: String,
    /// The operator driving this operated agent; default the agent's operator.
    #[serde(default)]
    pub operator: Option<String>,
    /// Instances of the agent in the team (default 1).
    #[serde(default)]
    pub instances: Option<i32>,
    /// Not sold alone.
    #[serde(default)]
    pub team_only: bool,
}

/// Parses a roster file.
///
/// # Errors
/// [`RosterError::Parse`] for TOML that is not a roster (unknown fields included — a price has no
/// field to land in).
pub fn parse(text: &str) -> Result<Roster, RosterError> {
    toml::from_str(text).map_err(|e| RosterError::Parse(e.to_string()))
}

/// The title rule: "Virtual " + the human title with the tier's seniority (Engineer → none,
/// Senior → "Senior", Lead → "Lead").
#[must_use]
pub fn title_fits_tier(title: &str, tier: &str) -> bool {
    let Some(rest) = title.strip_prefix("Virtual ") else {
        return false;
    };
    let words: Vec<&str> = rest.split_whitespace().collect();
    let has = |w: &str| words.contains(&w);
    match tier {
        "senior" => has("Senior") && !has("Lead"),
        "lead" => has("Lead") && !has("Senior"),
        "engineer" => !has("Senior") && !has("Lead"),
        _ => false,
    }
}

/// The offline catalogue rules (catalogue-spec §4, §8.2; teams-spec §1).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn validate(r: &Roster) -> Vec<String> {
    let mut p = Vec::new();
    if r.format != FORMAT {
        p.push(format!(
            "format is `{}`, this importer reads `{FORMAT}`",
            r.format
        ));
    }
    if !valid_slug(&r.provider.slug) {
        p.push(format!("provider slug `{}` is not a slug", r.provider.slug));
    }
    if !["agency", "internal"].contains(&r.provider.kind.as_str()) {
        p.push("provider.kind is agency or internal".to_owned());
    }
    if !["ever_now_only", "direct_only", "ever_now_and_direct"]
        .contains(&r.provider.integrates_via.as_str())
    {
        p.push(
            "provider.integrates_via is ever_now_only, direct_only or ever_now_and_direct"
                .to_owned(),
        );
    }
    if r.provider.country.len() != 2 {
        p.push("provider.country is a two-letter ISO code".to_owned());
    }
    // People, agents and teams share Ever Now's handle space.
    let mut seen = BTreeSet::new();
    for slug in r
        .humans
        .iter()
        .map(|h| &h.slug)
        .chain(r.agents.iter().map(|a| &a.slug))
        .chain(r.teams.iter().map(|t| &t.slug))
    {
        if !valid_slug(slug) {
            p.push(format!(
                "`{slug}` is not a slug (^[a-z0-9][a-z0-9-]{{1,62}}$)"
            ));
        }
        if !seen.insert(slug.as_str()) {
            p.push(format!("slug `{slug}` is used twice (one handle space)"));
        }
    }
    let humans: HashMap<&str, &RosterHuman> =
        r.humans.iter().map(|h| (h.slug.as_str(), h)).collect();
    let agents: HashMap<&str, &RosterAgent> =
        r.agents.iter().map(|a| (a.slug.as_str(), a)).collect();
    if r.humans.iter().filter(|h| h.owner).count() > 1 {
        p.push("at most one human is the provider owner".to_owned());
    }
    for h in &r.humans {
        if !HUMAN_ROLES.contains(&h.role.as_str()) {
            p.push(format!(
                "human `{}`: role `{}` is not a human role",
                h.slug, h.role
            ));
        }
        if let Some(url) = &h.ever_now_url
            && !ever_now_url_ok(url)
        {
            p.push(format!(
                "human `{}`: ever_now_url `{url}` is not an Ever Now profile URL (https://now.ever.co/@<handle> or https://ever.co/@<handle>)",
                h.slug
            ));
        }
        if h.title.trim().is_empty() {
            p.push(format!("human `{}`: title is required", h.slug));
        }
    }
    for a in &r.agents {
        if !AGENT_TIERS.contains(&a.tier.as_str()) {
            p.push(format!(
                "agent `{}`: tier `{}` — agents sit at engineer, senior or lead; specialists are priced at a tier",
                a.slug, a.tier
            ));
        } else if !title_fits_tier(&a.title, &a.tier) {
            p.push(format!(
                "agent `{}`: title `{}` is not \"Virtual \" + the human title with the {} tier's seniority",
                a.slug, a.title, a.tier
            ));
        }
        if a.title.chars().count() > 120 {
            p.push(format!(
                "agent `{}`: title is at most 120 characters",
                a.slug
            ));
        }
        if a.bio.chars().count() > 320 {
            p.push(format!("agent `{}`: bio is at most 320 characters", a.slug));
        }
        if a.good_at.len() != 3
            || a.good_at
                .iter()
                .any(|g| g.trim().is_empty() || g.chars().count() > 80)
        {
            p.push(format!(
                "agent `{}`: good_at is exactly 3 items of at most 80 characters",
                a.slug
            ));
        }
        if a.track_record.len() > 20
            || a.track_record
                .iter()
                .any(|t| t.project.trim().is_empty() || t.outcome.trim().is_empty())
        {
            p.push(format!("agent `{}`: track_record has at most 20 entries, each with a project and an outcome", a.slug));
        }
        for t in &a.track_record {
            if let Some(op) = &t.operator
                && !humans.contains_key(op.as_str())
            {
                p.push(format!(
                    "agent `{}`: track record operator `{op}` is not a human of this roster",
                    a.slug
                ));
            }
        }
        if let Some(rs) = &a.runtimes
            && (rs.is_empty() || rs.iter().any(|x| !RUNTIMES.contains(&x.as_str())))
        {
            p.push(format!(
                "agent `{}`: runtimes are claude-code, codex, openclaw, openhands",
                a.slug
            ));
        }
        match (a.managed, &a.operator) {
            (true, None) => p.push(format!("agent `{}`: an operated agent names its default operator", a.slug)),
            (true, Some(op)) if !humans.contains_key(op.as_str()) => {
                p.push(format!("agent `{}`: operator `{op}` is not a human of this roster", a.slug));
            }
            (false, Some(_)) => p.push(format!(
                "agent `{}`: an automated agent has no operator (catalogue-spec §4: flip it to operated instead)",
                a.slug
            )),
            _ => {}
        }
        if !a.managed && !a.also_certified.is_empty() {
            p.push(format!(
                "agent `{}`: an automated agent has no certified operators",
                a.slug
            ));
        }
        for op in &a.also_certified {
            if !humans.contains_key(op.as_str()) {
                p.push(format!(
                    "agent `{}`: certified operator `{op}` is not a human of this roster",
                    a.slug
                ));
            }
        }
    }
    for t in &r.teams {
        let n = t.name.chars().count();
        if !(3..=40).contains(&n) {
            p.push(format!("team `{}`: name is 3–40 characters", t.slug));
        }
        if t.tagline.chars().count() > 80 {
            p.push(format!(
                "team `{}`: tagline is at most 80 characters",
                t.slug
            ));
        }
        if t.description.chars().count() > 1200 {
            p.push(format!(
                "team `{}`: description is at most 1 200 characters",
                t.slug
            ));
        }
        if !["team_rate", "per_member"].contains(&t.billing_mode.as_str()) {
            p.push(format!(
                "team `{}`: billing_mode is team_rate or per_member",
                t.slug
            ));
        }
        if t.concurrency < 1 {
            p.push(format!("team `{}`: concurrency is at least 1", t.slug));
        }
        if !humans.contains_key(t.lead.as_str()) {
            p.push(format!(
                "team `{}`: lead `{}` is not a human of this roster (a human member, or the provider's responsible admin)",
                t.slug, t.lead
            ));
        }
        let mut members = BTreeSet::new();
        members.insert(t.lead.clone());
        if t.members.is_empty() {
            p.push(format!(
                "team `{}`: the team has no member besides its lead",
                t.slug
            ));
        }
        for m in &t.members {
            let who = match (&m.agent, &m.human) {
                (Some(a), None) => a.clone(),
                (None, Some(h)) => h.clone(),
                _ => {
                    p.push(format!(
                        "team `{}`: a member names exactly one of agent / human",
                        t.slug
                    ));
                    continue;
                }
            };
            if !members.insert(who.clone()) {
                p.push(format!("team `{}`: `{who}` is a member twice", t.slug));
            }
            if !MEMBER_ROLES.contains(&m.role.as_str()) || m.role == "lead" {
                p.push(format!(
                    "team `{}`: member `{who}` role `{}` — engineer, qa, pm, design or specialist (the lead is the team's lead)",
                    t.slug, m.role
                ));
            }
            if let Some(h) = &m.human {
                if !humans.contains_key(h.as_str()) {
                    p.push(format!(
                        "team `{}`: human `{h}` is not in this roster",
                        t.slug
                    ));
                }
                if m.operator.is_some() {
                    p.push(format!(
                        "team `{}`: human member `{h}` has no operator",
                        t.slug
                    ));
                }
            }
            if let Some(slug) = &m.agent {
                let Some(agent) = agents.get(slug.as_str()) else {
                    p.push(format!(
                        "team `{}`: agent `{slug}` is not in this roster",
                        t.slug
                    ));
                    continue;
                };
                let op = m.operator.as_ref().or(agent.operator.as_ref());
                match (agent.managed, op) {
                    (true, Some(op)) => {
                        let certified = agent.operator.as_deref() == Some(op.as_str())
                            || agent.also_certified.iter().any(|c| c == op);
                        if !certified {
                            p.push(format!(
                                "team `{}`: operator `{op}` is not certified for agent `{slug}`",
                                t.slug
                            ));
                        }
                    }
                    (true, None) => p.push(format!(
                        "team `{}`: operated agent `{slug}` has no operator",
                        t.slug
                    )),
                    (false, Some(_)) if m.operator.is_some() => {
                        p.push(format!(
                            "team `{}`: automated agent `{slug}` has no operator",
                            t.slug
                        ));
                    }
                    _ => {}
                }
            }
        }
    }
    p
}

/// One entry of the agents registry (`registry.json`).
#[derive(Debug, Clone, Deserialize)]
pub struct RegistryEntry {
    /// Agent slug.
    pub slug: String,
    /// `owner/agent-<slug>`.
    pub repo: String,
    /// `operated` | `automated`.
    #[serde(default)]
    pub mode: Option<String>,
    /// The release.
    pub release: RegistryRelease,
    /// The lock file.
    pub manifest: RegistryManifest,
    /// The eval summary (kept as evidence on the release).
    #[serde(default)]
    pub evals: Value,
}

/// A registry entry's release.
#[derive(Debug, Clone, Deserialize)]
pub struct RegistryRelease {
    /// `0.1.0-rc.1`.
    pub version: String,
    /// `v0.1.0-rc.1`.
    pub tag: String,
    /// `dev` | `stage` | `stable`.
    pub channel: String,
    /// The tagged commit.
    pub git_sha: String,
    /// The GitHub release.
    #[serde(default)]
    pub release_url: Option<String>,
}

/// A registry entry's lock reference.
#[derive(Debug, Clone, Deserialize)]
pub struct RegistryManifest {
    /// `manifests/<slug>/agent.lock.json`.
    pub lock: String,
    /// SHA-256 of the lock file.
    pub lock_sha256: String,
}

/// `registry.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct RegistryFile {
    /// `ever-agents.registry/1`.
    pub format: String,
    /// The provider slug.
    pub provider: String,
    /// Released agents.
    #[serde(default)]
    pub agents: Vec<RegistryEntry>,
}

/// A release ready to import: the registry entry and its verified lock.
#[derive(Debug, Clone)]
pub struct RegistryRow {
    /// The entry.
    pub entry: RegistryEntry,
    /// The parsed lock.
    pub lock: ParsedLock,
}

/// Reads and verifies a registry: every lock's SHA-256 matches its entry, every lock passes
/// [`lock::parse`], and lock and entry agree on provider, slug, version, channel and mode.
///
/// `read` returns the bytes of a path relative to the registry root.
///
/// # Errors
/// [`RosterError::Registry`] naming the entry.
pub fn read_registry(
    registry_json: &[u8],
    mut read: impl FnMut(&str) -> std::io::Result<Vec<u8>>,
) -> Result<(String, Vec<RegistryRow>), RosterError> {
    use sha2::{Digest, Sha256};
    let file: RegistryFile = serde_json::from_slice(registry_json)
        .map_err(|e| RosterError::Registry(format!("registry.json: {e}")))?;
    if file.format != REGISTRY_FORMAT {
        return Err(RosterError::Registry(format!(
            "registry.json format `{}`, this importer reads `{REGISTRY_FORMAT}`",
            file.format
        )));
    }
    let mut rows = Vec::new();
    for e in file.agents {
        if e.manifest.lock.contains("..") || e.manifest.lock.starts_with(['/', '\\']) {
            return Err(RosterError::Registry(format!(
                "{}: lock path `{}` leaves the registry",
                e.slug, e.manifest.lock
            )));
        }
        let bytes = read(&e.manifest.lock).map_err(|err| {
            RosterError::Registry(format!(
                "{}: cannot read {}: {err}",
                e.slug, e.manifest.lock
            ))
        })?;
        let sha = hex::encode(Sha256::digest(&bytes));
        if sha != e.manifest.lock_sha256 {
            return Err(RosterError::Registry(format!(
                "{}: lock_sha256 {} does not match the file ({sha})",
                e.slug, e.manifest.lock_sha256
            )));
        }
        let lock = lock::parse(&bytes)
            .map_err(|err| RosterError::Registry(format!("{}: {err}", e.slug)))?;
        crate::policy::check(&lock.manifest, lock.managed)
            .map_err(|(code, msg)| RosterError::Registry(format!("{}: {code}: {msg}", e.slug)))?;
        let mismatch = if lock.provider != file.provider {
            Some(format!(
                "provider `{}` ≠ `{}`",
                lock.provider, file.provider
            ))
        } else if lock.slug != e.slug {
            Some(format!("lock slug `{}`", lock.slug))
        } else if lock.version != e.release.version {
            Some(format!(
                "lock version `{}` ≠ `{}`",
                lock.version, e.release.version
            ))
        } else if lock.channel != e.release.channel {
            Some(format!(
                "lock channel `{}` ≠ `{}`",
                lock.channel, e.release.channel
            ))
        } else if e
            .mode
            .as_deref()
            .is_some_and(|m| (m == "operated") != lock.managed)
        {
            Some(format!(
                "mode `{}` contradicts managed = {}",
                e.mode.as_deref().unwrap_or_default(),
                lock.managed
            ))
        } else if !(e.release.git_sha.len() == 40
            && e.release.git_sha.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            Some(format!(
                "git_sha `{}` is not a full commit sha",
                e.release.git_sha
            ))
        } else {
            None
        };
        if let Some(m) = mismatch {
            return Err(RosterError::Registry(format!("{}: {m}", e.slug)));
        }
        rows.push(RegistryRow { entry: e, lock });
    }
    Ok((file.provider, rows))
}

/// Import options.
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    /// The sign-in e-mail of the roster's `owner = true` human (required for a new provider).
    pub owner_email: Option<String>,
    /// Releases to register from the agents registry.
    pub releases: Vec<RegistryRow>,
}

/// Counts per kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    /// Rows created.
    pub created: u32,
    /// Rows changed.
    pub updated: u32,
    /// Rows already as the roster says.
    pub unchanged: u32,
}

impl Counts {
    fn add(&mut self, o: Outcome) {
        match o {
            Outcome::Created => self.created += 1,
            Outcome::Updated => self.updated += 1,
            Outcome::Unchanged => self.unchanged += 1,
        }
    }

    /// Created + updated.
    #[must_use]
    pub const fn changed(&self) -> u32 {
        self.created + self.updated
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Created,
    Updated,
    Unchanged,
}

/// What an import did (the CLI prints it as JSON).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    /// The provider slug.
    pub provider: String,
    /// The provider row.
    pub provider_row: Counts,
    /// Humans.
    pub humans: Counts,
    /// Operator memberships (owner + humans with an e-mail).
    pub memberships: Counts,
    /// Agents.
    pub agents: Counts,
    /// Releases registered from the agents registry.
    pub releases: Counts,
    /// Operator certifications.
    pub certifications: Counts,
    /// Teams.
    pub teams: Counts,
    /// Team seats (lead + members); `updated` includes seats closed because they left the roster.
    pub team_members: Counts,
    /// Notes (defaults applied, mismatches the provider should look at).
    pub notes: Vec<String>,
}

impl ImportReport {
    /// Whether the run changed anything.
    #[must_use]
    pub const fn changed(&self) -> bool {
        self.provider_row.changed()
            + self.humans.changed()
            + self.memberships.changed()
            + self.agents.changed()
            + self.releases.changed()
            + self.certifications.changed()
            + self.teams.changed()
            + self.team_members.changed()
            > 0
    }
}

/// The deterministic id the seed sets use for `key` (`md5('ever-ops-seed:' || key)::uuid`).
async fn sid(conn: &mut PgConnection, key: &str) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar("SELECT md5('ever-ops-seed:' || $1)::uuid")
        .bind(key)
        .fetch_one(conn)
        .await
}

fn outcome(inserted: bool, affected: u64) -> Outcome {
    if inserted {
        Outcome::Created
    } else if affected > 0 {
        Outcome::Updated
    } else {
        Outcome::Unchanged
    }
}

/// Finds a catalogue row by slug and refuses one that belongs to another provider.
async fn owned(
    conn: &mut PgConnection,
    table: &'static str,
    what: &str,
    slug: &str,
    provider: Uuid,
) -> Result<Option<Uuid>, RosterError> {
    let row: Option<(Uuid, Uuid)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, provider_id FROM {table} WHERE slug = $1"
    )))
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    match row {
        Some((_, p)) if p != provider => Err(RosterError::Conflict(format!(
            "{what} `{slug}` belongs to another provider (slugs are one handle space)"
        ))),
        Some((id, _)) => Ok(Some(id)),
        None => Ok(None),
    }
}

/// Applies a validated roster in the caller's transaction (system pool, `ever_ops_worker`).
///
/// # Errors
/// [`RosterError::Invalid`] when [`validate`] finds problems; [`RosterError::Conflict`] for database
/// state that forbids the import; database errors.
#[allow(clippy::too_many_lines)]
pub async fn apply(
    conn: &mut PgConnection,
    r: &Roster,
    opts: &ImportOptions,
) -> Result<ImportReport, RosterError> {
    let problems = validate(r);
    if !problems.is_empty() {
        return Err(RosterError::Invalid(problems));
    }
    let mut rep = ImportReport {
        provider: r.provider.slug.clone(),
        ..ImportReport::default()
    };
    for row in &opts.releases {
        if row.lock.provider != r.provider.slug {
            return Err(RosterError::Registry(format!(
                "{}: the lock names provider `{}`, the roster is `{}`",
                row.lock.slug, row.lock.provider, r.provider.slug
            )));
        }
        if !r.agents.iter().any(|a| a.slug == row.lock.slug) {
            rep.notes.push(format!(
                "registry agent `{}` is not in the roster: its release is not imported",
                row.lock.slug
            ));
        }
    }
    let categories: Vec<String> = sqlx::query_scalar("SELECT slug::text FROM catalog_categories")
        .fetch_all(&mut *conn)
        .await?;
    for c in r
        .agents
        .iter()
        .filter_map(|a| a.category.as_ref())
        .chain(r.teams.iter().filter_map(|t| t.category.as_ref()))
    {
        if !categories.contains(c) {
            return Err(RosterError::Conflict(format!(
                "category `{c}` does not exist (run `ever-ops-admin seed --set platform` first, or fix the roster)"
            )));
        }
    }

    // ── provider ──────────────────────────────────────────────────────────────────────────────
    let pv = &r.provider;
    let internal = pv.kind == "internal";
    let owner_email = opts.owner_email.as_deref().map(str::to_lowercase);
    let tr_provider = json!({ "en": {
        "tagline": pv.tagline.clone().unwrap_or_else(|| pv.display_name.clone()),
        "about": pv.about.clone().unwrap_or_default(),
    }});
    let existing: Option<Uuid> = sqlx::query_scalar("/* tenancy: roster import - system pool; the provider being imported */ SELECT id FROM providers WHERE slug = $1")
        .bind(&pv.slug)
        .fetch_optional(&mut *conn)
        .await?;
    let provider_id = if let Some(id) = existing {
        let n = sqlx::query(
            "/* tenancy: roster import - system pool; the provider being imported */ UPDATE providers SET display_name = $2, legal_name = $3, country = upper($4), website_url = $5, \
               github_org = coalesce($6, github_org), integrates_via = $7, tr = $8 \
             WHERE id = $1 AND (display_name, legal_name, country, website_url, github_org, integrates_via, tr) \
               IS DISTINCT FROM ($2, $3, upper($4)::char(2), $5, coalesce($6, github_org), $7, $8)",
        )
        .bind(id)
        .bind(&pv.display_name)
        .bind(&pv.legal_name)
        .bind(&pv.country)
        .bind(&pv.website_url)
        .bind(&pv.github_org)
        .bind(&pv.integrates_via)
        .bind(&tr_provider)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        rep.provider_row.add(outcome(false, n));
        id
    } else {
        let Some(email) = owner_email.as_deref() else {
            return Err(RosterError::Conflict(format!(
                "provider `{}` does not exist yet: --owner-email names its first owner",
                pv.slug
            )));
        };
        let id = sid(conn, &format!("provider:{}", pv.slug)).await?;
        sqlx::query(
            "/* tenancy: creates the tenant (system pool) */ \
             INSERT INTO providers (id, slug, display_name, legal_name, country, kind, status, website_url, github_org, \
                                    support_email, billing_email, onboarding_source, integrates_via, tr, onboarded_at) \
             VALUES ($1, $2, $3, $4, upper($5), $6, CASE WHEN $6 = 'internal' THEN 'active'::provider_status \
                     ELSE 'onboarding'::provider_status END, $7, $8, $9, $9, 'staff_invite', $10, $11, \
                     CASE WHEN $6 = 'internal' THEN now() END)",
        )
        .bind(id)
        .bind(&pv.slug)
        .bind(&pv.display_name)
        .bind(&pv.legal_name)
        .bind(&pv.country)
        .bind(&pv.kind)
        .bind(&pv.website_url)
        .bind(&pv.github_org)
        .bind(email)
        .bind(&pv.integrates_via)
        .bind(&tr_provider)
        .execute(&mut *conn)
        .await?;
        rep.provider_row.add(Outcome::Created);
        id
    };

    // The person who certifies operators and accepts responsibility for automated agents: the
    // given owner, else the provider's current owner.
    let owner_user: Option<Uuid> = match owner_email.as_deref() {
        Some(email) => {
            let display = r
                .humans
                .iter()
                .find(|h| h.owner)
                .map_or_else(|| pv.display_name.clone(), display_of);
            Some(user_for(conn, email, &display).await?)
        }
        None => {
            sqlx::query_scalar(
                "SELECT user_id FROM provider_members WHERE provider_id = $1 AND role = 'provider_owner' \
                   AND archived_at IS NULL ORDER BY created_at, user_id LIMIT 1",
            )
            .bind(provider_id)
            .fetch_optional(&mut *conn)
            .await?
        }
    };
    let Some(owner_user) = owner_user else {
        return Err(RosterError::Conflict(format!(
            "provider `{}` has no owner: --owner-email names one",
            pv.slug
        )));
    };
    let pub_state = |publish: bool| if publish { "published" } else { "draft" };
    let moderation = if internal { "approved" } else { "pending" };

    // ── humans ────────────────────────────────────────────────────────────────────────────────
    let mut person_ids: BTreeMap<String, Uuid> = BTreeMap::new();
    for h in &r.humans {
        let email = if h.owner {
            owner_email.clone()
        } else {
            h.email.as_deref().map(str::to_lowercase)
        };
        let tr = json!({ "en": { "title": h.title, "position_label": h.title } });
        let display = display_of(h);
        let id = owned(conn, "people", "human", &h.slug, provider_id).await?;
        let (id, o) = if let Some(id) = id {
            let n = sqlx::query(
                "UPDATE people SET first_name = $2, last_name = $3, display_name = $4, human_role = $5::human_role, \
                   ever_now_url = $6, upwork_url = coalesce($7, upwork_url), email = coalesce($8::citext, email), \
                   sold_alone_in_ops = $9, position_order = $10, tr = $11, \
                   publication = CASE WHEN publication IN ('hidden', 'archived') THEN publication ELSE $12::publication_state END, \
                   moderation = CASE WHEN moderation = 'hidden' OR $12 = 'draft' THEN moderation ELSE $13::moderation_state END \
                 WHERE id = $1 AND provider_id = $14 AND (first_name, last_name, display_name, human_role, ever_now_url, upwork_url, email, \
                                    sold_alone_in_ops, position_order, tr, publication, moderation) IS DISTINCT FROM \
                   ($2, $3, $4, $5::human_role, $6, coalesce($7, upwork_url), coalesce($8::citext, email), $9, $10, $11, \
                    CASE WHEN publication IN ('hidden', 'archived') THEN publication ELSE $12::publication_state END, \
                    CASE WHEN moderation = 'hidden' OR $12 = 'draft' THEN moderation ELSE $13::moderation_state END)",
            )
            .bind(id)
            .bind(&h.first_name)
            .bind(&h.last_name)
            .bind(&display)
            .bind(&h.role)
            .bind(&h.ever_now_url)
            .bind(&h.upwork_url)
            .bind(&email)
            .bind(h.sold_alone)
            .bind(h.position)
            .bind(&tr)
            .bind(pub_state(h.publish))
            .bind(moderation)
            .bind(provider_id)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            (id, outcome(false, n))
        } else {
            let id = sid(conn, &format!("person:{}", h.slug)).await?;
            sqlx::query(
                "INSERT INTO people (id, provider_id, slug, first_name, last_name, display_name, kind, human_role, ever_now_url, \
                                     upwork_url, email, sold_alone_in_ops, position_order, tr, publication, moderation) \
                 VALUES ($1, $2, $3, $4, $5, $6, 'employee', $7::human_role, $8, $9, $10, $11, $12, $13, \
                         $14::publication_state, CASE WHEN $14 = 'draft' THEN 'pending'::moderation_state \
                         ELSE $15::moderation_state END)",
            )
            .bind(id)
            .bind(provider_id)
            .bind(&h.slug)
            .bind(&h.first_name)
            .bind(&h.last_name)
            .bind(&display)
            .bind(&h.role)
            .bind(&h.ever_now_url)
            .bind(&h.upwork_url)
            .bind(&email)
            .bind(h.sold_alone)
            .bind(h.position)
            .bind(&tr)
            .bind(pub_state(h.publish))
            .bind(moderation)
            .execute(&mut *conn)
            .await?;
            (id, Outcome::Created)
        };
        rep.humans.add(o);
        person_ids.insert(h.slug.clone(), id);

        // A sign-in e-mail makes the person an operator member now (the owner is also provider owner).
        if let Some(email) = &email {
            let user = if h.owner {
                owner_user
            } else {
                user_for(conn, email, &display).await?
            };
            let n = sqlx::query(
                "UPDATE users SET person_id = $2 WHERE id = $1 AND person_id IS DISTINCT FROM $2",
            )
            .bind(user)
            .bind(id)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            let mut membership = outcome(false, n);
            let roles: &[&str] = if h.owner {
                &["provider_owner", "operator"]
            } else {
                &["operator"]
            };
            for role in roles {
                let row: Option<(bool,)> = sqlx::query_as(
                    "INSERT INTO provider_members (provider_id, user_id, role, person_id) VALUES ($1, $2, $3::provider_role, $4) \
                     ON CONFLICT (provider_id, user_id, role) DO UPDATE SET person_id = EXCLUDED.person_id, archived_at = NULL \
                       WHERE provider_members.person_id IS DISTINCT FROM EXCLUDED.person_id \
                          OR provider_members.archived_at IS NOT NULL \
                     RETURNING (xmax = 0)",
                )
                .bind(provider_id)
                .bind(user)
                .bind(role)
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?;
                membership = match (membership, row) {
                    (_, Some((true,))) | (Outcome::Created, _) => Outcome::Created,
                    (_, Some((false,))) => Outcome::Updated,
                    (m, None) => m,
                };
            }
            let n = sqlx::query(
                "UPDATE people SET is_operator = true WHERE id = $1 AND provider_id = $2 AND NOT is_operator",
            )
            .bind(id)
            .bind(provider_id)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            if n > 0 && membership == Outcome::Unchanged {
                membership = Outcome::Updated;
            }
            rep.memberships.add(membership);
        }
    }
    let unlinked = r
        .humans
        .iter()
        .filter(|h| !h.owner && h.email.is_none())
        .count();
    if unlinked > 0 {
        rep.notes.push(format!(
            "{unlinked} human(s) without a sign-in e-mail: certified operators in the catalogue, operator members when they \
             first sign in (identity linking by verified e-mail); no e-mail is invented"
        ));
    }

    // ── agents ────────────────────────────────────────────────────────────────────────────────
    let releases: HashMap<&str, &RegistryRow> = opts
        .releases
        .iter()
        .map(|row| (row.lock.slug.as_str(), row))
        .collect();
    let mut agent_ids: BTreeMap<String, Uuid> = BTreeMap::new();
    for a in &r.agents {
        let lock = releases.get(a.slug.as_str()).map(|row| &row.lock);
        if let Some(l) = lock
            && l.managed != a.managed
        {
            rep.notes.push(format!(
                "agent `{}`: the catalogue says {} but its manifest says {} — the catalogue is authoritative; \
                 listing on Ever Now is refused until they agree",
                a.slug,
                if a.managed { "operated" } else { "automated" },
                if l.managed { "operated" } else { "automated" },
            ));
        }
        let manifest_str = |path: &str| {
            lock.and_then(|l| l.manifest.pointer(path))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        };
        let skills: Vec<String> = a.skills.clone().unwrap_or_else(|| {
            lock.and_then(|l| l.manifest.pointer("/agent/skills"))
                .and_then(Value::as_array)
                .map_or_else(
                    || {
                        a.tech
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned)
                            .collect()
                    },
                    |xs| {
                        xs.iter()
                            .filter_map(Value::as_str)
                            .map(ToOwned::to_owned)
                            .collect()
                    },
                )
        });
        let experience = a
            .experience_summary
            .clone()
            .or_else(|| manifest_str("/agent/experience_summary"))
            .unwrap_or_default();
        let (lock_runtimes, lock_default) = lock.map(ParsedLock::runtimes).unwrap_or_default();
        let runtimes = a.runtimes.clone().unwrap_or_else(|| {
            if lock_runtimes.is_empty() {
                vec!["claude-code".to_owned(), "codex".to_owned()]
            } else {
                lock_runtimes.clone()
            }
        });
        let runtime_default = a
            .runtime_default
            .clone()
            .or(lock_default)
            .filter(|d| runtimes.contains(d))
            .unwrap_or_else(|| runtimes[0].clone());
        let repo = a.repo.clone().unwrap_or_else(|| {
            format!(
                "{}/agent-{}",
                pv.github_org.as_deref().unwrap_or(pv.slug.as_str()),
                a.slug
            )
        });
        let avatar = a
            .avatar
            .clone()
            .unwrap_or_else(|| format!("/assets/pages/about-us/agents/{}.png", a.slug));
        let tr = json!({ "en": {
            "title": a.title, "bio": a.bio, "good_at": a.good_at, "card_blurb": "",
            "experience_summary": experience,
        }});
        let operator = a.operator.as_ref().and_then(|o| person_ids.get(o)).copied();
        let track = serde_json::to_value(&a.track_record).unwrap_or_else(|_| json!([]));
        let accepted_by = if a.managed { None } else { Some(owner_user) };
        let id = owned(conn, "agent_profiles", "agent", &a.slug, provider_id).await?;
        let (id, o) = if let Some(id) = id {
            let n = sqlx::query(
                "UPDATE agent_profiles SET name = $2, tier = $3::tier, category_slug = $4, repo_full_name = $5, \
                   repo_public = $6, avatar_path = $7, avatar_dark_path = $8, featured = $9, max_instances = $10, \
                   default_operator_person_id = $11, managed = $12, \
                   unmanaged_accepted_by = CASE WHEN $12 THEN NULL ELSE coalesce(unmanaged_accepted_by, $13) END, \
                   unmanaged_accepted_at = CASE WHEN $12 THEN NULL ELSE coalesce(unmanaged_accepted_at, now()) END, \
                   runtimes_supported = $14, runtime_default = $15, tech_list = $16, skills = $17, track_record = $18, \
                   position_order = $19, tr = $20, \
                   publication = CASE WHEN publication IN ('hidden', 'archived') THEN publication ELSE $21::publication_state END, \
                   moderation = CASE WHEN moderation = 'hidden' OR $21 = 'draft' THEN moderation ELSE $22::moderation_state END \
                 WHERE id = $1 AND provider_id = $23 AND (name, tier, category_slug, repo_full_name, repo_public, avatar_path, avatar_dark_path, \
                                    featured, max_instances, default_operator_person_id, managed, runtimes_supported, \
                                    runtime_default, tech_list, skills, track_record, position_order, tr, publication, \
                                    moderation) IS DISTINCT FROM \
                   ($2, $3::tier, $4::citext, $5, $6, $7, $8, $9, $10, $11, $12, $14, $15, $16, $17, $18, $19, $20, \
                    CASE WHEN publication IN ('hidden', 'archived') THEN publication ELSE $21::publication_state END, \
                    CASE WHEN moderation = 'hidden' OR $21 = 'draft' THEN moderation ELSE $22::moderation_state END)",
            )
            .bind(id)
            .bind(&a.name)
            .bind(&a.tier)
            .bind(&a.category)
            .bind(&repo)
            .bind(a.repo_public)
            .bind(&avatar)
            .bind(&a.avatar_dark)
            .bind(a.featured)
            .bind(a.max_instances)
            .bind(operator)
            .bind(a.managed)
            .bind(accepted_by)
            .bind(&runtimes)
            .bind(&runtime_default)
            .bind(&a.tech)
            .bind(&skills)
            .bind(&track)
            .bind(a.position)
            .bind(&tr)
            .bind(pub_state(a.publish))
            .bind(moderation)
            .bind(provider_id)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            (id, outcome(false, n))
        } else {
            let id = sid(conn, &format!("agent:{}", a.slug)).await?;
            sqlx::query(
                "INSERT INTO agent_profiles (id, provider_id, slug, name, tier, category_slug, repo_full_name, repo_public, \
                   avatar_path, avatar_dark_path, featured, max_instances, default_operator_person_id, managed, \
                   unmanaged_accepted_by, unmanaged_accepted_at, runtimes_supported, runtime_default, tech_list, skills, \
                   track_record, position_order, tr, publication, moderation) \
                 VALUES ($1, $2, $3, $4, $5::tier, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                         CASE WHEN $14 THEN NULL ELSE now() END, $16, $17, $18, $19, $20, $21, $22, \
                         $23::publication_state, CASE WHEN $23 = 'draft' THEN 'pending'::moderation_state \
                         ELSE $24::moderation_state END)",
            )
            .bind(id)
            .bind(provider_id)
            .bind(&a.slug)
            .bind(&a.name)
            .bind(&a.tier)
            .bind(&a.category)
            .bind(&repo)
            .bind(a.repo_public)
            .bind(&avatar)
            .bind(&a.avatar_dark)
            .bind(a.featured)
            .bind(a.max_instances)
            .bind(operator)
            .bind(a.managed)
            .bind(accepted_by)
            .bind(&runtimes)
            .bind(&runtime_default)
            .bind(&a.tech)
            .bind(&skills)
            .bind(&track)
            .bind(a.position)
            .bind(&tr)
            .bind(pub_state(a.publish))
            .bind(moderation)
            .execute(&mut *conn)
            .await?;
            (id, Outcome::Created)
        };
        rep.agents.add(o);
        agent_ids.insert(a.slug.clone(), id);

        // certifications: the default operator, the further certified ones, and the manifest's
        let mut certified: BTreeSet<String> = a.operator.iter().cloned().collect();
        certified.extend(a.also_certified.iter().cloned());
        if let Some(l) = lock {
            for op in l.operator_slugs() {
                if person_ids.contains_key(&op) {
                    certified.insert(op);
                } else {
                    rep.notes.push(format!(
                        "agent `{}`: manifest operator `{op}` is not a human of the roster (not certified)",
                        a.slug
                    ));
                }
            }
        }
        for op in &certified {
            let Some(person) = person_ids.get(op) else {
                continue;
            };
            let row: Option<(bool,)> = sqlx::query_as(
                "INSERT INTO operator_certifications (provider_id, person_id, agent_profile_id, certified_at, certified_by, evidence) \
                 VALUES ($1, $2, $3, now(), $4, $5) \
                 ON CONFLICT (person_id, agent_profile_id) DO UPDATE SET revoked_at = NULL \
                   WHERE operator_certifications.revoked_at IS NOT NULL \
                 RETURNING (xmax = 0)",
            )
            .bind(provider_id)
            .bind(person)
            .bind(id)
            .bind(owner_user)
            .bind(json!({ "import": "roster", "roster": FORMAT }))
            .fetch_optional(&mut *conn)
            .await?;
            rep.certifications.add(match row {
                Some((true,)) => Outcome::Created,
                Some((false,)) => Outcome::Updated,
                None => Outcome::Unchanged,
            });
        }

        // the release from the registry: registered once (immutable), then the agent's current one
        if let Some(row) = releases.get(a.slug.as_str()) {
            let l = &row.lock;
            let rel_id: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM agent_releases WHERE agent_profile_id = $1 AND version = $2 AND provider_id = $3",
            )
            .bind(id)
            .bind(&l.version)
            .bind(provider_id)
            .fetch_optional(&mut *conn)
            .await?;
            let rel_id = if let Some(rel) = rel_id {
                rep.releases.add(Outcome::Unchanged);
                rel
            } else {
                let rel = sid(conn, &format!("release:{}:{}", a.slug, l.version)).await?;
                let evidence = json!({
                    "source": "agents-registry", "release_url": row.entry.release.release_url,
                    "evals": row.entry.evals, "kit_version": l.kit_version, "features": l.features,
                });
                sqlx::query(
                    "INSERT INTO agent_releases (id, agent_profile_id, version, git_tag, git_sha, manifest, eval_report, \
                       changelog_md, base_image, status, channel, lock_sha256, manifest_sha256, runtime_digest, provider_id) \
                     VALUES ($1, $2, $3, $4, lower($5), $6, $7, '', $8, 'available', $9, $10, $11, $12, $13)",
                )
                .bind(rel)
                .bind(id)
                .bind(&l.version)
                .bind(&row.entry.release.tag)
                .bind(&row.entry.release.git_sha)
                .bind(l.stored_manifest())
                .bind(evidence)
                .bind(l.min_image.clone().unwrap_or_else(|| "unknown".to_owned()))
                .bind(&l.channel)
                .bind(&l.lock_sha256)
                .bind(&l.manifest_sha256)
                .bind(&l.runtime_digest)
                .bind(provider_id)
                .execute(&mut *conn)
                .await?;
                rep.releases.add(Outcome::Created);
                rel
            };
            let n = sqlx::query(
                "UPDATE agent_profiles SET current_release_id = $2 WHERE id = $1 AND provider_id = $3 AND current_release_id IS DISTINCT FROM $2",
            )
            .bind(id)
            .bind(rel_id)
            .bind(provider_id)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            if n > 0 && o == Outcome::Unchanged {
                // the agent row changed through its release pointer
                rep.agents.unchanged -= 1;
                rep.agents.updated += 1;
            }
        }
    }
    let without_release: Vec<&str> = r
        .agents
        .iter()
        .filter(|a| !releases.contains_key(a.slug.as_str()))
        .map(|a| a.slug.as_str())
        .collect();
    if !without_release.is_empty() {
        rep.notes.push(format!(
            "{} agent(s) without a release in the registry (they cannot be listed or run until one is registered): {}",
            without_release.len(),
            without_release.join(", ")
        ));
    }

    // ── teams ─────────────────────────────────────────────────────────────────────────────────
    for t in &r.teams {
        let lead = person_ids[&t.lead];
        let tr = json!({ "en": { "tagline": t.tagline, "description": t.description, "what_we_do": t.what_we_do } });
        let id = owned(conn, "teams", "team", &t.slug, provider_id).await?;
        let (team_id, o) = if let Some(id) = id {
            // billing_mode is NOT touched on an existing team: Ever Now's listing is its master.
            let n = sqlx::query(
                "UPDATE teams SET name = $2, category_slug = $3, lead_operator_person_id = $4, concurrency = $5, \
                   featured = $6, position_order = $7, tr = $8, \
                   publication = CASE WHEN publication IN ('hidden', 'archived') THEN publication ELSE $9::publication_state END, \
                   moderation = CASE WHEN moderation = 'hidden' OR $9 = 'draft' THEN moderation ELSE $10::moderation_state END \
                 WHERE id = $1 AND provider_id = $11 AND (name, category_slug, lead_operator_person_id, concurrency, featured, position_order, tr, \
                                    publication, moderation) IS DISTINCT FROM \
                   ($2, $3::citext, $4, $5, $6, $7, $8, \
                    CASE WHEN publication IN ('hidden', 'archived') THEN publication ELSE $9::publication_state END, \
                    CASE WHEN moderation = 'hidden' OR $9 = 'draft' THEN moderation ELSE $10::moderation_state END)",
            )
            .bind(id)
            .bind(&t.name)
            .bind(&t.category)
            .bind(lead)
            .bind(t.concurrency)
            .bind(t.featured)
            .bind(t.position)
            .bind(&tr)
            .bind(pub_state(t.publish))
            .bind(moderation)
            .bind(provider_id)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            (id, outcome(false, n))
        } else {
            let id = sid(conn, &format!("team:{}", t.slug)).await?;
            sqlx::query(
                "INSERT INTO teams (id, provider_id, slug, name, category_slug, lead_operator_person_id, billing_mode, \
                   concurrency, featured, position_order, tr, publication, moderation) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7::team_billing_mode, $8, $9, $10, $11, $12::publication_state, \
                         CASE WHEN $12 = 'draft' THEN 'pending'::moderation_state ELSE $13::moderation_state END)",
            )
            .bind(id)
            .bind(provider_id)
            .bind(&t.slug)
            .bind(&t.name)
            .bind(&t.category)
            .bind(lead)
            .bind(&t.billing_mode)
            .bind(t.concurrency)
            .bind(t.featured)
            .bind(t.position)
            .bind(&tr)
            .bind(pub_state(t.publish))
            .bind(moderation)
            .execute(&mut *conn)
            .await?;
            (id, Outcome::Created)
        };
        rep.teams.add(o);

        // seats: the lead (role lead) + the members, by the seed's deterministic ids
        let mut wanted: Vec<Uuid> = Vec::new();
        let lead_seat = sid(conn, &format!("team-member:{}:lead", t.slug)).await?;
        let seat = upsert_seat(
            conn,
            lead_seat,
            team_id,
            provider_id,
            "human",
            Some(lead),
            None,
            "lead",
            0,
            None,
            None,
            false,
            0,
        )
        .await?;
        rep.team_members.add(seat);
        wanted.push(lead_seat);
        for (i, m) in t.members.iter().enumerate() {
            let pos = i32::try_from(i + 1).unwrap_or(i32::MAX);
            let (key, outcome) = if let Some(slug) = &m.agent {
                let agent = r.agents.iter().find(|a| &a.slug == slug).ok_or_else(|| {
                    RosterError::Invalid(vec![format!("team `{}`: agent `{slug}` missing", t.slug)])
                })?;
                let key = sid(conn, &format!("team-member:{}:{slug}", t.slug)).await?;
                let op = if agent.managed {
                    m.operator
                        .as_ref()
                        .or(agent.operator.as_ref())
                        .and_then(|o| person_ids.get(o))
                        .copied()
                } else {
                    None
                };
                let accepted = if agent.managed {
                    None
                } else {
                    Some(owner_user)
                };
                let o = upsert_seat(
                    conn,
                    key,
                    team_id,
                    provider_id,
                    "agent",
                    None,
                    Some(agent_ids[slug]),
                    &m.role,
                    m.instances.unwrap_or(1),
                    op,
                    accepted,
                    m.team_only,
                    pos,
                )
                .await?;
                (key, o)
            } else {
                let slug = m.human.as_deref().unwrap_or_default();
                let key = sid(conn, &format!("team-member:{}:{slug}", t.slug)).await?;
                let o = upsert_seat(
                    conn,
                    key,
                    team_id,
                    provider_id,
                    "human",
                    Some(person_ids[slug]),
                    None,
                    &m.role,
                    0,
                    None,
                    None,
                    m.team_only,
                    pos,
                )
                .await?;
                (key, o)
            };
            rep.team_members.add(outcome);
            wanted.push(key);
        }
        // seats that left the roster are closed, never deleted (teams-spec §4)
        let closed = sqlx::query(
            "UPDATE team_members SET active_during = tstzrange(lower(active_during), greatest(now(), lower(active_during) + interval '1 microsecond')) \
             WHERE team_id = $1 AND provider_id = $3 AND upper_inf(active_during) AND NOT (id = ANY ($2))",
        )
        .bind(team_id)
        .bind(&wanted)
        .bind(provider_id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        rep.team_members.updated += u32::try_from(closed).unwrap_or(u32::MAX);
    }
    Ok(rep)
}

/// Reads an agents registry directory (`registry.json` + the lock files it names).
///
/// # Errors
/// [`RosterError::Registry`].
pub fn read_registry_dir(dir: &std::path::Path) -> Result<Vec<RegistryRow>, RosterError> {
    let index = std::fs::read(dir.join("registry.json")).map_err(|e| {
        RosterError::Registry(format!("{}: {e}", dir.join("registry.json").display()))
    })?;
    let (_, rows) = read_registry(&index, |rel| std::fs::read(dir.join(rel)))?;
    Ok(rows)
}

/// Imports `roster` in one transaction on the system pool (`dry_run`: everything runs, then rolls back).
///
/// # Errors
/// As [`apply`].
pub async fn import(
    pool: &sqlx::PgPool,
    roster: &Roster,
    opts: &ImportOptions,
    dry_run: bool,
) -> Result<ImportReport, RosterError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL timezone = 'UTC'")
        .execute(&mut *tx)
        .await?;
    let report = apply(&mut tx, roster, opts).await?;
    if dry_run {
        tx.rollback().await?;
    } else {
        // what the import changed reaches the provider's Ever Now accounts like any other edit
        if report.changed() {
            let provider: Option<Uuid> = sqlx::query_scalar(
                "/* tenancy: the roster's own provider (system pool) */ SELECT id FROM providers WHERE slug = $1::citext",
            )
            .bind(&report.provider)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(provider) = provider {
                crate::evernow::enqueue_provider(&mut tx, provider).await?;
            }
        }
        tx.commit().await?;
    }
    Ok(report)
}

/// Creates or updates one live seat; a seat closed earlier and back in the roster is reopened.
#[allow(clippy::too_many_arguments)]
async fn upsert_seat(
    conn: &mut PgConnection,
    id: Uuid,
    team: Uuid,
    provider: Uuid,
    kind: &str,
    person: Option<Uuid>,
    agent: Option<Uuid>,
    role: &str,
    instances: i32,
    operator: Option<Uuid>,
    accepted_by: Option<Uuid>,
    team_only: bool,
    position: i32,
) -> Result<Outcome, RosterError> {
    let exists: Option<bool> =
        sqlx::query_scalar("SELECT upper_inf(active_during) FROM team_members WHERE id = $1 AND team_id = $2 AND provider_id = $3")
            .bind(id)
            .bind(team)
            .bind(provider)
            .fetch_optional(&mut *conn)
            .await?;
    if exists.is_none() {
        sqlx::query(
            "INSERT INTO team_members (id, team_id, member_kind, person_id, agent_profile_id, role, instances, \
               operator_person_id, unmanaged_accepted_by, unmanaged_accepted_at, team_only, position_order, provider_id) \
             VALUES ($1, $2, $3::team_member_kind, $4, $5, $6::team_member_role, $7, $8, $9, \
                     CASE WHEN $9::uuid IS NULL THEN NULL ELSE now() END, $10, $11, $12)",
        )
        .bind(id)
        .bind(team)
        .bind(kind)
        .bind(person)
        .bind(agent)
        .bind(role)
        .bind(instances)
        .bind(operator)
        .bind(accepted_by)
        .bind(team_only)
        .bind(position)
        .bind(provider)
        .execute(&mut *conn)
        .await?;
        return Ok(Outcome::Created);
    }
    let n = sqlx::query(
        "UPDATE team_members SET role = $2::team_member_role, instances = $3, operator_person_id = $4, \
           managed = CASE WHEN member_kind = 'agent' THEN $4::uuid IS NOT NULL ELSE NULL END, \
           unmanaged_accepted_by = CASE WHEN member_kind = 'agent' AND $4::uuid IS NULL THEN coalesce(unmanaged_accepted_by, $5) END, \
           unmanaged_accepted_at = CASE WHEN member_kind = 'agent' AND $4::uuid IS NULL THEN coalesce(unmanaged_accepted_at, now()) END, \
           team_only = $6, position_order = $7, \
           active_during = CASE WHEN upper_inf(active_during) THEN active_during ELSE tstzrange(now(), NULL) END \
         WHERE id = $1 AND provider_id = $8 AND (role, instances, operator_person_id, team_only, position_order, upper_inf(active_during)) \
           IS DISTINCT FROM ($2::team_member_role, $3, $4, $6, $7, true)",
    )
    .bind(id)
    .bind(role)
    .bind(instances)
    .bind(operator)
    .bind(accepted_by)
    .bind(team_only)
    .bind(position)
    .bind(provider)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(outcome(false, n))
}

fn display_of(h: &RosterHuman) -> String {
    h.display_name
        .clone()
        .unwrap_or_else(|| format!("{} {}", h.first_name, h.last_name))
}

/// The user signing in with `email` (created when missing; never touched when present).
async fn user_for(
    conn: &mut PgConnection,
    email: &str,
    display: &str,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query("INSERT INTO users (email, display_name) VALUES (lower($1), $2) ON CONFLICT (email) DO NOTHING")
        .bind(email)
        .bind(display)
        .execute(&mut *conn)
        .await?;
    let row = sqlx::query("SELECT id FROM users WHERE email = lower($1)::citext")
        .bind(email)
        .fetch_one(conn)
        .await?;
    row.try_get("id")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn j10_titles() {
        assert!(title_fits_tier(
            "Virtual Senior Full Stack Engineer",
            "senior"
        ));
        assert!(title_fits_tier("Virtual Lead Full Stack Engineer", "lead"));
        assert!(title_fits_tier("Virtual Full Stack Engineer", "engineer"));
        assert!(title_fits_tier("Virtual QA Engineer", "engineer"));
        assert!(title_fits_tier("Virtual Senior Project Manager", "senior"));
        assert!(!title_fits_tier("Senior Full Stack Engineer", "senior"));
        assert!(!title_fits_tier("Virtual Full Stack Engineer", "senior"));
        assert!(!title_fits_tier(
            "Virtual Senior Full Stack Engineer",
            "lead"
        ));
        assert!(!title_fits_tier("Virtual Senior Engineer", "engineer"));
    }

    #[test]
    fn a_price_has_no_field_to_land_in() {
        let text = "format = \"ever-ops.roster/1\"\n[provider]\nslug = \"x-y\"\ndisplay_name = \"X\"\nlegal_name = \"X\"\n\
                    country = \"BG\"\nwebsite_url = \"https://x.test\"\nhourly_rate = 29\n";
        assert!(matches!(parse(text), Err(RosterError::Parse(_))));
    }

    #[test]
    fn the_former_format_name_is_still_read() {
        let roster = |format: &str| {
            parse(&format!(
                "format = \"{format}\"
[provider]
slug = \"x-y\"
display_name = \"X\"
legal_name = \"X\"
                 country = \"BG\"
website_url = \"https://x.test\"
"
            ))
        };
        let format_problem = |format: &str| {
            roster(format).map(|r| validate(&r).iter().any(|p| p.starts_with("format is")))
        };
        assert!(matches!(format_problem(FORMAT), Ok(false)));
        assert!(matches!(format_problem("other.roster/1"), Ok(true)));
    }

    #[test]
    fn ever_now_urls() {
        assert!(ever_now_url_ok("https://now.ever.co/@agency-lead"));
        assert!(ever_now_url_ok("https://now.ever.co/@aino-t"));
        assert!(!ever_now_url_ok("https://upwork.com/ever"));
        assert!(!ever_now_url_ok("https://now.ever.co/@Ever"));
        // the short form, and what is neither
        assert!(ever_now_url_ok("https://ever.co/@aino-t"));
        assert!(ever_now_url_ok("https://now.ever.co/@jigsaw-squad/"));
        assert_eq!(
            crate::people::handle_of("https://ever.co/@jigsaw-squad"),
            Some("jigsaw-squad")
        );
        assert_eq!(
            crate::people::handle_of("https://now.ever.co/@jigsaw-squad/"),
            Some("jigsaw-squad")
        );
        for bad in [
            "https://ever.co/aino-t",
            "https://ever.co/@Aino",
            "https://ever.co/@",
            "https://now.ever.co/@",
            "https://now.ever.co/@@aino-t",
            "http://now.ever.co/@aino-t",
            "https://now.ever.co/@aino-t/reviews",
            "https://now.ever.co.evil.example/@aino-t",
            // a query, a fragment, an encoded `@`, credentials, a port
            "https://now.ever.co/@aino-t?ref=ops",
            "https://now.ever.co/@aino-t#top",
            "https://now.ever.co/%40aino-t",
            "https://ever.co/%40aino-t",
            "https://user@now.ever.co/@aino-t",
            "https://now.ever.co:443/@aino-t",
            // the stage and dev hosts: refused (only the production hosts are accepted)
            "https://now-stage.ever.co/@aino-t",
            "https://now-dev.ever.co/@aino-t",
            "https://now-stage.ever.co/aino-t",
        ] {
            assert!(!ever_now_url_ok(bad), "{bad}");
            assert_eq!(crate::people::handle_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_old_ever_now_url_is_read_but_not_accepted() {
        // the older address form without `@`: a row stored in it still resolves to its handle,
        // but a new value in that form is refused (Ever Now answers 404 there)
        for (old, handle) in [
            ("https://now.ever.co/jigsaw-squad", "jigsaw-squad"),
            ("https://now.ever.co/aino-t/", "aino-t"),
        ] {
            assert_eq!(crate::people::handle_of(old), Some(handle), "{old}");
            assert!(!ever_now_url_ok(old), "{old}");
        }
        for bad in [
            "https://now.ever.co/Ever",
            "https://now.ever.co/aino-t/reviews",
        ] {
            assert_eq!(crate::people::handle_of(bad), None, "{bad}");
        }
    }
}
