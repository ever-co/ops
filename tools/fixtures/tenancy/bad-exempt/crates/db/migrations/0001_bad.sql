-- SPDX-License-Identifier: Apache-2.0
-- Known-bad fixture: a tenant table exempted from RLS without a reason.
CREATE TABLE webhook_inbox (id bigint PRIMARY KEY, provider_id uuid);
