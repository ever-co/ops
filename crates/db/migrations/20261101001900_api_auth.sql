-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): auth additions of the API. (1) The `Idempotency-Key` store (api-spec §1.7;
-- kept 24 h). A POST that creates something, moves hours or records a decision claims `(principal, key)`
-- inside the SAME transaction as its domain change and stores the response it answered; a replay with the
-- same body gets that response back (`Idempotent-Replayed: true`), the same key with another body
-- `422 idempotency_key_reused`. A concurrent duplicate waits on the primary key until the first commits,
-- then replays — so "in progress" is never observable and a rolled-back attempt leaves nothing behind.
--
-- No tenant key: rows are addressed by the principal (`user:<uuid>` for a session, `key:<uuid>` for an API
-- key), and every query names it. No role gets DELETE (D6); expired rows are overwritten in place.

CREATE TABLE api_idempotency (
  principal text NOT NULL CHECK (principal ~ '^(user|key):[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'),
  idempotency_key text NOT NULL CHECK (idempotency_key ~ '^[A-Za-z0-9_-]{16,64}$'),
  operation text NOT NULL,                             -- the route template, e.g. 'POST /v1/client/orgs'
  request_sha256 bytea NOT NULL CHECK (octet_length(request_sha256) = 32),
  status smallint CHECK (status BETWEEN 200 AND 599), -- NULL only inside the claiming transaction
  response jsonb,
  created_at timestamptz NOT NULL DEFAULT now(),
  expires_at timestamptz NOT NULL DEFAULT now() + interval '24 hours',
  PRIMARY KEY (principal, idempotency_key));
CREATE INDEX api_idempotency_expiry_idx ON api_idempotency (expires_at);

GRANT SELECT, INSERT, UPDATE ON api_idempotency TO ever_ops_app;

-- A magic link opens a session only on the origin it was requested for: a link mailed for `web` cannot
-- open an `admin` (staff) session, and the reverse. NULL = a link
-- issued before this migration (accepted on either origin until it expires, ≤ 15 minutes).
ALTER TABLE login_tokens ADD COLUMN origin text CHECK (origin IS NULL OR origin IN ('web', 'admin'));
