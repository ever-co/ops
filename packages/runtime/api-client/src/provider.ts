// SPDX-License-Identifier: Apache-2.0
/**
 * The provider surface (`/v1/provider/*`, api-spec §5A) as the provider portal reads it — the DTOs of
 * the API (hand-written from `/v1/openapi.json`). No type here
 * carries an editable price: prices exist only inside `ListingMirror`, read from Ever Now with its
 * `read_at` (Ever Ops has no commerce).
 */

export interface Page<T> {
  items: T[];
}

/** An `application/problem+json` body (api-spec §1.5). */
export interface ProblemBody {
  status: number;
  code: string;
  title: string;
  detail?: string;
  errors?: { field: string; code: string; message: string; locale?: string }[];
  checks?: string[];
  [extra: string]: unknown;
}

export interface MyProvider {
  slug: string;
  name: string;
  /** `onboarding` | `active` | `suspended` | `offboarded`. */
  status: string;
  roles: string[];
  scopes: string[];
}

export interface ProviderMe {
  providers: MyProvider[];
  factor: { enrolled: boolean; presented_at?: string | null };
}

export interface ProviderProfile {
  id: string;
  slug: string;
  display_name: string;
  legal_name: string;
  kind: string;
  status: string;
  tagline: string;
  about: string;
  website_url: string;
  support_email: string;
  billing_email: string;
  country: string;
  integrates_via: string;
  operator_totp_required: boolean;
  site_origins: string[];
  rev: string;
}

export interface PersonRef {
  slug: string;
  display: string;
}

export interface Avatar {
  light: string;
  dark?: string;
}

export interface EverNowLink {
  handle: string;
  profile_url?: string;
  kind: string;
  badges: string[];
  /** `requested` | `creating` | `active` | `paused` | `suspended` | `error` | `closed`. */
  sync_state: string;
}

export interface ReleaseRef {
  version: string;
  status: string;
  released_at: string;
}

export interface TrackRecord {
  project: string;
  role: string;
  operator?: string;
  outcome: string;
  from: string;
  to?: string;
}

export interface AgentDef {
  id: string;
  provider: string;
  slug: string;
  name: string;
  title: string;
  /** `engineer` | `senior` | `lead` | `specialist`. */
  tier: string;
  category?: string;
  repo_full_name: string;
  repo_public: boolean;
  avatar: Avatar;
  featured: boolean;
  listed: boolean;
  /** `true` = Operated, `false` = Automated. */
  managed: boolean;
  badge: string;
  default_operator?: PersonRef;
  runtimes_supported: string[];
  runtime_default: string;
  max_instances?: number;
  tech_list: string;
  skills: string[];
  experience_summary: string;
  track_record: TrackRecord[];
  bio: string;
  good_at: string[];
  card_blurb: string;
  /** Trial size as mirrored from the Ever Now trial slot (minutes). */
  trial_minutes: number;
  publication: string;
  moderation: string;
  position_order: number;
  current_release?: ReleaseRef;
  ever_now?: EverNowLink;
  rev: string;
}

export interface PersonDef {
  id: string;
  provider: string;
  slug: string;
  first_name: string;
  last_name: string;
  display_name: string;
  kind: string;
  human_role?: string;
  title: string;
  bio: string;
  country?: string;
  upwork_url?: string;
  ever_now_url?: string;
  is_operator: boolean;
  sold_alone_in_ops: boolean;
  publication: string;
  moderation: string;
  position_order: number;
  ever_now?: EverNowLink;
  rev: string;
}

export interface TeamMember {
  id: string;
  /** `human` | `agent`. */
  kind: string;
  slug: string;
  name: string;
  role: string;
  instances: number;
  managed?: boolean;
  /** `human` | `operated` | `automated`. */
  badge: string;
  operator?: PersonRef;
  team_only: boolean;
}

