-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): unconfirmed provider applications whose
-- confirmation link expired are purged. They never reached the staff desk (staff list confirmed applications
-- only) and hold contact PII nobody needs; the 12-month anonymisation of closed applications is a separate rule.
--
-- The worker calls this definer function and gets no DELETE on the table: it can remove exactly these rows.
-- A row stays at least one day after it was filed, so the per-IP daily limit (5 per day) keeps counting it.

CREATE FUNCTION purge_unconfirmed_provider_applications() RETURNS bigint
  LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
  WITH gone AS (
    DELETE FROM provider_applications
     WHERE status = 'new' AND email_verified_at IS NULL AND provider_id IS NULL
       AND verify_expires_at IS NOT NULL AND verify_expires_at < now()
       AND created_at < now() - interval '1 day'
     RETURNING 1)
  SELECT count(*) FROM gone
$$;
REVOKE ALL ON FUNCTION purge_unconfirmed_provider_applications() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION purge_unconfirmed_provider_applications() TO ever_ops_worker;
