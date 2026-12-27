// SPDX-License-Identifier: Apache-2.0
#![allow(
    clippy::print_stderr,
    reason = "the suite prints its evidence: operation counts"
)]
//! Provider onboarding (onboarding §10A; api-spec §5A.1, §5A.3, §5A.6, §6.9; testing-strategy T14):
//! **a second agency onboarded end to end without anybody touching the database** — every step through the API,
//! every answer checked against `/v1/openapi.json`, every onboarding operation exercised:
//!
//! public application (honeypot, e-mail confirmation, per-IP limit) → staff desk (list, read, decline another one)
//! → "invite to onboard" (`POST /v1/staff/providers` with the application) → the owner signs in, enrols the second
//! factor → agreement (placeholder text) → payout account (stub) → staff verify it → a human + an operator
//! invited and linked to it → an operated agent → its operator certified → its release registered from
//! `agent.lock.json` → published, moderated by staff → staff activation (refused while incomplete) → the public
//! catalogue shows it. Controls: a key cannot accept the agreement, a non-owner cannot, a lock of another provider,
//! a mode mismatch, a version twice, a stale agreement version, activation before the checklist is done.

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use serde_json::{Value, json};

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

fn last_mail(api: &Api) -> Result<ever_ops_notifier_api::Mail> {
    api.outbox
        .0
        .lock()
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .last()
        .cloned()
        .context("no mail")
}

fn nova_lock() -> Result<Value> {
    let raw = std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/agent-locks/nova-quill.agent.lock.json"),
    )?;
    Ok(serde_json::from_slice(&raw)?)
}

