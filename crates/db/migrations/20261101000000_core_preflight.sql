-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #1 (data-model §7): preflight.
--
-- Extensions come from the ever-ops-pg cluster's init SQL when hosted (data-model D2); on a
-- self-hosted Postgres the database owner may create them itself (D12; both are trusted
-- extensions). Either way this migration refuses to continue when one is missing, and when the
-- four Ever Ops roles (deployment-spec §2.1) do not exist yet.
DO $$
DECLARE
  r text;
BEGIN
  BEGIN
    CREATE EXTENSION IF NOT EXISTS citext;
    CREATE EXTENSION IF NOT EXISTS btree_gist;
  EXCEPTION WHEN insufficient_privilege THEN
    NULL;  -- hosted: the cluster created them; asserted below
  END;
  IF NOT EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'citext') THEN
    RAISE EXCEPTION 'extension citext is missing (ever-ops-pg init SQL, data-model D2)';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'btree_gist') THEN
    RAISE EXCEPTION 'extension btree_gist is missing (ever-ops-pg init SQL, data-model D2)';
  END IF;
  FOREACH r IN ARRAY ARRAY['ever_ops_app', 'ever_ops_worker', 'ever_ops_ro'] LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN
      RAISE EXCEPTION 'database role % is missing: create the four Ever Ops roles first (deployment-spec §2.1; deploy/selfhost/initdb)', r;
    END IF;
  END LOOP;
END $$;

-- Every mutable table: updated_at maintained by this trigger function (data-model §1).
CREATE FUNCTION set_updated_at() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.updated_at := now();
  RETURN NEW;
END $$;

-- Append-only tables refuse UPDATE / DELETE (data-model D6).
CREATE FUNCTION refuse_mutation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION '% is append-only: % refused', TG_TABLE_NAME, TG_OP;
END $$;
