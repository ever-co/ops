//! The target-policy engine (provisioning spec §2C steps 1–6; spec 014 decision 8): pure functions
//! shared by the real service and `platform-fake`, so the two cannot drift. The conformance suite
//! still checks outcomes, never this code.

use std::collections::BTreeSet;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::ids::valid_slug;
use crate::problem::{Code, Problem, policy_reason};
use crate::provisioner::{
    Candidate, CapacityReport, CostModel, Isolation, Mode, PolicyLayer, SizeClass, TargetLimits,
    TargetOwner, TargetPolicy, TargetState, TargetView,
};

/// The residency codes of PS §8.6.
pub const STANDARD_RESIDENCIES: [&str; 6] =
    ["eu", "eu-de", "eu-strict", "us-east", "us-west", "homelab"];

/// Hours in the month the rate-card arithmetic uses for monthly items.
const HOURS_PER_MONTH: u32 = 730;

/// Which tenants a platform target admits: `"all"` or a list of `"<caller>/<tenant_id>"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Admits {
    /// `"all"`.
    All(AllTenants),
    /// Named tenants, `"<caller>/<tenant_id>"`.
    Tenants(Vec<String>),
}

/// The literal `"all"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AllTenants {
    /// Every tenant of every caller.
    All,
}

impl Default for Admits {
    fn default() -> Self {
        Self::All(AllTenants::All)
    }
}

impl Admits {
    /// Whether `(caller, tenant_id)` is admitted.
    #[must_use]
    pub fn admits(&self, caller: &str, tenant_id: &str) -> bool {
        match self {
            Self::All(_) => true,
            Self::Tenants(list) => list
                .iter()
                .any(|entry| entry.split_once('/') == Some((caller, tenant_id))),
        }
    }
}

/// A target as the installation configures it (`provisioner.platform_targets`), or a tenant-owned
/// target as registered (owner set). Credentials are never part of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformTarget {
    /// The slug (`hetzner-eu`) or `tgt_…`.
    pub target_id: String,
    /// The backend that drives it.
    pub backend: String,
    /// For display.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Where it runs.
    #[serde(default)]
    pub locations: Vec<String>,
    /// The location groups it serves.
    #[serde(default)]
    pub regions: Vec<String>,
    /// The residency codes it serves.
    pub residency_codes: Vec<String>,
    /// Kubernetes: the modes the cluster offers (default `[sandbox]`); VM backends: always `[vm]`.
    #[serde(default)]
    pub isolation_modes: Option<Vec<Isolation>>,
    /// Which tenants it admits (default all).
    #[serde(default)]
    pub admits: Admits,
    /// Its limits.
    #[serde(default)]
    pub limits: TargetLimits,
    /// Its cost model.
    pub cost_model: CostModel,
    /// Its state.
    #[serde(default)]
    pub state: TargetState,
    /// The owning tenant (`"<caller>/<tenant_id>"`) for a tenant-owned target.
    #[serde(default)]
    pub owner_tenant: Option<String>,
    /// Backend settings (for the backend's factory; never shown).
    #[serde(default)]
    pub config: serde_json::Value,
}

impl PlatformTarget {
    /// The isolation modes it offers.
    #[must_use]
    pub fn isolation_modes(&self) -> Vec<Isolation> {
        if self.backend == "k8s" {
            self.isolation_modes
                .clone()
                .unwrap_or_else(|| vec![Isolation::Sandbox])
        } else {
            vec![Isolation::Vm]
        }
    }

    /// Whether `(caller, tenant_id)` may use it.
    #[must_use]
    pub fn admits(&self, caller: &str, tenant_id: &str) -> bool {
        match &self.owner_tenant {
            Some(owner) => owner.split_once('/') == Some((caller, tenant_id)),
            None => self.admits.admits(caller, tenant_id),
        }
    }

    /// The view a tenant gets.
    #[must_use]
    pub fn view(&self, backend_available: bool) -> TargetView {
        TargetView {
            target_id: self.target_id.clone(),
            backend: self.backend.clone(),
            owner: if self.owner_tenant.is_some() {
                TargetOwner::Tenant
            } else {
                TargetOwner::Platform
            },
            display_name: self
                .display_name
                .clone()
                .unwrap_or_else(|| self.target_id.clone()),
            locations: self.locations.clone(),
            regions: self.regions.clone(),
            residency_codes: self.residency_codes.clone(),
            isolation_modes: self.isolation_modes(),
            limits: self.limits.clone(),
            cost_model: self.cost_model.clone(),
            state: self.state,
            backend_available,
            verified_at: None,
        }
    }

