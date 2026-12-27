-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #2 (data-model §7): every enum of data-model §2, and check_tr_locales().
-- Adding a value later is `ALTER TYPE … ADD VALUE` in a new migration (additive, never removed).

CREATE TYPE locale_code      AS ENUM ('en','ar','bg','zh','nl','fr','de','he','it','pl','pt','ru','es');
CREATE TYPE tier             AS ENUM ('engineer','senior','lead','specialist');
CREATE TYPE human_role       AS ENUM ('engineer','senior_engineer','lead_engineer','designer','project_manager','qa_engineer');
CREATE TYPE role             AS ENUM ('owner','member','viewer','staff');
CREATE TYPE provider_role    AS ENUM ('provider_owner','provider_admin','operator','provider_billing');
CREATE TYPE provider_status  AS ENUM ('onboarding','active','suspended','offboarded');
CREATE TYPE channel_kind     AS ENUM ('ever_now','ever_works','direct');
CREATE TYPE team_member_kind AS ENUM ('human','agent');
CREATE TYPE team_member_role AS ENUM ('lead','engineer','qa','pm','design','specialist');
CREATE TYPE team_billing_mode AS ENUM ('per_member','team_rate');
CREATE TYPE engagement_kind  AS ENUM ('agent','team','human');
CREATE TYPE gate_mode        AS ENUM ('buyer_approves','provider_decides','no_gate');
CREATE TYPE approver_kind    AS ENUM ('operator','buyer');
CREATE TYPE identity_issuer  AS ENUM ('rauthy','ever_id','magic_link');
CREATE TYPE handoff_kind     AS ENUM ('agency_handoff','ever_now_activation','everworks_link','trial_lead');
CREATE TYPE instance_state   AS ENUM ('requested','provisioning','enrolling','ready','working','waiting',
                                      'paused','suspended','archiving','destroyed','failed');
CREATE TYPE meter_event_kind AS ENUM ('state_change','heartbeat');
CREATE TYPE meter_reason     AS ENUM ('task_started','task_resumed','task_done','client_reply','client_review',
  'client_merge','operator_review','operator_takeover','approval_pending','ci_wait','provider_outage',
  'rate_limited','budget_stop','client_pause','operator_pause','balance_exhausted','cap_daily','cap_weekly',
  'payment_overdue','staff_suspend','upgrade','smoke_eval','provisioning','recovery','crash');
CREATE TYPE task_state       AS ENUM ('queued','assigned','in_progress','waiting_client','waiting_operator',
                                      'in_review','done','cancelled','failed');
CREATE TYPE task_source      AS ENUM ('tracker','chat','github','email','operator','portal');
-- CLOSED vocabulary: exactly agent-repo-spec §3.5; 37 kinds.
CREATE TYPE action_kind      AS ENUM (
  'message.ack','message.progress','message.retract','message.reply','message.post','message.external',
  'email.send','comment.progress','issue.comment.internal','comment.issue','comment.pr',
  'issue.create','issue.update','issue.transition','issue.assign','issue.close','label.add',
  'branch.push','branch.delete','branch.push_default','branch.force_push',
  'pr.draft','pr.ready','pr.review','pr.merge','deploy.preview','deploy.production',
  'dependency.add','migration.run','spend.external','secret.read','repo.create','webhook.create',
  'secret.write','repo.delete','repo.settings','member.invite');
CREATE TYPE event_kind       AS ENUM ('message.received','mention.received','ticket.assigned','ticket.updated',
  'ticket.commented','pr.opened','pr.commented','pr.reviewed','pr.merged','ci.status','task.created',
  'task.state_changed','instance.state_changed','action.requested','action.executed','action.failed',
  'approval.requested','approval.decided','operator.note','budget.threshold');
CREATE TYPE approval_state   AS ENUM ('pending','approved','rejected','withdrawn','expired','superseded');
CREATE TYPE approval_subject AS ENUM ('action','plan','cap_change','trusted_actions','instructions');
CREATE TYPE connection_kind  AS ENUM ('slack','telegram','discord','linear','plane','github','jira','email','notion','figma');
CREATE TYPE engagement_state AS ENUM ('draft','trial','active','paused','ended');
CREATE TYPE machine_backend  AS ENUM ('hetzner','proxmox','kubernetes','other_cloud','ever_node');
CREATE TYPE assignment_role  AS ENUM ('lead_operator','backup_operator','reviewer');
CREATE TYPE incident_scope   AS ENUM ('fleet','backend','region','machine','instance','inference_vendor','agency');
CREATE TYPE billing_day_status AS ENUM ('open','closed','reported');
CREATE TYPE pool_kind        AS ENUM ('trial','ever_now_slot','staff_credit','everworks_postpaid','direct');
CREATE TYPE pool_status      AS ENUM ('pending','active','refunding','disputed','exhausted','expired',
                                      'refunded','revoked','closed');
CREATE TYPE pool_scope       AS ENUM ('organization','engagement','instance');
CREATE TYPE subject_kind     AS ENUM ('agent_tier','agent_profile','human_role','person','team','team_member');
CREATE TYPE rail_kind        AS ENUM ('ever_now','everworks','stripe_connect','bank','ever');
CREATE TYPE publication_state AS ENUM ('draft','published','hidden','archived');
CREATE TYPE moderation_state AS ENUM ('pending','approved','changes_requested','hidden');
CREATE TYPE person_kind      AS ENUM ('employee','contractor','alumni');
-- Mirrors the billing spec §6.3 list exactly (that list is authoritative).
CREATE TYPE ledger_entry_type AS ENUM (
  'ever.import','ever.import_min','ever.payout',
  'usage.consume','usage.recognize','usage.split','usage.trial','usage.overage','usage.adjust','usage.adjust_min',
  'holdback.withhold','holdback.release',
  'human.recognize','team.recognize','team.consume','direct.consume',
  'everworks.accrue','everworks.accrue_min','everworks.settle',
  'trial.verification_fee','trial.grant','trial.expire','credit.grant',
  'ever.refund','ever.refund_min','purchase.expire','purchase.expire_min','purchase.revoke','purchase.revoke_min',
  'ever.clawback','provider.clawback',
  'usage.recharge','receivable.net','receivable.settle','receivable.writeoff',
  'provider.payout','provider.payout_reversal','payment.fee');

-- Catalogue text lives in a JSONB column `tr` keyed by locale; `en` is mandatory (data-model D7).
CREATE FUNCTION check_tr_locales() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  k text;
BEGIN
  IF NEW.tr IS NULL OR NOT (NEW.tr ? 'en') THEN
    RAISE EXCEPTION '%.tr must contain en', TG_TABLE_NAME;
  END IF;
  FOR k IN SELECT jsonb_object_keys(NEW.tr) LOOP
    PERFORM k::locale_code;  -- raises on an unknown locale
  END LOOP;
  RETURN NEW;
END $$;
