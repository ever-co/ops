-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): outbound Standard Webhooks of customers and providers (api-spec
-- §5.5, §5A.1). Endpoints already exist (#17a); a delivery now records when it was made, its last attempt and why
-- that attempt failed (status code, or the network / SSRF-guard reason), so the owner reads its delivery log. An
-- endpoint records its last test event (one per 30 s) and why it was disabled (by its owner, or after 5 dead
-- deliveries in a row, integrations-spec §2A.4).

ALTER TABLE webhook_deliveries
  ADD COLUMN created_at timestamptz NOT NULL DEFAULT now(),
  ADD COLUMN last_attempt_at timestamptz,
  ADD COLUMN last_error text CHECK (last_error IS NULL OR length(last_error) <= 500);

ALTER TABLE webhook_endpoints
  ADD COLUMN last_tested_at timestamptz,
  ADD COLUMN disabled_reason text CHECK (disabled_reason IS NULL OR disabled_reason IN ('owner','dead_deliveries'));

CREATE INDEX webhook_deliveries_endpoint_idx ON webhook_deliveries (endpoint_id, id DESC);
CREATE INDEX webhook_endpoints_org_idx ON webhook_endpoints (org_id) WHERE org_id IS NOT NULL AND status = 'active';
CREATE INDEX webhook_endpoints_provider_idx ON webhook_endpoints (provider_id)
  WHERE provider_id IS NOT NULL AND status = 'active';

-- Whether an event has anywhere to go: the publisher (any tenant's transaction) writes the event and its fan-out
-- job only then. A boolean about active subscriptions, nothing else.
CREATE FUNCTION webhook_subscribed(p_org uuid, p_provider uuid, p_event text) RETURNS boolean
  LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
  SELECT EXISTS (SELECT 1 FROM webhook_endpoints e WHERE e.status = 'active'
                   AND ((p_org IS NOT NULL AND e.org_id = p_org) OR (p_provider IS NOT NULL AND e.provider_id = p_provider))
                   AND (p_event = 'webhook.test' OR p_event = ANY (e.events))) $$;
REVOKE ALL ON FUNCTION webhook_subscribed(uuid, uuid, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION webhook_subscribed(uuid, uuid, text) TO ever_ops_app, ever_ops_worker;