    /// Checks a configured target.
    ///
    /// # Errors
    /// What is wrong.
    pub fn validate(&self) -> Result<(), String> {
        if !valid_slug(&self.target_id) {
            return Err(format!("target id `{}` must be a slug", self.target_id));
        }
        if !valid_slug(&self.backend) || self.backend == "auto" {
            return Err(format!(
                "{}: backend must be a backend name",
                self.target_id
            ));
        }
        if self.residency_codes.is_empty() || !self.residency_codes.iter().all(|c| valid_slug(c)) {
            return Err(format!(
                "{}: residency_codes must be residency codes",
                self.target_id
            ));
        }
        if !self.regions.iter().all(|r| valid_slug(r)) {
            return Err(format!("{}: regions must be slugs", self.target_id));
        }
        match self.cost_model.kind.as_str() {
            "rate_card" if self.cost_model.rate_card.is_none() => Err(format!(
                "{}: a rate_card cost model needs its rate_card",
                self.target_id
            )),
            "rate_card" | "provider_pricing" | "tenant_paid" => Ok(()),
            other => Err(format!("{}: unknown cost model `{other}`", self.target_id)),
        }
    }

    /// The estimated EUR per running hour of a size, when the cost model alone says
    /// (`rate_card`, `tenant_paid`); `None` for `provider_pricing` until the backend prices it.
    #[must_use]
    pub fn price(&self, size: SizeClass, disk_gb: u32) -> Option<Decimal> {
        match self.cost_model.kind.as_str() {
            "tenant_paid" => Some(Decimal::ZERO),
            "rate_card" => {
                let card = self.cost_model.rate_card.as_ref()?;
                let (vcpu, ram) = size.shape();
                let hourly = card.eur_per_vcpu_hour * Decimal::from(vcpu)
                    + card.eur_per_gb_ram_hour * Decimal::from(ram)
                    + (card.eur_per_gb_disk_month * Decimal::from(disk_gb)
                        + card.eur_per_ipv4_month)
                        / Decimal::from(HOURS_PER_MONTH);
                Some(hourly.round_dp(6))
            }
            _ => None,
        }
    }
}

/// The effective policy after PS §2C step 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effective {
    /// Allowed backends.
    pub allowed_backends: BTreeSet<String>,
    /// Allowed targets (`None` = every target that admits the tenant).
    pub allowed_targets: Option<BTreeSet<String>>,
    /// Preferred backend.
    pub default_backend: Option<String>,
    /// Preferred target.
    pub default_target: Option<String>,
    /// Allowed regions (`None` = any).
    pub regions: Option<BTreeSet<String>>,
    /// Allowed residency codes (`None` = any).
    pub residency: Option<BTreeSet<String>>,
    /// Highest EUR per machine-hour.
    pub eur_per_machine_hour: Option<Decimal>,
    /// Highest month-to-date spend.
    pub eur_per_month: Option<Decimal>,
    /// `vm` if any layer asks for it.
    pub k8s_isolation: Isolation,
}

fn narrow(
    current: Option<BTreeSet<String>>,
    layer: Option<&Vec<String>>,
) -> Option<BTreeSet<String>> {
    match (current, layer) {
        (current, None) => current,
        (None, Some(list)) => Some(list.iter().cloned().collect()),
        (Some(set), Some(list)) => {
            Some(list.iter().filter(|x| set.contains(*x)).cloned().collect())
        }
    }
}

