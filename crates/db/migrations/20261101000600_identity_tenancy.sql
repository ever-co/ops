-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #7 (data-model §7): identity and tenancy, data-model §4.1.
--
-- Tenancy is in the first migration set (architecture §12 P8): customer organizations (demand side,
-- `org_id`) and providers (supply side, `provider_id`). Row-level security for these tables is
-- migration #18 (`…_rls.sql`). FKs that point at later tables (people, media, applications) are
-- added by the migrations that create those tables.

CREATE TABLE users (                                  -- one row per person who signs in to ops-app.ever.co or ops-admin.ever.co
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  rauthy_sub text UNIQUE,                               -- auth.ever.co subject (cache of identities, maintained by trigger)
  ever_id_sub text UNIQUE,                            -- Ever ID subject (cache of identities, maintained by trigger)
  email citext NOT NULL UNIQUE,
  display_name text NOT NULL,
  locale locale_code NOT NULL DEFAULT 'en',
  person_id uuid,                                     -- FK added with the catalogue (§4.2): staff users are people
  last_login_at timestamptz, archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE identities (                             -- Rauthy primary, Ever ID federated, magic link
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id uuid NOT NULL REFERENCES users(id),
  issuer identity_issuer NOT NULL,                     -- 'rauthy' (auth.ever.co or a self-host OIDC issuer) | 'ever_id' | 'magic_link'
  issuer_url text NOT NULL,                            -- exact iss claim; 'magic-link' for the magic link
  subject text NOT NULL,                               -- OIDC sub; for magic_link the lower-cased verified e-mail
  email_at_link citext NOT NULL, email_verified boolean NOT NULL,
  federated_via text,                                  -- 'auth.ever.co' when Ever ID arrives federated through Rauthy
  is_primary boolean NOT NULL DEFAULT false,
  linked_at timestamptz NOT NULL DEFAULT now(), linked_by text NOT NULL DEFAULT 'self',   -- 'self' | 'email_match' | 'staff:<uuid>'
  last_used_at timestamptz, revoked_at timestamptz,
  UNIQUE (issuer_url, subject));
CREATE UNIQUE INDEX identities_one_primary ON identities (user_id) WHERE is_primary AND revoked_at IS NULL;
CREATE INDEX identities_user_idx ON identities (user_id) WHERE revoked_at IS NULL;

CREATE TABLE organizations (                          -- customers (demand side); 'internal' = a provider's own dogfooding org
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9][a-z0-9-]{1,62}$'),
  name text NOT NULL,
  kind text NOT NULL DEFAULT 'client' CHECK (kind IN ('client','internal')),
  internal_of_provider_id uuid,                       -- FK providers (below); set only for kind 'internal'
  status text NOT NULL DEFAULT 'active' CHECK (status IN ('pending_claim','active','suspended')),
  created_via text NOT NULL DEFAULT 'direct'
    CHECK (created_via IN ('direct','agency_handoff','ever_now_activation','ever_works','staff')),
  ever_now_buyer_handle citext UNIQUE,
  ever_id_org_id text UNIQUE, rauthy_org_id text UNIQUE,
  website text, email_domain citext,
  everworks_workspace_id text UNIQUE,
  credit_hold boolean NOT NULL DEFAULT false,
  require_mfa boolean NOT NULL DEFAULT false,
  allow_magic_link boolean NOT NULL DEFAULT true,
  invite_domains citext[] NOT NULL DEFAULT '{}',
  email_domain_verified_at timestamptz,               -- identity linking by e-mail is automatic only then
  export_age_recipient text,                          -- the customer's age public key for workspace exports
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((kind = 'internal') = (internal_of_provider_id IS NOT NULL)));

CREATE TABLE providers (                              -- supply-side tenants: agencies that list and operate
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9][a-z0-9-]{1,62}$'),
  display_name text NOT NULL,                         -- shown as "operated by <display_name>"
  legal_name text NOT NULL, country char(2) NOT NULL, vat_id text,
  kind text NOT NULL DEFAULT 'agency' CHECK (kind IN ('agency','internal')),   -- internal = catalogue auto-approval only; same fees for all
  status provider_status NOT NULL DEFAULT 'onboarding',
  application_id uuid,                                -- FK provider_applications (§4.13), added with that table
  website_url text NOT NULL,
  site_origins text[] NOT NULL DEFAULT '{}',
  github_org text,
  logo_media_id uuid, logo_dark_media_id uuid,        -- FK media_assets (§4.11), added with that table
  support_email citext NOT NULL, billing_email citext NOT NULL,
  ever_now_workspace_ref text UNIQUE,                 -- the provider's Ever Now seller workspace
  ever_now_credentials_ref text,                      -- OpenBao path of the workspace API key; never the key itself
  ever_now_webhook_id text,
  ever_now_webhook_secret_ref text,                   -- a path in the secret store; never the key itself
  operator_totp_required boolean NOT NULL DEFAULT true,
  ever_now_payee text NOT NULL DEFAULT 'ever_ops'
    CHECK (ever_now_payee IN ('ever_ops','workspace_owner')),
  onboarding_source text NOT NULL DEFAULT 'application'
    CHECK (onboarding_source IN ('application','staff_invite','seed','self_host')),
  integrates_via text NOT NULL DEFAULT 'ever_now_and_direct'
    CHECK (integrates_via IN ('ever_now_only','direct_only','ever_now_and_direct')),
  everworks_publisher_id text UNIQUE,
  handoff_key_ref text,
  agreement_version text, agreement_accepted_at timestamptz, agreement_accepted_by uuid,
  tr jsonb NOT NULL,                                  -- {en:{tagline, about}} for "operated by" cards
  onboarded_at timestamptz, suspended_at timestamptz, suspension_reason text,
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
ALTER TABLE organizations ADD CONSTRAINT organizations_internal_provider_fk
  FOREIGN KEY (internal_of_provider_id) REFERENCES providers(id);

