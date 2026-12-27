// SPDX-License-Identifier: Apache-2.0
//! `platform-fake`: Ever One's Provisioner API in memory (local stack, self-host smoke;
//! testing-strategy §9).
//!
//! Machines are `running` as soon as they are created; the same idempotency key always answers the
//! same machine; a tenant must be registered first (`ensure_tenant`, like Ever One) and may be given
//! a machine quota to exercise `quota_exceeded`. Never the only proof: the integration suite drives
//! the vendored `ever-one-platform-fake` over HTTP through `platform-ever-one`, and `contract-platform`
//! replays the same calls against Ever One stage.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use async_trait::async_trait;
use ever_ops_platform_api::{
    Event, EventPage, EventStream, IdentityView, MachineAccepted, MachineSpec, MachineState,
    MachineView, PlatformError, Provisioner, TailnetView, VolumeView,
};
use ever_ops_plugin_api::Plugin;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Default)]
struct State {
    tenants: BTreeSet<String>,
    /// Idempotency key → (the request body it was first sent with, the machine).
    by_key: HashMap<String, (String, String)>,
    machines: HashMap<String, MachineView>,
    quotas: HashMap<String, usize>,
    /// The Provisioner's event stream (`machine.creating`, `machine.running`, and what tests add); the
    /// cursor is the number of events read.
    events: Vec<Event>,
    /// The Inference API's event stream (tests add to it).
    inference_events: Vec<Event>,
}

/// One event of `view`'s machine (PS §2A.4 envelope).
fn event_of(kind: &str, view: &MachineView, data: serde_json::Value) -> Event {
    Event {
        id: format!("evt-{}", Uuid::now_v7().simple()),
        kind: kind.to_owned(),
        at: OffsetDateTime::now_utc(),
        machine_id: Some(view.machine_id.clone()),
        instance_id: Some(view.instance_id.clone()),
        tenant_id: view.tenant_id.clone(),
        client_id: view.client_id.clone(),
        target_id: Some(view.target_id.clone()),
        pjob_id: None,
        batch_id: None,
        labels: view.labels.clone(),
        data,
    }
}

/// The in-memory provisioner.
#[derive(Debug, Default)]
pub struct FakeProvisioner {
    state: Mutex<State>,
}

impl FakeProvisioner {
    /// A fake with no tenants and no quotas.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Limits how many machines a tenant may hold.
    pub fn set_quota(&self, tenant: &str, max_machines: usize) {
        if let Ok(mut s) = self.state.lock() {
            s.quotas.insert(tenant.to_owned(), max_machines);
        }
    }

    /// Adds an event to a stream, as Ever One would emit it (tests: `machine.identity_issued`,
    /// `export.verified`, `budget.hard`, …).
    pub fn push_event(&self, stream: EventStream, event: Event) {
        if let Ok(mut s) = self.state.lock() {
            match stream {
                EventStream::Provisioner => s.events.push(event),
                EventStream::Inference => s.inference_events.push(event),
            }
        }
    }

    /// Issues the machine's identity (what Ever One's `:issue-identity` records): the serial and its
    /// expiry on the machine view, then `machine.identity_issued` and `machine.ready` on the stream.
    ///
    /// # Errors
    /// No such machine.
    pub fn issue_identity(&self, machine_id: &str, serial: &str) -> Result<(), PlatformError> {
        let mut s = self.lock()?;
        let view = s
            .machines
            .get_mut(machine_id)
            .ok_or_else(|| PlatformError::Refused {
                status: 404,
                code: "not_found".to_owned(),
                detail: format!("no machine `{machine_id}`"),
            })?;
        view.identity = IdentityView {
            serial: Some(serial.to_owned()),
            expires_at: Some(OffsetDateTime::now_utc() + time::Duration::days(7)),
        };
        let view = view.clone();
        s.events.push(event_of(
            "machine.identity_issued",
            &view,
            serde_json::json!({}),
        ));
        s.events
            .push(event_of("machine.ready", &view, serde_json::json!({})));
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, PlatformError> {
        self.state
            .lock()
            .map_err(|e| PlatformError::Unavailable(e.to_string()))
    }
}

impl Plugin for FakeProvisioner {
    fn id(&self) -> &'static str {
        "platform-fake"
    }
}

