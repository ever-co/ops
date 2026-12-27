-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #8 (data-model §7): the catalogue, data-model §4.2 — people, agents (operated =
-- `managed`, `automated` generated), releases, teams and team members (mixed: humans, operated agents
-- with their operator, automated agents), the read-only Ever Now listing mirror, availability,
-- operator slots, operator certifications, catalogue sync and the Ever Now profile links.
-- Row-level security and grants for these tables are at the end of this file (migration
-- #18 is immutable; a table never exists without its policy).
--
-- Deviations from data-model §4.2 (recorded in docs/data-model-implementation.md):
--   * No price column outside `ever_now_price_mirror` (D13): `teams.team_hourly_minor`
--     and `team_members.hourly_rate_minor` are not created; the current mirrored rates are read through the
--     view `ever_now_listing_current` (every value there carries Ever Now's `read_at` and `source_version`).
--     `price_mirror_sync_team()` therefore keeps only `teams.billing_mode` in step with the mirror.
--   * The mirror accepts whatever Ever Now reports: no whole-dollar CHECK on `hourly_minor`.
--   * `profile_technologies` carries `provider_id` (denormalised by trigger) so RLS can scope its writes.
--   * Catalogue children (releases, team members, mirror, availability, profile links, technologies)
--     are readable through their published parent by RLS policies with EXISTS sub-queries instead of
--     SECURITY BARRIER views; Ever Now profile links follow that shape too (the public catalogue feed and
--     "Buy more on Ever Now" need the link of a published profile), writes stay with the owning provider.
--   * Media foreign keys (`*_media_id`) and `profile_technologies.technology_id` are added by migration
--     #16 together with `media_assets` / `technologies` (as data-model §7 plans).

-- ---------------------------------------------------------------------------------------------------
-- The assertion every same-provider guard below uses. The guards themselves run as the function owner
-- (SECURITY DEFINER, search_path pinned) so a check sees the truth, not the caller's RLS-filtered view.

CREATE FUNCTION assert_same_provider(expected uuid, actual uuid, what text) RETURNS void
  LANGUAGE plpgsql IMMUTABLE AS $$
BEGIN
  IF actual IS NULL THEN
    RAISE EXCEPTION '% does not exist', what;
  END IF;
  IF expected IS DISTINCT FROM actual THEN
    RAISE EXCEPTION '% belongs to provider %, not to provider % (one provider per row, D10)', what, actual, expected;
  END IF;
END $$;

-- ---------------------------------------------------------------------------------------------------
-- Tables

CREATE TABLE people (                                 -- humans of a provider: operators, engineers, team leads
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9][a-z0-9-]*$'),   -- global: the shared Ever Now handle space
  first_name text NOT NULL, last_name text NOT NULL,
  display_name text NOT NULL,                          -- 'Dana O.'
  kind person_kind NOT NULL,
  human_role human_role,                               -- sellable role (NULL = not sold)
  country text,
  photo_path text,                                     -- legacy path kept from the import
  photo_media_id uuid,                                 -- FK media_assets (#16)
  social_links jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(social_links) = 'array'),
  upwork_url text, ever_now_url text,
  email citext UNIQUE,                                 -- work e-mail
  is_operator boolean NOT NULL DEFAULT false,          -- true ⇒ a live provider_members row with role 'operator' (deferred trigger)
  sold_alone_in_ops boolean NOT NULL DEFAULT true,       -- humans keep Upwork links AND get an Ever Now human profile
  publication publication_state NOT NULL DEFAULT 'draft',
  moderation moderation_state NOT NULL DEFAULT 'pending',
  position_order int NOT NULL DEFAULT 0,
  tr jsonb NOT NULL,                                   -- {en:{title, skills_line, bio, position_label}}
  legacy_strapi_document_id text UNIQUE,
  -- revision and per-locale publishing columns (§4.11)
  published_rev int, draft_rev int, publish_at timestamptz, unpublished_at timestamptz,
  legacy_hidden boolean NOT NULL DEFAULT false, needs_fixes boolean NOT NULL DEFAULT false,
  published_locales locale_code[] NOT NULL DEFAULT '{en}', machine_translated locale_code[] NOT NULL DEFAULT '{}',
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
ALTER TABLE users ADD CONSTRAINT users_person_fk FOREIGN KEY (person_id) REFERENCES people(id);
ALTER TABLE provider_members ADD CONSTRAINT provider_members_person_fk FOREIGN KEY (person_id) REFERENCES people(id);
CREATE INDEX people_public_idx ON people (provider_id, publication, position_order) WHERE archived_at IS NULL;

CREATE TABLE catalog_categories (                     -- filter facets; platform-wide, staff-curated
  slug citext PRIMARY KEY CHECK (slug ~ '^[a-z0-9][a-z0-9-]*$'),
  kind text NOT NULL CHECK (kind IN ('agent','human','team')),
  position_order int NOT NULL DEFAULT 0,
  tr jsonb NOT NULL,
  published_rev int, draft_rev int, publish_at timestamptz, unpublished_at timestamptz,
  legacy_hidden boolean NOT NULL DEFAULT false, needs_fixes boolean NOT NULL DEFAULT false,
  published_locales locale_code[] NOT NULL DEFAULT '{en}', machine_translated locale_code[] NOT NULL DEFAULT '{}');

CREATE TABLE agent_profiles (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9-]+$'),   -- 'demo-ava'
  name text NOT NULL,
  tier tier NOT NULL,                                  -- 'specialist' is a label; listings price at engineer/senior/lead
  category_slug citext REFERENCES catalog_categories(slug),
  repo_full_name text NOT NULL UNIQUE,                 -- in the provider's GitHub org; repos never move into Ever Ops
  repo_public boolean NOT NULL DEFAULT false,
  avatar_path text NOT NULL,
  avatar_dark_path text,
  avatar_media_id uuid, avatar_dark_media_id uuid,     -- FK media_assets (#16)
  featured boolean NOT NULL DEFAULT false,
  listed boolean NOT NULL DEFAULT true,
  trial_minutes int NOT NULL DEFAULT 240 CHECK (trial_minutes BETWEEN 0 AND 240),   -- mirrored from the Ever Now trial slot
  min_block_hours int NOT NULL DEFAULT 4 CHECK (min_block_hours >= 0),             -- mirrored listing attribute (display only)
  max_instances int CHECK (max_instances IS NULL OR max_instances >= 0),
  default_operator_person_id uuid REFERENCES people(id),   -- same provider (trigger); NULL only when NOT managed
  managed boolean NOT NULL DEFAULT true,               -- operated (badge Operated); false = Automated
  automated boolean GENERATED ALWAYS AS (NOT managed) STORED,
  unmanaged_accepted_by uuid REFERENCES users(id), unmanaged_accepted_at timestamptz,
  runtimes_supported text[] NOT NULL, runtime_default text NOT NULL,
  current_release_id uuid,                             -- FK below
  tech_list text NOT NULL,
  skills text[] NOT NULL DEFAULT '{}',
  track_record jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(track_record) = 'array'),
  publication publication_state NOT NULL DEFAULT 'draft',
  moderation moderation_state NOT NULL DEFAULT 'pending',
  position_order int NOT NULL DEFAULT 0,
  tr jsonb NOT NULL,                                   -- {en:{title, bio, good_at[3], card_blurb, experience_summary}}
  derived_from_person_id uuid REFERENCES people(id),
  published_rev int, draft_rev int, publish_at timestamptz, unpublished_at timestamptz,
  legacy_hidden boolean NOT NULL DEFAULT false, needs_fixes boolean NOT NULL DEFAULT false,
  published_locales locale_code[] NOT NULL DEFAULT '{en}', machine_translated locale_code[] NOT NULL DEFAULT '{}',
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT agent_profiles_runtimes_known CHECK (
    runtimes_supported <@ ARRAY['claude-code','codex','openclaw','openhands','ever-zero']::text[]
    AND runtime_default = ANY (runtimes_supported)),   -- 'ever-zero' reserved: refused at publish until available
  CONSTRAINT agent_profiles_managed_shape CHECK (
    managed OR (unmanaged_accepted_by IS NOT NULL AND unmanaged_accepted_at IS NOT NULL)),
  CONSTRAINT agent_profiles_operator_when_managed CHECK (
    NOT managed OR default_operator_person_id IS NOT NULL));
CREATE INDEX agent_profiles_public_idx ON agent_profiles (provider_id, publication, featured DESC, position_order)
  WHERE listed AND archived_at IS NULL;

CREATE TABLE agent_releases (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  agent_profile_id uuid NOT NULL REFERENCES agent_profiles(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = the profile's provider (trigger), for RLS
  version text NOT NULL CHECK (version ~ '^\d+\.\d+\.\d+$'),
  git_tag text NOT NULL, git_sha char(40) NOT NULL CHECK (git_sha ~ '^[0-9a-f]{40}$'),
  manifest jsonb NOT NULL,                             -- parsed agent.toml
  eval_report jsonb NOT NULL,
  changelog_md text NOT NULL,
  base_image text NOT NULL,
  status text NOT NULL DEFAULT 'available' CHECK (status IN ('available','deprecated','blocked')),
  released_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (agent_profile_id, version));
ALTER TABLE agent_profiles ADD CONSTRAINT agent_profiles_release_fk
  FOREIGN KEY (current_release_id) REFERENCES agent_releases(id);

CREATE TABLE teams (                                  -- teams-spec §1: humans + agents of ONE provider
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9-]+$'),
  name text NOT NULL,
  category_slug citext REFERENCES catalog_categories(slug),
  lead_operator_person_id uuid NOT NULL REFERENCES people(id),   -- a human member, or the provider's responsible admin
  billing_mode team_billing_mode NOT NULL DEFAULT 'team_rate',   -- an Ever Now listing attribute, mirrored (trigger)
  min_block_hours int NOT NULL DEFAULT 4 CHECK (min_block_hours >= 0),
  trial_minutes int NOT NULL DEFAULT 0 CHECK (trial_minutes BETWEEN 0 AND 240),   -- the 240-minute team pool
  concurrency int NOT NULL DEFAULT 1 CHECK (concurrency >= 1),   -- customers at once; operational, pushed to Ever Now
  listed boolean NOT NULL DEFAULT true,
  featured boolean NOT NULL DEFAULT false,
  avatar_media_id uuid, avatar_dark_media_id uuid,     -- FK media_assets (#16)
  publication publication_state NOT NULL DEFAULT 'draft',
  moderation moderation_state NOT NULL DEFAULT 'pending',
  position_order int NOT NULL DEFAULT 0,
  tr jsonb NOT NULL,                                   -- {en:{tagline, description, what_we_do[]}}
  published_rev int, draft_rev int, publish_at timestamptz, unpublished_at timestamptz,
  legacy_hidden boolean NOT NULL DEFAULT false, needs_fixes boolean NOT NULL DEFAULT false,
  published_locales locale_code[] NOT NULL DEFAULT '{en}', machine_translated locale_code[] NOT NULL DEFAULT '{}',
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX teams_public_idx ON teams (provider_id, publication, featured DESC, position_order)
  WHERE listed AND archived_at IS NULL;

CREATE TABLE team_members (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),       -- referenced by agent_instances.team_member_ref
  team_id uuid NOT NULL REFERENCES teams(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = the team's and the member's provider (trigger)
  member_kind team_member_kind NOT NULL,
  person_id uuid REFERENCES people(id),
  agent_profile_id uuid REFERENCES agent_profiles(id),
  role team_member_role NOT NULL,
  instances int NOT NULL DEFAULT 1 CHECK (instances >= 0),
  managed boolean,                                     -- agents only: copied from agent_profiles.managed on insert
  operator_person_id uuid REFERENCES people(id),       -- "operator_ref": the operator driving this operated agent
  unmanaged_accepted_by uuid REFERENCES users(id), unmanaged_accepted_at timestamptz,
  hours_share_pct int CHECK (hours_share_pct BETWEEN 0 AND 100),
  team_only boolean NOT NULL DEFAULT false,
  position_order int NOT NULL DEFAULT 0,
  active_during tstzrange NOT NULL DEFAULT tstzrange(now(), NULL),   -- replacement keeps history (teams-spec §4)
  CHECK ((member_kind = 'human') = (person_id IS NOT NULL)),
  CHECK ((member_kind = 'agent') = (agent_profile_id IS NOT NULL)),
  CHECK (member_kind = 'agent' OR instances = 0 OR instances = 1),
  CHECK ((member_kind = 'agent') = (managed IS NOT NULL)),
  CHECK (member_kind = 'agent' OR operator_person_id IS NULL),
  CHECK (managed IS NOT TRUE OR operator_person_id IS NOT NULL),
  CHECK (managed IS NOT FALSE OR (operator_person_id IS NULL AND unmanaged_accepted_at IS NOT NULL)),
  CHECK (NOT isempty(active_during)));
CREATE INDEX team_members_team_idx ON team_members (team_id, position_order);
CREATE INDEX team_members_operator_idx ON team_members (operator_person_id) WHERE operator_person_id IS NOT NULL;

CREATE TABLE profile_technologies (                   -- chips on cards, ordered
  subject_kind text NOT NULL CHECK (subject_kind IN ('agent','person','team')),
  subject_id uuid NOT NULL,
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = the subject's provider (trigger; deviation: RLS on writes)
  technology_id uuid NOT NULL,                         -- FK technologies (#16)
  position_order int NOT NULL DEFAULT 0,
  PRIMARY KEY (subject_kind, subject_id, technology_id));

CREATE TABLE ever_now_profile_links (                 -- one Ever Now account (= one handle) per agent, team or
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   human, inside the provider's seller workspace
  provider_id uuid NOT NULL REFERENCES providers(id),
  subject_kind text NOT NULL CHECK (subject_kind IN ('agent','person','team')),
  subject_id uuid NOT NULL,                            -- agent_profiles / people / teams id (trigger: same provider)
  workspace_ref text NOT NULL,                         -- = providers.ever_now_workspace_ref at creation
  ever_now_account_ref text UNIQUE,                    -- Ever Now's account id, once created
  handle citext NOT NULL UNIQUE CHECK (handle ~ '^[a-z0-9][a-z0-9-]*$'),   -- shared handle space
  profile_url text,
  kind text NOT NULL CHECK (kind IN ('agent','team','human')),
  badges text[] NOT NULL DEFAULT '{}'
    CHECK (badges <@ ARRAY['agent','operated','automated','team','human']::text[]),   -- Operated = the small label "Ops"
  member_refs jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(member_refs) = 'array'),
  payout_destination text NOT NULL DEFAULT 'ever_ops' CHECK (payout_destination IN ('ever_ops','workspace_owner')),
  listing_mirror jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(listing_mirror) = 'object'),   -- display only;
                                                       --   the values with provenance are ever_now_price_mirror rows
  sync_state text NOT NULL DEFAULT 'requested'
    CHECK (sync_state IN ('requested','creating','active','paused','suspended','error','closed')),
  last_pushed_at timestamptz, last_mirrored_at timestamptz, last_error text,
  created_by_job text,
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (subject_kind, subject_id),
  CONSTRAINT ever_now_profile_links_kind_matches CHECK (
    (subject_kind = 'agent' AND kind = 'agent') OR (subject_kind = 'person' AND kind = 'human')
    OR (subject_kind = 'team' AND kind = 'team')),
  CONSTRAINT ever_now_profile_links_badges_fit CHECK (           -- Operated only on a Ever Ops agent / team;
    (NOT ('operated' = ANY (badges)) OR kind IN ('agent','team'))  --   Automated only on an agent, never both
    AND (NOT ('automated' = ANY (badges)) OR kind = 'agent')
    AND NOT (badges @> ARRAY['operated','automated']::text[])
    AND (NOT ('human' = ANY (badges)) OR kind = 'human')
    AND (NOT ('team' = ANY (badges)) OR kind = 'team')),
  CONSTRAINT ever_now_profile_links_active_has_account CHECK (
    sync_state NOT IN ('active','paused','suspended','closed') OR ever_now_account_ref IS NOT NULL));
CREATE INDEX ever_now_profile_links_provider_idx ON ever_now_profile_links (provider_id, sync_state);

CREATE TABLE ever_now_price_mirror (                  -- a read-only MIRROR of the Ever Now listing: one row per listing
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   version of a linked profile (billing spec §7.1). The ONLY table in
  profile_link_id uuid NOT NULL REFERENCES ever_now_profile_links(id),   -- Ever Ops that holds a price; written only by the
  provider_id uuid NOT NULL REFERENCES providers(id), --   Ever Now sync (worker); never edited (append-only)
  subject_kind subject_kind NOT NULL CHECK (subject_kind IN ('agent_profile','person','team')),
  subject_ref uuid NOT NULL,                           -- = the link's subject (trigger)
  hourly_minor bigint CHECK (hourly_minor IS NULL OR hourly_minor > 0),
  team_billing_mode team_billing_mode,                 -- teams: the mode as listed (mirrored into teams.billing_mode)
  team_hourly_minor bigint CHECK (team_hourly_minor IS NULL OR team_hourly_minor > 0),   -- no floor
  member_rates jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(member_rates) = 'object'),   -- {<team_member_id>: hourly_minor}
  block_offers jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(block_offers) = 'array'),   -- [{hours, discount_bps}]
  trial_slot jsonb CHECK (trial_slot IS NULL OR jsonb_typeof(trial_slot) = 'object'),   -- {minutes ≤ 240, verification_fee_minor, enabled}
  next_slot_at timestamptz,                            -- as Ever Now shows it
  currency char(3) NOT NULL DEFAULT 'USD',
  source_version text NOT NULL,                        -- Ever Now's listing revision
  read_at timestamptz NOT NULL,                        -- older than PRICE_MIRROR_MAX_AGE → "price as of <date>"
  UNIQUE (profile_link_id, source_version),
  CHECK (subject_kind = 'team' OR (team_billing_mode IS NULL AND team_hourly_minor IS NULL AND member_rates = '{}'::jsonb)));