CREATE TABLE provider_members (                       -- provider staff; a user may hold several roles in one provider
  provider_id uuid NOT NULL REFERENCES providers(id),
  user_id uuid NOT NULL REFERENCES users(id),
  role provider_role NOT NULL,
  person_id uuid,                                     -- FK people (§4.2), added with the catalogue
  supervised boolean NOT NULL DEFAULT false,          -- operators in training (a flag, not a fifth role)
  invited_by uuid REFERENCES users(id),
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (provider_id, user_id, role));
CREATE INDEX provider_members_user_idx ON provider_members (user_id) WHERE archived_at IS NULL;

CREATE TABLE provider_invitations (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  email citext NOT NULL, role provider_role NOT NULL,
  token_sha256 bytea NOT NULL UNIQUE, expires_at timestamptz NOT NULL,
  accepted_at timestamptz, invited_by uuid NOT NULL REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE memberships (
  org_id uuid NOT NULL REFERENCES organizations(id),
  user_id uuid NOT NULL REFERENCES users(id),
  role role NOT NULL,
  invited_by uuid REFERENCES users(id),
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (org_id, user_id));
CREATE INDEX memberships_user_idx ON memberships (user_id) WHERE archived_at IS NULL;

CREATE TABLE invitations (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  email citext NOT NULL, role role NOT NULL CHECK (role <> 'staff'),
  token_sha256 bytea NOT NULL UNIQUE, expires_at timestamptz NOT NULL,
  accepted_at timestamptz, invited_by uuid NOT NULL REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE auth_sessions (                          -- login sessions, per origin
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id uuid NOT NULL REFERENCES users(id),
  token_sha256 bytea NOT NULL UNIQUE,
  origin text NOT NULL CHECK (origin IN ('web','admin')),
  issuer text NOT NULL CHECK (issuer IN ('rauthy','ever_id','magic_link')),
  identity_id uuid REFERENCES identities(id),
  amr text[] NOT NULL DEFAULT '{}', auth_time timestamptz NOT NULL,
  factor_presented_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), expires_at timestamptz NOT NULL,
  last_seen_at timestamptz, revoked_at timestamptz, user_agent text, ip inet);
CREATE INDEX auth_sessions_user_idx ON auth_sessions (user_id) WHERE revoked_at IS NULL;

CREATE TABLE login_tokens (                           -- the magic link (hash only; the raw token exists only in the e-mail)
  token_sha256 bytea PRIMARY KEY, email citext NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), expires_at timestamptz NOT NULL, used_at timestamptz);
CREATE INDEX login_tokens_email_idx ON login_tokens (email, created_at);

CREATE TABLE api_keys (                               -- customer- OR provider-scoped (staff keys have neither)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid REFERENCES organizations(id),
  provider_id uuid REFERENCES providers(id),
  created_by uuid NOT NULL REFERENCES users(id),
  name text NOT NULL, prefix text NOT NULL,
  key_sha256 bytea NOT NULL UNIQUE,
  scopes text[] NOT NULL CHECK (cardinality(scopes) > 0),
  allowed_ips cidr[],
  last_used_at timestamptz, expires_at timestamptz, revoked_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(org_id, provider_id) = 1
         OR (num_nonnulls(org_id, provider_id) = 0 AND prefix LIKE 'ops\_staff\_%')));

