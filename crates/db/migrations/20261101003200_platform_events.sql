-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): Ever One's events in (api-spec §8A; Ever One's provisioning and
-- inference-gateway specs). Events arrive two ways — pushed to `POST /internal/platform-events` and pulled by the
-- worker from `GET /v1/events?after=` (Provisioner) and `GET /control/v1/events?after=` (Inference) — and both land in
-- `webhook_inbox` (source `ever_one`, deduped on Ever One's event id), applied in order per instance (else per machine).
--
-- * `ever_one_event_cursors`: where the worker's pull stands per Ever One stream (worker only; no tenant key).
-- * the machine read-model keeps what `machine.running` / `machine.identity_issued` report: the provider's server id
--   and address (the enrollment token is bound to them), the tailnet device and the
--   identity's expiry; the instance keeps the certificate serial Ever One issued (the instance role's identity check)
--   with the time of the event that issued it.

CREATE TABLE ever_one_event_cursors (
  stream text PRIMARY KEY CHECK (stream IN ('provisioner','inference')),
  cursor text NOT NULL CHECK (length(cursor) BETWEEN 1 AND 4096),
  pulled_at timestamptz NOT NULL DEFAULT now());

ALTER TABLE machines
  ADD COLUMN provider_server_id text CHECK (provider_server_id IS NULL OR length(provider_server_id) <= 256),
  ADD COLUMN ipv4 inet,
  ADD COLUMN tailnet_ip inet,
  ADD COLUMN state_detail jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(state_detail) = 'object');

ALTER TABLE agent_instances
  ADD COLUMN cert_expires_at timestamptz,
  ADD COLUMN cert_issued_at timestamptz;                 -- the event time of the serial: a late, older event never rolls it back

CREATE INDEX webhook_inbox_ever_one_pending ON webhook_inbox (reference, occurred_at, id)
  WHERE source = 'ever_one' AND acknowledged_at IS NULL;