CREATE INDEX ever_now_price_mirror_current ON ever_now_price_mirror (subject_kind, subject_ref, read_at DESC);
CREATE TRIGGER ever_now_price_mirror_append_only BEFORE UPDATE OR DELETE ON ever_now_price_mirror
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

CREATE TABLE availability (                           -- capacity rules; the derived next slot is pushed to Ever Now
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  subject_kind text NOT NULL CHECK (subject_kind IN ('agent','person','team')),
  subject_id uuid NOT NULL,                            -- same provider (trigger)
  available_from timestamptz NOT NULL, available_until timestamptz,
  hours_per_week int CHECK (hours_per_week BETWEEN 0 AND 168),
  max_concurrent_instances int CHECK (max_concurrent_instances >= 0),
  note text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (available_until IS NULL OR available_until > available_from));
CREATE INDEX availability_subject_idx ON availability (subject_kind, subject_id, available_from);

CREATE TABLE operator_slots (                         -- operators' and leads' slot calendars (console §8.4)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  person_id uuid NOT NULL REFERENCES people(id),       -- a person of this provider (trigger)
  slot tstzrange NOT NULL CHECK (NOT isempty(slot) AND NOT lower_inf(slot) AND NOT upper_inf(slot)),
  capacity_points int NOT NULL DEFAULT 8 CHECK (capacity_points >= 0),
  state text NOT NULL DEFAULT 'open' CHECK (state IN ('open','held','booked','blocked')),
  source text NOT NULL DEFAULT 'calendar' CHECK (source IN ('calendar','manual','leave')),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  EXCLUDE USING gist (person_id WITH =, slot WITH &&));
