# Vendored: the agent manifest schema

| | |
|---|---|
| File | `agent.v1.json` (`$id` `https://ops.ever.co/schemas/agent/v1.json`, `x-schema-revision` 1.3.0) |
| Source | `ever-works/agent-template`, `schema/agent.v1.json` |
| Tag | `kit-v0.3.0` = `ad3261b85aaf5911326e9c93c764319922b8db71` |
| SHA-256 | `13306bbe489e501e31c389ebe25d195d5d9681dd21ca9fe22f71c625aabe66e4` |
| Licence | Apache-2.0 (Ever Co. LTD., see the source repository's `LICENSE` / `NOTICE`) |

Byte-identical to the tagged file (the catalogue crate's unit test checks the SHA-256 of this copy). The canonical
copy is the template's (its `schema/README.md` says so); this copy changes only by a re-sync.

**Re-sync:** `git -C <agent-template checkout> show <tag>:schema/agent.v1.json > crates/domain/catalog/schema/agent.v1.json`,
then update the tag, sha and SHA-256 above and `SCHEMA_SHA256` in `src/lock.rs`.

Ever Ops imports `agent.lock.json` (the manifest with every default filled, plus `managed`, features, skills, MCP pins
and prompts), never raw TOML — `src/lock.rs` validates the lock's `manifest` against this schema.
