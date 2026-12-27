-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): the public provider application's e-mail check and per-IP limit
-- (honeypot + rate limits + e-mail verification, no captcha; api-spec §6.9).
--
-- (1) An application reaches Ever Ops staff only once its work e-mail is confirmed by a one-time link: the
-- SHA-256 of the link's token and its expiry (48 h). The token itself is never stored; the hash is cleared when
-- the link is used.
-- (2) The per-IP daily limit (5 applications) is counted in the database, so it holds across API replicas and
-- restarts: a salted SHA-256 of the client address (never the address itself).
-- Worker / staff table (no app grant, `tools/tenancy-exempt.txt`): the public form writes through the system pool.

ALTER TABLE provider_applications
  ADD COLUMN verify_token_hash bytea UNIQUE,
  ADD COLUMN verify_expires_at timestamptz,
  ADD COLUMN request_ip_hash bytea,
  ADD CONSTRAINT provider_applications_verify_shape
    CHECK (verify_token_hash IS NULL OR verify_expires_at IS NOT NULL);

CREATE INDEX provider_applications_ip_day ON provider_applications (request_ip_hash, created_at)
  WHERE request_ip_hash IS NOT NULL;

-- (3) Provider invitations carry every role of the invitation and the catalogue person the account becomes (an
-- operator drives agents as that person). The invitee accepts in their own session (the e-mail must match); only
-- then are the memberships created and the account linked (api-spec §5A.1).
ALTER TABLE provider_invitations
  ADD COLUMN roles provider_role[] NOT NULL DEFAULT '{}',
  ADD COLUMN person_id uuid REFERENCES people(id),
  ADD CONSTRAINT provider_invitations_roles_fit CHECK (cardinality(roles) = 0 OR role = ANY (roles));
