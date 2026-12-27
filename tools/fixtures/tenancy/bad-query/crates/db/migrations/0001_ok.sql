-- SPDX-License-Identifier: Apache-2.0
-- Fixture: a correctly protected tenant table (the query below is the bad part).
CREATE TABLE memberships (
  org_id uuid NOT NULL,
  user_id uuid NOT NULL);
ALTER TABLE memberships ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON memberships FOR ALL TO ever_ops_app USING (org_id = ANY (app_org_ids()));
