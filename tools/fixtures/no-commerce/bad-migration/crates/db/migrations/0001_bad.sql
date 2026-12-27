-- SPDX-License-Identifier: Apache-2.0
-- Known-bad fixture: Ever Ops must never create a price list (M9).
CREATE TABLE price_lists (id uuid PRIMARY KEY, provider_id uuid NOT NULL);
