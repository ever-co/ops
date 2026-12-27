// SPDX-License-Identifier: Apache-2.0
//! The vendored Ever One contract (`vendor/ever-one`, tag `platform-api-v1.0.0`) works from Ever Ops:
//! the vendored client reaches the vendored `platform-fake` as caller **`ever-ops`**, registered with
//! `required_labels: ["engagement"]` — a machine request with the label is
//! accepted, the same request without it is refused with the contract's `invalid_request`, and a
//! caller nobody registered is refused before anything else (the control that the registration bites).

use ever_one_platform_api::Code;
use ever_one_platform_api::provisioner::{MachineSpec, TenantQuota};
use ever_one_platform_client::{ClientConfig, PlatformClient};
use ever_one_platform_fake::FakeConfig;
use serde_json::json;

/// A boxed error, so the test needs no extra dependency.
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const TENANT: &str = "0193a1b2-0000-7000-8000-0000000000aa";

fn spec(labels: &serde_json::Value) -> Result<MachineSpec> {
    Ok(serde_json::from_value(json!({
        "instance_id": "0193a1b2-0000-7000-8000-000000000001",
        "tenant_id": TENANT,
        "client_id": "0193a1b2-0000-7000-8000-0000000000bb",
        "labels": labels,
        "managed": true,
        "mode": "production",
        "residency": "eu",
        "machine": { "disk_gb": 80 },
        "enrollment": { "token": "etie_vendored-contract-test-not-a-secret-0000", "expires_at": "2030-01-01T00:00:00Z" }
    }))?)
}

#[tokio::test]
async fn ever_ops_is_a_registered_caller_with_the_engagement_label() -> Result<()> {
    let config = FakeConfig::default();
    assert_eq!(
        config.callers.get("ever-ops"),
        Some(&vec!["engagement".to_owned()]),
        "Ever Ops's registration: caller ever-ops, required_labels [engagement]"
    );
    let fake = ever_one_platform_fake::spawn(config).await?;
    let client = PlatformClient::new(ClientConfig::new(fake.base_url()).fake_caller("ever-ops"))?;
    // Provider onboarding creates the provider's Ever One tenant (api-spec §8A "provider onboarding").
    client
        .put_tenant_quota(TENANT, &TenantQuota::default(), Some("ops-test.0"))
        .await?;

    let accepted = client
        .create_machine(
            &spec(&json!({ "engagement": "0193a1b2-0000-7000-8000-0000000000cc" }))?,
            Some("ops-test.1"),
        )
        .await?;
    assert!(
        !accepted.machine_id.is_empty(),
        "the fake accepted the machine"
    );

    let refused = client
        .create_machine(&spec(&json!({ "agent": "jolt" }))?, Some("ops-test.2"))
        .await
        .err()
        .and_then(|e| e.problem().map(|p| p.code));
    assert_eq!(
        refused,
        Some(Code::InvalidRequest),
        "no engagement label → refused"
    );

    let stranger = PlatformClient::new(ClientConfig::new(fake.base_url()).fake_caller("stranger"))?;
    let denied = stranger
        .create_machine(&spec(&json!({ "engagement": "x" }))?, Some("ops-test.3"))
        .await
        .err()
        .and_then(|e| e.problem().map(|p| p.code));
    assert_eq!(
        denied,
        Some(Code::Forbidden),
        "an unregistered caller is refused (control)"
    );
    Ok(())
}