CREATE INDEX operator_slots_free_idx ON operator_slots (provider_id, lower(slot)) WHERE state = 'open';

CREATE TABLE operator_certifications (                -- per agent, not per team; operator and agent of one provider
  provider_id uuid NOT NULL REFERENCES providers(id),
  person_id uuid NOT NULL REFERENCES people(id),
  agent_profile_id uuid NOT NULL REFERENCES agent_profiles(id),
  certified_at timestamptz NOT NULL, certified_by uuid NOT NULL REFERENCES users(id),
  evidence jsonb NOT NULL,                             -- {evals_run, supervised_engagement_id} | {seed: …}
  revoked_at timestamptz,
  PRIMARY KEY (person_id, agent_profile_id),
  CHECK (revoked_at IS NULL OR revoked_at >= certified_at));

CREATE TABLE catalog_sync (                           -- push/pull state per target (Ever Now listing push, Ever Works)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  subject_kind text NOT NULL CHECK (subject_kind IN ('agent','person','team')),
  subject_id uuid NOT NULL,                            -- same provider (trigger)
  target text NOT NULL CHECK (target IN ('ever_now','ever_works')),
  ever_now_profile_link_id uuid REFERENCES ever_now_profile_links(id),
  external_id text, external_url text,
  payload_hash bytea, last_synced_at timestamptz,
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','synced','error','disabled')),
  last_error text,
  UNIQUE (subject_kind, subject_id, target),
  CHECK (target <> 'ever_now' OR ever_now_profile_link_id IS NOT NULL OR status IN ('pending','disabled')));

