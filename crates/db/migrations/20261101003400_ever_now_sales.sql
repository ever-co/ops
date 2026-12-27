-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): purchases in — a sale on Ever Now becomes an engagement (docs/specs/now-sync-spec.md).
--
-- * `ever_now_sales`: one row per slot an Ever Now seller workspace sold, keyed by Ever Now's slot id, whether or
--   not Ever Ops could match it. It is the idempotency key of the import, the place the facts of a slot's life
--   are kept when they arrive before the sale itself (deliveries are not ordered), and what staff and the
--   provider read when a sale could not be matched (`state = 'unmatched'`, with the reason): nothing is dropped.
--   It holds no price (the pool row carries what Ever Now reported).
-- * `organizations.ever_now_buyer_ref`: the buyer's Ever Now account id. `time.slot_won` names the buyer by that id
--   only (the handle and the e-mail arrive later, once the payment is captured), so it is the key a returning
--   buyer's next purchase finds the organization by.
-- * `entitlement_pools`: at the sale Ever Now does not know its seller fee yet (`price.seller_fee_minor` and
--   `price.net_minor` are null; it fixes them at settlement). A purchase pool therefore states its fee and net
--   together or not at all — never an invented zero.
--
-- Additive. No row is rewritten.

ALTER TABLE organizations ADD COLUMN ever_now_buyer_ref text UNIQUE
  CHECK (ever_now_buyer_ref IS NULL OR length(ever_now_buyer_ref) BETWEEN 1 AND 128);

-- The unnamed CHECK of migration #13 that required a fee and a net on every Ever Now pool is replaced by a named one.
DO $$
DECLARE
  old_check text;
BEGIN
  SELECT conname INTO old_check FROM pg_constraint
   WHERE conrelid = 'entitlement_pools'::regclass AND contype = 'c'
     AND pg_get_constraintdef(oid) LIKE '%channel_fee_minor IS NOT NULL%'
     AND pg_get_constraintdef(oid) LIKE '%gross_minor - channel_fee_minor%';
  IF old_check IS NULL THEN
    RAISE EXCEPTION 'entitlement_pools: the purchase-values CHECK of migration #13 was not found';
  END IF;
  EXECUTE format('ALTER TABLE entitlement_pools DROP CONSTRAINT %I', old_check);
END $$;
ALTER TABLE entitlement_pools ADD CONSTRAINT entitlement_pools_ever_now_values CHECK (
  kind <> 'ever_now_slot'
  OR (gross_minor IS NOT NULL
      AND ((channel_fee_minor IS NULL AND net_minor IS NULL)
           OR (channel_fee_minor IS NOT NULL AND net_minor = gross_minor - channel_fee_minor))));

CREATE TABLE ever_now_sales (
  slot_id text PRIMARY KEY CHECK (length(slot_id) BETWEEN 1 AND 128),   -- Ever Now's slot id (time.slot_won.slot_id)
  provider_id uuid NOT NULL REFERENCES providers(id),  -- the provider whose workspace the delivery's URL names
  workspace_ref text NOT NULL,
  state text NOT NULL DEFAULT 'pending'
    CHECK (state IN ('pending','imported','unmatched','ignored')),
                                                       -- pending   : a later fact arrived before the sale itself
                                                       -- imported  : engagement + pool exist
                                                       -- unmatched : the sale names no profile of this provider (problem says why)
                                                       -- ignored   : a profile Ever Ops does not operate (managed_by ≠ ever-ops)
  problem text CHECK (problem IS NULL OR length(problem) <= 600),
  sale_ref text,                                       -- the capture reference (`sale`)
  sale_type text,
  seller_handle citext,
  buyer_ref text,                                      -- the buyer's Ever Now account id
  buyer_handle citext,                                 -- the buyer's public handle, once named (slot.contact_exchange_ready)
  engagement_ref text,                                 -- the checkout's opaque `ref` ("Buy more hours")
  matched_by text CHECK (matched_by IS NULL OR matched_by IN ('handle','ever_ops_link')),
  profile_link_id uuid REFERENCES ever_now_profile_links(id),
  org_id uuid REFERENCES organizations(id),
  engagement_id uuid REFERENCES engagements(id),
  pool_id uuid REFERENCES entitlement_pools(id),
  minutes int CHECK (minutes IS NULL OR minutes >= 0),   -- as sold (the pool holds them rounded down to 6)
  window_start timestamptz, window_end timestamptz,
  won_at timestamptz,                                  -- time.slot_won (Ever Now's time of the event)
  captured_at timestamptz,                             -- slot.contact_exchange_ready: paid, the buyer is named
  started_at timestamptz,                              -- time.slot_started
  ended_at timestamptz,                                -- time.slot_ended
  cancelled_at timestamptz,                            -- time.slot_cancelled
  cancel_reason text CHECK (cancel_reason IS NULL OR cancel_reason IN ('buyer_cancelled','capture_declined')),
  activation_sent_at timestamptz,                      -- the activation e-mail left
  activation_attempts int NOT NULL DEFAULT 0 CHECK (activation_attempts >= 0),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((state = 'imported') = (engagement_id IS NOT NULL AND pool_id IS NOT NULL AND org_id IS NOT NULL)),
  CHECK (state <> 'unmatched' OR problem IS NOT NULL),
  CHECK ((cancelled_at IS NULL) = (cancel_reason IS NULL)));
CREATE INDEX ever_now_sales_provider_idx ON ever_now_sales (provider_id, state, created_at DESC);
CREATE INDEX ever_now_sales_engagement_idx ON ever_now_sales (engagement_id) WHERE engagement_id IS NOT NULL;

CREATE TRIGGER t_upd BEFORE UPDATE ON ever_now_sales FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- One provider per row; a sale never changes its slot, provider or workspace.
CREATE FUNCTION ever_now_sales_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND (NEW.slot_id, NEW.provider_id, NEW.workspace_ref)
       IS DISTINCT FROM (OLD.slot_id, OLD.provider_id, OLD.workspace_ref) THEN
    RAISE EXCEPTION 'a sale never changes its slot, provider or workspace';
  END IF;
  IF NEW.profile_link_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id,
      (SELECT provider_id FROM ever_now_profile_links WHERE id = NEW.profile_link_id), 'profile link');
  END IF;
  IF NEW.engagement_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id,
      (SELECT provider_id FROM engagements WHERE id = NEW.engagement_id), 'engagement');
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON ever_now_sales FOR EACH ROW EXECUTE FUNCTION ever_now_sales_guard();

-- Row-level security: a provider reads its own sales (the worker writes them; a customer reads the engagement and
-- its hours, never the sale).
ALTER TABLE ever_now_sales ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON ever_now_sales FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
GRANT SELECT ON ever_now_sales TO ever_ops_app;

-- The activation token of a sale is found by its slot (a second mail for the same sale replaces nothing: each
-- mail carries its own single-use token, and only one of an organization's tokens can ever be redeemed).
CREATE INDEX handoff_tokens_activation_idx ON handoff_tokens (org_id) WHERE kind = 'ever_now_activation';
