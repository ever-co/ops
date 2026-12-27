// SPDX-License-Identifier: Apache-2.0
#![allow(
    clippy::print_stderr,
    reason = "the suite prints its evidence: case and operation counts"
)]
//! Auth + orgs: every answer checked against `/v1/openapi.json` (the harness fails on
//! drift), every operation this suite owns exercised, and the generated provider × customer
//! isolation suite green — with its known-bad control (a planted leaky router) red on every case.
//!
//! Covers: customer sessions and keys (`ops_live_`), organizations (create with `Idempotency-Key`
//! replay / reuse, `If-Match` 428 / 409 / 200), members, key creation / listing / revocation;
//! provider members behind the second factor (enrol → confirm → present, lockout), provider
//! profile and keys (`ops_prov_`), one provider per request; staff behind `admin` + factor +
//! `platform.*` scopes (provider onboarding); the wrong surface for every kind of session.

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req, totp_now};
use ever_ops_integration_tests::isolation::{self, Attackers};
use serde_json::json;
use tower::ServiceExt as _;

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
    ensure!(
        a.headers.get("content-type").and_then(|v| v.to_str().ok())
            == Some("application/problem+json"),
        "{what}: a problem is application/problem+json"
    );
    ensure!(
        a.json["request_id"].is_string()
            && a.json["type"].as_str().is_some_and(|t| t.ends_with(code)),
        "{what}: problem shape {}",
        a.json
    );
    Ok(())
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn auth_orgs_providers_staff_contract_and_isolation() -> Result<()> {
    // The Ever Now seller-workspace flag is ON, so the generated isolation suite also covers the "List on
    // Ever Now" routes. Ever Now itself is never reached: every isolation case is
    // refused before a handler calls out, and the routes' own behaviour is proven in `ever_now_listing`.
    let api = Api::with_env(&[
        ("EVER_OPS_FLAGS", "ever_now.seller_workspace"),
        ("EVER_OPS_EVER_NOW_URL", "http://127.0.0.1:9"),
        (
            "EVER_OPS_CONNECTORS_KEK",
            "0000000000000000000000000000000000000000000000000000000000000002",
        ),
    ])
    .await?;
    ensure!(
        api.contract
            .operations()
            .iter()
            .any(|o| o.template.contains("/ever-now/listings/")),
        "the flag puts the Ever Now routes in the document"
    );
    let t = api.world.t.clone();

    // ── meta + sign-in ──────────────────────────────────────────────────────────────────────
    expect(
        &api.get("/healthz", Req::anonymous()).await?,
        StatusCode::OK,
        "healthz",
    )?;
    expect(
        &api.get("/healthz/version", Req::anonymous()).await?,
        StatusCode::OK,
        "version",
    )?;
    let meta = api.get("/v1/meta", Req::anonymous()).await?;
    expect(&meta, StatusCode::OK, "meta")?;
    ensure!(meta.json["commerce"] == false, "no commerce: {}", meta.json);
    let doc = api
        .get("/v1/openapi.json?surface=client", Req::anonymous())
        .await?;
    expect(&doc, StatusCode::OK, "openapi")?;
    ensure!(
        doc.json["paths"]
            .as_object()
            .is_some_and(|p| p.keys().all(|k| k.starts_with("/v1/client/"))),
        "surface filter"
    );
    let etag = doc
        .headers
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .context("etag")?
        .to_owned();
    let again = api
        .get(
            "/v1/openapi.json?surface=client",
            Req::anonymous().header("if-none-match", &etag),
        )
        .await?;
    expect(&again, StatusCode::NOT_MODIFIED, "If-None-Match → 304")?;
    expect_code(
        &api.post(
            "/v1/auth/magic-link",
            Req::anonymous().json(json!({ "email": "nope" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_email",
        "bad e-mail keeps the web's code",
    )?;
    // No OIDC issuer configured here (magic link only, the default): both OIDC steps answer 404. The
    // relying party itself is proven against a fake issuer in `signin_oidc`.
    expect_code(
        &api.post(
            "/v1/auth/oidc/rauthy/authorize",
            Req::anonymous().json(json!({ "origin": "web" })),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "an issuer that is not configured cannot start",
    )?;
    expect_code(
        &api.post(
            "/v1/auth/oidc/ever_id/exchange",
            Req::anonymous().json(json!({ "code": "c", "state": "s", "state_cookie": "x.y" })),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "an issuer that is not configured cannot finish",
    )?;

    let buyer_a = api.sign_in(&t.org_a_owner.1, "web").await?;
    let buyer_b = api.sign_in("buyer-b@example.test", "web").await?;
    let owner_a = api.sign_in(&t.provider_a_owner.1, "web").await?;
    expect(
        &api.get("/v1/me", Req::as_(&buyer_a)).await?,
        StatusCode::OK,
        "/v1/me",
    )?;
    expect_code(
        &api.get("/v1/me", Req::anonymous()).await?,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
        "anonymous /v1/me",
    )?;

    // ── customer surface ──────────────────────────────────────────────────────────────────────
    let me = api.get("/v1/client/me", Req::as_(&buyer_a)).await?;
    expect(&me, StatusCode::OK, "client me")?;
    ensure!(
        me.json["memberships"]
            .as_array()
            .is_some_and(|m| m.len() == 1 && m[0]["role"] == "owner"),
        "{}",
        me.json
    );
    let orgs = api.get("/v1/client/orgs", Req::as_(&buyer_a)).await?;
    ensure!(
        orgs.json["items"].as_array().map(Vec::len) == Some(1),
        "my orgs: {}",
        orgs.json
    );

    let idem = "create-org-0000000000000001";
    let body = json!({ "name": "Initech Labs", "website": "https://initech.example" });
    let missing_key = api
        .post("/v1/client/orgs", Req::as_(&buyer_a).json(body.clone()))
        .await?;
    expect_code(
        &missing_key,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "Idempotency-Key required",
    )?;
    let created = api
        .post(
            "/v1/client/orgs",
            Req::as_(&buyer_a)
                .header("idempotency-key", idem)
                .json(body.clone()),
        )
        .await?;
    expect(&created, StatusCode::CREATED, "create org")?;
    let replay = api
        .post(
            "/v1/client/orgs",
            Req::as_(&buyer_a)
                .header("idempotency-key", idem)
                .json(body.clone()),
        )
        .await?;
    expect(&replay, StatusCode::CREATED, "replay")?;
    ensure!(
        replay.headers.get("idempotent-replayed").is_some()
            && replay.json["id"] == created.json["id"],
        "replay = same org"
    );
    expect_code(
        &api.post(
            "/v1/client/orgs",
            Req::as_(&buyer_a)
                .header("idempotency-key", idem)
                .json(json!({ "name": "Other" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "idempotency_key_reused",
        "same key, other body",
    )?;
    expect_code(
        &api.post(
            "/v1/client/orgs",
            Req::as_(&buyer_a)
                .idem()
                .json(json!({ "name": "X", "price": 19 })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "no endpoint accepts a price (unknown field)",
    )?;
    let new_org = created.json["id"].as_str().context("org id")?.to_owned();
    ensure!(
        created.json["slug"] == "initech-labs",
        "derived slug: {}",
        created.json
    );

    let org_path = format!("/v1/client/orgs/{new_org}");
    let got = api.get(&org_path, Req::as_(&buyer_a)).await?;
    expect(&got, StatusCode::OK, "get org (fresh membership)")?;
    let rev = got.json["rev"].as_str().context("rev")?.to_owned();
    expect_code(
        &api.patch(
            &org_path,
            Req::as_(&buyer_a).json(json!({ "name": "Initech" })),
        )
        .await?,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
        "PATCH without If-Match",
    )?;
    expect_code(
        &api.patch(
            &org_path,
            Req::as_(&buyer_a)
                .header("if-match", "\"1\"")
                .json(json!({ "name": "Initech" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "stale",
        "stale If-Match",
    )?;
    let patched = api
        .patch(
            &org_path,
            Req::as_(&buyer_a)
                .header("if-match", &format!("\"{rev}\""))
                .json(json!({ "name": "Initech", "website": null })),
        )
        .await?;
    expect(&patched, StatusCode::OK, "patch org")?;
    ensure!(
        patched.json["name"] == "Initech"
            && patched.json.get("website").is_none()
            && patched.json["rev"] != rev,
        "{}",
        patched.json
    );
    let members = api
        .get(&format!("{org_path}/members"), Req::as_(&buyer_a))
        .await?;
    expect(&members, StatusCode::OK, "members")?;
    ensure!(
        members.json["items"][0]["email"] == t.org_a_owner.1,
        "{}",
        members.json
    );

    // Customer keys: created once, usable, session-only routes refuse them, revocable.
    let keys_path = format!("/v1/client/orgs/{}/api-keys", t.org_a);
    let made = api
        .post(
            &keys_path,
            Req::as_(&buyer_a)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["engagements:read", "instances:read", "billing:read"] })),
        )
        .await?;
    expect(&made, StatusCode::CREATED, "create customer key")?;
    let customer_key_a = made.json["key"]
        .as_str()
        .context("raw key once")?
        .to_owned();
    ensure!(customer_key_a.starts_with("ops_live_"), "prefix");
    expect_code(
        &api.post(
            &keys_path,
            Req::as_(&buyer_a)
                .idem()
                .json(json!({ "name": "bad", "scopes": ["provider.catalog.write"] })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "customer keys carry customer scopes only",
    )?;
    expect(
        &api.get(
            &format!("/v1/client/orgs/{}", t.org_a),
            Req::as_(&customer_key_a),
        )
        .await?,
        StatusCode::OK,
        "key reads its org",
    )?;
    expect_code(
        &api.get(&keys_path, Req::as_(&customer_key_a)).await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "keys cannot manage keys",
    )?;
    expect_code(
        &api.get("/v1/client/me", Req::as_(&customer_key_a)).await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "keys have no me",
    )?;
    let listed = api.get(&keys_path, Req::as_(&buyer_a)).await?;
    ensure!(
        listed.json["items"]
            .as_array()
            .is_some_and(|k| k.iter().all(|k| k.get("key").is_none())),
        "raw keys never listed"
    );
    let throwaway = api
        .post(
            &keys_path,
            Req::as_(&buyer_a)
                .idem()
                .json(json!({ "name": "tmp", "scopes": ["audit:read"] })),
        )
        .await?;
    let throwaway_id = throwaway.json["id"].as_str().context("key id")?.to_owned();
    let throwaway_raw = throwaway.json["key"].as_str().context("raw")?.to_owned();
    expect(
        &api.delete(&format!("{keys_path}/{throwaway_id}"), Req::as_(&buyer_a))
            .await?,
        StatusCode::NO_CONTENT,
        "revoke key",
    )?;
    expect_code(
        &api.get(
            &format!("/v1/client/orgs/{}", t.org_a),
            Req::as_(&throwaway_raw),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
        "a revoked key is dead",
    )?;
    expect_code(
        &api.delete(&format!("{keys_path}/{throwaway_id}"), Req::as_(&buyer_a))
            .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "revoking twice",
    )?;

    // ── provider surface: one provider per request, the factor by role ─────────────────────────
    expect_code(
        &api.get("/v1/provider/agency-a/profile", Req::as_(&owner_a))
            .await?,
        StatusCode::FORBIDDEN,
        "factor_not_enrolled",
        "owner without a factor",
    )?;
    expect_code(
        &api.get("/v1/provider/me", Req::as_(&buyer_a)).await?,
        StatusCode::FORBIDDEN,
        "not_provider_member",
        "a buyer has no provider",
    )?;
    let secret = api.second_factor(&owner_a, "/v1/provider/2fa").await?;
    let pme = api.get("/v1/provider/me", Req::as_(&owner_a)).await?;
    expect(&pme, StatusCode::OK, "provider me")?;
    ensure!(
        pme.json["providers"][0]["scopes"].as_array().map(Vec::len) == Some(13)
            && pme.json["factor"]["enrolled"] == true,
        "{}",
        pme.json
    );
    expect_code(
        &api.post("/v1/provider/2fa/enrol", Req::as_(&owner_a))
            .await?,
        StatusCode::CONFLICT,
        "factor_enrolled",
        "enrol twice",
    )?;
    // The next step's code is fresh; the same code again is refused. (Replaying the code the
    // confirm used would race the 30 s step boundary: after it, "the current code" is a new one.)
    let next = totp_now(&secret, 1)?;
    expect(
        &api.post(
            "/v1/provider/2fa/present",
            Req::as_(&owner_a).json(json!({ "code": next })),
        )
        .await?,
        StatusCode::OK,
        "present next step",
    )?;
    expect_code(
        &api.post(
            "/v1/provider/2fa/present",
            Req::as_(&owner_a).json(json!({ "code": next })),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "invalid_code",
        "a code is accepted once per step",
    )?;
    // A second session of the same person has the factor enrolled but not presented.
    let owner_a2 = api.sign_in(&t.provider_a_owner.1, "web").await?;
    expect_code(
        &api.get("/v1/provider/agency-a/profile", Req::as_(&owner_a2))
            .await?,
        StatusCode::FORBIDDEN,
        "factor_not_presented",
        "new session",
    )?;
    for _ in 0..5 {
        let _ = api
            .post(
                "/v1/provider/2fa/present",
                Req::as_(&owner_a2).json(json!({ "code": "000000" })),
            )
            .await?;
    }
    expect_code(
        &api.post(
            "/v1/provider/2fa/present",
            Req::as_(&owner_a2).json(json!({ "code": "000000" })),
        )
        .await?,
        StatusCode::LOCKED,
        "locked",
        "lockout after 5 wrong codes",
    )?;
    expect_code(
        &api.post(
            "/v1/provider/2fa/recovery",
            Req::as_(&owner_a2).json(json!({ "recovery_code": "aaaa-bbbb-cccc-dddd" })),
        )
        .await?,
        StatusCode::LOCKED,
        "locked",
        "recovery locked too",
    )?;

    let profile = api
        .get("/v1/provider/agency-a/profile", Req::as_(&owner_a))
        .await?;
    expect(&profile, StatusCode::OK, "provider profile")?;
    let prev = profile.json["rev"].as_str().context("rev")?.to_owned();
    expect_code(
        &api.patch(
            "/v1/provider/agency-a/profile",
            Req::as_(&owner_a)
                .header("if-match", &prev)
                .json(json!({ "team_hourly_usd": 85 })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "no price on a provider profile (Now-vs-Ops)",
    )?;
    let changed = api
        .patch("/v1/provider/agency-a/profile", Req::as_(&owner_a).header("if-match", &prev).json(json!({ "tagline": "Operated agents, by the hour", "operator_totp_required": false })))
        .await?;
    expect(&changed, StatusCode::OK, "patch profile")?;
    ensure!(
        changed.json["tagline"] == "Operated agents, by the hour",
        "{}",
        changed.json
    );
    expect(
        &api.get("/v1/provider/agency-a/members", Req::as_(&owner_a))
            .await?,
        StatusCode::OK,
        "provider members",
    )?;
    let pkeys = "/v1/provider/agency-a/api-keys";
    let pk = api.post(pkeys, Req::as_(&owner_a).idem().json(json!({ "name": "release-ci", "scopes": ["provider.releases.manage", "provider.catalog.write", "provider.settings.write", "provider.engagements.read", "provider.payouts.read"] }))).await?;
    expect(&pk, StatusCode::CREATED, "provider key")?;
    let provider_key_a = pk.json["key"]
        .as_str()
        .context("raw provider key")?
        .to_owned();
    expect_code(
        &api.post(
            pkeys,
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "name": "x", "scopes": ["provider.members.manage"] })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "keys never carry members.manage",
    )?;
    expect(
        &api.get("/v1/provider/agency-a/profile", Req::as_(&provider_key_a))
            .await?,
        StatusCode::OK,
        "a provider key reads its profile",
    )?;
    expect_code(
        &api.get(pkeys, Req::as_(&provider_key_a)).await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "keys cannot list keys",
    )?;
    let pk_id = pk.json["id"].as_str().context("id")?.to_owned();
    expect(
        &api.get(pkeys, Req::as_(&owner_a)).await?,
        StatusCode::OK,
        "list provider keys",
    )?;
    let spare = api
        .post(
            pkeys,
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "name": "spare", "scopes": ["provider.audit.read"] })),
        )
        .await?;
    let spare_id = spare.json["id"].as_str().context("id")?.to_owned();
    expect(
        &api.delete(&format!("{pkeys}/{spare_id}"), Req::as_(&owner_a))
            .await?,
        StatusCode::NO_CONTENT,
        "revoke provider key",
    )?;
    ensure!(pk_id != spare_id, "two keys");
    // The provider key is refused on the customer surface, and a customer session on staff.
    expect_code(
        &api.get(
            &format!("/v1/client/orgs/{}", t.org_a),
            Req::as_(&provider_key_a),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "provider key on client",
    )?;

    // ── staff surface ─────────────────────────────────────────────────────────────────────────
    api.make_staff(
        "staff@ever.test",
        &["platform.providers.read", "platform.providers.write"],
    )
    .await?;
    let staff = api.sign_in("staff@ever.test", "admin").await?;
    let staff_web = api.sign_in("staff@ever.test", "web").await?;
    expect_code(
        &api.get("/v1/staff/me", Req::as_(&staff_web)).await?,
        StatusCode::FORBIDDEN,
        "not_staff",
        "staff need the admin origin",
    )?;
    expect_code(
        &api.get(&format!("/v1/client/orgs/{}", t.org_a), Req::as_(&staff))
            .await?,
        StatusCode::FORBIDDEN,
        "forbidden",
        "admin session on the customer surface",
    )?;
    let sme = api.get("/v1/staff/me", Req::as_(&staff)).await?;
    expect(&sme, StatusCode::OK, "staff me")?;
    expect_code(
        &api.get("/v1/staff/providers", Req::as_(&staff)).await?,
        StatusCode::FORBIDDEN,
        "factor_not_enrolled",
        "staff without a factor",
    )?;
    let staff_secret = api.second_factor(&staff, "/v1/staff/2fa").await?;
    expect(
        &api.post(
            "/v1/staff/2fa/present",
            Req::as_(&staff).json(json!({ "code": totp_now(&staff_secret, 1)? })),
        )
        .await?,
        StatusCode::OK,
        "staff present",
    )?;
    let staff2 = api.sign_in("staff@ever.test", "admin").await?;
    let codes = api.post("/v1/staff/2fa/enrol", Req::as_(&staff2)).await?;
    expect_code(
        &codes,
        StatusCode::CONFLICT,
        "factor_enrolled",
        "staff enrol twice",
    )?;
    expect_code(
        &api.post(
            "/v1/staff/2fa/recovery",
            Req::as_(&staff2).json(json!({ "recovery_code": "zzzz-zzzz-zzzz-zzzz" })),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "invalid_code",
        "unknown recovery code",
    )?;
    expect_code(
        &api.post(
            "/v1/staff/2fa/confirm",
            Req::as_(&staff2).json(json!({ "code": "123456" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "factor_enrolled",
        "confirm twice",
    )?;
    let list = api
        .get("/v1/staff/providers?status=active", Req::as_(&staff))
        .await?;
    expect(&list, StatusCode::OK, "staff providers")?;
    ensure!(
        list.json["items"]
            .as_array()
            .is_some_and(|p| p.iter().all(|p| p["status"] == "active")),
        "filter"
    );
    let onboard = json!({ "slug": "northwind", "display_name": "Northwind", "legal_name": "Northwind Ltd", "country": "gb",
                          "website_url": "https://northwind.example", "owner_email": "Owner@Northwind.example" });
    let key = "onboard-northwind-000001";
    let nw = api
        .post(
            "/v1/staff/providers",
            Req::as_(&staff)
                .header("idempotency-key", key)
                .json(onboard.clone()),
        )
        .await?;
    expect(&nw, StatusCode::CREATED, "onboard provider")?;
    ensure!(
        nw.json["status"] == "onboarding" && nw.json["country"] == "GB",
        "{}",
        nw.json
    );
    let again = api
        .post(
            "/v1/staff/providers",
            Req::as_(&staff)
                .header("idempotency-key", key)
                .json(onboard),
        )
        .await?;
    ensure!(
        again.status == StatusCode::CREATED && again.json["id"] == nw.json["id"],
        "onboarding replay"
    );
    expect_code(
        &api.post("/v1/staff/providers", Req::as_(&staff).idem().json(json!({ "slug": "me", "display_name": "Me", "legal_name": "Me", "country": "BG", "website_url": "https://x.example", "owner_email": "a@b.example" }))).await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "reserved slug",
    )?;
    expect(
        &api.get("/v1/staff/providers/northwind", Req::as_(&staff))
            .await?,
        StatusCode::OK,
        "staff get provider",
    )?;
    let nwm = api
        .get("/v1/staff/providers/northwind/members", Req::as_(&staff))
        .await?;
    ensure!(
        nwm.json["items"][0]["email"] == "owner@northwind.example",
        "{}",
        nwm.json
    );
    let reader = api
        .make_staff("reader@ever.test", &["platform.providers.read"])
        .await;
    reader?;
    let r = api.sign_in("reader@ever.test", "admin").await?;
    api.second_factor(&r, "/v1/staff/2fa").await?;
    expect_code(
        &api.post("/v1/staff/providers", Req::as_(&r).idem().json(json!({})))
            .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "write needs platform.providers.write",
    )?;

    // ── hooks: flagged off on this instance (the Ever Now hook is on here: proven in ever_now_listing,
    // and an unsigned delivery is refused) ──────────────────────────────────────────────────────────
    expect_code(
        &api.post(
            "/v1/webhooks/ever-now/ws-1",
            Req::anonymous().json(json!({})),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "signature_invalid",
        "an unsigned Ever Now delivery",
    )?;
    for path in ["/v1/webhooks/stripe/connect", "/v1/webhooks/everworks"] {
        // Flagged off on this instance: absent from the document, answered `404 feature_disabled`.
        ensure!(
            api.contract.find("POST", path).is_none(),
            "{path} must be absent from the document"
        );
        expect_code(
            &api.post(path, Req::anonymous().json(json!({}))).await?,
            StatusCode::NOT_FOUND,
            "feature_disabled",
            path,
        )?;
    }

    // ── sign-out ───────────────────────────────────────────────────────────────────────────────
    expect(
        &api.post("/v1/auth/sign-out", Req::as_(&buyer_b)).await?,
        StatusCode::NO_CONTENT,
        "sign out",
    )?;
    expect_code(
        &api.get("/v1/me", Req::as_(&buyer_b)).await?,
        StatusCode::UNAUTHORIZED,
        "unauthenticated",
        "signed out",
    )?;

    // ── the isolation suite, generated from the document (with its known-bad control) ─────────────
    let who = Attackers {
        buyer_a: buyer_a.clone(),
        customer_key_a,
        provider_owner_a: owner_a.clone(),
        provider_key_a,
    };
    let report = isolation::run(&api, &who).await?;
    ensure!(
        report.cases >= 40,
        "the suite generated only {} cases",
        report.cases
    );
    ensure!(
        report.findings.is_empty(),
        "isolation findings:\n{}",
        report.findings.join("\n")
    );
    ensure!(
        report.caught == report.cases,
        "control: the suite caught {} of {} planted leaks",
        report.caught,
        report.cases
    );
    eprintln!(
        "isolation: {} generated cases green; control caught {}/{} planted leaks",
        report.cases, report.caught, report.cases
    );

    // ── coverage: every operation this suite owns was called and answered per contract ──────────
    // Catalogue, public, instance and onboarding operations prove their coverage in their own suites
    // (`api_catalogue`, `api_onboarding`, `api_meter_ledger`).
    let onboarding = |t: &str| {
        t.contains("/provider-applications")
            || t.ends_with("/onboarding")
            || t.contains("/legal/")
            || t.contains("/payout-accounts")
            || t.ends_with("/invitations")
            || t.ends_with("/invitations/accept")
            || t.contains("/operators/")
            || t.ends_with("/releases")
            || t.ends_with("/activate")
            // "List on Ever Now": exercised in `ever_now_listing` (with a running ever-now-fake)
            || t.contains("/ever-now/")
            // the activation door of an Ever Now purchase: exercised in `ever_now_sales`
            || t.starts_with("/v1/activate/")
            // an ended engagement's offboarding record: exercised in `engagement_offboarding`
            || t.contains("/offboarding")
            || t.starts_with("/v1/webhooks/")
    };
    let uncovered = api.contract.uncovered_where(|o| {
        !o.template.contains("/catalog")
            && !o.template.starts_with("/v1/public/")
            && !o.template.starts_with("/v1/instance/")
            // the event stream proves its coverage in `api_realtime`
            && !o.template.starts_with("/rt/")
            // MCP proves its coverage in `api_mcp`
            && o.template != "/mcp"
            // Ever One's events prove their coverage in `api_platform_events`
            && !o.template.starts_with("/internal/")
            // the connector gateway's connections, routes and apps prove their coverage in `gateway_linear`
            && !o.template.contains("/connections")
            && !o.template.starts_with("/v1/staff/gateway/")
            && !onboarding(&o.template)
    });
    ensure!(
        uncovered.is_empty(),
        "operations never exercised: {uncovered:?}"
    );
    eprintln!(
        "contract: {} operations, every one exercised and answered per contract {:?}",
        api.contract.operations().len(),
        api.contract.by_tag()
    );
    api.world.db.drop_database().await?;
    Ok(())
}

/// Security cases, each pinned by a test: a sign-in link opens a
/// session on its own origin only; the customer-org `staff` role grants nothing on the customer
/// surface; a provider key cannot change who reaches the provider or how its operators sign in, and
/// a person needs a factor presented in the last 5 minutes for it; parallel wrong codes cannot get
/// past the lockout.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn review_fixes_hold() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();

    // A link requested for `web` does not open an `admin` session (and is not spent by trying).
    let a = api
        .post(
            "/v1/auth/magic-link",
            Req::anonymous().json(json!({ "email": t.org_a_owner.1, "origin": "web" })),
        )
        .await?;
    expect(&a, StatusCode::ACCEPTED, "link for m")?;
    let mail = api
        .outbox
        .0
        .lock()
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .pop()
        .context("mail")?;
    let token = mail
        .text
        .split("token=")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .context("token")?
        .to_owned();
    expect_code(
        &api.post(
            "/v1/auth/magic-link/redeem",
            Req::anonymous().json(json!({ "token": token, "origin": "admin" })),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "invalid_link",
        "a web link on admin",
    )?;
    expect(
        &api.post(
            "/v1/auth/magic-link/redeem",
            Req::anonymous().json(json!({ "token": token, "origin": "web" })),
        )
        .await?,
        StatusCode::OK,
        "the same link on its own origin",
    )?;

    // The `staff` role of a customer org grants nothing on the customer surface.
    let mut sys = api.sys.acquire().await?;
    sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'staff')")
        .bind(t.org_a)
        .bind(t.provider_a_owner.0)
        .execute(&mut *sys)
        .await?;
    drop(sys);
    let shown_as_staff = api.sign_in(&t.provider_a_owner.1, "web").await?;
    for path in [
        format!("/v1/client/orgs/{}", t.org_a),
        format!("/v1/client/orgs/{}/members", t.org_a),
    ] {
        expect_code(
            &api.get(&path, Req::as_(&shown_as_staff)).await?,
            StatusCode::NOT_FOUND,
            "not_found",
            "staff role on the customer surface",
        )?;
    }
    let orgs = api
        .get("/v1/client/orgs", Req::as_(&shown_as_staff))
        .await?;
    ensure!(
        orgs.json["items"].as_array().is_some_and(Vec::is_empty),
        "no org through a staff role: {}",
        orgs.json
    );

    // Provider keys and stale factors cannot touch the sensitive profile fields.
    let owner = shown_as_staff;
    api.second_factor(&owner, "/v1/provider/2fa").await?;
    let pk = api
        .post(
            "/v1/provider/agency-a/api-keys",
            Req::as_(&owner)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["provider.settings.write"] })),
        )
        .await?;
    let key = pk.json["key"].as_str().context("key")?.to_owned();
    let rev = api
        .get("/v1/provider/agency-a/profile", Req::as_(&key))
        .await?
        .json["rev"]
        .as_str()
        .context("rev")?
        .to_owned();
    expect_code(
        &api.patch(
            "/v1/provider/agency-a/profile",
            Req::as_(&key)
                .header("if-match", &rev)
                .json(json!({ "operator_totp_required": false })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "a key cannot switch off the operator factor",
    )?;
    let tagline = api
        .patch(
            "/v1/provider/agency-a/profile",
            Req::as_(&key)
                .header("if-match", &rev)
                .json(json!({ "tagline": "By key" })),
        )
        .await?;
    expect(&tagline, StatusCode::OK, "a key may change the copy")?;
    let rev = tagline.json["rev"].as_str().context("rev")?.to_owned();
    let mut sys = api.sys.acquire().await?;
    sqlx::query("UPDATE auth_sessions SET factor_presented_at = now() - interval '10 minutes' WHERE user_id = $1")
        .bind(t.provider_a_owner.0)
        .execute(&mut *sys)
        .await?;
    drop(sys);
    expect_code(
        &api.patch(
            "/v1/provider/agency-a/profile",
            Req::as_(&owner)
                .header("if-match", &rev)
                .json(json!({ "billing_email": "x@agency-a.example" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "factor_stale",
        "contacts need a fresh factor",
    )?;
    expect(
        &api.patch(
            "/v1/provider/agency-a/profile",
            Req::as_(&owner)
                .header("if-match", &rev)
                .json(json!({ "tagline": "Still within the 12 h window" })),
        )
        .await?,
        StatusCode::OK,
        "copy needs only the 12 h window",
    )?;

    // Parallel wrong codes: at most five are ever checked.
    let mut sys = api.sys.acquire().await?;
    let admin =
        ever_ops_domain_identities::ensure_user(&mut sys, "admin-a@example.test", "Admin A")
            .await?;
    sqlx::query("INSERT INTO provider_members (provider_id, user_id, role) VALUES ($1, $2, 'provider_admin')")
        .bind(t.provider_a)
        .bind(admin)
        .execute(&mut *sys)
        .await?;
    drop(sys);
    let admin_session = api.sign_in("admin-a@example.test", "web").await?;
    api.second_factor(&admin_session, "/v1/provider/2fa")
        .await?;
    let second = api.sign_in("admin-a@example.test", "web").await?;
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..20 {
        let router = api.router.clone();
        let bearer = second.clone();
        set.spawn(async move {
            let req = axum::http::Request::post("/v1/provider/2fa/present")
                .header("authorization", format!("Bearer {bearer}"))
                .header("content-type", "application/json")
                .body(axum::body::Body::from(r#"{"code":"000000"}"#))?;
            anyhow::Ok(router.oneshot(req).await?.status())
        });
    }
    let (mut checked, mut locked) = (0, 0);
    while let Some(done) = set.join_next().await {
        match done?? {
            StatusCode::UNAUTHORIZED => checked += 1,
            StatusCode::LOCKED => locked += 1,
            other => anyhow::bail!("unexpected {other}"),
        }
    }
    ensure!(
        checked <= 5 && checked + locked == 20,
        "parallel guesses: {checked} checked, {locked} locked"
    );
    eprintln!("lockout: 20 parallel wrong codes → {checked} checked, {locked} locked");

    api.world.db.drop_database().await?;
    Ok(())
}