-- The current mirrored listing per subject: newest mirror row by read_at. Every value carries its Ever Now
-- provenance (`source = 'ever_now'`, `source_version`, `read_at`) — the testing-strategy §2.1 rule 10 shape.
-- security_invoker: RLS of the base table applies to the caller (a view owned by the table owner would
-- otherwise bypass it).
CREATE VIEW ever_now_listing_current WITH (security_invoker = true) AS
SELECT DISTINCT ON (m.subject_kind, m.subject_ref)
       m.id AS price_mirror_id, m.profile_link_id, m.provider_id, m.subject_kind, m.subject_ref,
       m.hourly_minor, m.team_billing_mode, m.team_hourly_minor, m.member_rates, m.block_offers, m.trial_slot,
       m.next_slot_at, m.currency, 'ever_now'::text AS source, m.source_version, m.read_at
FROM ever_now_price_mirror m
ORDER BY m.subject_kind, m.subject_ref, m.read_at DESC, m.id;

-- ---------------------------------------------------------------------------------------------------
-- Catalogue lookups used by the guards and the RLS policies below (created after the tables: SQL-language
-- bodies are validated at creation).

-- The provider that owns a catalogue subject ('agent' | 'person' | 'team'), or NULL when it does not exist.
CREATE FUNCTION catalogue_subject_provider(kind text, subject uuid) RETURNS uuid
  LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  p uuid;
