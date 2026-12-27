-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #4 (data-model §7): `ops_rail_call` — one row per outbound money call (a provider
-- payout transfer through Stripe Connect; no buyer charges exist in Ever Ops), with the resolution
-- winner guard: the first terminal resolution (from the rail's response, its webhook or the sweep)
-- wins and can never be overwritten. Fresh DDL; Ever Now's rail tables are not copied (licence).
--
-- Infrastructure: written by the worker only (A9), never granted to `ever_ops_app`; `provider_id` is a
-- dimension without a foreign key (like the ledger, infrastructure stays independent of domain tables)
-- and the table is listed in tools/tenancy-exempt.txt for that reason.

CREATE TABLE ops_rail_call (
  id text PRIMARY KEY,                                -- ULID; the idempotency key sent to the rail
  rail rail_kind NOT NULL CHECK (rail IN ('stripe_connect','bank')),   -- money out only
  operation text NOT NULL CHECK (operation IN ('transfer.create','transfer.reverse')),
  provider_id uuid NOT NULL,                          -- the payee provider (dimension)
  subject_kind text NOT NULL CHECK (subject_kind IN ('payout_statement')),
  subject_id text NOT NULL,                           -- payout_statements.id
  amount_minor bigint NOT NULL CHECK (amount_minor > 0),
  currency char(3) NOT NULL DEFAULT 'USD',
  request jsonb NOT NULL,                             -- the call as sent (secrets redacted)
  state text NOT NULL DEFAULT 'pending'
    CHECK (state IN ('pending','dispatched','succeeded','failed','unknown')),
  attempts int NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  last_error text,
  external_ref text UNIQUE,                           -- tr_… / trr_… once the rail answered
  resolved_by text CHECK (resolved_by IN ('response','webhook','sweep')),
  dispatched_at timestamptz, resolved_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (subject_kind, subject_id, operation),
  CHECK ((state IN ('succeeded','failed')) = (resolved_at IS NOT NULL AND resolved_by IS NOT NULL)));
CREATE INDEX ops_rail_call_open_idx ON ops_rail_call (state, created_at) WHERE state IN ('pending','dispatched','unknown');

-- Resolution winner: a terminal row never changes again; no row is ever deleted (D6).
CREATE FUNCTION ops_rail_call_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    RAISE EXCEPTION 'ops_rail_call is append-only: DELETE refused';
  END IF;
  IF OLD.state IN ('succeeded','failed') THEN
    RAISE EXCEPTION 'ops_rail_call % is already resolved (%, by %): the first resolution wins',
      OLD.id, OLD.state, OLD.resolved_by;
  END IF;
  IF (NEW.id, NEW.rail, NEW.operation, NEW.provider_id, NEW.subject_kind, NEW.subject_id, NEW.amount_minor,
      NEW.currency, NEW.request, NEW.created_at)
     IS DISTINCT FROM (OLD.id, OLD.rail, OLD.operation, OLD.provider_id, OLD.subject_kind, OLD.subject_id,
      OLD.amount_minor, OLD.currency, OLD.request, OLD.created_at) THEN
    RAISE EXCEPTION 'ops_rail_call % : the call itself is immutable; only its state may change', OLD.id;
  END IF;
  NEW.updated_at := now();
  RETURN NEW;
END $$;
CREATE TRIGGER ops_rail_call_guard BEFORE UPDATE OR DELETE ON ops_rail_call
  FOR EACH ROW EXECUTE FUNCTION ops_rail_call_guard();
