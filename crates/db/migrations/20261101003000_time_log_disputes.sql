-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): a buyer disputes a human time log (api-spec §5.2A) —
-- within 14 days of the log, with a reason and the minutes disputed; the provider corrects the log, which goes back
-- to `pending`. `billing_disputes` is about metered machine minutes (an instance), so a human log carries its own
-- dispute.
--
-- `corrected_at` restarts the 72-hour auto-approval and the dispute window after a correction; `person_name` is the
-- display name when the time was logged, so the buyer reads who worked even when that person's profile is not
-- published (the customer's `people` policy shows published profiles only).

ALTER TABLE human_time_entries
  ADD COLUMN dispute_reason text CHECK (dispute_reason IS NULL OR length(dispute_reason) >= 20),
  ADD COLUMN minutes_disputed int CHECK (minutes_disputed IS NULL OR minutes_disputed > 0),
  ADD COLUMN disputed_at timestamptz,
  ADD COLUMN disputed_by uuid REFERENCES users(id),
  ADD COLUMN corrected_at timestamptz,
  ADD COLUMN person_name text CHECK (person_name IS NULL OR length(person_name) <= 200);

ALTER TABLE human_time_entries DROP CONSTRAINT human_time_entries_status_check;
ALTER TABLE human_time_entries ADD CONSTRAINT human_time_entries_status_check
  CHECK (status IN ('pending','approved','rejected','reported','disputed'));
ALTER TABLE human_time_entries ADD CONSTRAINT human_time_entries_dispute_complete
  CHECK ((status = 'disputed') = (disputed_at IS NOT NULL AND dispute_reason IS NOT NULL AND minutes_disputed IS NOT NULL));

-- the guard (#13) also records the person's display name on every new entry, whoever writes it
CREATE OR REPLACE FUNCTION human_time_entries_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.person_id), 'person');
  IF TG_OP = 'UPDATE' AND OLD.status = 'reported' THEN
    RAISE EXCEPTION 'a reported time entry is immutable (a correction is an adjustment)';
  END IF;
  IF TG_OP = 'INSERT' AND NEW.person_name IS NULL THEN
    NEW.person_name := (SELECT display_name FROM people WHERE id = NEW.person_id);
  END IF;
  RETURN NEW;
END $$;

UPDATE human_time_entries h SET person_name = p.display_name FROM people p
 WHERE p.id = h.person_id AND h.person_name IS NULL AND h.status <> 'reported';
