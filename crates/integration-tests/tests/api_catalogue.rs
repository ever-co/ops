// SPDX-License-Identifier: Apache-2.0
#![allow(
    clippy::print_stderr,
    reason = "the suite prints its evidence: operation counts"
)]
//! Linked profiles + operational definitions + teams (api-spec §4.1, §4.4a, §5A.2, §6.2):
//! every answer checked against `/v1/openapi.json`, every catalogue and public operation exercised.
//!
//! Covers: humans, operated and automated agents (the provider's acceptance, certified operators for
//! the switch back), teams with mixed members (same provider, operator per operated agent, acceptance
//! per automated agent) and the composition guard; publication with Ever Ops moderation; the public
//! read of operational facts with ETags and **no price**; the read-only Ever Now listing mirror with
//! `source` + `read_at`; and that **no endpoint accepts a price** (unknown field → `422`).

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req, totp_now};
use serde_json::json;

fn expect(a: &Answer, status: StatusCode, what: &str) -> Result<()> {
    ensure!(
        a.status == status,
        "{what}: expected {status}, got {} {}",
        a.status,
        a.json
    );
    Ok(())
}

fn expect_code(a: &Answer, status: StatusCode, code: &str, what: &str) -> Result<()> {
    ensure!(
        a.status == status && a.code() == code,
        "{what}: expected {status} `{code}`, got {} {}",
        a.status,
        a.json
    );
    Ok(())
}

