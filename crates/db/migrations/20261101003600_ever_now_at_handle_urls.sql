-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration: stored Ever Now profile URLs move to the `@` form (owner decision 2026-12-12).
--
-- Ever Now's public page of an account is `https://now.ever.co/@<handle>`; the address without the `@` answers
-- Ever Now's normal 404, with no redirect. Rows written before the change hold the old form: a person's
-- `people.ever_now_url` (typed in the provider portal or imported from a roster) and a link's
-- `ever_now_profile_links.profile_url` (as Ever Now answered it, or as the adoption built it). Both are shown as
-- links (the public catalogue, "Hire on Ever Now", `buy_more_url`), and the provider portal sends a person's
-- stored URL back with every save, where the old form is now refused. So each is rewritten to the `@` form, on
-- Ever Now's prod, stage and dev origins.
--
-- Data only, and idempotent: a value already in the `@` form, the short `https://ever.co/@<handle>`, a path of
-- more than one segment and any other origin do not match and are left as they are; a trailing slash is
-- dropped. Issued usage statements (`usage_statements.totals`) are records of what was sent and are not
-- rewritten. A new file: no existing migration is touched.

UPDATE people
   SET ever_now_url = regexp_replace(ever_now_url,
         '^(https://now(-dev|-stage)?\.ever\.co)/([a-z0-9][a-z0-9-]{1,62})/?$', '\1/@\3')
 WHERE ever_now_url ~ '^https://now(-dev|-stage)?\.ever\.co/[a-z0-9][a-z0-9-]{1,62}/?$';

UPDATE ever_now_profile_links
   SET profile_url = regexp_replace(profile_url,
         '^(https://now(-dev|-stage)?\.ever\.co)/([a-z0-9][a-z0-9-]{1,62})/?$', '\1/@\3')
 WHERE profile_url ~ '^https://now(-dev|-stage)?\.ever\.co/[a-z0-9][a-z0-9-]{1,62}/?$';