BEGIN
  IF kind IN ('agent','agent_profile') THEN
    SELECT provider_id INTO p FROM agent_profiles WHERE id = subject;
  ELSIF kind IN ('person','human') THEN
    SELECT provider_id INTO p FROM people WHERE id = subject;
  ELSIF kind = 'team' THEN
    SELECT provider_id INTO p FROM teams WHERE id = subject;
  ELSE
    RAISE EXCEPTION 'unknown catalogue subject kind %', kind;
  END IF;
  RETURN p;
END $$;

-- Whether a catalogue subject is publicly visible (published, approved by moderation, not archived).
CREATE FUNCTION catalogue_subject_public(kind text, subject uuid) RETURNS boolean
  LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
  SELECT CASE
    WHEN kind IN ('agent','agent_profile') THEN EXISTS (SELECT 1 FROM agent_profiles s WHERE s.id = subject
      AND s.publication = 'published' AND s.moderation = 'approved' AND s.archived_at IS NULL)
    WHEN kind IN ('person','human') THEN EXISTS (SELECT 1 FROM people s WHERE s.id = subject
      AND s.publication = 'published' AND s.moderation = 'approved' AND s.archived_at IS NULL)
    WHEN kind = 'team' THEN EXISTS (SELECT 1 FROM teams s WHERE s.id = subject
      AND s.publication = 'published' AND s.moderation = 'approved' AND s.archived_at IS NULL)
    ELSE false END $$;

-- ---------------------------------------------------------------------------------------------------
-- Triggers: updated_at, tr locales, same-provider guards, mirrored attributes

CREATE TRIGGER t_upd BEFORE UPDATE ON people FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON agent_profiles FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON teams FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON ever_now_profile_links FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON availability FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON operator_slots FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_tr BEFORE INSERT OR UPDATE ON people FOR EACH ROW EXECUTE FUNCTION check_tr_locales();
CREATE TRIGGER t_tr BEFORE INSERT OR UPDATE ON catalog_categories FOR EACH ROW EXECUTE FUNCTION check_tr_locales();
CREATE TRIGGER t_tr BEFORE INSERT OR UPDATE ON agent_profiles FOR EACH ROW EXECUTE FUNCTION check_tr_locales();
CREATE TRIGGER t_tr BEFORE INSERT OR UPDATE ON teams FOR EACH ROW EXECUTE FUNCTION check_tr_locales();