fn lower(current: Option<Decimal>, layer: Option<Decimal>) -> Option<Decimal> {
    match (current, layer) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// The platform default policy (PS §2C): Hetzner only, any residency, no ceiling, `sandbox`.
#[must_use]
pub fn platform_default() -> TargetPolicy {
    TargetPolicy {
        layer: PolicyLayer {
            allowed_backends: Some(vec!["hetzner".to_owned()]),
            default_backend: Some("hetzner".to_owned()),
            k8s_isolation: Some(Isolation::Sandbox),
            ..PolicyLayer::default()
        },
        ..TargetPolicy::default()
    }
}

/// PS §2C step 1: platform default ∩ tenant ∩ client, then each layer's `mode_overrides[mode]`;
/// a layer only narrows; defaults by precedence client override → client → tenant override →
/// tenant → platform override → platform.
#[must_use]
pub fn effective(
    platform: &TargetPolicy,
    tenant: Option<&TargetPolicy>,
    client: Option<&TargetPolicy>,
    mode: Mode,
) -> Effective {
    let mut layers: Vec<&PolicyLayer> = Vec::new();
    for policy in [Some(platform), tenant, client].into_iter().flatten() {
        layers.push(&policy.layer);
        if let Some(over) = policy.mode_overrides.get(&mode) {
            layers.push(over);
        }
    }
    let mut backends: Option<BTreeSet<String>> = None;
    let mut targets = None;
    let mut regions = None;
    let mut residency = None;
    let mut hourly = None;
    let mut monthly = None;
    let mut isolation = Isolation::Sandbox;
    let mut default_backend = None;
    let mut default_target = None;
    for layer in &layers {
        backends = narrow(backends, layer.allowed_backends.as_ref());
        targets = narrow(targets, layer.allowed_targets.as_ref());
        regions = narrow(regions, layer.regions.as_ref());
        residency = narrow(residency, layer.residency.as_ref());
        if let Some(ceiling) = &layer.cost_ceiling {
            hourly = lower(hourly, ceiling.eur_per_machine_hour);
            monthly = lower(monthly, ceiling.eur_per_month);
        }
        if layer.k8s_isolation == Some(Isolation::Vm) {
            isolation = Isolation::Vm;
        }
        if layer.default_backend.is_some() {
            default_backend.clone_from(&layer.default_backend);
        }
        if layer.default_target.is_some() {
            default_target.clone_from(&layer.default_target);
        }
    }
    let allowed_backends = backends.unwrap_or_default();
    let default_backend = default_backend.filter(|b| allowed_backends.contains(b));
    let default_target = default_target.filter(|t| {
        targets
            .as_ref()
            .is_none_or(|set: &BTreeSet<String>| set.contains(t))
    });
    Effective {
        allowed_backends,
        allowed_targets: targets,
        default_backend,
        default_target,
        regions,
        residency,
        eur_per_machine_hour: hourly,
        eur_per_month: monthly,
        k8s_isolation: isolation,
    }
}

/// Checks a policy on write (spec 014 decision 8).
///
/// # Errors
/// What is wrong, for a `422 invalid_request`.
pub fn validate_policy(
    policy: &TargetPolicy,
    known_residencies: &BTreeSet<String>,
) -> Result<(), String> {
    let mut layers = vec![("policy".to_owned(), &policy.layer)];
    for (mode, layer) in &policy.mode_overrides {
        layers.push((format!("mode_overrides.{}", mode.as_str()), layer));
    }
    for (name, layer) in layers {
        if let Some(backends) = &layer.allowed_backends {
            for backend in backends {
                if !valid_slug(backend) || backend == "auto" {
                    return Err(format!("{name}: `{backend}` is not a backend name"));
                }
                if backend == "nodes" {
                    return Err(format!(
                        "{name}: the `nodes` backend is not available until the Nodes audit passes (Q-NEW-P17)"
                    ));
                }
            }
            if let Some(default) = &layer.default_backend
                && !backends.contains(default)
            {
                return Err(format!(
                    "{name}: default_backend `{default}` is not in allowed_backends"
                ));
            }
        }
        if let (Some(targets), Some(default)) = (&layer.allowed_targets, &layer.default_target)
            && !targets.contains(default)
        {
            return Err(format!(
                "{name}: default_target `{default}` is not in allowed_targets"
            ));
        }
        for list in [&layer.allowed_targets, &layer.regions]
            .into_iter()
            .flatten()
        {
            if let Some(bad) = list.iter().find(|x| !valid_slug(x)) {
                return Err(format!("{name}: `{bad}` is not a slug"));
            }
        }
        if let Some(codes) = &layer.residency
            && let Some(bad) = codes.iter().find(|c| !known_residencies.contains(*c))
        {
            return Err(format!("{name}: unknown residency code `{bad}`"));
        }
        if let Some(ceiling) = &layer.cost_ceiling
            && [ceiling.eur_per_machine_hour, ceiling.eur_per_month]
                .iter()
                .flatten()
                .any(Decimal::is_sign_negative)
        {
            return Err(format!("{name}: cost ceilings cannot be negative"));
        }
    }
    Ok(())
}

/// The residency codes this installation knows: PS §8.6's plus every target's.
#[must_use]
pub fn known_residencies<'a>(
    targets: impl IntoIterator<Item = &'a PlatformTarget>,
) -> BTreeSet<String> {
    let mut codes: BTreeSet<String> = STANDARD_RESIDENCIES
        .iter()
        .map(|c| (*c).to_owned())
        .collect();
    for target in targets {
        codes.extend(target.residency_codes.iter().cloned());
    }
    codes
}

/// A target and what the installation knows about it right now.
#[derive(Debug, Clone)]
pub struct TargetSnapshot<'a> {
    /// The target.
    pub target: &'a PlatformTarget,
    /// Whether its backend plugin is registered.
    pub backend_available: bool,
    /// Machines on it.
    pub machines: u32,
    /// Running machines on it.
    pub running: u32,
    /// vCPU of its running machines.
    pub vcpu: u32,
    /// What the backend reports, when it can.
    pub capacity: Option<CapacityReport>,
}

/// What is being placed.
#[derive(Debug, Clone, Copy)]
pub struct PlacementRequest<'a> {
    /// The caller.
    pub caller: &'a str,
    /// The tenant.
    pub tenant_id: &'a str,
    /// The residency code.
    pub residency: &'a str,
    /// An explicit backend (`None` = `auto`).
    pub backend: Option<&'a str>,
    /// An explicit target.
    pub target_id: Option<&'a str>,
    /// The request's `machine.isolation`.
    pub isolation: Isolation,
    /// The size.
    pub size: SizeClass,
    /// The data volume.
    pub disk_gb: u32,
}

/// The ordered candidates and the chosen target (PS §2C steps 2–5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    /// The candidates, in order.
    pub candidates: Vec<Candidate>,
    /// The first eligible one.
    pub chosen: Option<String>,
    /// The effective isolation.
    pub isolation: Isolation,
}

