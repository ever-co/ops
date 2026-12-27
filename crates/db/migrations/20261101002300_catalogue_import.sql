-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): agent releases as the agent registry hands them over.
--
-- (1) Release versions follow the agent manifest's semver (agent.v1.json `$defs.semver`, agent-repo-spec §10.1):
-- a first release is a release candidate on `stage` (`0.1.0-rc.1`, §8.1 / V16), which the data model's
-- `^\d+\.\d+\.\d+$` refused. Additive: every version the old CHECK accepted still passes.
--
-- (2) The release records what the registry verified (agent-repo-spec §9.1 `agent_releases`): the channel the
-- release serves (`dev` | `stage` | `stable` — rc releases serve trials and internal clients, stable ones are
-- listed), the SHA-256 of the imported `agent.lock.json`, the kit's `manifest_sha256` and the runtime digest.
-- Existing rows (the seeds' `0.0.0` placeholders) are `stable` with no lock. Releases stay immutable apart from
-- their status (`agent_releases_guard`, extended here to the new columns).

ALTER TABLE agent_releases DROP CONSTRAINT agent_releases_version_check;
ALTER TABLE agent_releases ADD CONSTRAINT agent_releases_version_check
  CHECK (version ~ '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$');

ALTER TABLE agent_releases
  ADD COLUMN channel text NOT NULL DEFAULT 'stable' CHECK (channel IN ('dev','stage','stable')),
  ADD COLUMN lock_sha256 text CHECK (lock_sha256 IS NULL OR lock_sha256 ~ '^[0-9a-f]{64}$'),
  ADD COLUMN manifest_sha256 text,
  ADD COLUMN runtime_digest text;

CREATE OR REPLACE FUNCTION agent_releases_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    NEW.provider_id := coalesce(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id));
  END IF;
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id),
                               'agent ' || NEW.agent_profile_id);
  IF TG_OP = 'UPDATE' AND (NEW.agent_profile_id, NEW.version, NEW.git_tag, NEW.git_sha, NEW.manifest, NEW.eval_report,
                           NEW.base_image, NEW.released_at, NEW.channel, NEW.lock_sha256, NEW.manifest_sha256,
                           NEW.runtime_digest)
       IS DISTINCT FROM (OLD.agent_profile_id, OLD.version, OLD.git_tag, OLD.git_sha, OLD.manifest, OLD.eval_report,
                         OLD.base_image, OLD.released_at, OLD.channel, OLD.lock_sha256, OLD.manifest_sha256,
                         OLD.runtime_digest) THEN
    RAISE EXCEPTION 'a release is immutable; only its status (available / deprecated / blocked) may change';
  END IF;
  RETURN NEW;
END $$;
