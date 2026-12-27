-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #6 (data-model §7): the webhook inbox (every inbound webhook stored before it is
-- processed; acknowledged only after the consumer transaction commits) and the mail outbox
-- (data-model §3.2). Fresh DDL from the data model.
--
-- The `hooks` binary role connects as `ever_ops_app` and may only INSERT into the inbox (never read it
-- back); the worker processes it. `webhook_inbox.provider_id` is a dimension filled after parsing, kept
-- without a foreign key (infrastructure stays independent of domain tables, like the ledger) and listed
-- in tools/tenancy-exempt.txt (the app role cannot SELECT it).

CREATE TABLE webhook_inbox (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  source text NOT NULL CHECK (source IN ('stripe','ever_now','ever_works','github','slack','telegram',
                                         'discord','linear','plane','email','gauzy','ever_one')),
                                            -- ever_one = Provisioner / gateway events; gauzy only with the
                                            --   `gauzy.sync` flag (off by default)
  provider_id uuid,                         -- the agency the event concerns, once known after parsing
  source_event text NOT NULL UNIQUE,        -- '<source>:<delivery id>' — a redelivery is a no-op
  event_type text NOT NULL,
  reference text,                           -- the sender's object id
  occurred_at timestamptz,
  received_at timestamptz NOT NULL DEFAULT now(),
  signature_ok boolean NOT NULL,
  raw jsonb NOT NULL,                       -- secrets redacted before insert
  acknowledged_at timestamptz,              -- set only after the consumer transaction commits
  attempts int NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  last_error text,
  CHECK (source_event LIKE source || ':%'));
CREATE INDEX webhook_inbox_pending ON webhook_inbox (id) WHERE acknowledged_at IS NULL;

CREATE TABLE mail_outbox (
  id text PRIMARY KEY,                      -- ULID
  to_address citext NOT NULL,
  template text NOT NULL,
  data jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  sent_at timestamptz,
  attempts int NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  last_error text,
  halted_at timestamptz);
CREATE INDEX mail_outbox_unsent ON mail_outbox (created_at) WHERE sent_at IS NULL;

-- Neither table is ever deleted from (D6; archiving completed rows is a separate job, data-model §8).
CREATE TRIGGER webhook_inbox_no_delete BEFORE DELETE ON webhook_inbox
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
CREATE TRIGGER mail_outbox_no_delete BEFORE DELETE ON mail_outbox
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

GRANT INSERT ON webhook_inbox TO ever_ops_app;
GRANT INSERT ON mail_outbox TO ever_ops_app;
