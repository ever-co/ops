// SPDX-License-Identifier: Apache-2.0
//! The `instance` role (`ops-instance.ever.co`, Ever One mesh only, mTLS) — Ever One's Runtime API
//! served by Ever Ops (api-spec §7; the contract is the vendored `ever-one-instance-proto`).
//!
//! **Identity.** Every call presents an instance certificate issued by Ever One's Instance CA. The
//! listener ([`serve_mtls`]) verifies the chain and validity against the configured CA during the
//! TLS handshake (no certificate, no request) and hands the leaf to the router; [`InstanceCaller`]
//! then reads its URI SAN `spiffe://one.ever.co/instance/<id>`, and the instance must exist, must
//! not be `destroyed` or `failed`, its provider must not be `offboarded`, and the certificate's
//! serial must be the one Ever Ops recorded for it (`agent_instances.cert_serial`, set at enrollment —
//! an instance Ever Ops never saw enrol is refused). Ever Ops issues no certificate.
//!
//! **Served**: `POST /v1/instance/meter-events` (meter ingest, idempotent on
//! `(instance_id, boot_id, seq)`). The link, enrollment, uploads, tokens and leases answer
//! `503 instance_link_not_configured` until they are built.

use std::future::Future;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, FromRequestParts, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::routing::{any, get};
use axum::{Extension, Json, Router};
use ever_one_instance_proto::routes::{MAX_METER_BYTES, MAX_METER_EVENTS, MeterAck, MeterBatch};
use ever_one_instance_proto::spiffe::parse_instance_spiffe;
use ever_ops_core::env::{ConfigError, Env, Source};
use rustls::RootCertStore;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use tokio::net::TcpListener;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::problem::Problem;
use crate::routes::Body;

/// The leaf certificate the client presented, already verified against the Instance CA.
#[derive(Debug, Clone)]
pub struct PeerCertificate(pub Arc<Vec<u8>>);

/// The mTLS settings of the `instance` role.
#[derive(Clone)]
pub struct InstanceTls {
    server: Arc<rustls::ServerConfig>,
}

impl std::fmt::Debug for InstanceTls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InstanceTls(<redacted>)")
    }
}

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

impl InstanceTls {
    /// From PEM: the listener's certificate chain and key, and Ever One's Instance CA.
    ///
    /// # Errors
    /// Unparseable PEM, no CA certificate, or a key that does not fit the certificate.
    pub fn from_pem(cert_pem: &[u8], key_pem: &[u8], ca_pem: &[u8]) -> Result<Self, String> {
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
            .collect::<Result<_, _>>()
            .map_err(|e| format!("listener certificate: {e}"))?;
        let key =
            PrivateKeyDer::from_pem_slice(key_pem).map_err(|e| format!("listener key: {e}"))?;
        let mut roots = RootCertStore::empty();
        for ca in CertificateDer::pem_slice_iter(ca_pem) {
            roots
                .add(ca.map_err(|e| format!("Instance CA: {e}"))?)
                .map_err(|e| format!("Instance CA: {e}"))?;
        }
        if roots.is_empty() {
            return Err("the Instance CA file holds no certificate".to_owned());
        }
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider())
            .build()
            .map_err(|e| format!("client verifier: {e}"))?;
        let mut server = rustls::ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
            .map_err(|e| format!("listener certificate / key: {e}"))?;
        server.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Self {
            server: Arc::new(server),
        })
    }

    /// `EVER_OPS_INSTANCE_TLS_CERT`, `EVER_OPS_INSTANCE_TLS_KEY` (the `ops-instance` server certificate issued by
    /// Ever One) and `EVER_OPS_EVER_ONE_CA_BUNDLE` (the Instance CA that signs instance certificates) —
    /// deployment-spec §2.3; each the PEM itself or the path of a PEM file. The former
    /// `EVER_OPS_INSTANCE_TLS_{CERT,KEY}_FILE` / `EVER_OPS_INSTANCE_CA_FILE` are read as fallbacks.
    /// `None` when none is set (the role then answers `503`).
    ///
    /// # Errors
    /// Some but not all set, an unreadable file, or unusable PEM.
    pub fn from_env<S: Source>(env: &Env<S>) -> Result<Option<Self>, ConfigError> {
        let names = [
            (
                "EVER_OPS_INSTANCE_TLS_CERT",
                "EVER_OPS_INSTANCE_TLS_CERT_FILE",
            ),
            (
                "EVER_OPS_INSTANCE_TLS_KEY",
                "EVER_OPS_INSTANCE_TLS_KEY_FILE",
            ),
            ("EVER_OPS_EVER_ONE_CA_BUNDLE", "EVER_OPS_INSTANCE_CA_FILE"),
        ];
        // configured = the listener's certificate or key is set; the CA bundle alone (it may be in a
        // shared ConfigMap) never switches the listener on
        let cert = env.pem(names[0].0, &[names[0].1])?;
        let key = env.pem(names[1].0, &[names[1].1])?;
        if cert.is_none() && key.is_none() {
            return Ok(None);
        }
        let pems = [cert, key, env.pem(names[2].0, &[names[2].1])?];
        let mut found = Vec::new();
        for ((name, _), pem) in names.iter().zip(pems) {
            let Some(pem) = pem else {
                return Err(ConfigError::Malformed {
                    name: (*name).to_owned(),
                    reason: "the instance listener needs its certificate, key and the Instance CA"
                        .to_owned(),
                });
            };
            found.push(pem);
        }
        Self::from_pem(&found[0], &found[1], &found[2])
            .map(Some)
            .map_err(|reason| ConfigError::Malformed {
                name: "EVER_OPS_INSTANCE_TLS_CERT".to_owned(),
                reason,
            })
    }
}

