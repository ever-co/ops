// SPDX-License-Identifier: Apache-2.0
/**
 * The customer surface (`/v1/client`), the activation door (`/v1/activate`) and the operator console queue
 * (`/v1/provider/{provider}/console/queue`) as the customer app reads them (hand-written from
 * `/v1/openapi.json`, like `provider.ts`). No type here carries a price: Ever Ops shows hours, and buying is a
 * link to Ever Now.
 */

/** A party of an engagement. */
export interface PartyRef {
  slug: string;
  name: string;
}

/** The Ever Now profile an engagement was bought on. */
export interface EngagementEverNow {
  handle: string;
  profile_url?: string | null;
  kind: string;
  badges: string[];
  sync_state: string;
}

/** An agent instance of an engagement. */
export interface InstanceView {
  id: string;
  engagement_id: string;
  agent: { slug: string; name: string; version?: string };
  ordinal: number;
  display_name?: string;
  /** `requested` | `provisioning` | `enrolling` | `ready` | `working` | `waiting` | `paused` | `suspended` | … */
  state: string;
  managed: boolean;
  is_trial: boolean;
  state_changed_at: string;
  created_at: string;
}

/** `Engagement` (api-spec §5.2). */
export interface EngagementView {
  id: string;
  code: string;
  /** `agent` | `team` | `human`. */
  kind: string;
  /** `draft` | `trial` | `active` | `paused` | `ended`. */
  state: string;
  /** `ever_now` | `ever_works` | `direct`. */
  channel: string;
  customer: PartyRef;
  provider: PartyRef;
  team?: { slug: string; name: string; billing_mode: string; billing_mode_label: string };
  starts_at?: string;
  started_at?: string;
  ended_at?: string;
  ever_now?: EngagementEverNow;
  created_at: string;
  instances?: InstanceView[];
  rev: string;
}

/** One minute pool of an engagement (hours; never money). */
export interface PoolView {
  id: string;
  kind: string;
  status: string;
  minutes_total?: number;
  minutes_remaining?: number;
  purchased_at?: string;
  expires_at?: string;
}

/** `HoursBalance`: the engagement's hours. */
export interface HoursBalanceView {
  engagement_id: string;
  channel: string;
  purchased_min?: number;
  used_min: number;
  refunded_min: number;
  expired_min: number;
  remaining_min?: number;
  pools: PoolView[];
  /** Where to buy more: the profile on Ever Now. */
  buy_more_url?: string;
  note?: string;
}

/** One step of an ended engagement's offboarding record. */
export interface OffboardingStepView {
  /**
   * `notice` | `handover` | `final_hours` | `export` | `access_revoked` | `machine_archived` |
   * `retention_wipe` | `closed`.
   */
  step: string;
  /** `pending` | `done` | `skipped`. */
  state: string;
  /** Who moves it: `system` | `operator` | `staff`. */
  marked_by: string;
  /** What was done, or why the step was not needed. */
  detail?: string;
  done_at?: string;
}

/** `GET /v1/client/engagements/{id}/offboarding`: the record of how an ended engagement is closed. */
export interface OffboardingView {
  engagement_id: string;
  /** `not_started` (the engagement has not ended) | `in_progress` | `closed`. */
  state: string;
  /** Until when the workspace export is kept. */
  retention_until?: string;
  steps: OffboardingStepView[];
}

/** An organization of the signed-in person. */
export interface OrgView {
  id: string;
  slug: string;
  name: string;
}

/** A team's public card (`/v1/public/teams/{slug}`): who is on it. */
export interface PublicTeam {
  slug: string;
  name: string;
  tagline: string;
  lead: { slug: string; display: string };
  members: {
    id: string;
    /** `human` | `agent`. */
    kind: string;
    slug: string;
    name: string;
    role: string;
    /** Agents: operated (true) or automated (false). */
    managed?: boolean;
    operator?: { slug: string; display: string };
  }[];
}

/** `GET /v1/activate/{token}`: what an activation link is for. */
export interface ActivationPreview {
  /** `ready` | `redeemed` | `expired` | `cancelled`. */
  state: string;
  provider: PartyRef;
  kind: string;
  profile: string;
  starts_at?: string;
  minutes: number;
  email_hint?: string;
  expires_at: string;
  signin_hint?: string;
}

/** `POST /v1/activate/{token}/redeem`. */
export interface Activated {
  org_id: string;
  engagement_id: string;
  next: string;
  first_time: boolean;
}

/** An item of the operator console queue. */
export interface QueueItemView {
  id: string;
  kind: string;
  /** `P0` … `P3`. */
  priority: string;
  /** `critical` | `warn` | `info`. */
  severity: string;
  title: string;
  detail?: string;
  state: string;
  engagement?: { id: string; code: string };
  approval_id?: string;
  claimed_by_me: boolean;
  claimed: boolean;
  raised_at: string;
  sla_due_at?: string;
}
