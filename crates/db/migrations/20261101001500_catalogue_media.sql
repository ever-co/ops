-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #16 (data-model §7): catalogue media, technology facets, entity revisions and Ever Ops's own
-- legal documents with their acceptances (data-model §4.11), then the foreign keys that waited for these tables:
-- `profile_technologies.technology_id`, the media keys of providers / people / agents / teams, and the
-- `legal_versions` keys of waivers and deploy consents. The per-locale publishing / revision columns of §4.11 are
-- added to `providers` here (people, agents, teams and catalog_categories got them in #8). RLS and grants at the end.
-- Agency website content (case studies, logos, jobs …) is NOT part of Ever Ops (§4.11 note): none of it is created.

CREATE TABLE media_assets (                           -- avatars, photos, team art, provider logos, technology icons
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid REFERENCES providers(id),           -- owner; NULL = platform asset
  path text NOT NULL UNIQUE,
  storage text NOT NULL CHECK (storage IN ('repo','object_store')),   -- object_store = EVER_OPS_STORAGE (s3 | fs)
  object_key text, mime text NOT NULL, bytes int CHECK (bytes IS NULL OR bytes >= 0),
  width int CHECK (width IS NULL OR width > 0), height int CHECK (height IS NULL OR height > 0),
  alt jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(alt) = 'object'),
  dark_media_id uuid REFERENCES media_assets(id),      -- light/dark pair
  same_in_dark boolean NOT NULL DEFAULT false,
  variants jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(variants) = 'array'),
  dominant text CHECK (dominant IS NULL OR dominant ~ '^#[0-9a-f]{6}$'),
  focal_point jsonb,
  legacy_path text,
  sha256 bytea CHECK (sha256 IS NULL OR length(sha256) = 32), legacy_strapi_file_id int UNIQUE,
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (storage <> 'object_store' OR object_key IS NOT NULL),
  CHECK (dark_media_id IS NULL OR NOT same_in_dark));
CREATE INDEX media_assets_provider_idx ON media_assets (provider_id) WHERE archived_at IS NULL;

CREATE TABLE tech_categories (                        -- platform-wide facets (curated by Ever Ops staff)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9][a-z0-9-]*$'),
  icon_label text, icon_path text, position_order int NOT NULL DEFAULT 0,
  tr jsonb NOT NULL, legacy_strapi_document_id text UNIQUE,
  published_rev int, draft_rev int, publish_at timestamptz, unpublished_at timestamptz,
  legacy_hidden boolean NOT NULL DEFAULT false, needs_fixes boolean NOT NULL DEFAULT false,
  published_locales locale_code[] NOT NULL DEFAULT '{en}', machine_translated locale_code[] NOT NULL DEFAULT '{}');

CREATE TABLE technologies (                           -- the chip vocabulary shared by every provider's catalogue
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9][a-z0-9.+#-]*$'),
  icon_label text, icon_path text, icon_media_id uuid REFERENCES media_assets(id),
  tech_category_id uuid REFERENCES tech_categories(id),
  tr jsonb NOT NULL,
  legacy_strapi_document_id text UNIQUE,
  published_rev int, draft_rev int, publish_at timestamptz, unpublished_at timestamptz,
  legacy_hidden boolean NOT NULL DEFAULT false, needs_fixes boolean NOT NULL DEFAULT false,
  published_locales locale_code[] NOT NULL DEFAULT '{en}', machine_translated locale_code[] NOT NULL DEFAULT '{}');
ALTER TABLE profile_technologies ADD CONSTRAINT profile_tech_fk FOREIGN KEY (technology_id) REFERENCES technologies(id);

CREATE TABLE entity_revisions (                       -- every catalogue save, immutable
  entity_type text NOT NULL CHECK (entity_type IN ('person','agent_profile','team','provider','catalog_category',
                                                   'tech_category','technology','legal_version')),
  entity_id uuid NOT NULL,
  rev int NOT NULL CHECK (rev > 0),
  provider_id uuid REFERENCES providers(id),           -- owner (NULL for platform entities)
  data jsonb NOT NULL, i18n jsonb NOT NULL DEFAULT '{}'::jsonb,
  author_user_id uuid NOT NULL REFERENCES users(id), note text,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (entity_type, entity_id, rev));
CREATE TRIGGER entity_revisions_append_only BEFORE UPDATE OR DELETE ON entity_revisions
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

-- per-locale publishing and revision columns on providers
ALTER TABLE providers ADD COLUMN published_rev int;
ALTER TABLE providers ADD COLUMN draft_rev int;
ALTER TABLE providers ADD COLUMN publish_at timestamptz;
ALTER TABLE providers ADD COLUMN unpublished_at timestamptz;
ALTER TABLE providers ADD COLUMN legacy_hidden boolean NOT NULL DEFAULT false;
ALTER TABLE providers ADD COLUMN needs_fixes boolean NOT NULL DEFAULT false;
ALTER TABLE providers ADD COLUMN published_locales locale_code[] NOT NULL DEFAULT '{en}';
ALTER TABLE providers ADD COLUMN machine_translated locale_code[] NOT NULL DEFAULT '{}';

CREATE TABLE legal_versions (                         -- Ever Ops's own documents (operations terms; commerce terms are Ever Now's)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  kind text NOT NULL CHECK (kind IN ('platform_terms','customer_terms','dpa','subprocessors','privacy','cookie',
                                     'trial_terms','operated_agents_addendum','provider_agreement',
                                     'gate_waiver_provider_decides','gate_waiver_no_gate','deploy_consent')),
  version text NOT NULL, effective_at timestamptz NOT NULL,
  package_ref text NOT NULL,                           -- legal package version + path; the text is never typed in admin
  material boolean NOT NULL DEFAULT false,
  summary_md text,
  publication publication_state NOT NULL DEFAULT 'draft',
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (kind, version));