-- people.is_operator ⇒ a live provider_members row of the same provider with role 'operator' (checked at commit).
CREATE FUNCTION people_operator_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.is_operator AND NOT EXISTS (
       SELECT 1 FROM provider_members m
       WHERE m.person_id = NEW.id AND m.provider_id = NEW.provider_id AND m.role = 'operator'
         AND m.archived_at IS NULL) THEN
    RAISE EXCEPTION 'person % is marked is_operator but has no live operator membership in provider %',
      NEW.slug, NEW.provider_id;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER t_operator_guard AFTER INSERT OR UPDATE OF is_operator, provider_id ON people
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION people_operator_guard();

-- A provider member's person is a person of that provider.
CREATE FUNCTION provider_members_person_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.person_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.person_id),
                                 'person ' || NEW.person_id);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_person_guard BEFORE INSERT OR UPDATE OF person_id, provider_id ON provider_members
  FOR EACH ROW EXECUTE FUNCTION provider_members_person_guard();

CREATE FUNCTION agent_profiles_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.default_operator_person_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.default_operator_person_id),
                                 'default operator ' || NEW.default_operator_person_id);
  END IF;
  IF NEW.derived_from_person_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.derived_from_person_id),
                                 'derived-from person ' || NEW.derived_from_person_id);
  END IF;
  IF NEW.current_release_id IS NOT NULL AND NOT EXISTS (
       SELECT 1 FROM agent_releases r WHERE r.id = NEW.current_release_id AND r.agent_profile_id = NEW.id) THEN
    RAISE EXCEPTION 'current release % is not a release of agent %', NEW.current_release_id, NEW.slug;
  END IF;
  IF TG_OP = 'UPDATE' AND NEW.provider_id IS DISTINCT FROM OLD.provider_id THEN
    RAISE EXCEPTION 'an agent never changes provider (D10)';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON agent_profiles
  FOR EACH ROW EXECUTE FUNCTION agent_profiles_guard();

CREATE FUNCTION agent_releases_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    NEW.provider_id := coalesce(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id));
  END IF;
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id),
                               'agent ' || NEW.agent_profile_id);
  IF TG_OP = 'UPDATE' AND (NEW.agent_profile_id, NEW.version, NEW.git_tag, NEW.git_sha, NEW.manifest, NEW.eval_report,
                           NEW.base_image, NEW.released_at)
       IS DISTINCT FROM (OLD.agent_profile_id, OLD.version, OLD.git_tag, OLD.git_sha, OLD.manifest, OLD.eval_report,
                         OLD.base_image, OLD.released_at) THEN
    RAISE EXCEPTION 'a release is immutable; only its status (available / deprecated / blocked) may change';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON agent_releases
  FOR EACH ROW EXECUTE FUNCTION agent_releases_guard();
CREATE TRIGGER agent_releases_no_delete BEFORE DELETE ON agent_releases FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

-- teams: the lead is a person of the provider; billing_mode follows the newest mirrored listing once one exists.
CREATE FUNCTION teams_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  mirrored team_billing_mode;
BEGIN
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.lead_operator_person_id),
                               'team lead ' || NEW.lead_operator_person_id);
  IF TG_OP = 'UPDATE' AND NEW.provider_id IS DISTINCT FROM OLD.provider_id THEN
    RAISE EXCEPTION 'a team never changes provider (Q-T3)';
  END IF;
  SELECT m.team_billing_mode INTO mirrored FROM ever_now_price_mirror m
   WHERE m.subject_kind = 'team' AND m.subject_ref = NEW.id AND m.team_billing_mode IS NOT NULL
   ORDER BY m.read_at DESC, m.id LIMIT 1;
  IF mirrored IS NOT NULL AND NEW.billing_mode IS DISTINCT FROM mirrored THEN
    RAISE EXCEPTION 'team % billing_mode is mirrored from Ever Now (%): change it in Ever Now, not in Ever Ops (Q-T2)',
      NEW.slug, mirrored;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON teams FOR EACH ROW EXECUTE FUNCTION teams_guard();

CREATE FUNCTION team_members_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  team_provider uuid := catalogue_subject_provider('team', NEW.team_id);
BEGIN
  IF TG_OP = 'INSERT' THEN
    NEW.provider_id := coalesce(NEW.provider_id, team_provider);
    IF NEW.member_kind = 'agent' AND NEW.managed IS NULL THEN
      SELECT managed INTO NEW.managed FROM agent_profiles WHERE id = NEW.agent_profile_id;
    END IF;
  END IF;
  PERFORM assert_same_provider(NEW.provider_id, team_provider, 'team ' || NEW.team_id);
  IF NEW.person_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.person_id),
                                 'member person ' || NEW.person_id);
  END IF;
  IF NEW.agent_profile_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id),
                                 'member agent ' || NEW.agent_profile_id);
  END IF;
  IF NEW.operator_person_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.operator_person_id),
                                 'operator ' || NEW.operator_person_id);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON team_members FOR EACH ROW EXECUTE FUNCTION team_members_guard();
