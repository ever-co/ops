-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #5 (data-model §7): the double-entry ledger (data-model §3.3; billing spec §6 — no money entry
-- at import, Ever Now settles per usage report). Ever Now's ledger crate is NOT copied (still proprietary): the
-- invariants the data model names are implemented here, fresh, as database constraints:
--   * append-only — accounts, entries, postings and idempotency claims refuse UPDATE / DELETE (D6);
--   * balanced — every entry has ≥ 2 postings summing to zero, in ONE unit (USD or MIN — minutes never mix with
--     money), each posting in its account's unit; checked at commit (deferred constraint triggers);
--   * named — an entry touching `rail:funds` names its rail; an entry touching a provider-attributable account
--     (`provider:*`, `rev:provider_services:*`, `rev:platform_usage:*`, `exp:channel_fee:*`, `min:pool:*`) names its
--     provider, and that provider IS the account's provider (billing R11 "provider isolation in money" as a constraint);
--   * chained — entries are serialised by an advisory lock, numbered in commit order, and `prev_hash` must equal the
--     previous entry's `hash`; at commit `hash` must equal the canonical hash (v1, `ledger_hash_v1`) of the entry's
--     header and ALL its postings, so a posting added to an old entry later breaks the chain and is refused;
--   * idempotent — `(kind, reference)` is claimed once; `ledger_post()` returns the original entry for a replay with
--     the same postings and refuses one with different postings (billing §6.4);
--   * open period — an entry needs an open accounting period (trigger added by #14 with `accounting_periods`).
-- `ledger_post()` is the one writer (worker / CLI); the Rust ledger crate wraps it. Kinds follow billing §6.3;
-- `ever.expiry_settle` is added to the enum here (additive; `ever.import` stays, retired, never posted).
-- No foreign keys into domain tables (the ledger stays independent of them; links are reference strings + the
-- `provider_id` / `pool_ref` dimensions).

ALTER TYPE ledger_entry_type ADD VALUE IF NOT EXISTS 'ever.expiry_settle' AFTER 'ever.payout';

CREATE TABLE ledger_account (
  id bigserial PRIMARY KEY,
  key text NOT NULL UNIQUE CHECK (key ~ '^[a-z][a-z_]*(:[A-Za-z0-9_.-]+)+$'),
  kind text NOT NULL CHECK (kind IN ('asset','liability','revenue','expense','memo')),
  currency text NOT NULL CHECK (currency IN ('USD','EUR','MIN')),
  provider_id uuid,                                    -- derived from the key (trigger), never typed
  org_id uuid,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((currency = 'MIN') = (kind = 'memo')));       -- minutes are memo accounts, money never is

CREATE TABLE ledger_entry (
  id bigserial PRIMARY KEY,                            -- re-assigned under the chain lock: commit order
  ulid text NOT NULL UNIQUE CHECK (ulid ~ '^[0-9A-HJKMNP-TV-Z]{26}$'),
  kind text NOT NULL CHECK (kind = ANY (enum_range(NULL::ledger_entry_type)::text[])),
  reference text,
  occurred_at timestamptz NOT NULL DEFAULT now(),
  prev_hash text NOT NULL CHECK (prev_hash ~ '^[0-9a-f]{64}$'),
  hash text NOT NULL UNIQUE CHECK (hash ~ '^[0-9a-f]{64}$'),
  platform_entity text NOT NULL CHECK (length(btrim(platform_entity)) > 0),   -- no default; e.g. 'ever-co'
  rail text CHECK (rail IS NULL OR rail = ANY (enum_range(NULL::rail_kind)::text[])),
  attestation_ref text CHECK (attestation_ref IS NULL OR length(btrim(attestation_ref)) > 0),
  provider_id uuid,                                    -- dimension (billing A4)
  pool_ref uuid,                                       -- the entitlement pool the entry concerns
  door pool_kind);                                     -- the pool kind a usage.split consumed

CREATE TABLE ledger_posting (
  id bigserial PRIMARY KEY,
  entry_id bigint NOT NULL REFERENCES ledger_entry(id),
  account_id bigint NOT NULL REFERENCES ledger_account(id),
  amount_minor bigint NOT NULL CHECK (amount_minor <> 0),   -- debit +, credit −
  currency text NOT NULL);

CREATE TABLE ledger_idempotency (
  kind text NOT NULL, reference text NOT NULL,
  entry_id bigint NOT NULL REFERENCES ledger_entry(id) ON DELETE RESTRICT,
  claimed_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (kind, reference));

CREATE INDEX ledger_posting_account ON ledger_posting (account_id);
CREATE INDEX ledger_posting_entry   ON ledger_posting (entry_id);
CREATE INDEX ledger_entry_reference ON ledger_entry (reference);
CREATE INDEX ledger_entry_kind_time ON ledger_entry (kind, occurred_at);
CREATE INDEX ledger_account_key_prefix ON ledger_account (key text_pattern_ops);
CREATE INDEX ledger_account_provider ON ledger_account (provider_id) WHERE provider_id IS NOT NULL;
CREATE INDEX ledger_entry_provider ON ledger_entry (provider_id, occurred_at) WHERE provider_id IS NOT NULL;
CREATE INDEX ledger_entry_pool ON ledger_entry (pool_ref) WHERE pool_ref IS NOT NULL;

-- ---------------------------------------------------------------------------------------------------
-- Append-only

CREATE FUNCTION ledger_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'the ledger is append-only: % on % refused (post a compensating entry)', TG_OP, TG_TABLE_NAME;
END $$;
CREATE TRIGGER ledger_immutable BEFORE UPDATE OR DELETE ON ledger_account FOR EACH ROW EXECUTE FUNCTION ledger_immutable();
CREATE TRIGGER ledger_immutable BEFORE UPDATE OR DELETE ON ledger_entry FOR EACH ROW EXECUTE FUNCTION ledger_immutable();
CREATE TRIGGER ledger_immutable BEFORE UPDATE OR DELETE ON ledger_posting FOR EACH ROW EXECUTE FUNCTION ledger_immutable();
CREATE TRIGGER ledger_immutable BEFORE UPDATE OR DELETE ON ledger_idempotency FOR EACH ROW EXECUTE FUNCTION ledger_immutable();

-- ---------------------------------------------------------------------------------------------------
-- Accounts: the provider / org dimension comes from the key (billing §6.2: field 3 of every provider key)

-- Whether an account key is provider-attributable (an entry touching it must name its provider).
CREATE FUNCTION ledger_key_needs_provider(k text) RETURNS boolean LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT k ~ '^(provider:[a-z_]+|rev:provider_services|rev:platform_usage|exp:channel_fee|min:pool):' $$;

CREATE FUNCTION ledger_account_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  field3 text := split_part(NEW.key, ':', 3);
  derived uuid;
  pool_org uuid;
BEGIN
  IF NEW.key ~ '^(provider:[a-z_]+|rev:provider_services|rev:platform_usage):' THEN
    IF field3 !~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' THEN
      RAISE EXCEPTION 'ledger account % must carry its provider id in field 3', NEW.key;
    END IF;
    derived := field3::uuid;
  ELSIF NEW.key ~ '^min:pool:' THEN
    -- a pool account belongs to the pool's provider and org (entitlement_pools, #13; resolved at run time)
    SELECT provider_id, org_id INTO derived, pool_org FROM entitlement_pools WHERE id::text = field3;
    IF NOT FOUND THEN
      RAISE EXCEPTION 'ledger account % names no entitlement pool', NEW.key;
    END IF;
    NEW.org_id := coalesce(NEW.org_id, pool_org);
  ELSIF NEW.key ~ '^liab:prepaid:' THEN
    NEW.org_id := coalesce(NEW.org_id, field3::uuid);   -- retired family (I12), kept readable
  END IF;
  IF derived IS NOT NULL THEN
    IF NEW.provider_id IS NOT NULL AND NEW.provider_id <> derived THEN
      RAISE EXCEPTION 'ledger account % names provider % but its key says %', NEW.key, NEW.provider_id, derived;
    END IF;
    NEW.provider_id := derived;
  ELSIF NEW.provider_id IS NOT NULL AND NOT ledger_key_needs_provider(NEW.key) THEN
    RAISE EXCEPTION 'ledger account % is not provider-attributable; provider_id must stay empty', NEW.key;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT ON ledger_account FOR EACH ROW EXECUTE FUNCTION ledger_account_guard();

CREATE FUNCTION ledger_posting_currency_matches() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  unit text;
BEGIN
  SELECT currency INTO unit FROM ledger_account WHERE id = NEW.account_id;
  IF unit IS DISTINCT FROM NEW.currency THEN
    RAISE EXCEPTION 'posting in % to an account kept in %', NEW.currency, unit;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_currency BEFORE INSERT ON ledger_posting FOR EACH ROW EXECUTE FUNCTION ledger_posting_currency_matches();

-- ---------------------------------------------------------------------------------------------------
-- The hash chain (canonical form v1). The Rust ledger crate must produce exactly this text.
--   header   = 'ops-ledger-v1' | prev_hash | ulid | kind | reference | occurred_at (UTC, microseconds, ISO 8601 'Z')
--              | platform_entity | rail | attestation_ref | provider_id | pool_ref | door        (NULL → empty)
--   postings = '<account key>=<amount_minor> <currency>' for every posting, sorted by key then amount, joined by '|'
--   hash     = lower-hex sha256( utf8( header || '#' || postings ) ), fields joined by '|'

CREATE FUNCTION ledger_hash_v1(prev_hash text, ulid text, kind text, reference text, occurred_at timestamptz,
                               platform_entity text, rail text, attestation_ref text, provider_id uuid, pool_ref uuid,
                               door text, postings text) RETURNS text
  LANGUAGE sql STABLE PARALLEL SAFE AS $$
  SELECT encode(sha256(convert_to(
    array_to_string(ARRAY['ops-ledger-v1', prev_hash, ulid, kind, coalesce(reference, ''),
      to_char(occurred_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"'), platform_entity, coalesce(rail, ''),
      coalesce(attestation_ref, ''), coalesce(provider_id::text, ''), coalesce(pool_ref::text, ''), coalesce(door, '')], '|')
    || '#' || postings, 'UTF8')), 'hex') $$;

-- The canonical postings text of a requested posting set: [{key, amount, currency}, …].
CREATE FUNCTION ledger_postings_text(postings jsonb) RETURNS text LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT coalesce(string_agg(p ->> 'key' || '=' || (p ->> 'amount')::bigint || ' ' || (p ->> 'currency'), '|'
                             ORDER BY p ->> 'key', (p ->> 'amount')::bigint), '')
  FROM jsonb_array_elements(postings) AS p $$;

-- The canonical postings text of a stored entry.
CREATE FUNCTION ledger_entry_postings_text(entry bigint) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT coalesce(string_agg(a.key || '=' || p.amount_minor || ' ' || p.currency, '|' ORDER BY a.key, p.amount_minor), '')
  FROM ledger_posting p JOIN ledger_account a ON a.id = p.account_id WHERE p.entry_id = entry $$;

CREATE FUNCTION ledger_entry_hash(entry bigint) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT ledger_hash_v1(e.prev_hash, e.ulid, e.kind, e.reference, e.occurred_at, e.platform_entity, e.rail,
                        e.attestation_ref, e.provider_id, e.pool_ref, e.door::text, ledger_entry_postings_text(e.id))
  FROM ledger_entry e WHERE e.id = entry $$;

-- The advisory-lock key that serialises the chain.
CREATE FUNCTION ledger_chain_lock() RETURNS void LANGUAGE sql AS $$ SELECT pg_advisory_xact_lock(7302152016) $$;

CREATE FUNCTION ledger_entry_chain() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  last_hash text;
BEGIN
  PERFORM ledger_chain_lock();
  -- under the lock: the newest committed (or own) entry is the predecessor; number this one after it
  SELECT hash INTO last_hash FROM ledger_entry ORDER BY id DESC LIMIT 1;
  IF NEW.prev_hash IS DISTINCT FROM coalesce(last_hash, repeat('0', 64)) THEN
    RAISE EXCEPTION 'ledger chain: prev_hash % does not follow the newest entry (%)', NEW.prev_hash,
      coalesce(last_hash, 'genesis');
  END IF;
  NEW.id := nextval(pg_get_serial_sequence('ledger_entry', 'id'));
  RETURN NEW;
END $$;
CREATE TRIGGER t_chain BEFORE INSERT ON ledger_entry FOR EACH ROW EXECUTE FUNCTION ledger_entry_chain();

-- At commit, per entry: balanced, one unit, rail and provider named, provider of every account = the entry's,
-- hash = canonical hash of header + all postings.
CREATE FUNCTION ledger_entry_verify(entry bigint) RETURNS void
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e ledger_entry%ROWTYPE;
  n int;
  total numeric;
  units int;
  bad text;
BEGIN
  SELECT * INTO e FROM ledger_entry WHERE id = entry;
  SELECT count(*), coalesce(sum(amount_minor), 0), count(DISTINCT currency) INTO n, total, units
    FROM ledger_posting WHERE entry_id = entry;
  IF n < 2 THEN
    RAISE EXCEPTION 'ledger entry % (%) has % posting(s): double entry needs at least two', e.ulid, e.kind, n;
  END IF;
  IF total <> 0 THEN
    RAISE EXCEPTION 'ledger entry % (%) does not balance: postings sum to %', e.ulid, e.kind, total;
  END IF;
  IF units <> 1 THEN
    RAISE EXCEPTION 'ledger entry % (%) mixes units: minutes and money are separate entries', e.ulid, e.kind;
  END IF;
  IF e.rail IS NULL AND EXISTS (SELECT 1 FROM ledger_posting p JOIN ledger_account a ON a.id = p.account_id
                                 WHERE p.entry_id = entry AND a.key = 'rail:funds') THEN
    RAISE EXCEPTION 'ledger entry % (%) moves rail:funds without naming its rail', e.ulid, e.kind;
  END IF;
  SELECT a.key INTO bad FROM ledger_posting p JOIN ledger_account a ON a.id = p.account_id
   WHERE p.entry_id = entry AND ledger_key_needs_provider(a.key) AND e.provider_id IS NULL LIMIT 1;
  IF bad IS NOT NULL THEN
    RAISE EXCEPTION 'ledger entry % (%) touches % without naming its provider (billing A4)', e.ulid, e.kind, bad;
  END IF;
  SELECT a.key INTO bad FROM ledger_posting p JOIN ledger_account a ON a.id = p.account_id
   WHERE p.entry_id = entry AND a.provider_id IS NOT NULL AND a.provider_id IS DISTINCT FROM e.provider_id LIMIT 1;
  IF bad IS NOT NULL THEN
    RAISE EXCEPTION 'ledger entry % (%) of provider % touches %, an account of another provider (R11)',
      e.ulid, e.kind, e.provider_id, bad;
  END IF;
  IF e.hash IS DISTINCT FROM ledger_entry_hash(entry) THEN
    RAISE EXCEPTION 'ledger entry % (%) hash does not match its header and postings (chain v1)', e.ulid, e.kind;
  END IF;
END $$;

CREATE FUNCTION ledger_entry_verify_trigger() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF TG_TABLE_NAME = 'ledger_entry' THEN
    PERFORM ledger_entry_verify(NEW.id);
  ELSE
    PERFORM ledger_entry_verify(NEW.entry_id);
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER t_verify AFTER INSERT ON ledger_entry
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION ledger_entry_verify_trigger();
CREATE CONSTRAINT TRIGGER t_verify AFTER INSERT ON ledger_posting
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION ledger_entry_verify_trigger();

-- ---------------------------------------------------------------------------------------------------
-- The writer

-- A ULID (Crockford base32): 48-bit millisecond time + 80 random bits.
CREATE FUNCTION ledger_new_ulid(at timestamptz DEFAULT clock_timestamp()) RETURNS text LANGUAGE plpgsql VOLATILE AS $$
DECLARE
  alphabet text := '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
  ms bigint := floor(extract(epoch FROM at) * 1000);
  rnd bytea := substring(uuid_send(gen_random_uuid()) FROM 1 FOR 10);
  acc numeric := 0;
  result text := '';
  i int;
BEGIN
  FOR i IN 0..9 LOOP                                   -- 10 characters of time (50 bits, the top 2 are zero)
    result := result || substr(alphabet, ((ms >> (5 * (9 - i))) & 31)::int + 1, 1);
  END LOOP;
  FOR i IN 0..9 LOOP                                   -- 80 random bits
    acc := acc * 256 + get_byte(rnd, i);
  END LOOP;
  FOR i IN 0..15 LOOP                                  -- 16 characters of randomness
    result := result || substr(alphabet, (floor(acc / power(32::numeric, 15 - i)) % 32)::int + 1, 1);
  END LOOP;
  RETURN result;
END $$;

-- Posts one balanced entry with its postings ([{key, kind, currency, amount}, …]; accounts are created on first
-- use) and claims (kind, reference). A replay with the same postings returns the original entry id; a replay with
-- different postings is refused. Runs in the caller's transaction (billing §6.5 rule 1).
CREATE FUNCTION ledger_post(p_kind text, p_reference text, p_platform_entity text, p_postings jsonb,
                            p_occurred_at timestamptz DEFAULT now(), p_rail text DEFAULT NULL,
                            p_provider_id uuid DEFAULT NULL, p_pool_ref uuid DEFAULT NULL, p_door pool_kind DEFAULT NULL,
                            p_attestation_ref text DEFAULT NULL, p_ulid text DEFAULT NULL) RETURNS bigint
  LANGUAGE plpgsql SET search_path = public, pg_temp AS $$
DECLARE
  claimed bigint;
  p jsonb;
  acct ledger_account%ROWTYPE;
  prev text;
  v_ulid text := coalesce(p_ulid, ledger_new_ulid(p_occurred_at));
  wanted text := ledger_postings_text(p_postings);
  new_id bigint;
BEGIN
  IF jsonb_typeof(p_postings) IS DISTINCT FROM 'array' THEN
    RAISE EXCEPTION 'ledger_post: postings must be a JSON array';
  END IF;
  IF p_reference IS NOT NULL THEN
    SELECT entry_id INTO claimed FROM ledger_idempotency WHERE kind = p_kind AND reference = p_reference;
    IF FOUND THEN
      IF ledger_entry_postings_text(claimed) = wanted THEN
        RETURN claimed;                                -- a replay: the original entry
      END IF;
      RAISE EXCEPTION 'ledger replay of (%, %) with different postings refused', p_kind, p_reference;
    END IF;
  END IF;
  FOR p IN SELECT * FROM jsonb_array_elements(p_postings) LOOP
    INSERT INTO ledger_account (key, kind, currency) VALUES (p ->> 'key', p ->> 'kind', p ->> 'currency')
      ON CONFLICT (key) DO NOTHING;
    SELECT * INTO acct FROM ledger_account WHERE key = p ->> 'key';
    IF acct.kind IS DISTINCT FROM p ->> 'kind' OR acct.currency IS DISTINCT FROM p ->> 'currency' THEN
      RAISE EXCEPTION 'ledger account % is % in %, not % in %', acct.key, acct.kind, acct.currency, p ->> 'kind',
        p ->> 'currency';
    END IF;
  END LOOP;
  PERFORM ledger_chain_lock();
  SELECT hash INTO prev FROM ledger_entry ORDER BY id DESC LIMIT 1;
  prev := coalesce(prev, repeat('0', 64));
  INSERT INTO ledger_entry (ulid, kind, reference, occurred_at, prev_hash, hash, platform_entity, rail, attestation_ref,
                            provider_id, pool_ref, door)
  VALUES (v_ulid, p_kind, p_reference, p_occurred_at, prev,
          ledger_hash_v1(prev, v_ulid, p_kind, p_reference, p_occurred_at, p_platform_entity, p_rail, p_attestation_ref,
                         p_provider_id, p_pool_ref, p_door::text, wanted),
          p_platform_entity, p_rail, p_attestation_ref, p_provider_id, p_pool_ref, p_door)
  RETURNING id INTO new_id;
  INSERT INTO ledger_posting (entry_id, account_id, amount_minor, currency)
  SELECT new_id, a.id, (q ->> 'amount')::bigint, q ->> 'currency'
  FROM jsonb_array_elements(p_postings) AS q JOIN ledger_account a ON a.key = q ->> 'key';
  IF p_reference IS NOT NULL THEN
    INSERT INTO ledger_idempotency (kind, reference, entry_id) VALUES (p_kind, p_reference, new_id);
  END IF;
  RETURN new_id;
END $$;
REVOKE EXECUTE ON FUNCTION ledger_post(text, text, text, jsonb, timestamptz, text, uuid, uuid, pool_kind, text, text)
  FROM PUBLIC;
GRANT EXECUTE ON FUNCTION ledger_post(text, text, text, jsonb, timestamptz, text, uuid, uuid, pool_kind, text, text)
  TO ever_ops_worker;

-- Verifies the whole chain (`ever-ops-cli verify-ledger`, billing R7): returns the first broken entry, or NULL.
CREATE FUNCTION ledger_verify_chain() RETURNS TABLE (broken_entry bigint, reason text) LANGUAGE plpgsql STABLE AS $$
DECLARE
  e record;
  prev text := repeat('0', 64);
BEGIN
  FOR e IN SELECT id, prev_hash, hash FROM ledger_entry ORDER BY id LOOP
    IF e.prev_hash <> prev THEN
      broken_entry := e.id; reason := 'prev_hash does not link'; RETURN NEXT; RETURN;
    END IF;
    IF e.hash <> ledger_entry_hash(e.id) THEN
      broken_entry := e.id; reason := 'hash does not match header and postings'; RETURN NEXT; RETURN;
    END IF;
    prev := e.hash;
  END LOOP;
END $$;

-- Row-level security for the ledger is enabled by #14 (accounting guard): app_provider_ids() exists only from #7.