fn rev(a: &Answer) -> Result<String> {
    a.json["rev"].as_str().map(ToOwned::to_owned).context("rev")
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn catalogue_linked_profiles_teams_public_and_mirror() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let owner = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&owner, "/v1/provider/2fa").await?;
    let base = "/v1/provider/agency-a/catalog";

    // ── humans ────────────────────────────────────────────────────────────────────────────────────
    let ada = json!({ "slug": "ada-a", "first_name": "Ada", "last_name": "Lovelace", "display_name": "Ada L.",
                      "kind": "employee", "title": "Senior Engineer", "human_role": "senior_engineer",
                      "upwork_url": "https://www.upwork.com/freelancers/ada",
                      "ever_now_url": "https://now.ever.co/@ada-a" });
    let h = api
        .post(
            &format!("{base}/humans"),
            Req::as_(&owner)
                .header("idempotency-key", "human-ada-a-0000001")
                .json(ada.clone()),
        )
        .await?;
    expect(&h, StatusCode::CREATED, "create human")?;
    ensure!(
        h.json["sold_alone_in_ops"] == true
            && h.json["publication"] == "draft"
            && h.json["ever_now_url"] == "https://now.ever.co/@ada-a",
        "{}",
        h.json
    );
    // the Ever Now human profile is an Ever Now URL, nothing else (control)
    expect_code(
        &api.post(
            &format!("{base}/humans"),
            Req::as_(&owner).idem().json(
                json!({ "slug": "bad-url", "first_name": "B", "last_name": "U",
                "display_name": "B U.", "kind": "employee", "title": "Engineer",
                "ever_now_url": "https://upwork.com/bad-url" }),
            ),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a non-Ever Now profile URL",
    )?;
    let again = api
        .post(
            &format!("{base}/humans"),
            Req::as_(&owner)
                .header("idempotency-key", "human-ada-a-0000001")
                .json(ada),
        )
        .await?;
    ensure!(
        again.status == StatusCode::CREATED && again.headers.get("idempotent-replayed").is_some(),
        "replay"
    );
    expect_code(
        &api.post(&format!("{base}/humans"), Req::as_(&owner).idem().json(json!({ "slug": "x-a", "first_name": "X", "last_name": "Y",
            "display_name": "X Y.", "kind": "employee", "title": "Engineer", "hourly_rate": 2900 }))).await?,
        StatusCode::UNPROCESSABLE_ENTITY, "validation", "a human has no rate in Ever Ops",
    )?;
    expect(
        &api.get(&format!("{base}/humans"), Req::as_(&owner)).await?,
        StatusCode::OK,
        "list humans",
    )?;
    let got = api
        .get(&format!("{base}/humans/ada-a"), Req::as_(&owner))
        .await?;
    expect(&got, StatusCode::OK, "get human")?;
    let patched = api
        .patch(
            &format!("{base}/humans/ada-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&got)?)
                .json(json!({ "title": "Lead Engineer" })),
        )
        .await?;
    expect(&patched, StatusCode::OK, "patch human")?;
    ensure!(patched.json["title"] == "Lead Engineer", "{}", patched.json);
    // an address in the older form without `@` (a server of an older release still writes it during a rollout) and sent
    // back unchanged, as the portal sends every field: kept as it is, and the rest of the edit goes through
    let bare = "https://now.ever.co/ada-a";
    sqlx::query("UPDATE people SET ever_now_url = $1 WHERE slug = 'ada-a'")
        .bind(bare)
        .execute(&api.sys)
        .await?;
    let got = api
        .get(&format!("{base}/humans/ada-a"), Req::as_(&owner))
        .await?;
    ensure!(got.json["ever_now_url"] == bare, "{}", got.json);
    let echoed = api
        .patch(
            &format!("{base}/humans/ada-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&got)?)
                .json(json!({ "title": "Staff Engineer", "ever_now_url": bare })),
        )
        .await?;
    expect(
        &echoed,
        StatusCode::OK,
        "an unchanged old-form address sent back",
    )?;
    ensure!(
        echoed.json["title"] == "Staff Engineer" && echoed.json["ever_now_url"] == bare,
        "{}",
        echoed.json
    );
    // a changed address is still checked: the old form is refused on write (control)
    expect_code(
        &api.patch(
            &format!("{base}/humans/ada-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&echoed)?)
                .json(json!({ "ever_now_url": "https://now.ever.co/ada-b" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a changed address in the old form",
    )?;
    let moved = api
        .patch(
            &format!("{base}/humans/ada-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&echoed)?)
                .json(json!({ "ever_now_url": "https://now.ever.co/@ada-a" })),
        )
        .await?;
    expect(&moved, StatusCode::OK, "a changed address in the `@` form")?;
    ensure!(
        moved.json["ever_now_url"] == "https://now.ever.co/@ada-a",
        "{}",
        moved.json
    );

    // ── agents: operated and automated; no price, titles, one provider ─────────────────────
    let agent = |slug: &str, managed: bool| {
        let mut a = json!({ "slug": slug, "name": "Jolt Test", "title": "Virtual Senior Full-Stack Engineer", "tier": "senior",
            "repo_full_name": format!("agency-a/agent-{slug}"), "avatar_path": "/avatars/jolt.png",
            "runtimes_supported": ["claude-code", "codex"], "runtime_default": "claude-code", "tech_list": "Rust, TypeScript",
            "good_at": ["APIs", "Tests", "Reviews"], "skills": ["Rust"], "experience_summary": "Ships APIs.",
            "track_record": [{ "project": "Ever Ops", "role": "API", "operator": "fx-a-op", "outcome": "Shipped", "from": "2026-10" }] });
        if managed {
            a["default_operator"] = json!("fx-a-op");
        } else {
            a["managed"] = json!(false);
        }
        a
    };
    let operated = api
        .post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(agent("jolt-a", true)),
        )
        .await?;
    expect(&operated, StatusCode::CREATED, "create operated agent")?;
    ensure!(
        operated.json["badge"] == "operated"
            && operated.json["default_operator"]["slug"] == "fx-a-op",
        "{}",
        operated.json
    );
    expect_code(
        &api.post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(agent("jolt-a", true)),
        )
        .await?,
        StatusCode::CONFLICT,
        "slug_taken",
        "slug taken",
    )?;
    let mut bad_title = agent("bad-a", true);
    bad_title["title"] = json!("Senior Engineer");
    expect_code(
        &api.post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(bad_title),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "title",
    )?;
    let mut priced = agent("priced-a", true);
    priced["price"] = json!(2900);
    expect_code(
        &api.post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(priced),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "no price on an agent",
    )?;
    let mut foreign_op = agent("foreign-a", true);
    foreign_op["default_operator"] = json!("fx-c-op");
    expect_code(
        &api.post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(foreign_op),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "provider_mismatch",
        "an operator of another provider",
    )?;
    let unaccepted = api
        .post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(agent("auto-a", false)),
        )
        .await?;
    expect_code(
        &unaccepted,
        StatusCode::CONFLICT,
        "unmanaged_not_accepted",
        "automated needs acceptance",
    )?;
    ensure!(
        unaccepted.json["consequences"]
            .as_str()
            .is_some_and(|c| c.contains("Your agency remains responsible")),
        "consequences shown"
    );
    let mut accepted = agent("auto-a", false);
    accepted["accept_responsibility"] = json!(true);
    let automated = api
        .post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(accepted),
        )
        .await?;
    expect(&automated, StatusCode::CREATED, "create automated agent")?;
    ensure!(
        automated.json["badge"] == "automated" && automated.json.get("default_operator").is_none(),
        "{}",
        automated.json
    );

    let list = api
        .get(
            &format!("{base}/agents?publication=draft"),
            Req::as_(&owner),
        )
        .await?;
    ensure!(
        list.json["items"].as_array().is_some_and(|a| a.len() == 2),
        "two drafts: {}",
        list.json
    );
    let jolt = api
        .get(&format!("{base}/agents/jolt-a"), Req::as_(&owner))
        .await?;
    expect(&jolt, StatusCode::OK, "get agent")?;
    expect_code(
        &api.patch(
            &format!("{base}/agents/jolt-a"),
            Req::as_(&owner)
                .header("if-match", "\"1\"")
                .json(json!({ "name": "Jolt" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "stale",
        "stale agent",
    )?;
    expect_code(
        &api.patch(
            &format!("{base}/agents/jolt-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&jolt)?)
                .json(json!({ "hourly_rate": 29 })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "no rate on an agent",
    )?;
    let jolt = api
        .patch(
            &format!("{base}/agents/jolt-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&jolt)?)
                .json(json!({ "card_blurb": "Operated by Agency A" })),
        )
        .await?;
    expect(&jolt, StatusCode::OK, "patch agent")?;

    // Operated ↔ Automated: back to Operated only with a certified operator.
    let pk = api
        .post(
            "/v1/provider/agency-a/api-keys",
            Req::as_(&owner)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["provider.catalog.write"] })),
        )
        .await?;
    let key = pk.json["key"].as_str().context("key")?.to_owned();
    expect_code(
        &api.post(
            &format!("{base}/agents/auto-a/managed"),
            Req::as_(&key).json(json!({ "managed": true, "default_operator": "fx-a-op" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "a key never switches managed",
    )?;
    expect_code(
        &api.post(
            &format!("{base}/agents/auto-a/managed"),
            Req::as_(&owner).json(json!({ "managed": true, "default_operator": "fx-a-op" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "operator not certified",
    )?;
    let mut sys = api.sys.acquire().await?;
    sqlx::query(
        "INSERT INTO operator_certifications (provider_id, person_id, agent_profile_id, certified_at, certified_by, evidence) \
         SELECT a.provider_id, p.id, a.id, now(), $1, '{\"test\": true}'::jsonb FROM agent_profiles a, people p \
         WHERE a.slug IN ('auto-a', 'jolt-a') AND p.slug = 'fx-a-op'",
    )
    .bind(t.provider_a_owner.0)
    .execute(&mut *sys)
    .await?;
    drop(sys);
    let switched = api
        .post(
            &format!("{base}/agents/auto-a/managed"),
            Req::as_(&owner).json(json!({ "managed": true, "default_operator": "fx-a-op" })),
        )
        .await?;
    expect(&switched, StatusCode::OK, "switch to operated")?;
    ensure!(switched.json["managed"] == true, "{}", switched.json);
    expect_code(
        &api.post(
            &format!("{base}/agents/auto-a/managed"),
            Req::as_(&owner).json(json!({ "managed": false })),
        )
        .await?,
        StatusCode::CONFLICT,
        "unmanaged_not_accepted",
        "back to automated needs acceptance",
    )?;
    let back = api
        .post(
            &format!("{base}/agents/auto-a/managed"),
            Req::as_(&owner).json(json!({ "managed": false, "accept_responsibility": true })),
        )
        .await?;
    ensure!(
        back.status == StatusCode::OK && back.json["badge"] == "automated",
        "{}",
        back.json
    );

    // ── teams: mixed members of one provider, billing mode mirrored, composition guard ─────────
    let team = api.post(&format!("{base}/teams"), Req::as_(&owner).idem().json(json!({ "slug": "squad-a", "name": "Squad A", "lead": "fx-a-lead", "tagline": "Ships" }))).await?;
    expect(&team, StatusCode::CREATED, "create team")?;
    ensure!(
        team.json["billing_mode"] == "team_rate"
            && team.json["billing_mode_label"] == "Billed as a team",
        "{}",
        team.json
    );
    expect_code(&api.post(&format!("{base}/teams"), Req::as_(&owner).idem().json(json!({ "slug": "squad-x", "name": "Squad X", "lead": "fx-a-lead", "team_hourly_usd": 85 }))).await?, StatusCode::UNPROCESSABLE_ENTITY, "validation", "no team rate in Ever Ops")?;
    expect_code(
        &api.patch(
            &format!("{base}/teams/squad-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&team)?)
                .json(json!({ "billing_mode": "per_member" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "billing mode is Ever Now's",
    )?;
    let team = api
        .patch(
            &format!("{base}/teams/squad-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&team)?)
                .json(json!({ "name": "Squad Alpha", "concurrency": 2 })),
        )
        .await?;
    expect(&team, StatusCode::OK, "patch team")?;
    let members = json!({ "members": [
        { "member_kind": "human", "ref": "fx-a-lead", "role": "lead", "hours_share_pct": 40 },
        { "member_kind": "agent", "ref": "jolt-a", "role": "engineer", "operator": "fx-a-op" },
        { "member_kind": "agent", "ref": "auto-a", "role": "qa", "accept_responsibility": true }
    ]});
    let with = api
        .put(
            &format!("{base}/teams/squad-a/members"),
            Req::as_(&owner)
                .header("if-match", &rev(&team)?)
                .json(members),
        )
        .await?;
    expect(&with, StatusCode::OK, "set members")?;
    ensure!(
        with.json["badges"] == json!(["team", "operated", "automated"])
            && with.json["members"].as_array().map(Vec::len) == Some(3),
        "{}",
        with.json
    );
    // an editor that does not show the hours share (the provider portal) never wipes it
    let with = api
        .put(
            &format!("{base}/teams/squad-a/members"),
            Req::as_(&owner)
                .header("if-match", &rev(&with)?)
                .json(json!({ "members": [
                    { "member_kind": "human", "ref": "fx-a-lead", "role": "lead" },
                    { "member_kind": "agent", "ref": "jolt-a", "role": "engineer", "operator": "fx-a-op" },
                    { "member_kind": "agent", "ref": "auto-a", "role": "qa", "accept_responsibility": true }
                ]})),
        )
        .await?;
    expect(&with, StatusCode::OK, "members again, without the share")?;
    let share: Option<i32> = sqlx::query_scalar(
        "SELECT m.hours_share_pct FROM team_members m JOIN people p ON p.id = m.person_id \
         JOIN teams t ON t.id = m.team_id WHERE t.slug = 'squad-a' AND p.slug = 'fx-a-lead' AND upper_inf(m.active_during)",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        share == Some(40),
        "the stored hours share was wiped: {share:?}"
    );
    expect_code(
        &api.put(&format!("{base}/teams/squad-a/members"), Req::as_(&owner).header("if-match", &rev(&with)?).json(json!({ "members": [
            { "member_kind": "agent", "ref": "fx-c-operated", "role": "engineer", "operator": "fx-a-op" } ] }))).await?,
        StatusCode::UNPROCESSABLE_ENTITY, "provider_mismatch", "a member of another provider",
    )?;
    let check = api
        .get(&format!("{base}/teams/squad-a/check"), Req::as_(&owner))
        .await?;
    expect(&check, StatusCode::OK, "composition")?;
    ensure!(
        check.json["ok"] == false
            && check.json["checks"]
                .to_string()
                .contains("no available current release"),
        "{}",
        check.json
    );
    expect_code(
        &api.post(&format!("{base}/teams/squad-a/publish"), Req::as_(&owner))
            .await?,
        StatusCode::CONFLICT,
        "team_incomplete",
        "publish needs a passing guard",
    )?;
    expect(
        &api.get(&format!("{base}/teams"), Req::as_(&owner)).await?,
        StatusCode::OK,
        "list teams",
    )?;
    expect(
        &api.get(&format!("{base}/teams/squad-a"), Req::as_(&owner))
            .await?,
        StatusCode::OK,
        "get team",
    )?;

    // ── publication + moderation (an external provider waits for Ever Ops) ──────────────────────────
    expect_code(
        &api.post(
            &format!("{base}/agents/jolt-a/publish?channel=ever_now"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "feature_disabled",
        "List on Ever Now needs the `ever_now.seller_workspace` flag (on in tests/ever_now_listing.rs)",
    )?;
    let published = api
        .post(
            &format!("{base}/agents/jolt-a/publish?channel=provider_site"),
            Req::as_(&owner),
        )
        .await?;
    expect(&published, StatusCode::OK, "publish")?;
    ensure!(
        published.json["moderation"] == "pending",
        "an external provider waits for moderation: {}",
        published.json
    );
    expect_code(
        &api.get("/v1/public/agents/jolt-a", Req::anonymous())
            .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "pending is not public",
    )?;
    api.make_staff("mod@ever.test", &["platform.catalog.moderate"])
        .await?;
    let staff = api.sign_in("mod@ever.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;
    let pending = api
        .get(
            "/v1/staff/catalog/agents?moderation=pending",
            Req::as_(&staff),
        )
        .await?;
    ensure!(
        pending.json["items"]
            .as_array()
            .is_some_and(|i| i.iter().any(|e| e["slug"] == "jolt-a")),
        "{}",
        pending.json
    );
    expect(
        &api.get("/v1/staff/catalog/humans", Req::as_(&staff))
            .await?,
        StatusCode::OK,
        "staff humans",
    )?;
    expect(
        &api.get(
            "/v1/staff/catalog/teams?provider=agency-a",
            Req::as_(&staff),
        )
        .await?,
        StatusCode::OK,
        "staff teams",
    )?;
    expect_code(
        &api.post(
            "/v1/staff/catalog/agents/jolt-a/moderation",
            Req::as_(&staff).json(json!({ "decision": "request_changes" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a note is required",
    )?;
    let approved = api
        .post(
            "/v1/staff/catalog/agents/jolt-a/moderation",
            Req::as_(&staff).json(json!({ "decision": "approve" })),
        )
        .await?;
    ensure!(
        approved.status == StatusCode::OK && approved.json["moderation"] == "approved",
        "{}",
        approved.json
    );
    let public = api
        .get("/v1/public/agents/jolt-a", Req::anonymous())
        .await?;
    expect(&public, StatusCode::OK, "approved is public")?;
    ensure!(
        public.json["badge"] == "operated"
            && public.json["operator"]["slug"] == "fx-a-op"
            && public.json["provider"]["slug"] == "agency-a",
        "{}",
        public.json
    );
    ensure!(
        public
            .headers
            .get("cache-control")
            .and_then(|v| v.to_str().ok())
            == Some("public, max-age=60, stale-while-revalidate=300"),
        "public cache"
    );
    expect(
        &api.post(&format!("{base}/agents/jolt-a/unpublish"), Req::as_(&owner))
            .await?,
        StatusCode::OK,
        "unpublish",
    )?;
    expect_code(
        &api.get("/v1/public/agents/jolt-a", Req::anonymous())
            .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "unpublished",
    )?;
    let republished = api
        .post(&format!("{base}/agents/jolt-a/publish"), Req::as_(&owner))
        .await?;
    ensure!(
        republished.json["moderation"] == "approved",
        "approval kept: {}",
        republished.json
    );
    expect(
        &api.post(&format!("{base}/humans/ada-a/publish"), Req::as_(&owner))
            .await?,
        StatusCode::OK,
        "publish a human",
    )?;

    // ── the read-only mirror of the Ever Now listing ───────────────────────────────────────────────
    let empty = api
        .get(
            &format!("{base}/agents/jolt-a/price-mirror"),
            Req::as_(&owner),
        )
        .await?;
    ensure!(
        empty.status == StatusCode::OK && empty.json.get("listing").is_none(),
        "not listed yet: {}",
        empty.json
    );
    let mut sys = api.sys.acquire().await?;
    let link: uuid::Uuid = sqlx::query_scalar(
        "INSERT INTO ever_now_profile_links (provider_id, subject_kind, subject_id, workspace_ref, ever_now_account_ref, handle, \
           profile_url, kind, badges, sync_state) \
         SELECT provider_id, 'agent', id, 'ws-a', 'acct-jolt-a', 'jolt-a', 'https://now.ever.co/@jolt-a', \
           'agent', ARRAY['agent','operated'], 'active' FROM agent_profiles WHERE slug = 'jolt-a' RETURNING id",
    )
    .fetch_one(&mut *sys)
    .await?;
    sqlx::query(
        "INSERT INTO ever_now_price_mirror (profile_link_id, subject_kind, subject_ref, hourly_minor, block_offers, source_version, read_at) \
         SELECT $1, 'agent_profile', id, 2900, '[{\"hours\": 10, \"discount_bps\": 500}]'::jsonb, 'listing-v7', now() \
         FROM agent_profiles WHERE slug = 'jolt-a'",
    )
    .bind(link)
    .execute(&mut *sys)
    .await?;
    drop(sys);
    let mirror = api
        .get(
            &format!("{base}/agents/jolt-a/price-mirror"),
            Req::as_(&owner),
        )
        .await?;
    expect(&mirror, StatusCode::OK, "price mirror")?;
    let listing = &mirror.json["listing"];
    ensure!(
        listing["source"] == "ever_now"
            && listing["read_at"].is_string()
            && listing["source_version"] == "listing-v7",
        "{listing}"
    );
    ensure!(
        listing["hourly"]["amount_minor"] == 2900
            && listing["hourly"]["unit"] == "operated agent-hour",
        "{listing}"
    );
    ensure!(
        listing["block_discounts"][0]["discount_bps"] == 500,
        "{listing}"
    );
    expect(
        &api.get(
            &format!("{base}/teams/fx-a-team/price-mirror"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::OK,
        "team mirror route (static teams vs {{kind}})",
    )?;
    let links = api
        .get(&format!("{base}/ever-now-links"), Req::as_(&owner))
        .await?;
    ensure!(
        links.json["items"].as_array().is_some_and(|l| l
            .iter()
            .any(|x| x["handle"] == "jolt-a" && x["sync_state"] == "active")),
        "{}",
        links.json
    );

    // ── public reads: operational facts + Ever Now links, never a price ─────────────────────────────
    let providers = api.get("/v1/public/providers", Req::anonymous()).await?;
    let slugs: Vec<&str> = providers.json["items"]
        .as_array()
        .map(|p| p.iter().filter_map(|x| x["slug"].as_str()).collect())
        .unwrap_or_default();
    ensure!(
        slugs.contains(&"agency-a") && slugs.contains(&"agency-c") && !slugs.contains(&"agency-b"),
        "active providers only: {slugs:?}"
    );
    expect(
        &api.get("/v1/public/providers/agency-a", Req::anonymous())
            .await?,
        StatusCode::OK,
        "provider card",
    )?;
    let cards = api
        .get("/v1/public/agents?provider=agency-a", Req::anonymous())
        .await?;
    ensure!(
        cards.json["items"]
            .as_array()
            .is_some_and(|a| a.iter().all(|c| c["provider"]["slug"] == "agency-a")),
        "{}",
        cards.json
    );
    let fx = api
        .get("/v1/public/agents/jolt-a", Req::anonymous())
        .await?;
    ensure!(
        fx.json["ever_now"]["handle"] == "jolt-a",
        "the Ever Now link is public: {}",
        fx.json
    );
    for (path, body) in [("agents", &fx.json), ("cards", &cards.json)] {
        let text = body.to_string();
        ensure!(
            !text.contains("2900") && !text.contains("price") && !text.contains("discount"),
            "{path}: a public answer carries a price: {text}"
        );
    }
    expect(
        &api.get("/v1/public/people?provider=agency-a", Req::anonymous())
            .await?,
        StatusCode::OK,
        "people",
    )?;
    let person = api.get("/v1/public/people/ada-a", Req::anonymous()).await?;
    expect_code(
        &person,
        StatusCode::NOT_FOUND,
        "not_found",
        "a human of an external provider waits for moderation",
    )?;
    expect(
        &api.get("/v1/public/people/fx-a-lead", Req::anonymous())
            .await?,
        StatusCode::OK,
        "published person",
    )?;
    let teams = api
        .get("/v1/public/teams?provider=agency-a", Req::anonymous())
        .await?;
    ensure!(
        teams.json["items"]
            .as_array()
            .is_some_and(|t| t.iter().all(|x| x["billing_mode_explainer"].is_string())),
        "{}",
        teams.json
    );
    expect(
        &api.get("/v1/public/teams/fx-a-team", Req::anonymous())
            .await?,
        StatusCode::OK,
        "published team",
    )?;
    let feed = api
        .get("/v1/public/providers/agency-a/catalog", Req::anonymous())
        .await?;
    expect(&feed, StatusCode::OK, "feed")?;
    ensure!(
        feed.json["feed_version"] == 1 && !feed.json.to_string().contains("2900"),
        "{}",
        feed.json
    );
    let etag = feed
        .headers
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .context("etag")?
        .to_owned();
    expect(
        &api.get(
            "/v1/public/providers/agency-a/catalog",
            Req::anonymous().header("if-none-match", &etag),
        )
        .await?,
        StatusCode::NOT_MODIFIED,
        "feed 304",
    )?;
    let current = api
        .get(&format!("{base}/agents/jolt-a"), Req::as_(&owner))
        .await?;
    expect(
        &api.patch(
            &format!("{base}/agents/jolt-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&current)?)
                .json(json!({ "card_blurb": "Changed" })),
        )
        .await?,
        StatusCode::OK,
        "change a published agent",
    )?;
    let changed = api
        .get(
            "/v1/public/providers/agency-a/catalog",
            Req::anonymous().header("if-none-match", &etag),
        )
        .await?;
    expect(&changed, StatusCode::OK, "a change bumps the feed ETag")?;

    // ── coverage of the catalogue and public operations ───────────────────────────────────────────
    let _ = totp_now;
    // (the onboarding operations — applications, releases — prove their coverage in `api_onboarding`)
    let uncovered = api.contract.uncovered_where(|o| {
        (o.template.contains("/catalog") || o.template.starts_with("/v1/public/"))
            && !o.template.contains("/provider-applications")
            && !o.template.ends_with("/releases")
    });
    ensure!(
        uncovered.is_empty(),
        "catalogue operations never exercised: {uncovered:?}"
    );
    eprintln!(
        "catalogue: {} catalogue + public operations exercised and answered per contract",
        api.contract
            .operations()
            .iter()
            .filter(|o| o.template.contains("/catalog") || o.template.starts_with("/v1/public/"))
            .count()
    );
    api.world.db.drop_database().await?;
    Ok(())
}

/// Regressions, one case each: moderation bypass, public 500 on a non-public team member, stale
/// `managed` copies, duplicate / case-mismatched members, rules after publication, foreign
/// track-record operators, the unique-value message.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn catalogue_review_fixes_hold() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let owner = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&owner, "/v1/provider/2fa").await?;
    api.make_staff("mod@ever.test", &["platform.catalog.moderate"])
        .await?;
    let staff = api.sign_in("mod@ever.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;
    let base = "/v1/provider/agency-a/catalog";
    let agent = json!({ "slug": "mod-a", "name": "Mod Agent", "title": "Virtual Senior Engineer", "tier": "senior",
        "repo_full_name": "agency-a/agent-mod", "avatar_path": "/avatars/mod.png", "runtimes_supported": ["claude-code"],
        "runtime_default": "claude-code", "tech_list": "Rust", "default_operator": "fx-a-op" });
    expect(
        &api.post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(agent.clone()),
        )
        .await?,
        StatusCode::CREATED,
        "create mod-a",
    )?;

    // (2) unpublish → edit → publish does not skip moderation; a staff hide survives a publish.
    let publish = |slug: &str| format!("{base}/agents/{slug}/publish");
    expect(
        &api.post(&publish("mod-a"), Req::as_(&owner)).await?,
        StatusCode::OK,
        "publish",
    )?;
    let approve = api
        .post(
            "/v1/staff/catalog/agents/mod-a/moderation",
            Req::as_(&staff).json(json!({ "decision": "approve" })),
        )
        .await?;
    ensure!(approve.json["moderation"] == "approved", "{}", approve.json);
    expect(
        &api.get("/v1/public/agents/mod-a", Req::anonymous()).await?,
        StatusCode::OK,
        "approved is public",
    )?;
    expect(
        &api.post(&format!("{base}/agents/mod-a/unpublish"), Req::as_(&owner))
            .await?,
        StatusCode::OK,
        "unpublish",
    )?;
    let got = api
        .get(&format!("{base}/agents/mod-a"), Req::as_(&owner))
        .await?;
    let edited = api
        .patch(
            &format!("{base}/agents/mod-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&got)?)
                .json(json!({ "name": "Impersonator" })),
        )
        .await?;
    ensure!(
        edited.json["moderation"] == "pending",
        "an edit while unpublished resets: {}",
        edited.json
    );
    let again = api.post(&publish("mod-a"), Req::as_(&owner)).await?;
    ensure!(again.json["moderation"] == "pending", "{}", again.json);
    expect_code(
        &api.get("/v1/public/agents/mod-a", Req::anonymous()).await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "republished edit waits for moderation",
    )?;
    api.post(
        "/v1/staff/catalog/agents/mod-a/moderation",
        Req::as_(&staff).json(json!({ "decision": "approve" })),
    )
    .await?;
    let got = api
        .get(&format!("{base}/agents/mod-a"), Req::as_(&owner))
        .await?;
    let avatar = api
        .patch(
            &format!("{base}/agents/mod-a"),
            Req::as_(&owner)
                .header("if-match", &rev(&got)?)
                .json(json!({ "avatar_path": "/avatars/other.png" })),
        )
        .await?;
    ensure!(
        avatar.json["moderation"] == "pending",
        "an avatar is material: {}",
        avatar.json
    );
    let hidden = api
        .post(
            "/v1/staff/catalog/agents/mod-a/moderation",
            Req::as_(&staff).json(json!({ "decision": "hide", "note": "impersonation" })),
        )
        .await?;
    ensure!(hidden.json["moderation"] == "hidden", "{}", hidden.json);
    let republish = api.post(&publish("mod-a"), Req::as_(&owner)).await?;
    ensure!(
        republish.json["moderation"] == "hidden",
        "a publish never undoes a hide: {}",
        republish.json
    );

    // (8) a non-slug unique value says what it is; (7) a track-record operator is a person of this provider.
    let mut clash = agent.clone();
    clash["slug"] = json!("mod-b");
    let taken = api
        .post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(clash),
        )
        .await?;
    expect_code(
        &taken,
        StatusCode::CONFLICT,
        "taken",
        "repo_full_name in use",
    )?;
    ensure!(
        taken.json["detail"]
            .as_str()
            .is_some_and(|d| d.contains("repo_full_name")),
        "{}",
        taken.json
    );
    let mut foreign = agent.clone();
    foreign["slug"] = json!("mod-c");
    foreign["repo_full_name"] = json!("agency-a/agent-mod-c");
    foreign["track_record"] = json!([{ "project": "X", "role": "API", "operator": "fx-c-op", "outcome": "Done", "from": "2026-01" }]);
    expect_code(
        &api.post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(foreign),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "provider_mismatch",
        "a foreign track-record operator",
    )?;

    // (1) a member whose own profile is not public never breaks the public reads: it is left out.
    let mut sys = api.sys.acquire().await?;
    sqlx::query("UPDATE agent_profiles SET moderation = 'hidden' WHERE slug = 'fx-a-automated'")
        .execute(&mut *sys)
        .await?;
    let card = api
        .get("/v1/public/teams/fx-a-team", Req::anonymous())
        .await?;
    expect(&card, StatusCode::OK, "team with a hidden member")?;
    ensure!(
        card.json["members"].as_array().is_some_and(|m| m.len() == 2
            && m.iter()
                .all(|x| x["slug"].is_string() && x["slug"] != "fx-a-automated")),
        "{}",
        card.json
    );
    expect(
        &api.get("/v1/public/teams", Req::anonymous()).await?,
        StatusCode::OK,
        "public team list",
    )?;
    expect(
        &api.get("/v1/public/providers/agency-a/catalog", Req::anonymous())
            .await?,
        StatusCode::OK,
        "feed",
    )?;
    let check = api
        .get(&format!("{base}/teams/fx-a-team/check"), Req::as_(&owner))
        .await?;
    ensure!(
        check.json["ok"] == false
            && check.json["checks"]
                .to_string()
                .contains("agent fx-a-automated is not published"),
        "{}",
        check.json
    );
    sqlx::query("UPDATE agent_profiles SET moderation = 'approved' WHERE slug = 'fx-a-automated'")
        .execute(&mut *sys)
        .await?;
    drop(sys);

    // (4) a member listed twice is refused; members that stay keep their rows (matched by id).
    let team = api
        .get(&format!("{base}/teams/fx-a-team"), Req::as_(&owner))
        .await?;
    let ids_of = |a: &Answer| -> Vec<String> {
        a.json["members"]
            .as_array()
            .map(|m| {
                let mut ids: Vec<String> = m
                    .iter()
                    .filter_map(|x| x["id"].as_str().map(ToOwned::to_owned))
                    .collect();
                ids.sort();
                ids
            })
            .unwrap_or_default()
    };
    let ids_before = ids_of(&team);
    let seats = |lead: &str, op: &str| {
        json!({ "members": [
            { "member_kind": "human", "ref": lead, "role": "lead" },
            { "member_kind": "agent", "ref": "fx-a-operated", "role": "engineer", "operator": op },
            { "member_kind": "agent", "ref": "fx-a-automated", "role": "qa", "accept_responsibility": true } ] })
    };
    let mut twice = seats("fx-a-lead", "fx-a-op");
    twice["members"]
        .as_array_mut()
        .context("members")?
        .push(json!({ "member_kind": "human", "ref": "fx-a-lead", "role": "engineer" }));
    expect_code(
        &api.put(
            &format!("{base}/teams/fx-a-team/members"),
            Req::as_(&owner)
                .header("if-match", &rev(&team)?)
                .json(twice),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a member twice",
    )?;
    let upper = api
        .put(
            &format!("{base}/teams/fx-a-team/members"),
            Req::as_(&owner)
                .header("if-match", &rev(&team)?)
                .json(seats("fx-a-lead", "fx-a-op")),
        )
        .await?;
    expect(&upper, StatusCode::OK, "same members again")?;
    let ids_after = ids_of(&upper);
    ensure!(
        ids_before.len() == 3 && ids_before == ids_after,
        "rows kept: {ids_before:?} vs {ids_after:?}"
    );

    // (5) an uncertified operator is refused; a published team stays structurally sound.
    expect_code(
        &api.put(
            &format!("{base}/teams/fx-a-team/members"),
            Req::as_(&owner)
                .header("if-match", &rev(&upper)?)
                .json(seats("fx-a-lead", "fx-a-lead")),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "uncertified operator",
    )?;
    let mut no_lead = seats("fx-a-lead", "fx-a-op");
    no_lead["members"][0]["role"] = json!("engineer");
    expect_code(
        &api.put(
            &format!("{base}/teams/fx-a-team/members"),
            Req::as_(&owner)
                .header("if-match", &rev(&upper)?)
                .json(no_lead),
        )
        .await?,
        StatusCode::CONFLICT,
        "team_incomplete",
        "a published team keeps its lead",
    )?;

    // (3) a managed switch carries to the agent's live seats: the automated seat can be kept.
    let switched = api
        .post(
            &format!("{base}/agents/fx-a-operated/managed"),
            Req::as_(&owner).json(json!({ "managed": false, "accept_responsibility": true })),
        )
        .await?;
    expect(&switched, StatusCode::OK, "switch to automated")?;
    let team = api
        .get(&format!("{base}/teams/fx-a-team"), Req::as_(&owner))
        .await?;
    let seat = team.json["members"]
        .as_array()
        .and_then(|m| m.iter().find(|x| x["slug"] == "fx-a-operated"))
        .context("seat")?
        .clone();
    ensure!(
        seat["managed"] == false && seat["badge"] == "automated" && seat.get("operator").is_none(),
        "{seat}"
    );
    let mut keep = seats("fx-a-lead", "fx-a-op");
    keep["members"][1] = json!({ "member_kind": "agent", "ref": "fx-a-operated", "role": "engineer", "accept_responsibility": true });
    expect(
        &api.put(
            &format!("{base}/teams/fx-a-team/members"),
            Req::as_(&owner).header("if-match", &rev(&team)?).json(keep),
        )
        .await?,
        StatusCode::OK,
        "keep the switched agent",
    )?;

    // People: a material edit of an approved person goes back to moderation.
    let op = api
        .get(&format!("{base}/humans/fx-a-op"), Req::as_(&owner))
        .await?;
    let op = api
        .patch(
            &format!("{base}/humans/fx-a-op"),
            Req::as_(&owner)
                .header("if-match", &rev(&op)?)
                .json(json!({ "display_name": "Someone Else" })),
        )
        .await?;
    ensure!(op.json["moderation"] == "pending", "{}", op.json);

    api.world.db.drop_database().await?;
    Ok(())
}