/// At most this many connections at once (each one holds a file descriptor before it authenticates).
const MAX_CONNECTIONS: usize = 1024;
/// A TLS handshake (and the request headers after it) must finish within this.
const HANDSHAKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Serves `router` over mTLS on `listener` until `shutdown` resolves: the TLS handshake demands a
/// client certificate chaining to the Instance CA; the verified leaf reaches the handlers as a
/// [`PeerCertificate`] extension. A peer that does not authenticate cannot hold the listener: the
/// handshake and the request headers are bounded in time, the connections in number (they share
/// the process with the api role), and an accept error backs off instead of spinning.
pub async fn serve_mtls(
    listener: TcpListener,
    router: Router,
    tls: InstanceTls,
    shutdown: impl Future<Output = ()>,
) {
    let acceptor = tokio_rustls::TlsAcceptor::from(tls.server);
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    tokio::pin!(shutdown);
    loop {
        let Ok(slot) = Arc::clone(&slots).acquire_owned().await else {
            break;
        };
        let accepted = tokio::select! {
            () = &mut shutdown => break,
            a = listener.accept() => a,
        };
        let (tcp, peer) = match accepted {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!(error = %e, "instance listener: accept failed");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            }
        };
        let acceptor = acceptor.clone();
        let router = router.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let stream = match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    tracing::debug!(%peer, error = %e, "instance TLS handshake refused");
                    return;
                }
                Err(_) => {
                    tracing::debug!(%peer, "instance TLS handshake timed out");
                    return;
                }
            };
            let leaf = stream
                .get_ref()
                .1
                .peer_certificates()
                .and_then(|c| c.first())
                .map(|c| PeerCertificate(Arc::new(c.as_ref().to_vec())));
            let svc = match leaf {
                Some(leaf) => router.layer(Extension(leaf)),
                None => router,
            };
            let svc = hyper_util::service::TowerToHyperService::new(svc);
            let mut builder =
                hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new());
            builder
                .http1()
                .timer(hyper_util::rt::TokioTimer::new())
                .header_read_timeout(HANDSHAKE_TIMEOUT);
            if let Err(e) = builder
                .serve_connection(hyper_util::rt::TokioIo::new(stream), svc)
                .await
            {
                tracing::debug!(%peer, error = %e, "instance connection ended");
            }
        });
    }
}

/// Normalises a certificate serial: lowercase hex, no separators, no leading zeros.
#[must_use]
pub fn normalize_serial(s: &str) -> String {
    let hex: String = s
        .chars()
        .filter(char::is_ascii_hexdigit)
        .collect::<String>()
        .to_ascii_lowercase();
    let t = hex.trim_start_matches('0');
    if t.is_empty() {
        "0".to_owned()
    } else {
        t.to_owned()
    }
}

