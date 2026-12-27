-- SPDX-License-Identifier: Apache-2.0
-- Known-bad fixture: a tenant table without row-level security.
CREATE TABLE engagements (
  id uuid PRIMARY KEY,
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL);