CREATE TRIGGER team_members_no_delete BEFORE DELETE ON team_members FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

-- Rows that name a catalogue subject: provider_id is the subject's provider (filled on insert when omitted).
CREATE FUNCTION catalogue_subject_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  owner uuid := catalogue_subject_provider(NEW.subject_kind, NEW.subject_id);
BEGIN
  IF TG_OP = 'INSERT' THEN
    NEW.provider_id := coalesce(NEW.provider_id, owner);
  END IF;
  PERFORM assert_same_provider(NEW.provider_id, owner, NEW.subject_kind || ' ' || NEW.subject_id);
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON profile_technologies FOR EACH ROW EXECUTE FUNCTION catalogue_subject_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON ever_now_profile_links FOR EACH ROW EXECUTE FUNCTION catalogue_subject_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON availability FOR EACH ROW EXECUTE FUNCTION catalogue_subject_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON catalog_sync FOR EACH ROW EXECUTE FUNCTION catalogue_subject_guard();
CREATE TRIGGER ever_now_profile_links_no_delete BEFORE DELETE ON ever_now_profile_links
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();   -- a link is never deleted: closing pauses/closes the account

CREATE FUNCTION catalog_sync_link_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.ever_now_profile_link_id IS NOT NULL AND NOT EXISTS (
       SELECT 1 FROM ever_now_profile_links l WHERE l.id = NEW.ever_now_profile_link_id
         AND l.subject_kind = NEW.subject_kind AND l.subject_id = NEW.subject_id) THEN
    RAISE EXCEPTION 'catalog_sync row names profile link % of another subject', NEW.ever_now_profile_link_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_link_guard BEFORE INSERT OR UPDATE ON catalog_sync FOR EACH ROW EXECUTE FUNCTION catalog_sync_link_guard();

CREATE FUNCTION operator_slots_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.person_id),
                               'person ' || NEW.person_id);
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON operator_slots FOR EACH ROW EXECUTE FUNCTION operator_slots_guard();

CREATE FUNCTION operator_certifications_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.person_id),
                               'operator ' || NEW.person_id);
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id),
                               'agent ' || NEW.agent_profile_id);
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON operator_certifications
  FOR EACH ROW EXECUTE FUNCTION operator_certifications_guard();
CREATE TRIGGER operator_certifications_no_delete BEFORE DELETE ON operator_certifications
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();   -- revoke with revoked_at

-- The mirror: provider and subject are the link's; a team mode in the mirror becomes teams.billing_mode.
CREATE FUNCTION price_mirror_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  l ever_now_profile_links%ROWTYPE;
BEGIN
  SELECT * INTO l FROM ever_now_profile_links WHERE id = NEW.profile_link_id;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'profile link % does not exist', NEW.profile_link_id;
  END IF;
  NEW.provider_id := coalesce(NEW.provider_id, l.provider_id);
  PERFORM assert_same_provider(NEW.provider_id, l.provider_id, 'profile link ' || l.id);
  IF NEW.subject_ref IS DISTINCT FROM l.subject_id
     OR NEW.subject_kind::text IS DISTINCT FROM (CASE l.subject_kind WHEN 'agent' THEN 'agent_profile'
                                                                     ELSE l.subject_kind END) THEN
    RAISE EXCEPTION 'mirror row names subject % %, but link % is for % %',
      NEW.subject_kind, NEW.subject_ref, l.id, l.subject_kind, l.subject_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT ON ever_now_price_mirror FOR EACH ROW EXECUTE FUNCTION price_mirror_guard();

CREATE FUNCTION price_mirror_sync_team() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.subject_kind = 'team' AND NEW.team_billing_mode IS NOT NULL
     AND NOT EXISTS (SELECT 1 FROM ever_now_price_mirror m
                     WHERE m.subject_kind = 'team' AND m.subject_ref = NEW.subject_ref AND m.id <> NEW.id
                       AND m.team_billing_mode IS NOT NULL
                       AND (m.read_at, m.id) > (NEW.read_at, NEW.id)) THEN
    UPDATE teams SET billing_mode = NEW.team_billing_mode
     WHERE id = NEW.subject_ref AND billing_mode IS DISTINCT FROM NEW.team_billing_mode;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER t_sync_team AFTER INSERT ON ever_now_price_mirror FOR EACH ROW EXECUTE FUNCTION price_mirror_sync_team();

-- Composition guard, checked before "List on Ever Now" (not on every write): the problems that keep a team from
-- being publishable; an empty array means publishable. No price floor; rates are Ever Now's.
CREATE FUNCTION teams_publishable(team uuid) RETURNS text[]
  LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  t teams%ROWTYPE;
  problems text[] := '{}';
  m record;