/// The identity a certificate names: `(instance id, normalised serial)`.
///
/// # Errors
/// Not a certificate, or no instance URI SAN.
pub fn identity_of(der: &[u8], accept_legacy: bool) -> Result<(Uuid, String), &'static str> {
    let (_, cert) =
        x509_parser::parse_x509_certificate(der).map_err(|_| "not an X.509 certificate")?;
    // The handshake checked validity; an HTTP/2 connection may outlive the certificate.
    if !cert.validity().is_valid() {
        return Err("the certificate is not valid now");
    }
    let serial = normalize_serial(&hex::encode(cert.raw_serial()));
    let san = cert
        .subject_alternative_name()
        .ok()
        .flatten()
        .ok_or("no subject alternative name")?;
    for name in &san.value.general_names {
        if let x509_parser::extensions::GeneralName::URI(uri) = name
            && let Some(id) = parse_instance_spiffe(uri, accept_legacy)
        {
            return id
                .parse::<Uuid>()
                .map(|id| (id, serial))
                .map_err(|_| "the instance id is not a UUID");
        }
    }
    Err("no spiffe://one.ever.co/instance/<id> URI SAN")
}

/// A verified instance.
#[derive(Debug, Clone)]
pub struct InstanceCaller {
    /// The instance.
    pub instance_id: Uuid,
    /// Its org.
    pub org_id: Uuid,
    /// Its provider.
    pub provider_id: Uuid,
    /// Its state.
    pub state: String,
}

fn refused(detail: &str) -> Problem {
    Problem::new(
        StatusCode::FORBIDDEN,
        "instance_refused",
        "This instance certificate is not accepted",
    )
    .detail(detail.to_owned())
}

impl FromRequestParts<ApiState> for InstanceCaller {
    type Rejection = Problem;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ApiState,
    ) -> Result<Self, Self::Rejection> {
        let Some(PeerCertificate(der)) = parts.extensions.get::<PeerCertificate>().cloned() else {
            return Err(Problem::new(
                StatusCode::UNAUTHORIZED,
                "instance_unauthenticated",
                "An instance certificate (mTLS) is required",
            ));
        };
        let (instance, serial) = identity_of(&der, false).map_err(refused)?;
        let row: Option<(Uuid, Uuid, String, Option<String>, String)> = sqlx::query_as(
            "/* tenancy: the instance named by its own certificate (system pool) */ \
             SELECT i.org_id, i.provider_id, i.state::text, i.cert_serial, p.status::text \
             FROM agent_instances i JOIN providers p ON p.id = i.provider_id WHERE i.id = $1",
        )
        .bind(instance)
        .fetch_optional(&state.inner.sys)
        .await?;
        let Some((org_id, provider_id, st, recorded, provider_status)) = row else {
            return Err(refused("unknown instance"));
        };
        if recorded.as_deref().map(normalize_serial) != Some(serial) {
            return Err(refused("the certificate is not the instance's current one"));
        }
        if matches!(st.as_str(), "destroyed" | "failed") || provider_status == "offboarded" {
            return Err(refused("the instance is not running"));
        }
        Ok(Self {
            instance_id: instance,
            org_id,
            provider_id,
            state: st,
        })
    }
}

// ── routes ───────────────────────────────────────────────────────────────────────────────────────

async fn not_configured() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "instance_link_not_configured",
        "This part of the instance link (WebSocket, enrollment, uploads, tokens, leases) is not built yet",
    )
}

/// The calling instance's meter events (`ever-tech.meter.v1`, at most 500 events and 512 KiB):
/// persisted append-only and idempotently; answers what the runtime's spool may drop.
#[utoipa::path(post, path = "/v1/instance/meter-events", tag = "instance", security(("instance_mtls" = [])),
    request_body = MeterBatch,
    responses((status = 200, body = MeterAck), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 413, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn meter_events(
    State(state): State<ApiState>,
    caller: InstanceCaller,
    Body(batch): Body<MeterBatch>,
) -> Result<Json<MeterAck>, Problem> {
    if batch.events.len() > MAX_METER_EVENTS {
        return Err(Problem::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_many_events",
            "At most 500 events per request",
        ));
    }
    let mut tx = state.inner.sys.begin().await?;
    let ack = ever_ops_domain_meter::ingest(&mut tx, caller.instance_id, &batch).await?;
    tx.commit().await?;
    Ok(Json(ack))
}

/// The instance role's operations (documented with the api role's; served on `ops-instance` only).
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new().routes(routes!(meter_events))
}

pub(crate) fn router(state: ApiState) -> Router {
    let (served, _) = routes().split_for_parts();
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .merge(served.layer(DefaultBodyLimit::max(MAX_METER_BYTES)))
        .route("/v1/instance/{*rest}", any(not_configured))
        .fallback(|| async { Problem::not_found() })
        .layer(axum::middleware::from_fn(crate::middleware::responses))
        .with_state(state)
}
