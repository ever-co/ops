# Ever Now event schemas (copied)

These files are **copies** of Ever Now's published webhook contract (Ever Now spec 033, the webhook catalogue):
the JSON Schemas of the events Ever Ops consumes for purchases, and Ever Now's own fixtures for them.

|               |                                                                      |
| ------------- | -------------------------------------------------------------------- |
| Source repo   | `ever-co/now` (Apache-2.0)                                           |
| Source path   | `contracts/events/*.schema.json`, `contracts/events/fixtures/*.json` |
| Source commit | `91ca1359d5e9791857624927569cd387ad21d2fc` (`develop`, 2026-12-08)   |

Copied, byte for byte:

- `time.slot_won.v2.schema.json` + `.valid.json`, `.invalid-missing-slot-id.json`, `.invalid-missing-sale.json`
- `time.slot_started.v1.schema.json` + `.valid.json`
- `time.slot_ended.v2.schema.json` + `.valid.json`
- `time.slot_cancelled.v2.schema.json` + `.valid.json`, `.valid-capture-declined.json`
- `slot.contact_exchange_ready.v2.schema.json` + `.valid.json`
- `listing.updated.v1.schema.json` + `.valid.json`, `.valid-fixed-price.json` (the price read-back, `listed.rs`)

What they are for:

- `crates/contracts/evernow` reads every valid fixture into its typed payloads (`events.rs`), so a field Ever Ops
  relies on cannot drift from the schema unnoticed.
- `crates/plugins/evernow-fake` validates every sale event it emits against these schemas, so the test double
  cannot drift from what Ever Now really sends.

To re-sync: copy the same files again from a newer commit, update the commit above, run
`cargo test -p ever-ops-evernow-api -p ever-ops-plugin-evernow-fake`.
