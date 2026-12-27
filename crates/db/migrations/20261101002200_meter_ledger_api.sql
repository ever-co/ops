-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): what the meter and ledger API needs.
--
-- (1) The meter reason vocabulary follows the contract. Ever One's `ever-one-instance-proto` (`MeterReason`)
-- names `billing_suspend` for a transition into `suspended`; the data model's `meter_reason` lacked it,
-- so such an event could not be stored. api-spec §7: where the summary and instance-proto differ, instance-proto
-- wins. Additive; no value is removed or renamed.
--
-- (2) A provider reads its own payout statements (api-spec §5A.6). `payout_statements` already carries the
-- `provider_isolation` SELECT policy for the app role, but no SELECT grant, so the policy could never apply; the
-- grant makes the provider portal read them under RLS instead of through the system pool. Read only.

ALTER TYPE meter_reason ADD VALUE IF NOT EXISTS 'billing_suspend';

-- (3) Every meter event Ever Ops refuses is recorded with its `seq` (the runtime never retries a refused event), so
-- the acknowledgement can say "everything up to seq N is settled" without waiting forever on a refused one.
ALTER TABLE meter_anomalies DROP CONSTRAINT meter_anomalies_kind_check;
ALTER TABLE meter_anomalies ADD CONSTRAINT meter_anomalies_kind_check CHECK (kind IN ('unexpected_transition',
  'heartbeat_state_mismatch','anchor_regression','clock_skew','seq_gap_lost','payload_conflict','identity_mismatch',
  'event_rejected'));

GRANT SELECT ON payout_statements TO ever_ops_app;