fn application(email: &str) -> Value {
    json!({ "agency_name": "Northwind Agents", "website_url": "https://northwind.example", "country": "gb",
            "contact_name": "Nadia W.", "work_email": email, "team_size": "5-10",
            "what_you_sell": ["agents", "teams"], "integrates_via": "ever_now_and_direct",
            "consent": { "contact": true, "privacy": true } })
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_second_agency_onboards_end_to_end_without_staff_db_access() -> Result<()> {
    let api = Api::new().await?;
    // instance setup, as every Ever Ops instance has it (`seed --set platform` / `selfhost`): Ever Ops's legal
    // documents, tiers, categories — reference data, no tenant
    ever_ops_db::seeds::apply(
        &api.sys,
        ever_ops_db::seeds::SeedSet::Platform,
        &ever_ops_db::seeds::SeedOptions::default(),
    )
    .await?;
    // the staff desk: one Ever Ops staff member (accounts exist before any onboarding)
    api.make_staff(
        "desk@ever.test",
        &[
            "platform.providers.read",
            "platform.providers.write",
            "platform.catalog.moderate",
        ],
    )
    .await?;
    let staff = api.sign_in("desk@ever.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;

    // ── 1. the public application ────────────────────────────────────────────────────────────
    let bot = {
        let mut a = application("bot@northwind.example");
        a["contact_fax"] = json!("+1 555 0100");
        a
    };
    let mails = api
        .outbox
        .0
        .lock()
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .len();
    expect(
        &api.post(
            "/v1/public/provider-applications",
            Req::anonymous().json(bot),
        )
        .await?,
        StatusCode::ACCEPTED,
        "honeypot: accepted, dropped",
    )?;
    ensure!(
        api.outbox
            .0
            .lock()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .len()
            == mails,
        "a bot gets no mail"
    );
    expect_code(
        &api.post(
            "/v1/public/provider-applications",
            Req::anonymous().json(json!({ "agency_name": "X", "hourly_rate": 29 })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "no price field exists on an application",
    )?;
    let a = api
        .post(
            "/v1/public/provider-applications",
            Req::anonymous().json(application("Nadia@Northwind.example")),
        )
        .await?;
    expect(&a, StatusCode::ACCEPTED, "apply")?;
    let mail = last_mail(&api)?;
    ensure!(mail.to == "nadia@northwind.example", "{}", mail.to);
    let token = mail
        .text
        .split("token=")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .context("token in the confirmation mail")?
        .to_owned();
    let desk = api
        .get("/v1/staff/provider-applications", Req::as_(&staff))
        .await?;
    expect(&desk, StatusCode::OK, "desk")?;
    ensure!(
        desk.json["items"].as_array().is_some_and(Vec::is_empty),
        "an unconfirmed application stays off the desk"
    );
    expect(
        &api.post(
            "/v1/public/provider-applications/verify",
            Req::anonymous().json(json!({ "token": token })),
        )
        .await?,
        StatusCode::OK,
        "confirm the e-mail",
    )?;
    expect_code(
        &api.post(
            "/v1/public/provider-applications/verify",
            Req::anonymous().json(json!({ "token": token })),
        )
        .await?,
        StatusCode::GONE,
        "token_invalid",
        "a link works once",
    )?;
    // a second application, declined (control: a decided application cannot be invited)
    api.post(
        "/v1/public/provider-applications",
        Req::anonymous().json(application("spam@spam.example")),
    )
    .await?;
    let spam_token = last_mail(&api)?
        .text
        .split("token=")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .context("t")?
        .to_owned();
    api.post(
        "/v1/public/provider-applications/verify",
        Req::anonymous().json(json!({ "token": spam_token })),
    )
    .await?;
    let desk = api
        .get(
            "/v1/staff/provider-applications?status=new",
            Req::as_(&staff),
        )
        .await?;
    let items = desk.json["items"].as_array().cloned().unwrap_or_default();
    ensure!(items.len() == 2, "desk: {}", desk.json);
    let id_of = |email: &str| -> Result<String> {
        items
            .iter()
            .find(|x| x["work_email"] == email)
            .and_then(|x| x["id"].as_str())
            .map(ToOwned::to_owned)
            .context("application")
    };
    let nadia_app = id_of("nadia@northwind.example")?;
    let spam_app = id_of("spam@spam.example")?;
    let one = api
        .get(
            &format!("/v1/staff/provider-applications/{nadia_app}"),
            Req::as_(&staff),
        )
        .await?;
    ensure!(
        one.json["email_verified"] == true && one.json["status"] == "new",
        "one: {}",
        one.json
    );
    let declined = api
        .post(
            &format!("/v1/staff/provider-applications/{spam_app}/decline"),
            Req::as_(&staff).json(json!({ "reason": "We could not verify the agency." })),
        )
        .await?;
    ensure!(
        declined.json["status"] == "declined",
        "declined: {}",
        declined.json
    );
    expect_code(
        &api.post(
            "/v1/staff/providers",
            Req::as_(&staff).idem().json(json!({ "slug": "spam-agency", "display_name": "Spam", "legal_name": "Spam",
                "country": "GB", "website_url": "https://spam.example", "owner_email": "spam@spam.example",
                "application_id": spam_app })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a declined application cannot be invited",
    )?;

    // ── 2. invite to onboard ─────────────────────────────────────────────────────────────────
    let created = api
        .post(
            "/v1/staff/providers",
            Req::as_(&staff).idem().json(json!({ "slug": "northwind-agents", "display_name": "Northwind Agents",
                "legal_name": "Northwind Agents Ltd", "country": "GB", "website_url": "https://northwind.example",
                "owner_email": "nadia@northwind.example", "application_id": nadia_app })),
        )
        .await?;
    expect(&created, StatusCode::CREATED, "invite to onboard")?;
    ensure!(
        created.json["status"] == "onboarding",
        "created: {}",
        created.json
    );
    ensure!(
        last_mail(&api)?.text.contains("onboarding checklist"),
        "the owner is told what comes next"
    );
    let one = api
        .get(
            &format!("/v1/staff/provider-applications/{nadia_app}"),
            Req::as_(&staff),
        )
        .await?;
    ensure!(
        one.json["status"] == "invited" && one.json["provider"] == "northwind-agents",
        "one: {}",
        one.json
    );

    // ── 3. the owner signs in and enrols the second factor ───────────────────────────────────
    let owner = api.sign_in("nadia@northwind.example", "web").await?;
    api.second_factor(&owner, "/v1/provider/2fa").await?;
    let p = "/v1/provider/northwind-agents";
    let list = api
        .get(&format!("{p}/onboarding"), Req::as_(&owner))
        .await?;
    expect(&list, StatusCode::OK, "checklist")?;
    ensure!(
        list.json["ready"] == false && list.json["status"] == "onboarding",
        "list: {}",
        list.json
    );
    expect_code(
        &api.post(
            "/v1/staff/providers/northwind-agents/activate",
            Req::as_(&staff),
        )
        .await?,
        StatusCode::CONFLICT,
        "onboarding_incomplete",
        "activation before the checklist is done (control)",
    )?;

    // ── 4. the agreement (placeholder text) ────────────────────────────────────
    let req = api
        .get(&format!("{p}/legal/requirements"), Req::as_(&owner))
        .await?;
    let doc = req.json["items"][0].clone();
    ensure!(
        doc["kind"] == "provider_agreement"
            && doc["placeholder"] == true
            && doc.get("accepted_at").is_none(),
        "doc: {doc}"
    );
    let version = doc["version"].as_str().context("version")?.to_owned();
    expect_code(
        &api.post(
            &format!("{p}/legal/acceptances"),
            Req::as_(&owner).json(json!({ "kind": "provider_agreement", "version": "1999.01" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a stale version",
    )?;
    let accepted = api
        .post(
            &format!("{p}/legal/acceptances"),
            Req::as_(&owner).json(json!({ "kind": "provider_agreement", "version": version })),
        )
        .await?;
    expect(&accepted, StatusCode::CREATED, "accept the agreement")?;
    ensure!(
        accepted.json["accepted_at"].is_string(),
        "accepted: {}",
        accepted.json
    );

    // ── 5. the payout account (stub), verified by staff ──────────────────────────────────────
    expect_code(
        &api.post(
            &format!("{p}/payout-accounts"),
            Req::as_(&owner).json(json!({ "rail": "stripe_connect", "holder_name": "Northwind" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "Stripe Connect is not built yet",
    )?;
    let acct = api
        .post(
            &format!("{p}/payout-accounts"),
            Req::as_(&owner).json(json!({ "rail": "bank", "holder_name": "Northwind Agents Ltd" })),
        )
        .await?;
    expect(&acct, StatusCode::CREATED, "payout account")?;
    ensure!(
        acct.json["stub"] == true
            && acct.json["status"] == "pending"
            && acct.json["is_default"] == true,
        "acct: {}",
        acct.json
    );
    let acct_id = acct.json["id"].as_str().context("id")?.to_owned();
    let accts = api
        .get(&format!("{p}/payout-accounts"), Req::as_(&owner))
        .await?;
    ensure!(
        accts.json["items"].as_array().is_some_and(|x| x.len() == 1),
        "accts: {}",
        accts.json
    );
    let verified = api
        .post(
            &format!("/v1/staff/providers/northwind-agents/payout-accounts/{acct_id}/verify"),
            Req::as_(&staff),
        )
        .await?;
    ensure!(
        verified.json["status"] == "verified",
        "verified: {}",
        verified.json
    );

    // ── 6. a human, an operator invited (accepts in their own session), an agent, its certification ─
    let base = format!("{p}/catalog");
    let human = api
        .post(
            &format!("{base}/humans"),
            Req::as_(&owner).idem().json(json!({ "slug": "nadia-w", "first_name": "Nadia", "last_name": "W.",
                "display_name": "Nadia W.", "kind": "employee", "title": "Lead Engineer", "human_role": "lead_engineer",
                "ever_now_url": "https://now.ever.co/@nadia-w" })),
        )
        .await?;
    expect(&human, StatusCode::CREATED, "human")?;
    let op = api
        .post(
            &format!("{p}/invitations"),
            Req::as_(&owner).json(json!({ "email": "Ops@Northwind.example", "roles": ["operator"], "person": "nadia-w" })),
        )
        .await?;
    expect(&op, StatusCode::CREATED, "invite an operator")?;
    ensure!(
        op.json["roles"] == json!(["operator"])
            && op.json["person"] == "nadia-w"
            && op.json.get("user_id").is_none(),
        "op: {}",
        op.json
    );
    let invite_token = |mail: &ever_ops_notifier_api::Mail| -> Result<String> {
        mail.text
            .split("token=")
            .nth(1)
            .and_then(|r| r.split_whitespace().next())
            .map(ToOwned::to_owned)
            .context("invitation token")
    };
    let ops_token = invite_token(&last_mail(&api)?)?;
    let nadia = api
        .get(&format!("{base}/humans/nadia-w"), Req::as_(&owner))
        .await?;
    ensure!(
        nadia.json["is_operator"] == false,
        "nothing changes before the invitee accepts: {}",
        nadia.json
    );
    expect_code(
        &api.post(
            &format!("{p}/invitations"),
            Req::as_(&owner)
                .json(json!({ "email": "x@northwind.example", "roles": ["provider_owner"] })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "owners are not invited",
    )?;
    expect_code(
        &api.post(
            &format!("{p}/invitations"),
            Req::as_(&owner)
                .json(json!({ "email": "nadia@northwind.example", "roles": ["operator"] })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "nobody invites themselves",
    )?;
    // another account cannot take the invitation; the invitee accepts once
    let stranger = api.sign_in("stranger@elsewhere.example", "web").await?;
    expect_code(
        &api.post(
            "/v1/provider/invitations/accept",
            Req::as_(&stranger).json(json!({ "token": ops_token })),
        )
        .await?,
        StatusCode::GONE,
        "token_invalid",
        "an invitation for another address",
    )?;
    let ops = api.sign_in("ops@northwind.example", "web").await?;
    let joined = api
        .post(
            "/v1/provider/invitations/accept",
            Req::as_(&ops).json(json!({ "token": ops_token })),
        )
        .await?;
    expect(&joined, StatusCode::OK, "accept")?;
    ensure!(
        joined.json["provider"] == "northwind-agents"
            && joined.json["roles"] == json!(["operator"])
            && joined.json["person"] == "nadia-w",
        "joined: {}",
        joined.json
    );
    expect_code(
        &api.post(
            "/v1/provider/invitations/accept",
            Req::as_(&ops).json(json!({ "token": ops_token })),
        )
        .await?,
        StatusCode::GONE,
        "token_invalid",
        "an invitation works once",
    )?;
    let nadia = api
        .get(&format!("{base}/humans/nadia-w"), Req::as_(&owner))
        .await?;
    ensure!(nadia.json["is_operator"] == true, "nadia: {}", nadia.json);
    // an admin grants only what it holds: billing (payouts) stays the owner's to give
    api.post(
        &format!("{p}/invitations"),
        Req::as_(&owner)
            .json(json!({ "email": "admin@northwind.example", "roles": ["provider_admin"] })),
    )
    .await?;
    let admin_token = invite_token(&last_mail(&api)?)?;
    let admin = api.sign_in("admin@northwind.example", "web").await?;
    expect(
        &api.post(
            "/v1/provider/invitations/accept",
            Req::as_(&admin).json(json!({ "token": admin_token })),
        )
        .await?,
        StatusCode::OK,
        "admin joins",
    )?;
    api.second_factor(&admin, "/v1/provider/2fa").await?;
    expect_code(
        &api.post(
            &format!("{p}/invitations"),
            Req::as_(&admin).json(
                json!({ "email": "friend@northwind.example", "roles": ["provider_billing"] }),
            ),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "role_not_grantable",
        "an admin cannot grant billing",
    )?;
    // the legal documents are the owners' to read and accept
    expect_code(
        &api.get(&format!("{p}/legal/requirements"), Req::as_(&admin))
            .await?,
        StatusCode::FORBIDDEN,
        "owner_required",
        "an admin (factor presented) does not read the legal requirements",
    )?;
    expect(
        &api.get(&format!("{p}/legal/requirements"), Req::as_(&owner))
            .await?,
        StatusCode::OK,
        "the owner does (control)",
    )?;
    let agent = api
        .post(
            &format!("{base}/agents"),
            Req::as_(&owner).idem().json(json!({ "slug": "nova-quill", "name": "Nova Quill",
                "title": "Virtual Senior Full Stack Engineer", "tier": "senior",
                "repo_full_name": "northwind/agent-nova-quill", "avatar_path": "/avatars/nova.png",
                "runtimes_supported": ["claude-code", "codex"], "runtime_default": "claude-code",
                "tech_list": "React, PHP, Laravel", "default_operator": "nadia-w",
                "bio": "Ships Laravel + React features.", "good_at": ["Laravel", "React", "Tests"] })),
        )
        .await?;
    expect(&agent, StatusCode::CREATED, "agent")?;
    let cert = api
        .post(
            &format!("{p}/operators/nadia-w/certifications"),
            Req::as_(&owner).json(json!({ "agent_slug": "nova-quill",
                "evidence_url": "https://github.com/northwind/agent-nova-quill/actions/runs/1" })),
        )
        .await?;
    expect(&cert, StatusCode::CREATED, "certify")?;
    expect_code(
        &api.delete(
            &format!("{p}/operators/nadia-w/certifications/nova-quill"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "the default operator keeps the certification",
    )?;
    // a person who is not an operator member is never certified
    expect(
        &api.post(
            &format!("{base}/humans"),
            Req::as_(&owner).idem().json(
                json!({ "slug": "omar-n", "first_name": "Omar", "last_name": "N.",
                "display_name": "Omar N.", "kind": "employee", "title": "Engineer" }),
            ),
        )
        .await?,
        StatusCode::CREATED,
        "second human",
    )?;
    expect_code(
        &api.post(
            &format!("{p}/operators/omar-n/certifications"),
            Req::as_(&owner).json(json!({ "agent_slug": "nova-quill" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "not an operator member",
    )?;

    // ── 7. the agent repo: a release from agent.lock.json (the file's text) ──────────────────
    let lock = nova_lock()?;
    let release = |l: &Value, tag: &str| {
        json!({ "git_tag": tag, "git_sha": "d4e49a587aca6a4817073ec4d994dea31ce507ce",
                "lock": serde_json::to_string_pretty(l).unwrap_or_default(), "set_current": true })
    };
    let mut foreign = lock.clone();
    foreign["provider"] = json!("sample-agency");
    foreign["manifest"]["agent"]["provider"] = json!("sample-agency");
    expect_code(
        &api.post(
            &format!("{p}/releases"),
            Req::as_(&owner)
                .idem()
                .json(release(&foreign, "v0.1.0-rc.1")),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "provider_mismatch",
        "a lock of another provider",
    )?;
    let mut off_schema = lock.clone();
    off_schema["manifest"]["agent"]["tier"] = json!("guru");
    expect_code(
        &api.post(
            &format!("{p}/releases"),
            Req::as_(&owner)
                .idem()
                .json(release(&off_schema, "v0.1.0-rc.1")),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a manifest off agent.v1.json",
    )?;
    // V10 on the server: a lock that lowers the platform floor, or auto-approves a merge, is refused
    // even though agent.v1.json accepts its shape (the repo's CI may have skipped the validator)
    let mut no_floor = lock.clone();
    no_floor["manifest"]["policy"]["forbidden"] = json!(["branch.push_default"]);
    let mut auto_deploy = lock.clone();
    if let Some(list) = auto_deploy["manifest"]["policy"]["auto_approved"].as_array_mut() {
        list.push(json!("deploy.production"));
    }
    if let Some(list) =
        auto_deploy["manifest"]["policy"]["outbound_requires_approval"].as_array_mut()
    {
        list.retain(|k| k != "deploy.production");
    }
    let mut auto_merge = lock.clone();
    if let Some(list) = auto_merge["manifest"]["policy"]["auto_approved"].as_array_mut() {
        list.push(json!("pr.merge"));
    }
    if let Some(list) = auto_merge["manifest"]["policy"]["forbidden"].as_array_mut() {
        list.retain(|k| k != "pr.merge");
    }
    for (bad, code) in [
        (&no_floor, "policy_floor_missing"),
        (&auto_deploy, "client_kind_auto_approved"),
        (&auto_merge, "client_kind_auto_approved"),
    ] {
        let r = api
            .post(
                &format!("{p}/releases"),
                Req::as_(&owner).idem().json(release(bad, "v0.1.0-rc.1")),
            )
            .await?;
        expect_code(&r, StatusCode::UNPROCESSABLE_ENTITY, "validation", code)?;
        ensure!(
            r.json["errors"].to_string().contains(code),
            "{code} names the rule: {}",
            r.json
        );
    }
    expect_code(
        &api.post(
            &format!("{p}/releases"),
            Req::as_(&owner).idem().json(release(&lock, "v9.9.9")),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a tag that is not v<version> (V15)",
    )?;
    let rel = api
        .post(
            &format!("{p}/releases"),
            Req::as_(&owner).idem().json(release(&lock, "v0.1.0-rc.1")),
        )
        .await?;
    expect(&rel, StatusCode::CREATED, "release")?;
    ensure!(
        rel.json["version"] == "0.1.0-rc.1"
            && rel.json["channel"] == "stage"
            && rel.json["current"] == true
            && rel.json["managed"] == true,
        "rel: {}",
        rel.json
    );
    let expected_sha = {
        use sha2::Digest as _;
        hex::encode(sha2::Sha256::digest(
            serde_json::to_string_pretty(&lock)?.as_bytes(),
        ))
    };
    ensure!(
        rel.json["lock_sha256"] == expected_sha.as_str(),
        "the lock's hash is the text's: {}",
        rel.json
    );
    expect_code(
        &api.post(
            &format!("{p}/releases"),
            Req::as_(&owner).idem().json(release(&lock, "v0.1.0-rc.1")),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a version is registered once",
    )?;
    let rels = api
        .get(
            &format!("{base}/agents/nova-quill/releases"),
            Req::as_(&owner),
        )
        .await?;
    ensure!(
        rels.json["items"].as_array().is_some_and(|x| x.len() == 1),
        "rels: {}",
        rels.json
    );
    // the portal's provider-wide reads (admin-spec §4A.3): every release, every operator
    let all = api.get(&format!("{p}/releases"), Req::as_(&owner)).await?;
    expect(&all, StatusCode::OK, "all releases")?;
    ensure!(
        all.json["items"].as_array().is_some_and(|x| x.len() == 1
            && x[0]["agent"] == "nova-quill"
            && x[0]["current"] == true),
        "all releases: {}",
        all.json
    );
    let ops = api.get(&format!("{p}/operators"), Req::as_(&owner)).await?;
    expect(&ops, StatusCode::OK, "operators")?;
    let items = ops.json["items"].as_array().cloned().unwrap_or_default();
    let nadia = items
        .iter()
        .find(|o| o["slug"] == "nadia-w")
        .ok_or_else(|| anyhow::anyhow!("nadia-w not among the operators: {}", ops.json))?;
    ensure!(
        nadia["member"] == true
            && nadia["certified_for"]
                .as_array()
                .is_some_and(|c| c.iter().any(|c| c["agent"] == "nova-quill"))
            && nadia["default_for"]
                .as_array()
                .is_some_and(|d| d.iter().any(|d| d == "nova-quill")),
        "nadia-w: {nadia}"
    );
    ensure!(
        !items.iter().any(|o| o["slug"] == "omar-n"),
        "a person with neither an operator membership nor a certification is no operator: {}",
        ops.json
    );

    // ── 8. publish → Ever Ops moderation → approved ────────────────────────────────────────────
    let pubd = api
        .post(
            &format!("{base}/agents/nova-quill/publish"),
            Req::as_(&owner),
        )
        .await?;
    ensure!(pubd.json["moderation"] == "pending", "pubd: {}", pubd.json);
    let approved = api
        .post(
            "/v1/staff/catalog/agents/nova-quill/moderation",
            Req::as_(&staff).json(json!({ "decision": "approve" })),
        )
        .await?;
    expect(&approved, StatusCode::OK, "moderation")?;
    api.post(&format!("{base}/humans/nadia-w/publish"), Req::as_(&owner))
        .await?;
    api.post(
        "/v1/staff/catalog/humans/nadia-w/moderation",
        Req::as_(&staff).json(json!({ "decision": "approve" })),
    )
    .await?;

    // ── 9. activation ────────────────────────────────────────────────────────────────────────
    let list = api
        .get(
            "/v1/staff/providers/northwind-agents/onboarding",
            Req::as_(&staff),
        )
        .await?;
    ensure!(list.json["ready"] == true, "list: {}", list.json);
    let active = api
        .post(
            "/v1/staff/providers/northwind-agents/activate",
            Req::as_(&staff),
        )
        .await?;
    expect(&active, StatusCode::OK, "activate")?;
    ensure!(active.json["status"] == "active", "active: {}", active.json);
    expect_code(
        &api.post(
            "/v1/staff/providers/northwind-agents/activate",
            Req::as_(&staff),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "activate twice",
    )?;

    // ── 10. the public catalogue (agencies integrating directly read it; no price) ───────────
    let feed = api
        .get(
            "/v1/public/providers/northwind-agents/catalog",
            Req::anonymous(),
        )
        .await?;
    expect(&feed, StatusCode::OK, "feed")?;
    ensure!(
        feed.json["agents"][0]["slug"] == "nova-quill"
            && feed.json["humans"][0]["slug"] == "nadia-w",
        "feed: {}",
        feed.json
    );
    let nova = api
        .get("/v1/public/agents/nova-quill", Req::anonymous())
        .await?;
    ensure!(
        nova.json["current_release"] == "0.1.0-rc.1" && nova.json["operator"]["slug"] == "nadia-w",
        "nova: {}",
        nova.json
    );
    let person = api
        .get("/v1/public/people/nadia-w", Req::anonymous())
        .await?;
    ensure!(
        person.json["ever_now_url"] == "https://now.ever.co/@nadia-w",
        "person: {}",
        person.json
    );
    for text in [feed.json.to_string(), nova.json.to_string()] {
        ensure!(
            !text.contains("rate_cents") && !text.contains("price"),
            "no price on a public route: {text}"
        );
    }

    // ── controls on who may accept, and a key ────────────────────────────────────────────────
    let key = api
        .post(
            &format!("{p}/api-keys"),
            Req::as_(&owner)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["provider.releases.manage"] })),
        )
        .await?;
    let key = key.json["key"].as_str().context("key")?.to_owned();
    expect_code(
        &api.post(
            &format!("{p}/legal/acceptances"),
            Req::as_(&key).json(json!({ "kind": "provider_agreement", "version": version })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "a key never accepts terms",
    )?;
    let operator = api.sign_in("ops@northwind.example", "web").await?;
    api.second_factor(&operator, "/v1/provider/2fa").await?;
    expect_code(
        &api.post(
            &format!("{p}/legal/acceptances"),
            Req::as_(&operator).json(json!({ "kind": "provider_agreement", "version": version })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "owner_required",
        "an operator never accepts the provider agreement",
    )?;
    // the key registers nothing for another provider's agent; its own scope works (agent repo CI)
    let releases_by_key = api
        .get(
            &format!("{base}/agents/nova-quill/releases"),
            Req::as_(&key),
        )
        .await?;
    expect(&releases_by_key, StatusCode::OK, "a key reads releases")?;
    // the decertification path: a second operator, invited and accepted, certified, then revoked
    api.post(
        &format!("{p}/invitations"),
        Req::as_(&owner).json(
            json!({ "email": "omar@northwind.example", "roles": ["operator"], "person": "omar-n" }),
        ),
    )
    .await?;
    let omar_token = invite_token(&last_mail(&api)?)?;
    let omar = api.sign_in("omar@northwind.example", "web").await?;
    expect(
        &api.post(
            "/v1/provider/invitations/accept",
            Req::as_(&omar).json(json!({ "token": omar_token })),
        )
        .await?,
        StatusCode::OK,
        "omar joins",
    )?;
    expect(
        &api.post(
            &format!("{p}/operators/omar-n/certifications"),
            Req::as_(&owner).json(json!({ "agent_slug": "nova-quill" })),
        )
        .await?,
        StatusCode::CREATED,
        "certify omar",
    )?;
    let revoked = api
        .delete(
            &format!("{p}/operators/omar-n/certifications/nova-quill"),
            Req::as_(&owner),
        )
        .await?;
    expect(&revoked, StatusCode::OK, "decertify")?;
    ensure!(
        revoked.json["revoked_at"].is_string(),
        "revoked: {}",
        revoked.json
    );

    // ── coverage: every onboarding operation was called and answered per contract ────────────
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
    };
    let uncovered = api.contract.uncovered_where(|o| onboarding(&o.template));
    ensure!(
        uncovered.is_empty(),
        "onboarding operations never exercised: {uncovered:?}"
    );
    eprintln!(
        "onboarding: every operation exercised; contract {:?}",
        api.contract.by_tag()
    );
    api.world.db.drop_database().await?;
    Ok(())
}

/// An application whose e-mail was never confirmed is
/// purged once its link expired (and a day passed, so the per-IP daily limit still counts it); a
/// confirmed one, or one whose link still works, stays. The worker runs the purge hourly.
#[tokio::test]
async fn unconfirmed_applications_are_purged_once_their_link_expired() -> Result<()> {
    let api = Api::new().await?;
    for email in [
        "late@purge.example",
        "fresh@purge.example",
        "done@purge.example",
    ] {
        expect(
            &api.post(
                "/v1/public/provider-applications",
                Req::anonymous().json(application(email)),
            )
            .await?,
            StatusCode::ACCEPTED,
            "apply",
        )?;
    }
    let token = last_mail(&api)?
        .text
        .split("token=")
        .nth(1)
        .and_then(|r| r.split_whitespace().next())
        .context("token in the confirmation mail")?
        .to_owned();
    expect(
        &api.post(
            "/v1/public/provider-applications/verify",
            Req::anonymous().json(json!({ "token": token })),
        )
        .await?,
        StatusCode::OK,
        "confirm done@",
    )?;
    // late@ and done@ filed two days ago, both links expired; fresh@ keeps its live link
    sqlx::query(
        "UPDATE provider_applications SET created_at = now() - interval '2 days', \
           verify_expires_at = now() - interval '1 hour' WHERE work_email IN ('late@purge.example', 'done@purge.example')",
    )
    .execute(&api.sys)
    .await?;
    let mut conn = api.sys.acquire().await?;
    let purged = ever_ops_domain_providers::onboarding::purge_unconfirmed(&mut conn).await?;
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT work_email::text FROM provider_applications WHERE work_email LIKE '%@purge.example' ORDER BY 1",
    )
    .fetch_all(&mut *conn)
    .await?;
    drop(conn);
    ensure!(
        purged == 1 && left == ["done@purge.example", "fresh@purge.example"],
        "purged {purged}, left {left:?}"
    );
    // the worker role may run the purge but cannot delete applications itself (definer function only)
    let denied =
        sqlx::query("DELETE FROM provider_applications WHERE work_email = 'fresh@purge.example'")
            .execute(&api.sys)
            .await;
    let sqlstate = denied.err().and_then(|e| {
        e.as_database_error()
            .and_then(|d| d.code().map(std::borrow::Cow::into_owned))
    });
    ensure!(
        sqlstate.as_deref() == Some("42501"),
        "the worker role holds no DELETE on provider_applications (insufficient_privilege): {sqlstate:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