export interface TeamDef {
  id: string;
  provider: string;
  slug: string;
  name: string;
  tagline: string;
  description: string;
  what_we_do: string[];
  lead: PersonRef;
  /** `per_member` | `team_rate` — mirrored from the Ever Now listing, never edited here. */
  billing_mode: "per_member" | "team_rate";
  billing_mode_label: string;
  billing_mode_explainer: string;
  concurrency: number;
  trial_minutes: number;
  listed: boolean;
  featured: boolean;
  badges: string[];
  members: TeamMember[];
  publication: string;
  moderation: string;
  position_order: number;
  ever_now?: EverNowLink;
  rev: string;
}

export interface Composition {
  ok: boolean;
  checks: string[];
}

export interface ListedAmount {
  amount_minor: number;
  currency: string;
  /** `operated agent-hour` | `agent-hour` | `team-hour` | `member-hour` | `hour`. */
  unit: string;
}

/** The mirrored Ever Now listing of one profile — read-only, `source: ever_now` with `read_at`. */
export interface ListingMirror {
  source: "ever_now";
  source_version: string;
  read_at: string;
  hourly?: ListedAmount;
  billing_mode?: "per_member" | "team_rate";
  team_rate?: ListedAmount;
  member_rates: { member_id: string; amount: ListedAmount }[];
  block_discounts: { hours: number; discount_bps: number }[];
  trial_minutes?: number;
  next_slot_at?: string;
}

export interface PriceMirrorView {
  kind: string;
  slug: string;
  listing?: ListingMirror;
  edit_on: string;
  /** Ever Now's seller console for this profile (absent when the instance has no Ever Now). */
  console_url?: string;
}

export interface Listed {
  kind: string;
  slug: string;
  handle: string;
  sync_state: string;
  badges: string[];
  profile_url?: string;
  last_pushed_at?: string;
  last_mirrored_at?: string;
  last_error?: string;
  edit_on: string;
}

export interface ListingView {
  link?: Listed;
  listing?: ListingMirror;
  console_url?: string;
}

export interface ProfileLink {
  id: string;
  kind: string;
  subject_kind: string;
  subject_slug: string;
  handle: string;
  sync_state: string;
  badges: string[];
  profile_url?: string;
  last_pushed_at?: string;
  last_mirrored_at?: string;
  last_error?: string;
}

export interface ReleaseDef {
  id: string;
  agent: string;
  version: string;
  /** `dev` | `stage` | `stable`. */
  channel: string;
  /** `available` | `deprecated` | `blocked`. */
  status: string;
  git_tag: string;
  git_sha: string;
  lock_sha256?: string;
  managed?: boolean | null;
  current: boolean;
  released_at: string;
}

export interface Certification {
  person: string;
  agent: string;
  certified_at: string;
  revoked_at?: string;
}

export interface OperatorView {
  slug: string;
  display_name: string;
  title: string;
  certified_for: Certification[];
  default_for: string[];
  team_seats: number;
  /** A live operator membership; `false` = a catalogue operator who has not signed in yet. */
  member: boolean;
}

export interface ChecklistStep {
  key: string;
  detail: string;
  done: boolean;
  required: boolean;
}

export interface Checklist {
  ready: boolean;
  status: string;
  steps: ChecklistStep[];
}

export interface PublicationState {
  channel: string;
  publication: string;
  moderation: string;
  note?: string;
  ever_now?: Listed;
}

export interface WorkspaceLink {
  linked: boolean;
  linked_at?: string | null;
  name?: string | null;
  payee: string;
  scopes: string[];
  webhook_url?: string | null;
  workspace_ref?: string | null;
}

export interface Enrolment {
  secret: string;
  otpauth_uri: string;
}

/** The scopes a portal action needs (api-spec §1.3.2), mirrored for disabled controls with a reason. */
export const PROVIDER_SCOPE = {
  catalogWrite: "provider.catalog.write",
  catalogPublish: "provider.catalog.publish",
  releasesManage: "provider.releases.manage",
  operatorsManage: "provider.operators.manage",
  membersManage: "provider.members.manage",
} as const;