CREATE TABLE legal_acceptances (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  legal_version_id uuid NOT NULL REFERENCES legal_versions(id),
  org_id uuid REFERENCES organizations(id), provider_id uuid REFERENCES providers(id),
  user_id uuid NOT NULL REFERENCES users(id),
  accepted_at timestamptz NOT NULL DEFAULT now(), ip_hash bytea,
  CHECK (num_nonnulls(org_id, provider_id) = 1));
CREATE TRIGGER legal_acceptances_append_only BEFORE UPDATE OR DELETE ON legal_acceptances
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

-- the foreign keys that waited for these tables
ALTER TABLE providers ADD CONSTRAINT providers_logo_media_fk FOREIGN KEY (logo_media_id) REFERENCES media_assets(id);
ALTER TABLE providers ADD CONSTRAINT providers_logo_dark_media_fk FOREIGN KEY (logo_dark_media_id) REFERENCES media_assets(id);
ALTER TABLE people ADD CONSTRAINT people_photo_media_fk FOREIGN KEY (photo_media_id) REFERENCES media_assets(id);
ALTER TABLE agent_profiles ADD CONSTRAINT agent_profiles_avatar_media_fk FOREIGN KEY (avatar_media_id) REFERENCES media_assets(id);
ALTER TABLE agent_profiles ADD CONSTRAINT agent_profiles_avatar_dark_media_fk FOREIGN KEY (avatar_dark_media_id) REFERENCES media_assets(id);
ALTER TABLE teams ADD CONSTRAINT teams_avatar_media_fk FOREIGN KEY (avatar_media_id) REFERENCES media_assets(id);
ALTER TABLE teams ADD CONSTRAINT teams_avatar_dark_media_fk FOREIGN KEY (avatar_dark_media_id) REFERENCES media_assets(id);
ALTER TABLE waiver_acceptances ADD CONSTRAINT waiver_acceptances_legal_fk FOREIGN KEY (legal_version_id) REFERENCES legal_versions(id);
ALTER TABLE deploy_consents ADD CONSTRAINT deploy_consents_legal_fk FOREIGN KEY (legal_version_id) REFERENCES legal_versions(id);

-- the legal document a waiver / consent names is the right kind and published
CREATE FUNCTION legal_kind_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  want text;
  lv legal_versions%ROWTYPE;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    RETURN NEW;                                        -- withdraw-only after insert (acceptance_guard)
  END IF;
  IF TG_TABLE_NAME = 'deploy_consents' THEN
    want := 'deploy_consent';
  ELSE
    want := 'gate_waiver_' || NEW.gate_mode::text;
  END IF;
  SELECT * INTO lv FROM legal_versions WHERE id = NEW.legal_version_id;
  IF lv.kind IS DISTINCT FROM want OR lv.publication <> 'published' THEN
    RAISE EXCEPTION '% must name a published % document (H29), got % %', TG_TABLE_NAME, want, lv.kind, lv.publication;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_legal BEFORE INSERT OR UPDATE ON waiver_acceptances FOR EACH ROW EXECUTE FUNCTION legal_kind_guard();
CREATE TRIGGER t_legal BEFORE INSERT OR UPDATE ON deploy_consents FOR EACH ROW EXECUTE FUNCTION legal_kind_guard();

-- media: a provider's own assets, or a platform asset; another provider's media only once that provider is active
CREATE FUNCTION media_owner_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  owner uuid;
BEGIN
  IF NEW.dark_media_id IS NOT NULL THEN
    SELECT provider_id INTO owner FROM media_assets WHERE id = NEW.dark_media_id;
    IF owner IS DISTINCT FROM NEW.provider_id THEN
      RAISE EXCEPTION 'the dark variant of a media asset belongs to the same owner';
    END IF;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON media_assets FOR EACH ROW EXECUTE FUNCTION media_owner_guard();
CREATE TRIGGER t_tr BEFORE INSERT OR UPDATE ON tech_categories FOR EACH ROW EXECUTE FUNCTION check_tr_locales();
CREATE TRIGGER t_tr BEFORE INSERT OR UPDATE ON technologies FOR EACH ROW EXECUTE FUNCTION check_tr_locales();

-- ---------------------------------------------------------------------------------------------------
-- Row-level security and grants. Platform tables (tech_categories, technologies, legal_versions) carry no tenant
-- key: the app reads them, staff routes write them.

ALTER TABLE media_assets ENABLE ROW LEVEL SECURITY;
CREATE POLICY catalogue_read ON media_assets FOR SELECT TO ever_ops_app
  USING (provider_id IS NULL OR provider_id = ANY (app_provider_ids())
         OR EXISTS (SELECT 1 FROM providers p WHERE p.id = media_assets.provider_id
                      AND p.status = 'active' AND p.archived_at IS NULL));
CREATE POLICY catalogue_write ON media_assets FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON media_assets FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE entity_revisions ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON entity_revisions FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

ALTER TABLE legal_acceptances ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON legal_acceptances FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));

GRANT SELECT, INSERT, UPDATE ON media_assets TO ever_ops_app;
GRANT SELECT, INSERT ON entity_revisions, legal_acceptances TO ever_ops_app;
GRANT SELECT ON tech_categories, technologies, legal_versions TO ever_ops_app;
