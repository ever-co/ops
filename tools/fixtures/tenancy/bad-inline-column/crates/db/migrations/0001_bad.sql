-- SPDX-License-Identifier: Apache-2.0
-- Known-bad fixture: the tenant keys sit mid-line (several columns per line) and the table has no
-- row-level security — a line-start-only parser would miss it.
CREATE TABLE engagement_notes (
  id uuid PRIMARY KEY, engagement_id uuid NOT NULL,
  author text NOT NULL, provider_id uuid NOT NULL, org_id uuid NOT NULL,
  body_md text NOT NULL CHECK (length(body_md) > 0));
