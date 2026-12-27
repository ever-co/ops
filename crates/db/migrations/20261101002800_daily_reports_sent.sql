-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): a SENT daily report never changes.
-- The API already refuses an edit after sending; the database now holds the rule too, so no writer (the worker's
-- daily-report job included) can rewrite what the customer was sent.

CREATE FUNCTION daily_reports_sent_guard() RETURNS trigger
  LANGUAGE plpgsql SET search_path = public, pg_temp AS $$
BEGIN
  IF OLD.sent_at IS NOT NULL
     AND (NEW.draft_md, NEW.final_md, NEW.sent_at, NEW.sent_by_person_id, NEW.engagement_id, NEW.report_date)
         IS DISTINCT FROM
         (OLD.draft_md, OLD.final_md, OLD.sent_at, OLD.sent_by_person_id, OLD.engagement_id, OLD.report_date) THEN
    RAISE EXCEPTION 'daily report % was sent on %: it never changes', OLD.id, OLD.sent_at;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_sent BEFORE UPDATE ON daily_reports FOR EACH ROW EXECUTE FUNCTION daily_reports_sent_guard();
