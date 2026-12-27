-- SPDX-License-Identifier: Apache-2.0
-- Known-bad fixture for the M9 schema rule: a team rate kept outside the Ever Now mirror (no read_at),
-- a buyer fee on engagements, a "mirror" price in a table without provenance.
CREATE TABLE teams (id uuid PRIMARY KEY, provider_id uuid NOT NULL, team_hourly_minor bigint, name text NOT NULL);
CREATE TABLE engagements (id uuid PRIMARY KEY, org_id uuid NOT NULL);
ALTER TABLE engagements ADD COLUMN buyer_fee_minor bigint NOT NULL DEFAULT 0;
CREATE TABLE people (id uuid PRIMARY KEY, hourly_minor bigint);
