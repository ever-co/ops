-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #18 (data-model §7): row-level security and grants for the identity and
-- tenancy tables of migration #7, per the data-model §3.4 template and the §8 "RLS" column.
-- Later table groups add their own policies in their own migrations (migrations are immutable).
--
-- Roles: ever_ops_owner owns everything and runs migrations; ever_ops_app (api, instance,
-- hooks) is the only role RLS applies to; ever_ops_worker (worker, CLI, the API's auth lookups)
-- and ever_ops_ro (reporting) carry BYPASSRLS. No role gets DELETE: no hard deletes (D6).

-- (a) customer tables
ALTER TABLE organizations ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON organizations FOR ALL TO ever_ops_app
  USING (id = ANY (app_org_ids())) WITH CHECK (id = ANY (app_org_ids()));

ALTER TABLE memberships ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON memberships FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids())) WITH CHECK (org_id = ANY (app_org_ids()));

ALTER TABLE invitations ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON invitations FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids())) WITH CHECK (org_id = ANY (app_org_ids()));

ALTER TABLE billing_profiles ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON billing_profiles FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids())) WITH CHECK (org_id = ANY (app_org_ids()));

-- (c) provider tables
ALTER TABLE provider_members ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON provider_members FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE provider_invitations ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON provider_invitations FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

-- providers: catalogue-style on id — active rows readable by all (the public ProviderCard), the
-- own row updatable by its members; no INSERT policy (providers are created by staff onboarding).
ALTER TABLE providers ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON providers FOR SELECT TO ever_ops_app
  USING ((status = 'active' AND archived_at IS NULL) OR id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON providers FOR UPDATE TO ever_ops_app
  USING (id = ANY (app_provider_ids())) WITH CHECK (id = ANY (app_provider_ids()));

-- api_keys: customer or provider, by which key is set; staff keys (neither) are invisible to the app.
ALTER TABLE api_keys ENABLE ROW LEVEL SECURITY;
CREATE POLICY key_isolation ON api_keys FOR ALL TO ever_ops_app
  USING ((org_id IS NOT NULL AND org_id = ANY (app_org_ids()))
         OR (provider_id IS NOT NULL AND provider_id = ANY (app_provider_ids())))
  WITH CHECK ((org_id IS NOT NULL AND org_id = ANY (app_org_ids()))
              OR (provider_id IS NOT NULL AND provider_id = ANY (app_provider_ids())));

-- Grants. The app role reads users / identities (display names) but never touches the auth
-- tables (sessions, login tokens, TOTP, recovery codes, staff scopes): the API resolves sessions
-- through its ever_ops_worker pool (deployment-spec §2: "4 staff-route connections as ever_ops_worker").
GRANT USAGE ON SCHEMA public TO ever_ops_app, ever_ops_worker, ever_ops_ro;
GRANT SELECT, INSERT, UPDATE ON organizations, memberships, invitations, billing_profiles,
  provider_members, provider_invitations, api_keys TO ever_ops_app;
GRANT SELECT, UPDATE ON providers TO ever_ops_app;
GRANT SELECT ON users, identities TO ever_ops_app;

GRANT SELECT, INSERT, UPDATE ON ALL TABLES IN SCHEMA public TO ever_ops_worker;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO ever_ops_ro;

-- Tables created by later migrations (run by the same owner) get the worker / reporting grants by
-- default; the app role is always granted table by table, next to that table's policy.
ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT SELECT, INSERT, UPDATE ON TABLES TO ever_ops_worker;
ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT SELECT ON TABLES TO ever_ops_ro;
