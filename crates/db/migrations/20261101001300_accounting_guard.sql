-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #14 (data-model §7): the accounting-period guard (billing spec §6.6) — a ledger entry needs an
-- OPEN accounting period covering its `occurred_at` — and the current and next month's periods, both `open` (the
-- close runbook moves the closing one to `closing` on the 1st). Also the ledger's row-level security, which waited for
-- app_provider_ids() (#7): the ledger stays a worker / staff table (no app grant), RLS is defence in depth.

CREATE FUNCTION ledger_entry_period_open() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM accounting_periods p
                  WHERE p.status = 'open' AND NEW.occurred_at >= p.starts_at AND NEW.occurred_at < p.ends_at) THEN
    RAISE EXCEPTION 'no open accounting period covers % (billing §6.6: the close runbook opens the next period first)',
      NEW.occurred_at;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_period BEFORE INSERT ON ledger_entry FOR EACH ROW EXECUTE FUNCTION ledger_entry_period_open();

-- periods never overlap and are whole calendar months (UTC)
ALTER TABLE accounting_periods ADD CONSTRAINT accounting_periods_whole_month CHECK (
  starts_at = (period || '-01 00:00:00+00')::timestamptz
  AND ends_at = (period || '-01 00:00:00+00')::timestamptz + interval '1 month');

-- a closed period never reopens
CREATE FUNCTION accounting_periods_forward() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    RAISE EXCEPTION 'accounting periods are never deleted';
  END IF;
  IF OLD.status = 'closed' AND (to_jsonb(NEW) IS DISTINCT FROM to_jsonb(OLD)) THEN
    RAISE EXCEPTION 'accounting period % is closed (adjustments post in the current period)', OLD.period;
  END IF;
  IF OLD.status = 'closing' AND NEW.status = 'open' THEN
    RAISE EXCEPTION 'accounting period % is closing and cannot reopen', OLD.period;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER accounting_periods_forward BEFORE UPDATE OR DELETE ON accounting_periods
  FOR EACH ROW EXECUTE FUNCTION accounting_periods_forward();

INSERT INTO accounting_periods (period, status, starts_at, ends_at)
SELECT to_char(m, 'YYYY-MM'), 'open', m, m + interval '1 month'
FROM (VALUES (date_trunc('month', now() AT TIME ZONE 'UTC') AT TIME ZONE 'UTC'),
             ((date_trunc('month', now() AT TIME ZONE 'UTC') + interval '1 month') AT TIME ZONE 'UTC')) AS v(m)
ON CONFLICT (period) DO NOTHING;

ALTER TABLE ledger_account ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON ledger_account FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE ledger_entry ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON ledger_entry FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