impl Placement {
    /// The problem a create answers when nothing was chosen: `422 policy_denied {cost_ceiling}`
    /// when the ceiling alone excluded every candidate, `429 quota_exceeded {scope: target}` when
    /// the request named a full target, else `503 capacity_unavailable`.
    #[must_use]
    pub fn unplaced(&self, named_target: Option<&str>) -> Problem {
        let notes: Vec<&str> = self
            .candidates
            .iter()
            .filter_map(|c| c.note.as_deref())
            .collect();
        if let Some(target) = named_target
            && notes.iter().all(|n| *n == NOTE_TARGET_FULL)
            && !notes.is_empty()
        {
            return Problem::quota("target", format!("target `{target}` is at its limits"))
                .on_target(
                    self.candidates.first().map_or("", |c| c.backend.as_str()),
                    target,
                );
        }
        if !notes.is_empty()
            && notes
                .iter()
                .all(|n| *n == NOTE_COST_CEILING || *n == NOTE_PRICE_UNKNOWN)
        {
            return Problem::policy_denied(
                policy_reason::COST_CEILING,
                "no candidate target is within the policy's cost ceiling (an unknown price is never chosen under a ceiling)",
            );
        }
        Problem::new(
            Code::CapacityUnavailable,
            "no candidate target has capacity now",
        )
    }
}