CREATE TABLE staff_scope_grants (                     -- Ever Ops staff only; closed vocabulary (api-spec §1.3.1)
  user_id uuid NOT NULL REFERENCES users(id),
  scope text NOT NULL CHECK (scope IN (
    'platform.providers.read','platform.providers.write','platform.catalog.write','platform.catalog.moderate',
    'platform.engagements.write','platform.engagements.suspend','platform.clients.read','platform.clients.write',
    'platform.clients.support_view','platform.billing.read','platform.billing.adjust','platform.billing.refund',
    'platform.payouts.run','platform.operators.manage','platform.provisioning.run','platform.provisioning.destroy',
    'platform.console.operate','platform.instances.attach','platform.incidents.manage','platform.sync.run',
    'platform.queue.manage','platform.import.run','platform.legal.publish','platform.settings.write',
    'platform.flags.write','platform.reports.read','platform.audit.read','platform.scope.grant',
    'platform.read_all','platform.kill_switch','platform.act_on_behalf')),
  granted_by uuid NOT NULL REFERENCES users(id),
  reason text NOT NULL,
  granted_at timestamptz NOT NULL DEFAULT now(), revoked_at timestamptz, revoked_by uuid REFERENCES users(id),
  PRIMARY KEY (user_id, scope, granted_at));
CREATE UNIQUE INDEX staff_scope_live_key ON staff_scope_grants (user_id, scope) WHERE revoked_at IS NULL;

CREATE TABLE user_totp (                              -- XChaCha20-Poly1305 seed under EVER_OPS_TOTP_KEY
  user_id uuid PRIMARY KEY REFERENCES users(id),
  seed_ciphertext bytea NOT NULL, nonce bytea NOT NULL,
  last_accepted_step bigint, enrolled_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE user_recovery_codes (
  user_id uuid NOT NULL REFERENCES users(id), code_sha256 bytea NOT NULL,
  used_at timestamptz, PRIMARY KEY (user_id, code_sha256));

CREATE TABLE billing_profiles (                       -- statement day / recipients only; no payment data (Ever Now holds it)
  org_id uuid PRIMARY KEY REFERENCES organizations(id),
  statement_name text NOT NULL,
  statement_emails citext[] NOT NULL DEFAULT '{}',
  billing_tz text NOT NULL DEFAULT 'UTC',
  billing_tz_pending text, billing_tz_effective_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());

-- updated_at triggers (data-model §1) and the tr check on providers.
CREATE TRIGGER t_upd BEFORE UPDATE ON users FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON organizations FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON providers FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON provider_members FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON memberships FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON billing_profiles FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_tr BEFORE INSERT OR UPDATE ON providers FOR EACH ROW EXECUTE FUNCTION check_tr_locales();

-- users.rauthy_sub / users.ever_id_sub are read-only caches of identities (data-model §4.1).
CREATE FUNCTION identities_sync_user_subs() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.issuer = 'rauthy' THEN
    UPDATE users SET rauthy_sub = CASE WHEN NEW.revoked_at IS NULL THEN NEW.subject END WHERE id = NEW.user_id;
  ELSIF NEW.issuer = 'ever_id' THEN
    UPDATE users SET ever_id_sub = CASE WHEN NEW.revoked_at IS NULL THEN NEW.subject END WHERE id = NEW.user_id;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER t_sync_subs AFTER INSERT OR UPDATE ON identities
  FOR EACH ROW EXECUTE FUNCTION identities_sync_user_subs();

-- At least one live provider_owner per active provider (deferred: checked at commit).
CREATE FUNCTION provider_members_owner_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  pid uuid := COALESCE(NEW.provider_id, OLD.provider_id);
BEGIN
  IF EXISTS (SELECT 1 FROM providers p WHERE p.id = pid AND p.status = 'active' AND p.archived_at IS NULL)
     AND NOT EXISTS (SELECT 1 FROM provider_members m
                     WHERE m.provider_id = pid AND m.role = 'provider_owner' AND m.archived_at IS NULL) THEN
    RAISE EXCEPTION 'provider % must keep at least one live provider_owner', pid;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER t_owner_guard AFTER INSERT OR UPDATE ON provider_members
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION provider_members_owner_guard();

-- At least one live owner per active client org (deferred: checked at commit).
CREATE FUNCTION memberships_owner_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  org uuid := COALESCE(NEW.org_id, OLD.org_id);
BEGIN
  IF EXISTS (SELECT 1 FROM organizations o
             WHERE o.id = org AND o.kind = 'client' AND o.status = 'active' AND o.archived_at IS NULL)
     AND NOT EXISTS (SELECT 1 FROM memberships m
                     WHERE m.org_id = org AND m.role = 'owner' AND m.archived_at IS NULL) THEN
    RAISE EXCEPTION 'organization % must keep at least one live owner', org;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER t_owner_guard AFTER INSERT OR UPDATE ON memberships
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION memberships_owner_guard();

-- The tenant keys of the current transaction (data-model §3.4; set by the API with SET LOCAL).
CREATE FUNCTION app_org_ids() RETURNS uuid[] LANGUAGE sql STABLE AS
  $$ SELECT coalesce(nullif(current_setting('app.org_ids', true), ''), '{}')::uuid[] $$;
CREATE FUNCTION app_provider_ids() RETURNS uuid[] LANGUAGE sql STABLE AS
  $$ SELECT coalesce(nullif(current_setting('app.provider_ids', true), ''), '{}')::uuid[] $$;
