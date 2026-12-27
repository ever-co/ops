-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19):
--
-- 1. `approvals_guard` (migration #11) gains two rules the API already enforces, so the database holds them too:
--    an operated agent's MERGE (not only its production deploy) is reviewed by its operator before the client
--    decides it; and a production deploy or a merge is decided by an OWNER of the org — a member never, even where
--    the engagement lets members decide other approvals.
-- 2. When an approval leaves `pending` — decided, expired, withdrawn or superseded, by whoever — the open console
--    items that carry it are resolved (definer function: a customer's decision closes the provider's item, which
--    the customer cannot otherwise touch). An open item would otherwise hold its dedupe key forever.

CREATE OR REPLACE FUNCTION approvals_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
  i agent_instances%ROWTYPE;
  c deploy_consents%ROWTYPE;
  cls char(1);
  env text;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    IF OLD.state <> 'pending' THEN
      RAISE EXCEPTION 'approval % is already % — a decided approval never changes (J26)', OLD.id, OLD.state;
    END IF;
    IF (NEW.instance_id, NEW.engagement_id, NEW.org_id, NEW.provider_id, NEW.task_id, NEW.subject, NEW.action,
        NEW.proposed_payload, NEW.requested_at, NEW.approver_kind, NEW.gate_mode, NEW.expires_at)
       IS DISTINCT FROM (OLD.instance_id, OLD.engagement_id, OLD.org_id, OLD.provider_id, OLD.task_id, OLD.subject,
        OLD.action, OLD.proposed_payload, OLD.requested_at, OLD.approver_kind, OLD.gate_mode, OLD.expires_at) THEN
      RAISE EXCEPTION 'an approval request is immutable; only its decision may be recorded';
    END IF;
  END IF;

  SELECT * INTO e FROM engagements WHERE id = NEW.engagement_id;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'engagement % does not exist', NEW.engagement_id;
  END IF;
  IF TG_OP = 'INSERT' THEN
    NEW.org_id := coalesce(NEW.org_id, e.org_id);
    NEW.provider_id := coalesce(NEW.provider_id, e.provider_id);
    NEW.gate_mode := e.gate_mode;                     -- frozen from the engagement when requested
  END IF;
  IF NEW.org_id IS DISTINCT FROM e.org_id OR NEW.provider_id IS DISTINCT FROM e.provider_id THEN
    RAISE EXCEPTION 'approval names another org / provider than engagement %', e.code;
  END IF;
  IF NEW.instance_id IS NOT NULL THEN
    SELECT * INTO i FROM agent_instances WHERE id = NEW.instance_id;
    IF i.engagement_id IS DISTINCT FROM e.id THEN
      RAISE EXCEPTION 'instance % is not an instance of engagement %', NEW.instance_id, e.code;
    END IF;
  END IF;
  IF NEW.task_id IS NOT NULL AND NOT EXISTS (
       SELECT 1 FROM tasks t WHERE t.id = NEW.task_id AND t.instance_id IS NOT DISTINCT FROM NEW.instance_id) THEN
    RAISE EXCEPTION 'task % is not a task of the approval''s instance', NEW.task_id;
  END IF;
  IF NEW.approver_kind = 'operator' AND (NEW.instance_id IS NULL OR NOT i.managed) THEN
    RAISE EXCEPTION 'only an operated instance has an operator to approve (automated instances: the buyer, Q-T5)';
  END IF;

  IF NEW.action IS NOT NULL THEN
    cls := action_kind_class(NEW.action);
    IF NEW.instance_id IS NOT NULL AND i.managed AND cls IN ('R','G') AND NEW.approver_kind <> 'operator' THEN
      RAISE EXCEPTION 'an operated agent''s % action is approved by its operator in every gate mode (Q-T5)', NEW.action;
    END IF;
    IF NEW.action = 'pr.merge' AND NOT e.merge_enabled THEN
      RAISE EXCEPTION 'engagement % has not enabled "agent may merge" (pr.merge)', e.code;
    END IF;
    IF NEW.action = 'deploy.production' THEN
      env := NEW.proposed_payload ->> 'env';
      IF env IS NULL OR NOT (env = ANY (e.deploy_envs)) THEN
        RAISE EXCEPTION 'deploys to % are not enabled on engagement % (Q13)', coalesce(env, '<no env>'), e.code;
      END IF;
    END IF;
    IF NEW.auto_decision IS NOT NULL THEN
      IF NEW.instance_id IS NULL OR i.managed THEN
        RAISE EXCEPTION 'only an automated instance''s action can pass without a human decision';
      END IF;
      IF NEW.auto_decision = 'trusted_action_kind'
         AND NOT (NEW.gate_mode = 'provider_decides' AND NEW.action = ANY (e.trusted_action_kinds) AND cls IN ('R','G')) THEN
        RAISE EXCEPTION '% is not a provider-trusted kind of engagement % under provider_decides', NEW.action, e.code;
      END IF;
      IF NEW.auto_decision = 'no_gate' AND NOT (NEW.gate_mode = 'no_gate' AND cls IN ('A','R','G')) THEN
        RAISE EXCEPTION '% cannot pass on no_gate (class %; deploys need the standing consent, merges the client)', NEW.action, cls;
      END IF;
      IF NEW.auto_decision = 'deploy_consent' THEN
        SELECT * INTO c FROM deploy_consents WHERE id = NEW.deploy_consent_id;
        IF NOT FOUND OR c.engagement_id <> e.id OR c.withdrawn_at IS NOT NULL OR NEW.gate_mode <> 'no_gate'
           OR c.env IS DISTINCT FROM env THEN
          RAISE EXCEPTION 'deploy to % has no current standing consent of engagement % under no_gate (H1)', env, e.code;
        END IF;
      END IF;
    ELSIF NEW.instance_id IS NOT NULL AND NOT i.managed AND NEW.approver_kind <> 'buyer' THEN
      RAISE EXCEPTION 'an automated instance''s action is decided by the buyer (Q-T5)';
    END IF;
    -- an operated agent's deploy or merge: the operator reviews before the client decides (Q13; merges added)
    IF NEW.action IN ('deploy.production','pr.merge') AND NEW.state = 'approved' AND NEW.instance_id IS NOT NULL
       AND i.managed AND NEW.operator_reviewed_by_person_id IS NULL THEN
      RAISE EXCEPTION 'an operated agent''s % is reviewed by the operator before the client decides (Q13)', NEW.action;
    END IF;
  END IF;

  IF NEW.state IN ('approved','rejected') AND NEW.auto_decision IS NULL THEN
    IF NEW.approver_kind = 'buyer' AND NOT org_member_has_role(e.org_id, NEW.decided_by_user_id,
         CASE WHEN e.members_can_approve THEN ARRAY['owner','member']::role[] ELSE ARRAY['owner']::role[] END) THEN
      RAISE EXCEPTION 'buyer approvals of engagement % are decided by an owner%', e.code,
        CASE WHEN e.members_can_approve THEN ' or member' ELSE '' END;
    END IF;
    -- a production deploy or a merge: an owner, never a member (Q13, Q-NEW-API-S1)
    IF NEW.approver_kind = 'buyer' AND NEW.action IN ('deploy.production','pr.merge')
       AND NOT org_member_has_role(e.org_id, NEW.decided_by_user_id, ARRAY['owner']::role[]) THEN
      RAISE EXCEPTION '% of engagement % is decided by an owner of the org (Q13)', NEW.action, e.code;
    END IF;
    IF NEW.decided_by_person_id IS NOT NULL THEN
      PERFORM assert_same_provider(e.provider_id, catalogue_subject_provider('person', NEW.decided_by_person_id),
                                   'deciding operator ' || NEW.decided_by_person_id);
    END IF;
  END IF;
  IF NEW.operator_reviewed_by_person_id IS NOT NULL THEN
    PERFORM assert_same_provider(e.provider_id, catalogue_subject_provider('person', NEW.operator_reviewed_by_person_id),
                                 'reviewing operator ' || NEW.operator_reviewed_by_person_id);
  END IF;
  RETURN NEW;
END $$;

-- An approval that leaves `pending` closes the console items that carry it.
CREATE FUNCTION approvals_close_items() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF OLD.state = 'pending' AND NEW.state <> 'pending' THEN
    UPDATE needs_a_look_items
       SET state = 'resolved',
           resolution = CASE NEW.state
                          WHEN 'approved' THEN CASE WHEN NEW.edited THEN 'edited_approved' ELSE 'approved' END
                          WHEN 'rejected' THEN 'rejected'
                          ELSE 'auto_cleared' END,
           resolution_reason = coalesce(resolution_reason, 'approval ' || NEW.state::text),
           resolved_at = now()
     WHERE approval_id = NEW.id
       AND state IN ('open','in_progress','pending_cosign','waiting_client','snoozed');
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER t_close_items AFTER UPDATE OF state ON approvals
  FOR EACH ROW EXECUTE FUNCTION approvals_close_items();
