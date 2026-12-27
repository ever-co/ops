-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #17 (data-model §7): legacy import bookkeeping (data-model §4.12) — used once per provider that
-- brings a legacy catalogue (for example a provider's Strapi `employee` rows, technologies and their files).
-- Staff / CLI only (`ever-ops-cli import-legacy-catalog`): no app grant; `legacy_import_runs` is listed in
-- tools/tenancy-exempt.txt. Every table is append-only apart from the run's own status and report.

CREATE TABLE legacy_import_runs (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- whose catalogue the run imports
  export_sha256 bytea NOT NULL CHECK (length(export_sha256) = 32),
  export_created_at timestamptz NOT NULL,
  started_at timestamptz NOT NULL DEFAULT now(), finished_at timestamptz,
  status text NOT NULL CHECK (status IN ('running','succeeded','failed')),
  report jsonb,                                        -- counts per type / locale, parity results
  CHECK ((status = 'running') = (finished_at IS NULL)));
CREATE UNIQUE INDEX legacy_import_runs_done_key ON legacy_import_runs (provider_id, export_sha256)
  WHERE status = 'succeeded';                          -- re-running the same export is a no-op (§10 step 1)

CREATE TABLE legacy_import_raw (                      -- every Strapi row verbatim: the zero-loss guarantee
  run_id uuid NOT NULL REFERENCES legacy_import_runs(id),
  strapi_type text NOT NULL,
  document_id text NOT NULL, locale text NOT NULL,
  published boolean NOT NULL, row_id int NOT NULL,
  data jsonb NOT NULL, links jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(links) = 'array'),
  PRIMARY KEY (run_id, strapi_type, document_id, locale, published));
CREATE TRIGGER legacy_import_raw_append_only BEFORE UPDATE OR DELETE ON legacy_import_raw
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

CREATE TABLE legacy_id_map (
  strapi_type text NOT NULL, document_id text NOT NULL,
  target_table text NOT NULL CHECK (target_table IN ('people','tech_categories','technologies','media_assets')),
  target_id uuid NOT NULL,
  first_run_id uuid NOT NULL REFERENCES legacy_import_runs(id),
  PRIMARY KEY (strapi_type, document_id, target_table));
CREATE TRIGGER legacy_id_map_append_only BEFORE UPDATE OR DELETE ON legacy_id_map
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
