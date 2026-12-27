-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): the offboarding record of an ended engagement
-- (runbooks/engagement-lifecycle.md §5; provider-front-handoff-spec §3.3; docs/specs/offboarding-spec.md).
--
-- One row per step of the runbook, written by the worker job `engagement.offboard` when staff end an
-- engagement and moved on as each step is done: by the system (final hours, access revoked, the machines
-- archived, closed), by the provider's operator (notice, handover, the client's export) or by Ever Ops staff
-- (the retention wipe, the second person). It is what the client and the operator read: nothing here deletes
-- anything, and no step is ever marked done by a guess.
--
-- Additive. A new file: no existing migration is touched.

CREATE TABLE engagement_offboarding_steps (
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  org_id uuid NOT NULL REFERENCES organizations(id),   -- = the engagement's (trigger)
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = the engagement's (trigger)
  step text NOT NULL CHECK (step IN ('notice','handover','final_hours','export','access_revoked',
                                     'machine_archived','retention_wipe','closed')),
  position_order int NOT NULL CHECK (position_order BETWEEN 1 AND 8),
  marked_by text NOT NULL CHECK (marked_by IN ('system','operator','staff')),   -- who moves this step
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','done','skipped')),
  actor text CHECK (actor IS NULL OR length(actor) <= 80),   -- 'job:engagement.offboard' | 'user:<id>'
  detail text CHECK (detail IS NULL OR length(detail) <= 600),
  done_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (engagement_id, step),
  UNIQUE (engagement_id, position_order),
  CHECK ((state IN ('done','skipped')) = (done_at IS NOT NULL)),
  CHECK ((state = 'pending') = (actor IS NULL)));
CREATE INDEX engagement_offboarding_open_idx ON engagement_offboarding_steps (engagement_id)
  WHERE step = 'closed' AND state = 'pending';

CREATE TRIGGER t_upd BEFORE UPDATE ON engagement_offboarding_steps FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON engagement_offboarding_steps
  FOR EACH ROW EXECUTE FUNCTION engagement_child_guard();

-- A step that is done stays done: the record is a history, not a draft.
CREATE FUNCTION engagement_offboarding_steps_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.state <> 'pending' AND (NEW.state, NEW.done_at, NEW.actor) IS DISTINCT FROM (OLD.state, OLD.done_at, OLD.actor) THEN
    RAISE EXCEPTION 'offboarding step % of engagement % is % already', OLD.step, OLD.engagement_id, OLD.state;
  END IF;
  IF (NEW.engagement_id, NEW.step, NEW.position_order, NEW.marked_by)
       IS DISTINCT FROM (OLD.engagement_id, OLD.step, OLD.position_order, OLD.marked_by) THEN
    RAISE EXCEPTION 'an offboarding step never changes its engagement, name, order or owner';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE UPDATE ON engagement_offboarding_steps
  FOR EACH ROW EXECUTE FUNCTION engagement_offboarding_steps_guard();

-- (b) shared: the customer org and the provider of the engagement read it; the worker and the API's system
-- pool write it (an operator's or a staff member's mark goes through the API, which checks who may)
ALTER TABLE engagement_offboarding_steps ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON engagement_offboarding_steps FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
GRANT SELECT ON engagement_offboarding_steps TO ever_ops_app;
