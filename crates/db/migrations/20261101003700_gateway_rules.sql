-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration: more rules the connector gateway's rows keep (connector-gateway-spec §0A.2, §3.1, §5.3, §7.7).
-- The guards of `…000900` and `…003300` stay as they are; these run next to them.
--
-- * Branded apps (§0A.2): a connection carries the provider that owns its app, copied from the app. A route joins a
--   branded connection only to that provider's instances. An app somebody connected keeps its tool, agent and owner.
-- * Operated agents (§7.7): an action names an operator only for an operated agent, and one of the instance's provider.
--   A blocked action may name one for an automated agent: that is the record of the refusal.
-- * Origin: the task a binding, delivery or action names is the instance's own; the event it names is its customer's.
-- * Actions (§5.3): a status moves only along the state machine, a final action never changes, and an action keeps its
--   operator, task, origin and approval.
-- * Requesters: a tool user linked to a customer member is linked to a member of the connection's organization.
--
-- No data changes: no code before this slot could register a branded app, or write any of the rows the other rules are
-- about.

-- ---------------------------------------------------------------------------------------------------
-- Branded apps

-- the app row is locked, so an app cannot change its owner while a connection of it is being stored
CREATE FUNCTION connections_owner_stamp() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.provider_app_id IS NOT NULL THEN
    SELECT owner_provider_id INTO NEW.owner_provider_id FROM provider_apps WHERE id = NEW.provider_app_id FOR SHARE;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_owner BEFORE INSERT OR UPDATE OF provider_app_id, owner_provider_id ON connections
  FOR EACH ROW EXECUTE FUNCTION connections_owner_stamp();

CREATE FUNCTION provider_apps_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF (NEW.tool, NEW.app_key, NEW.agent_profile_id, NEW.identity_mode, NEW.owner_provider_id)
       IS DISTINCT FROM (OLD.tool, OLD.app_key, OLD.agent_profile_id, OLD.identity_mode, OLD.owner_provider_id)
     AND EXISTS (SELECT 1 FROM connections c WHERE c.provider_app_id = OLD.id) THEN
    RAISE EXCEPTION 'app % has connections: it keeps its tool, key, agent and owner', OLD.app_key;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE UPDATE ON provider_apps FOR EACH ROW EXECUTE FUNCTION provider_apps_guard();

CREATE FUNCTION routes_branded_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM connections c JOIN agent_instances i ON i.id = NEW.instance_id
              WHERE c.id = NEW.connection_id AND c.owner_provider_id IS NOT NULL
                AND c.owner_provider_id IS DISTINCT FROM i.provider_id) THEN
    RAISE EXCEPTION 'connection % is a branded connection of another provider', NEW.connection_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_branded BEFORE INSERT ON routes FOR EACH ROW EXECUTE FUNCTION routes_branded_guard();

-- ---------------------------------------------------------------------------------------------------
-- Where a binding, a delivery or an action comes from, and who posts it

CREATE FUNCTION gateway_origin_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  i agent_instances%ROWTYPE;
  j jsonb := to_jsonb(NEW);
  task uuid := (j ->> 'task_id')::uuid;
  event uuid := (coalesce(j ->> 'event_id', j ->> 'in_reply_to_event'))::uuid;
  operator uuid := (j ->> 'operator_person_id')::uuid;
BEGIN
  SELECT * INTO i FROM agent_instances WHERE id = NEW.instance_id;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'instance % does not exist', NEW.instance_id;
  END IF;
  IF task IS NOT NULL AND NOT EXISTS (SELECT 1 FROM tasks t WHERE t.id = task AND t.instance_id = i.id) THEN
    RAISE EXCEPTION '% row: task % is not one of instance %', TG_TABLE_NAME, task, i.id;
  END IF;
  IF event IS NOT NULL AND NOT EXISTS (SELECT 1 FROM gw_events e WHERE e.id = event AND e.org_id = i.org_id) THEN
    RAISE EXCEPTION '% row: event % is not one of the instance''s customer', TG_TABLE_NAME, event;
  END IF;
  IF operator IS NOT NULL THEN
    IF NOT i.managed AND j ->> 'status' IS DISTINCT FROM 'blocked' THEN
      RAISE EXCEPTION '% row: nobody posts as an automated agent (gateway §7.7)', TG_TABLE_NAME;
    END IF;
    PERFORM assert_same_provider(i.provider_id, catalogue_subject_provider('person', operator), 'operator ' || operator);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_origin BEFORE INSERT OR UPDATE OF task_id ON thread_bindings
  FOR EACH ROW EXECUTE FUNCTION gateway_origin_guard();
CREATE TRIGGER t_origin BEFORE INSERT OR UPDATE OF task_id, event_id ON gw_event_deliveries
  FOR EACH ROW EXECUTE FUNCTION gateway_origin_guard();
CREATE TRIGGER t_origin BEFORE INSERT ON gw_actions
  FOR EACH ROW EXECUTE FUNCTION gateway_origin_guard();

-- ---------------------------------------------------------------------------------------------------
-- An action's life (§5.3); its operation, kind, target, payload and poster are already fixed (`gw_actions_guard`)

CREATE FUNCTION gw_actions_moves() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.status IN ('blocked','succeeded','dead','rejected','withdrawn','expired','superseded') THEN
    RAISE EXCEPTION 'action % is %: final', OLD.id, OLD.status;
  END IF;
  IF (NEW.operator_person_id, NEW.task_id, NEW.runtime_action_id, NEW.in_reply_to_event, NEW.approval_id)
       IS DISTINCT FROM (OLD.operator_person_id, OLD.task_id, OLD.runtime_action_id, OLD.in_reply_to_event, OLD.approval_id) THEN
    RAISE EXCEPTION 'an action never changes its operator, task, origin or approval';
  END IF;
  IF NEW.status IS DISTINCT FROM OLD.status AND NOT (
       (OLD.status = 'awaiting_approval'
          AND NEW.status IN ('executing','blocked','rejected','withdrawn','expired','superseded'))
       OR (OLD.status = 'executing' AND NEW.status IN ('succeeded','failed','dead'))
       OR (OLD.status = 'failed' AND NEW.status IN ('executing','dead'))) THEN
    RAISE EXCEPTION 'action %: % to % is no step of an action', OLD.id, OLD.status, NEW.status;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_moves BEFORE UPDATE ON gw_actions FOR EACH ROW EXECUTE FUNCTION gw_actions_moves();

-- ---------------------------------------------------------------------------------------------------
-- Requesters

CREATE FUNCTION actor_identities_member_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.kind = 'client' AND NEW.user_id IS NOT NULL AND NOT EXISTS (
       SELECT 1 FROM memberships m JOIN connections c ON c.org_id = m.org_id
        WHERE c.id = NEW.connection_id AND m.user_id = NEW.user_id AND m.archived_at IS NULL) THEN
    RAISE EXCEPTION 'user % is not a member of the connection''s organization', NEW.user_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_member BEFORE INSERT OR UPDATE OF connection_id, kind, user_id ON actor_identities
  FOR EACH ROW EXECUTE FUNCTION actor_identities_member_guard();
