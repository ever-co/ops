-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): the provider's Ever Now seller-workspace link.
--
-- The workspace credential and the webhook signing secret are connector secrets: ciphertext in the database under
-- a KEK from the environment (`EVER_OPS_CONNECTORS_KEK`; hosted: OpenBao through ESO) — the single connector-secret
-- model. They live on `provider_integrations` (kind `ever_now`, provider RLS), never in plain text and never in
-- an answer; `providers.ever_now_credentials_ref` / `ever_now_webhook_secret_ref` name where they are
-- (`db:provider_integrations/ever_now`). Additive: one more allowed kind.

ALTER TABLE provider_integrations DROP CONSTRAINT provider_integrations_kind_check;
ALTER TABLE provider_integrations ADD CONSTRAINT provider_integrations_kind_check
  CHECK (kind IN ('gauzy','posthog','slack_ops','ever_now'));

-- At most one waiting push per link: an edit (or a provider looping "pull") queues a push only when none is
-- waiting to start; a running one does not count (an edit made while it runs gets its own). The app role may
-- only INSERT into ops_job, so the check is a definer function that answers one boolean for one link id.
CREATE INDEX ops_job_ever_now_waiting ON ops_job ((payload->>'link'))
  WHERE kind = 'catalog.sync_ever_now' AND claimed_at IS NULL AND completed_at IS NULL AND parked_at IS NULL;

CREATE FUNCTION ever_now_push_waiting(link uuid) RETURNS boolean
  LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
  SELECT EXISTS (SELECT 1 FROM ops_job WHERE kind = 'catalog.sync_ever_now' AND claimed_at IS NULL
                   AND completed_at IS NULL AND parked_at IS NULL AND payload->>'link' = $1::text) $$;
REVOKE ALL ON FUNCTION ever_now_push_waiting(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION ever_now_push_waiting(uuid) TO ever_ops_app, ever_ops_worker;
