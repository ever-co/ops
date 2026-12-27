-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #3 (data-model §7): the transactional outbox, its per-topic sequence and the job
-- queue (data-model §3.1). Fresh DDL from the data model; no Ever Now code is copied (licence).
--
-- Writers: the API (`ever_ops_app`) appends outbox rows and enqueues jobs in the same transaction as
-- the domain change (billing spec §6.5 rule 1); the worker (`ever_ops_worker`) dispatches and claims.
-- None of these tables carries a tenant key: the app may append but never read them back.

CREATE TABLE ops_outbox (
  id text PRIMARY KEY,                                -- ULID; the consumer's dedupe key
  topic text NOT NULL,
  seq bigint NOT NULL CHECK (seq > 0),
  event_type text NOT NULL,
  data jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  dispatched_at timestamptz,
  UNIQUE (topic, seq));
CREATE INDEX ops_outbox_undispatched ON ops_outbox (id) WHERE dispatched_at IS NULL;
CREATE INDEX ops_outbox_topic_seq ON ops_outbox (topic, seq);

CREATE TABLE ops_topic_seq (
  topic text PRIMARY KEY,
  last_seq bigint NOT NULL DEFAULT 0 CHECK (last_seq >= 0));

CREATE TABLE ops_job (
  id bigserial PRIMARY KEY,
  kind text NOT NULL,
  payload jsonb NOT NULL,
  run_at timestamptz,
  claimed_at timestamptz, completed_at timestamptz, parked_at timestamptz,
  attempts int NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  last_error text,
  dedupe_key text,                                    -- Ever One idempotency key for steps that call it (data-model §3.1)
  created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ops_job_claimable ON ops_job (run_at NULLS FIRST, id)
  WHERE claimed_at IS NULL AND completed_at IS NULL AND parked_at IS NULL;
CREATE UNIQUE INDEX ops_job_dedupe_key ON ops_job (dedupe_key)
  WHERE dedupe_key IS NOT NULL AND completed_at IS NULL;

-- An outbox row is immutable once written, except for its dispatch stamp.
CREATE FUNCTION ops_outbox_dispatch_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    RAISE EXCEPTION 'ops_outbox is append-only: DELETE refused';
  END IF;
  IF (NEW.id, NEW.topic, NEW.seq, NEW.event_type, NEW.data, NEW.created_at)
     IS DISTINCT FROM (OLD.id, OLD.topic, OLD.seq, OLD.event_type, OLD.data, OLD.created_at) THEN
    RAISE EXCEPTION 'ops_outbox rows are immutable except dispatched_at';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER ops_outbox_dispatch_only BEFORE UPDATE OR DELETE ON ops_outbox
  FOR EACH ROW EXECUTE FUNCTION ops_outbox_dispatch_only();

-- Grants (data-model §1 roles). The worker and reporting roles get their table grants from migration
-- #18 (GRANT … ON ALL TABLES on a fresh database, its default privileges on one already past #18); the
-- app role is granted table by table. Sequences (bigserial / identity columns) need USAGE for INSERT:
-- every sequence created from here on is usable by the worker; the app gets USAGE where it inserts.
ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT USAGE ON SEQUENCES TO ever_ops_worker;
GRANT INSERT ON ops_outbox TO ever_ops_app;
GRANT SELECT, INSERT, UPDATE ON ops_topic_seq TO ever_ops_app;
GRANT INSERT ON ops_job TO ever_ops_app;
GRANT USAGE ON SEQUENCE ops_job_id_seq TO ever_ops_app, ever_ops_worker;