/// PS §7.10 admission for a batch: every member is placed under its own effective policy (its
/// client, mode, backend, target, isolation and size), before any backend call. With
/// `same_target`, one target must be eligible for every member, and every member gets it.
///
/// # Errors
/// A member's `422 policy_denied`, the problem of the first member nothing can take
/// ([`Placement::unplaced`]), or `503 capacity_unavailable` when no one target fits every member.
pub fn place_batch(
    members: &[(Effective, PlacementRequest<'_>)],
    targets: &[TargetSnapshot<'_>],
    same_target: bool,
) -> Result<Vec<Placement>, Problem> {
    let mut placements = Vec::with_capacity(members.len());
    for (effective, request) in members {
        let placement = place(effective, request, targets)?;
        if placement.chosen.is_none() {
            return Err(placement.unplaced(request.target_id));
        }
        placements.push(placement);
    }
    if same_target && placements.len() > 1 {
        let eligible_for_all = |id: &str| {
            placements
                .iter()
                .all(|p| p.candidates.iter().any(|c| c.eligible && c.target_id == id))
        };
        let common = placements.first().and_then(|first| {
            first
                .candidates
                .iter()
                .filter(|c| c.eligible)
                .map(|c| c.target_id.clone())
                .find(|id| eligible_for_all(id))
        });
        let Some(common) = common else {
            return Err(Problem::new(
                Code::CapacityUnavailable,
                "no one target the policy allows can take every member of the batch",
            ));
        };
        for placement in &mut placements {
            placement.chosen = Some(common.clone());
        }
    }
    Ok(placements)
}

/// Why a candidate was not eligible.
pub const NOTE_TARGET_FULL: &str = "target_limits";
/// The backend reported no room.
pub const NOTE_NO_CAPACITY: &str = "no_capacity";
/// Over the cost ceiling.
pub const NOTE_COST_CEILING: &str = "cost_ceiling";
/// A ceiling is set and the price is unknown.
pub const NOTE_PRICE_UNKNOWN: &str = "price_unknown";
/// The target is draining or disabled, or its backend is not installed.
pub const NOTE_UNAVAILABLE: &str = "unavailable";

fn denied(reason: &str, detail: &str) -> Problem {
    Problem::policy_denied(reason, detail)
}

/// One candidate filter of PS §2C step 2.
type Keep<'a> = Box<dyn Fn(&TargetSnapshot<'_>) -> bool + 'a>;

/// PS §2C steps 2–5 for one request. Policy refusals come back as `Err(422 policy_denied)`; a
/// placement with nothing eligible comes back as `Ok` with `chosen: None` (see
/// [`Placement::unplaced`]).
///
/// # Errors
/// `422 policy_denied {reason}`: the first filter that left no candidate names the reason.
#[allow(
    clippy::too_many_lines,
    reason = "the PS §2C steps in order, one block each"
)]
pub fn place(
    effective: &Effective,
    request: &PlacementRequest<'_>,
    targets: &[TargetSnapshot<'_>],
) -> Result<Placement, Problem> {
    let isolation =
        if request.isolation == Isolation::Vm || effective.k8s_isolation == Isolation::Vm {
            Isolation::Vm
        } else {
            Isolation::Sandbox
        };
    // Step 3: an explicit backend or target must be allowed.
    if let Some(backend) = request.backend
        && !effective.allowed_backends.contains(backend)
    {
        return Err(denied(
            policy_reason::BACKEND_NOT_ALLOWED,
            &format!("backend `{backend}` is not allowed by the target policy"),
        ));
    }
    if let (Some(target), Some(allowed)) = (request.target_id, &effective.allowed_targets)
        && !allowed.contains(target)
    {
        return Err(denied(
            policy_reason::TARGET_NOT_ALLOWED,
            &format!("target `{target}` is not allowed by the target policy"),
        ));
    }
    if let Some(allowed) = &effective.residency
        && !allowed.contains(request.residency)
    {
        return Err(denied(
            policy_reason::RESIDENCY,
            &format!(
                "residency `{}` is not allowed by the target policy",
                request.residency
            ),
        ));
    }
    // Step 2: the candidates, filter by filter; the first filter that empties the set is the reason.
    let mut pool: Vec<&TargetSnapshot<'_>> = targets.iter().collect();
    let steps: [(&str, &str, Keep<'_>); 6] = [
        (
            policy_reason::TARGET_ADMISSION,
            "no target admits this tenant",
            Box::new(|t| t.target.admits(request.caller, request.tenant_id)),
        ),
        (
            policy_reason::BACKEND_NOT_ALLOWED,
            "no admitting target runs an allowed backend",
            Box::new(|t| {
                effective.allowed_backends.contains(&t.target.backend)
                    && request.backend.is_none_or(|b| b == t.target.backend)
            }),
        ),
        (
            policy_reason::TARGET_NOT_ALLOWED,
            "no allowed target",
            Box::new(|t| {
                effective
                    .allowed_targets
                    .as_ref()
                    .is_none_or(|a| a.contains(&t.target.target_id))
                    && request.target_id.is_none_or(|id| id == t.target.target_id)
            }),
        ),
        (
            policy_reason::RESIDENCY,
            "no allowed target serves this residency",
            Box::new(|t| {
                t.target
                    .residency_codes
                    .iter()
                    .any(|c| c == request.residency)
            }),
        ),
        (
            policy_reason::REGION,
            "no allowed target is in the policy's regions",
            Box::new(|t| {
                effective
                    .regions
                    .as_ref()
                    .is_none_or(|r| t.target.regions.iter().any(|x| r.contains(x)))
            }),
        ),
        (
            policy_reason::ISOLATION,
            "no allowed target offers the effective isolation",
            Box::new(move |t| {
                t.target.backend != "k8s" || t.target.isolation_modes().contains(&isolation)
            }),
        ),
    ];
    for (reason, detail, keep) in &steps {
        pool.retain(|t| keep(t));
        if pool.is_empty() {
            return Err(denied(reason, detail));
        }
    }
    // Step 4: order.
    let price = |t: &TargetSnapshot<'_>| t.target.price(request.size, request.disk_gb);
    let free = |t: &TargetSnapshot<'_>| {
        t.capacity
            .as_ref()
            .map_or(0, |c| c.project_limit.saturating_sub(c.project_used))
    };
    pool.sort_by(|a, b| {
        let rank = |t: &TargetSnapshot<'_>| {
            (
                effective.default_target.as_deref() != Some(t.target.target_id.as_str()),
                effective.default_backend.as_deref() != Some(t.target.backend.as_str()),
            )
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| match (price(a), price(b)) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| free(b).cmp(&free(a)))
            .then_with(|| a.target.target_id.cmp(&b.target.target_id))
    });
    // Step 5: the first eligible.
    let (vcpu, _) = request.size.shape();
    let mut candidates = Vec::with_capacity(pool.len());
    let mut chosen = None;
    for t in pool {
        let est = price(t);
        let limits = &t.target.limits;
        let note = if t.target.state != TargetState::Active || !t.backend_available {
            Some(NOTE_UNAVAILABLE)
        } else if limits.max_machines.is_some_and(|m| t.machines >= m)
            || limits.max_running.is_some_and(|m| t.running >= m)
            || limits.max_vcpu.is_some_and(|m| t.vcpu + vcpu > m)
        {
            Some(NOTE_TARGET_FULL)
        } else if t
            .capacity
            .as_ref()
            .is_some_and(|c| !c.size_available || c.location_ok.is_empty())
        {
            Some(NOTE_NO_CAPACITY)
        } else if let Some(ceiling) = effective.eur_per_machine_hour {
            match est {
                None => Some(NOTE_PRICE_UNKNOWN),
                Some(p) if p > ceiling => Some(NOTE_COST_CEILING),
                Some(_) => None,
            }
        } else {
            None
        };
        if note.is_none() && chosen.is_none() {
            chosen = Some(t.target.target_id.clone());
        }
        candidates.push(Candidate {
            target_id: t.target.target_id.clone(),
            backend: t.target.backend.clone(),
            capacity: t.capacity.clone(),
            est_cost_eur_hour: est,
            eligible: note.is_none(),
            note: note.map(str::to_owned),
        });
    }
    Ok(Placement {
        candidates,
        chosen,
        isolation,
    })
}

/// A tenant quota check (PS §9.2) for `count` new machines of `vcpu` each.
///
/// # Errors
/// `429 quota_exceeded {scope: tenant}` naming the limit.
pub fn check_tenant_quota(
    quota: &crate::provisioner::TenantQuotaView,
    count: u32,
    vcpu_each: u32,
) -> Result<(), Problem> {
    check_tenant_quota_total(quota, count, count.saturating_mul(vcpu_each))
}