BEGIN
  SELECT * INTO t FROM teams WHERE id = team;
  IF NOT FOUND THEN
    RETURN ARRAY['team does not exist'];
  END IF;
  IF NOT EXISTS (SELECT 1 FROM team_members WHERE team_id = team AND upper_inf(active_during)) THEN
    problems := problems || 'the team has no current member'::text;
  END IF;
  IF EXISTS (SELECT 1 FROM team_members WHERE team_id = team AND upper_inf(active_during) AND member_kind = 'human') THEN
    IF (SELECT count(*) FROM team_members WHERE team_id = team AND upper_inf(active_during)
          AND member_kind = 'human' AND role = 'lead') <> 1 THEN
      problems := problems || 'a team with humans needs exactly one human member with role lead'::text;
    ELSIF NOT EXISTS (SELECT 1 FROM team_members WHERE team_id = team AND upper_inf(active_during)
          AND member_kind = 'human' AND role = 'lead' AND person_id = t.lead_operator_person_id) THEN
      problems := problems || 'the lead member is not the team''s lead_operator_person_id'::text;
    END IF;
  END IF;
  FOR m IN SELECT tm.*, a.slug AS agent_slug, a.current_release_id
             FROM team_members tm JOIN agent_profiles a ON a.id = tm.agent_profile_id
            WHERE tm.team_id = team AND upper_inf(tm.active_during) LOOP
    IF m.current_release_id IS NULL OR NOT EXISTS (
         SELECT 1 FROM agent_releases r WHERE r.id = m.current_release_id AND r.status = 'available') THEN
      problems := problems || format('agent %s has no available current release', m.agent_slug);
    END IF;
    IF m.managed AND NOT EXISTS (
         SELECT 1 FROM operator_certifications c WHERE c.person_id = m.operator_person_id
           AND c.agent_profile_id = m.agent_profile_id AND c.revoked_at IS NULL) THEN
      problems := problems || format('the operator of agent %s holds no live certification for it', m.agent_slug);
    END IF;
    IF NOT m.managed AND m.unmanaged_accepted_at IS NULL THEN
      problems := problems || format('automated agent %s lacks the provider''s acceptance', m.agent_slug);
    END IF;
  END LOOP;
  RETURN problems;
END $$;

-- ---------------------------------------------------------------------------------------------------
-- Row-level security (data-model §3.4 shapes, §8 column) and grants for ever_ops_app.

-- (d) catalogue tables with their own publication / moderation columns
ALTER TABLE people ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON people FOR SELECT TO ever_ops_app
  USING ((publication = 'published' AND moderation = 'approved' AND archived_at IS NULL)
         OR provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_write ON people FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON people FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE agent_profiles ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON agent_profiles FOR SELECT TO ever_ops_app
  USING ((publication = 'published' AND moderation = 'approved' AND archived_at IS NULL)
         OR provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_write ON agent_profiles FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON agent_profiles FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE teams ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON teams FOR SELECT TO ever_ops_app
  USING ((publication = 'published' AND moderation = 'approved' AND archived_at IS NULL)
         OR provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_write ON teams FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON teams FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

-- (d) catalogue children: readable through their published parent, written by the owning provider
ALTER TABLE agent_releases ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON agent_releases FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()) OR catalogue_subject_public('agent', agent_profile_id));
CREATE POLICY catalogue_write ON agent_releases FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON agent_releases FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE team_members ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON team_members FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()) OR catalogue_subject_public('team', team_id));
CREATE POLICY catalogue_write ON team_members FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON team_members FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE profile_technologies ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON profile_technologies FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()) OR catalogue_subject_public(subject_kind, subject_id));
CREATE POLICY catalogue_write ON profile_technologies FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON profile_technologies FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE availability ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON availability FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()) OR catalogue_subject_public(subject_kind, subject_id));
CREATE POLICY catalogue_write ON availability FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON availability FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE ever_now_profile_links ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON ever_now_profile_links FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()) OR catalogue_subject_public(subject_kind, subject_id));
CREATE POLICY catalogue_write ON ever_now_profile_links FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON ever_now_profile_links FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

-- the mirror: read through the published subject; no app write at all (written only by the Ever Now sync, worker)
ALTER TABLE ever_now_price_mirror ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON ever_now_price_mirror FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())
         OR catalogue_subject_public(CASE subject_kind WHEN 'agent_profile' THEN 'agent' ELSE subject_kind::text END,
                                     subject_ref));

-- (c) provider tables
ALTER TABLE operator_slots ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON operator_slots FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE operator_certifications ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON operator_certifications FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE catalog_sync ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON catalog_sync FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

GRANT SELECT, INSERT, UPDATE ON people, agent_profiles, agent_releases, teams, team_members, profile_technologies,
  availability, ever_now_profile_links, operator_slots, operator_certifications TO ever_ops_app;
GRANT SELECT ON catalog_categories, ever_now_price_mirror, catalog_sync, ever_now_listing_current TO ever_ops_app;
GRANT SELECT ON ever_now_listing_current TO ever_ops_worker, ever_ops_ro;
GRANT EXECUTE ON FUNCTION teams_publishable(uuid) TO ever_ops_app, ever_ops_worker;
