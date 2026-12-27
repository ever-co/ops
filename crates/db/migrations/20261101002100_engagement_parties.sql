-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): what the two parties of an engagement may read about each other.
--
-- RLS keeps `organizations` private to their members and the catalogue to published rows or the own provider. So a
-- provider cannot read its customer's org row, and a customer cannot read an unpublished team or agent of its
-- provider (a staff-created direct engagement, a team_only agent). The engagement and instance DTOs need exactly these
-- names, nothing else: each function answers them only to a PARTY of the engagement / instance — its org or its
-- provider in the caller's scope (`app_org_ids()` / `app_provider_ids()`) — and no row to anyone else (staff read on
-- the system pool with their own joins). Parameters are referenced positionally (`$1`), so no column can shadow them.

CREATE FUNCTION engagement_parties(engagement uuid)
  RETURNS TABLE (org_slug text, org_name text, provider_slug text, provider_name text, team_slug text, team_name text)
  LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
  SELECT o.slug::text, o.name, p.slug::text, p.display_name, t.slug::text, t.name
  FROM engagements e
  JOIN organizations o ON o.id = e.org_id
  JOIN providers p ON p.id = e.provider_id
  LEFT JOIN teams t ON t.id = e.team_id
  WHERE e.id = $1
    AND (e.org_id = ANY (app_org_ids()) OR e.provider_id = ANY (app_provider_ids())) $$;

CREATE FUNCTION instance_agent(instance uuid)
  RETURNS TABLE (agent_slug text, agent_name text, release_version text)
  LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
  SELECT a.slug::text, a.name, r.version::text
  FROM agent_instances i
  JOIN agent_profiles a ON a.id = i.agent_profile_id
  JOIN agent_releases r ON r.id = i.release_id
  WHERE i.id = $1
    AND (i.org_id = ANY (app_org_ids()) OR i.provider_id = ANY (app_provider_ids())) $$;

REVOKE ALL ON FUNCTION engagement_parties(uuid), instance_agent(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION engagement_parties(uuid), instance_agent(uuid) TO ever_ops_app, ever_ops_worker, ever_ops_ro;