/// [`check_tenant_quota`] for `count` machines of `vcpu` vCPU in all (a batch of mixed sizes).
///
/// # Errors
/// `429 quota_exceeded {scope: tenant}` naming the first quota the request would pass.
pub fn check_tenant_quota_total(
    quota: &crate::provisioner::TenantQuotaView,
    count: u32,
    vcpu: u32,
) -> Result<(), Problem> {
    let used = quota.used;
    let over = |what: &str, used: u32, adding: u32, limit: u32| {
        (used.saturating_add(adding) > limit).then(|| {
            Problem::quota(
                "tenant",
                format!("the tenant's {what} quota is {limit} ({used} in use)"),
            )
        })
    };
    if let Some(problem) = over("max_machines", used.machines, count, quota.max_machines)
        .or_else(|| over("max_running", used.running, count, quota.max_running))
        .or_else(|| over("max_vcpu", used.vcpu, vcpu, quota.max_vcpu))
        .or_else(|| {
            over(
                "max_concurrent_provisioning",
                used.provisioning,
                count.min(1),
                quota.max_concurrent_provisioning,
            )
        })
    {
        return Err(problem);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rust_decimal::Decimal;
    use serde_json::json;

    use super::{
        Admits, PlacementRequest, PlatformTarget, TargetSnapshot, effective, known_residencies,
        place, place_batch, platform_default, validate_policy,
    };
    use crate::provisioner::{CostCeiling, Isolation, Mode, PolicyLayer, SizeClass, TargetPolicy};

    fn target(value: serde_json::Value) -> PlatformTarget {
        serde_json::from_value(value).expect("target")
    }

    fn fixture() -> Vec<PlatformTarget> {
        vec![
            target(
                json!({ "target_id": "hetzner-eu", "backend": "hetzner", "locations": ["fsn1", "nbg1", "hel1"], "regions": ["eu-central", "eu-north"], "residency_codes": ["eu", "eu-de", "eu-strict"], "cost_model": { "kind": "rate_card", "rate_card": { "eur_per_vcpu_hour": "0.004", "eur_per_gb_ram_hour": "0.001", "eur_per_gb_disk_month": "0.05", "eur_per_ipv4_month": "0.6" } } }),
            ),
            target(
                json!({ "target_id": "hetzner-us", "backend": "hetzner", "locations": ["ash"], "regions": ["us-east"], "residency_codes": ["us-east"], "cost_model": { "kind": "provider_pricing" } }),
            ),
            target(
                json!({ "target_id": "k8s-agents", "backend": "k8s", "regions": ["eu-central"], "residency_codes": ["eu", "eu-de"], "cost_model": { "kind": "rate_card", "rate_card": { "eur_per_vcpu_hour": "0.002", "eur_per_gb_ram_hour": "0.0005", "eur_per_gb_disk_month": "0.04" } } }),
            ),
            target(
                json!({ "target_id": "pve-homelab", "backend": "proxmox", "regions": ["homelab"], "residency_codes": ["homelab", "eu"], "admits": ["ever-ops/tenant-1"], "limits": { "max_machines": 6 }, "cost_model": { "kind": "rate_card", "rate_card": { "eur_per_vcpu_hour": "0.001", "eur_per_gb_ram_hour": "0.0002", "eur_per_gb_disk_month": "0.02" } } }),
            ),
        ]
    }

    fn snapshots(targets: &[PlatformTarget]) -> Vec<TargetSnapshot<'_>> {
        targets
            .iter()
            .map(|t| TargetSnapshot {
                target: t,
                backend_available: true,
                machines: 0,
                running: 0,
                vcpu: 0,
                capacity: None,
            })
            .collect()
    }

    fn request<'a>(tenant: &'a str, residency: &'a str) -> PlacementRequest<'a> {
        PlacementRequest {
            caller: "ever-ops",
            tenant_id: tenant,
            residency,
            backend: None,
            target_id: None,
            isolation: Isolation::Sandbox,
            size: SizeClass::Standard,
            disk_gb: 80,
        }
    }

    fn policy(layer: PolicyLayer) -> TargetPolicy {
        TargetPolicy {
            layer,
            ..TargetPolicy::default()
        }
    }

    fn reason(result: Result<super::Placement, crate::problem::Problem>) -> String {
        result.expect_err("denied").reason.expect("a reason")
    }

    #[test]
    fn the_platform_default_places_on_hetzner() {
        let targets = fixture();
        let eff = effective(&platform_default(), None, None, Mode::Production);
        let placed = place(&eff, &request("t", "eu"), &snapshots(&targets)).expect("placed");
        assert_eq!(placed.chosen.as_deref(), Some("hetzner-eu"));
        assert_eq!(
            placed.candidates.len(),
            1,
            "only Hetzner targets serving eu"
        );
        assert_eq!(
            placed.candidates[0].est_cost_eur_hour,
            Some(Decimal::new(30_301, 6)),
            "4×0.004 + 8×0.001 + (80×0.05 + 0.6)/730"
        );
    }

    /// AT-24: a tenant policy `allowed_backends: [hetzner]` + `backend: proxmox` → `backend_not_allowed`.
    #[test]
    fn an_explicit_backend_outside_the_policy_is_denied() {
        let targets = fixture();
        let tenant = policy(PolicyLayer {
            allowed_backends: Some(vec!["hetzner".into()]),
            ..PolicyLayer::default()
        });
        let platform = policy(PolicyLayer {
            allowed_backends: Some(vec!["hetzner".into(), "k8s".into(), "proxmox".into()]),
            ..PolicyLayer::default()
        });
        let eff = effective(&platform, Some(&tenant), None, Mode::Production);
        let mut req = request("tenant-1", "eu");
        req.backend = Some("proxmox");
        assert_eq!(
            reason(place(&eff, &req, &snapshots(&targets))),
            "backend_not_allowed"
        );
    }

    /// A client policy can only narrow: `eu-de` excludes `pve-homelab` and the US.
    #[test]
    fn a_client_narrows_residency_and_mode_overrides_change_defaults() {
        let targets = fixture();
        let platform = policy(PolicyLayer {
            allowed_backends: Some(vec!["hetzner".into(), "k8s".into(), "proxmox".into()]),
            default_backend: Some("hetzner".into()),
            ..PolicyLayer::default()
        });
        let mut tenant = policy(PolicyLayer::default());
        tenant.mode_overrides = BTreeMap::from([(
            Mode::Trial,
            PolicyLayer {
                default_backend: Some("proxmox".into()),
                default_target: Some("pve-homelab".into()),
                ..PolicyLayer::default()
            },
        )]);
        let client = policy(PolicyLayer {
            residency: Some(vec!["eu-de".into()]),
            ..PolicyLayer::default()
        });

        // Tenant #1's trials go to the homelab pool…
        let eff = effective(&platform, Some(&tenant), None, Mode::Trial);
        let placed = place(&eff, &request("tenant-1", "eu"), &snapshots(&targets)).expect("placed");
        assert_eq!(placed.chosen.as_deref(), Some("pve-homelab"));
        // …a tenant pve-homelab does not admit falls through to the next candidate…
        let placed = place(&eff, &request("tenant-2", "eu"), &snapshots(&targets)).expect("placed");
        assert_ne!(placed.chosen.as_deref(), Some("pve-homelab"));
        // …and a client with `eu-de` refuses `eu`.
        let eff = effective(&platform, Some(&tenant), Some(&client), Mode::Trial);
        assert_eq!(
            reason(place(
                &eff,
                &request("tenant-1", "eu"),
                &snapshots(&targets)
            )),
            "residency"
        );
        let placed =
            place(&eff, &request("tenant-1", "eu-de"), &snapshots(&targets)).expect("placed");
        assert!(
            placed
                .candidates
                .iter()
                .all(|c| c.target_id != "pve-homelab")
        );
    }

    /// Q-CP5: `k8s_isolation: vm` on a cluster without `KubeVirt` → isolation (or a VM backend).
    #[test]
    fn vm_isolation_skips_sandbox_only_clusters() {
        let targets = fixture();
        let k8s_only = policy(PolicyLayer {
            allowed_backends: Some(vec!["k8s".into()]),
            ..PolicyLayer::default()
        });
        let vm = policy(PolicyLayer {
            k8s_isolation: Some(Isolation::Vm),
            ..PolicyLayer::default()
        });
        let eff = effective(&k8s_only, Some(&vm), None, Mode::Production);
        assert_eq!(eff.k8s_isolation, Isolation::Vm);
        assert_eq!(
            reason(place(&eff, &request("t", "eu"), &snapshots(&targets))),
            "isolation"
        );
        let both = policy(PolicyLayer {
            allowed_backends: Some(vec!["k8s".into(), "hetzner".into()]),
            ..PolicyLayer::default()
        });
        let eff = effective(&both, None, None, Mode::Production);
        let mut req = request("t", "eu");
        req.isolation = Isolation::Vm;
        let placed = place(&eff, &req, &snapshots(&targets)).expect("placed");
        assert_eq!(
            placed.chosen.as_deref(),
            Some("hetzner-eu"),
            "the VM request lands on a VM backend"
        );
        assert_eq!(placed.isolation, Isolation::Vm);
    }

    #[test]
    fn the_cost_ceiling_refuses_and_unknown_prices_are_never_chosen() {
        let targets = fixture();
        let ceiling = policy(PolicyLayer {
            allowed_backends: Some(vec!["hetzner".into()]),
            cost_ceiling: Some(CostCeiling {
                eur_per_machine_hour: Some(Decimal::new(1, 2)),
                eur_per_month: None,
            }),
            ..PolicyLayer::default()
        });
        let eff = effective(&ceiling, None, None, Mode::Production);
        let placed = place(&eff, &request("t", "eu"), &snapshots(&targets)).expect("evaluated");
        assert_eq!(placed.chosen, None);
        assert_eq!(
            placed.unplaced(None).reason.as_deref(),
            Some("cost_ceiling")
        );
        let placed =
            place(&eff, &request("t", "us-east"), &snapshots(&targets)).expect("evaluated");
        assert_eq!(placed.candidates[0].note.as_deref(), Some("price_unknown"));
        assert_eq!(placed.unplaced(None).code.as_str(), "policy_denied");
    }

    #[test]
    fn regions_admission_and_named_full_targets() {
        let mut targets = fixture();
        let all = policy(PolicyLayer {
            allowed_backends: Some(vec!["hetzner".into(), "k8s".into(), "proxmox".into()]),
            ..PolicyLayer::default()
        });
        let north = policy(PolicyLayer {
            regions: Some(vec!["eu-west".into()]),
            ..PolicyLayer::default()
        });
        let eff = effective(&all, Some(&north), None, Mode::Production);
        assert_eq!(
            reason(place(&eff, &request("t", "eu"), &snapshots(&targets))),
            "region"
        );
        targets.retain(|t| t.target_id == "pve-homelab");
        let eff = effective(&all, None, None, Mode::Production);
        assert_eq!(
            reason(place(
                &eff,
                &request("tenant-2", "eu"),
                &snapshots(&targets)
            )),
            "target_admission"
        );
        let mut snaps = snapshots(&targets);
        snaps[0].machines = 6;
        let mut req = request("tenant-1", "eu");
        req.target_id = Some("pve-homelab");
        let placed = place(&eff, &req, &snaps).expect("evaluated");
        assert_eq!(placed.chosen, None);
        let problem = placed.unplaced(Some("pve-homelab"));
        assert_eq!(
            (problem.code.as_str(), problem.scope.as_deref()),
            ("quota_exceeded", Some("target"))
        );
    }

    #[test]
    fn policies_are_validated_on_write() {
        let codes = known_residencies(&fixture());
        let ok = policy(PolicyLayer {
            allowed_backends: Some(vec!["hetzner".into()]),
            default_backend: Some("hetzner".into()),
            residency: Some(vec!["eu".into()]),
            ..PolicyLayer::default()
        });
        assert!(validate_policy(&ok, &codes).is_ok());
        for bad in [
            policy(PolicyLayer {
                allowed_backends: Some(vec!["nodes".into()]),
                ..PolicyLayer::default()
            }),
            policy(PolicyLayer {
                allowed_backends: Some(vec!["hetzner".into()]),
                default_backend: Some("k8s".into()),
                ..PolicyLayer::default()
            }),
            policy(PolicyLayer {
                residency: Some(vec!["mars".into()]),
                ..PolicyLayer::default()
            }),
            policy(PolicyLayer {
                cost_ceiling: Some(CostCeiling {
                    eur_per_machine_hour: Some(Decimal::new(-1, 0)),
                    eur_per_month: None,
                }),
                ..PolicyLayer::default()
            }),
        ] {
            assert!(validate_policy(&bad, &codes).is_err(), "{bad:?}");
        }
        assert!(Admits::Tenants(vec!["ever-ops/t1".into()]).admits("ever-ops", "t1"));
        assert!(
            !Admits::Tenants(vec!["ever-ops/t1".into()]).admits("other", "t1"),
            "tenant ids are caller-scoped"
        );
    }

    /// PS §7.10: a batch is admitted member by member — a member whose own client policy
    /// forbids the placement refuses the batch, even when the first member is fine.
    #[test]
    fn a_batch_places_every_member_under_its_own_policy() {
        let targets = fixture();
        let snaps = snapshots(&targets);
        let platform = platform_default();
        let open = effective(&platform, None, None, Mode::Production);
        let narrow_client = policy(PolicyLayer {
            residency: Some(vec!["eu-de".into()]),
            ..PolicyLayer::default()
        });
        let narrow = effective(&platform, None, Some(&narrow_client), Mode::Production);

        let both_eu = [
            (open.clone(), request("t", "eu")),
            (open.clone(), request("t", "eu")),
        ];
        let placed = place_batch(&both_eu, &snaps, true).expect("placed");
        assert_eq!(placed.len(), 2);
        assert!(
            placed
                .iter()
                .all(|p| p.chosen.as_deref() == Some("hetzner-eu"))
        );

        // The second member's client allows only eu-de: its `eu` request is refused.
        let mixed = [
            (open.clone(), request("t", "eu")),
            (narrow, request("t", "eu")),
        ];
        assert_eq!(
            reason(place_batch(&mixed, &snaps, true).map(|mut p| p.remove(0))),
            "residency"
        );

        // A member naming a target the others cannot use: no one target for all.
        let mut us = request("t", "us-east");
        us.target_id = Some("hetzner-us");
        let split = [(open.clone(), request("t", "eu")), (open.clone(), us)];
        let refused = place_batch(&split, &snaps, true).expect_err("no common target");
        assert_eq!(refused.code, crate::problem::Code::CapacityUnavailable);
        // Without `same_target`, each member keeps its own target.
        let placed = place_batch(&split, &snaps, false).expect("placed");
        assert_eq!(placed[0].chosen.as_deref(), Some("hetzner-eu"));
        assert_eq!(placed[1].chosen.as_deref(), Some("hetzner-us"));
    }
}