#[async_trait]
impl Provisioner for FakeProvisioner {
    fn name(&self) -> &'static str {
        "platform-fake"
    }

    async fn ensure_tenant(&self, tenant: &str, _key: &str) -> Result<(), PlatformError> {
        self.lock()?.tenants.insert(tenant.to_owned());
        Ok(())
    }

    async fn create_machine(
        &self,
        spec: &MachineSpec,
        key: &str,
    ) -> Result<MachineAccepted, PlatformError> {
        let mut s = self.lock()?;
        let body = serde_json::to_string(spec).unwrap_or_default();
        if let Some((first, id)) = s.by_key.get(key).cloned() {
            // Like Ever One: the same key with another body is a caller bug, not a replay.
            if first != body {
                return Err(PlatformError::Misconfigured {
                    code: "idempotency_mismatch".to_owned(),
                    detail: format!("key `{key}` was used with another request"),
                });
            }
            return Ok(MachineAccepted {
                machine_id: id.clone(),
                pjob_id: format!("pjob-{id}"),
                state: MachineState::Creating,
            });
        }
        if !s.tenants.contains(&spec.tenant_id) {
            return Err(PlatformError::UnknownTenant(spec.tenant_id.clone()));
        }
        if spec
            .labels
            .get("engagement")
            .and_then(Option::as_ref)
            .is_none()
        {
            return Err(PlatformError::Refused {
                status: 422,
                code: "invalid_request".to_owned(),
                detail: "label `engagement` is required for this caller".to_owned(),
            });
        }
        let held = s
            .machines
            .values()
            .filter(|m| m.tenant_id == spec.tenant_id)
            .count();
        if s.quotas
            .get(&spec.tenant_id)
            .is_some_and(|max| held >= *max)
        {
            return Err(PlatformError::Refused {
                status: 429,
                code: "quota_exceeded".to_owned(),
                detail: format!("tenant {} holds {held} machines", spec.tenant_id),
            });
        }
        let id = format!("m-{}", Uuid::now_v7().simple());
        let view = MachineView {
            machine_id: id.clone(),
            instance_id: spec.instance_id.clone(),
            tenant_id: spec.tenant_id.clone(),
            client_id: spec.client_id.clone(),
            labels: spec.labels.clone(),
            managed: spec.managed,
            mode: spec.mode,
            target_id: "fake-local".to_owned(),
            backend: "kubernetes".to_owned(),
            isolation: spec.machine.isolation,
            provider_server_id: Some(format!("pod-{id}")),
            location: Some("local".to_owned()),
            size_name: Some(format!("{:?}", spec.size_class()).to_lowercase()),
            image_version: Some("ever-agent-base-fake".to_owned()),
            state: MachineState::Running,
            tailnet: TailnetView::default(),
            volume: VolumeView::default(),
            identity: IdentityView::default(),
            created_at: OffsetDateTime::now_utc(),
            est_cost_eur_hour: None,
        };
        s.by_key.insert(key.to_owned(), (body, id.clone()));
        s.events
            .push(event_of("machine.creating", &view, serde_json::json!({})));
        s.events.push(event_of(
            "machine.running",
            &view,
            serde_json::json!({ "provider_server_id": view.provider_server_id, "ipv4": "10.0.0.10" }),
        ));
        s.machines.insert(id.clone(), view);
        Ok(MachineAccepted {
            pjob_id: format!("pjob-{id}"),
            machine_id: id,
            state: MachineState::Creating,
        })
    }

    async fn machine(&self, machine_id: &str) -> Result<MachineView, PlatformError> {
        self.lock()?
            .machines
            .get(machine_id)
            .cloned()
            .ok_or_else(|| PlatformError::Refused {
                status: 404,
                code: "not_found".to_owned(),
                detail: format!("no machine `{machine_id}`"),
            })
    }

    async fn events(
        &self,
        stream: EventStream,
        after: Option<&str>,
    ) -> Result<EventPage, PlatformError> {
        let s = self.lock()?;
        let all = match stream {
            EventStream::Provisioner => &s.events,
            EventStream::Inference => &s.inference_events,
        };
        let from = match after {
            None => 0,
            Some(c) => c.parse::<usize>().map_err(|_| PlatformError::Refused {
                status: 400,
                code: "invalid_request".to_owned(),
                detail: format!("`{c}` is not a cursor of this stream"),
            })?,
        };
        let events: Vec<Event> = all.iter().skip(from).take(100).cloned().collect();
        Ok(EventPage {
            cursor: (from + events.len()).to_string(),
            events,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ever_ops_platform_api::{EnrollmentToken, ImageChoice, MachineRequest, Mode};

    use super::*;

    fn spec(tenant: &str, engagement: Option<&str>) -> MachineSpec {
        MachineSpec {
            instance_id: "i-1".to_owned(),
            tenant_id: tenant.to_owned(),
            client_id: Some("c-1".to_owned()),
            labels: BTreeMap::from([("engagement".to_owned(), engagement.map(ToOwned::to_owned))]),
            managed: true,
            mode: Mode::Production,
            residency: "eu".to_owned(),
            backend: "auto".to_owned(),
            target_id: None,
            machine: MachineRequest::default(),
            egress_allow: None,
            image: ImageChoice::default(),
            enrollment: EnrollmentToken {
                token: "etie_test".to_owned(),
                expires_at: time::macros::datetime!(2030-01-01 0:00 UTC),
            },
        }
    }

    #[tokio::test]
    async fn tenants_labels_idempotency_and_quota() {
        let fake = FakeProvisioner::new();
        assert_eq!(
            fake.create_machine(&spec("t1", Some("e")), "k0").await,
            Err(PlatformError::UnknownTenant("t1".to_owned()))
        );
        assert!(fake.ensure_tenant("t1", "k").await.is_ok());
        fake.set_quota("t1", 1);
        let a = fake.create_machine(&spec("t1", Some("e")), "k1").await;
        let again = fake.create_machine(&spec("t1", Some("e")), "k1").await;
        assert_eq!(a, again);
        let mut other = spec("t1", Some("e"));
        other.enrollment.token = "etie_other".to_owned();
        assert!(matches!(
            fake.create_machine(&other, "k1").await,
            Err(PlatformError::Misconfigured { .. })
        ));
        let id = a.map(|m| m.machine_id).unwrap_or_default();
        assert!(
            fake.machine(&id)
                .await
                .is_ok_and(|m| m.state == MachineState::Running)
        );
        assert!(matches!(
            fake.create_machine(&spec("t1", Some("e")), "k2").await,
            Err(PlatformError::Refused { status: 429, .. })
        ));
        assert!(matches!(
            fake.create_machine(&spec("t1", None), "k3").await,
            Err(PlatformError::Refused { status: 422, .. })
        ));
        // the machine's events, by cursor; an identity adds two more
        let page = fake.events(EventStream::Provisioner, None).await;
        let kinds: Vec<String> = page
            .as_ref()
            .map(|p| p.events.iter().map(|e| e.kind.clone()).collect())
            .unwrap_or_default();
        assert_eq!(kinds, ["machine.creating", "machine.running"]);
        let cursor = page.map(|p| p.cursor).unwrap_or_default();
        assert!(fake.issue_identity(&id, "0a1b").is_ok());
        let next = fake
            .events(EventStream::Provisioner, Some(&cursor))
            .await
            .map(|p| p.events.len());
        assert_eq!(next, Ok(2));
        assert!(fake.issue_identity("m-none", "0a1b").is_err());
    }
}
