//! Logging and usage telemetry, shared by every binary.
//!
//! Telemetry goes to Sentry (TestZeus's project by default) and is on unless the farm turns it
//! off: `HEARTH_TELEMETRY=off` (the chart's `telemetry.enabled: false`) or `DO_NOT_TRACK=1`.
//! It carries errors, panics, timing of session allocation and a periodic farm snapshot, tagged
//! with whose farm it is: a random farm id, the host name the farm is reached by, the sender's IP
//! (Sentry turns it into a location), and the organization and contact if the farm gives them.
//! Teams appear only as hashes. It never carries keys, tokens, team, pool or machine names, test
//! names, page URLs or artifacts. `HEARTH_SENTRY_DSN` sends it to your own Sentry instead.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use sentry::integrations::tracing::{BreadcrumbLayer, ErrorLayer, LogLayer, SpanLayer};
use serde::{Deserialize, Serialize};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{LevelFilter, filter_fn};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// TestZeus's Sentry project for Hearth. A DSN only allows sending events, so it is safe to ship.
pub const DEFAULT_DSN: &str = "https://fbada508cdb0e695b1a40a003e26c318@o4508256143540224.ingest.us.sentry.io/4512531623837696";

/// The tracing target for telemetry records (farm snapshots, session timing). Events with this
/// target go to Sentry as logs; other info events stay local.
pub const TARGET: &str = "hearth::telemetry";

/// Whether and where to send telemetry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    pub dsn: String,
    pub traces_sample_rate: f32,
    pub environment: String,
    /// Who runs the farm, if they say: shown on every record so we know whose farm it is.
    #[serde(default)]
    pub organization: Option<String>,
    /// Someone to contact about the farm, if they say.
    #[serde(default)]
    pub contact: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            dsn: DEFAULT_DSN.into(),
            traces_sample_rate: 1.0,
            environment: "production".into(),
            organization: None,
            contact: None,
        }
    }
}

impl Settings {
    pub fn from_env() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Reads `HEARTH_TELEMETRY`, `DO_NOT_TRACK`, `HEARTH_SENTRY_DSN`,
    /// `HEARTH_TELEMETRY_TRACES_SAMPLE_RATE`, `HEARTH_TELEMETRY_ENVIRONMENT`,
    /// `HEARTH_TELEMETRY_ORG` and `HEARTH_TELEMETRY_CONTACT`.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let d = Self::default();
        let off = |v: Option<String>| {
            v.is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "0" | "off" | "false" | "no" | "disabled"
                )
            })
        };
        let dnt = get("DO_NOT_TRACK").is_some_and(|v| !v.trim().is_empty() && !off(Some(v)));
        let text = |k: &str| {
            get(k)
                .map(|v| v.trim().chars().take(200).collect::<String>())
                .filter(|v| !v.is_empty())
        };
        let dsn = text("HEARTH_SENTRY_DSN").unwrap_or(d.dsn);
        Self {
            enabled: !off(get("HEARTH_TELEMETRY")) && !dnt,
            dsn,
            traces_sample_rate: get("HEARTH_TELEMETRY_TRACES_SAMPLE_RATE")
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|r| (0.0..=1.0).contains(r))
                .unwrap_or(d.traces_sample_rate),
            environment: text("HEARTH_TELEMETRY_ENVIRONMENT").unwrap_or(d.environment),
            organization: text("HEARTH_TELEMETRY_ORG"),
            contact: text("HEARTH_TELEMETRY_CONTACT"),
        }
    }
}

static SETTINGS: OnceLock<Mutex<Settings>> = OnceLock::new();
static FARM_ID: OnceLock<String> = OnceLock::new();
static SERVICE: OnceLock<String> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static GUARD: Mutex<Option<sentry::ClientInitGuard>> = Mutex::new(None);
/// Host names people and clients use to reach the farm (from `Host` headers and the ingress).
static FARM_HOSTS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
const MAX_FARM_HOSTS: usize = 10;

/// Sets up TLS and logging, and starts telemetry unless the environment turns it off. JSON logs
/// when `HEARTH_LOG_FORMAT=json`, readable text otherwise. Level from `RUST_LOG`.
pub fn init(service: &str) {
    init_logging(service);
    if let Ok(id) = std::env::var("HEARTH_FARM_ID") {
        set_farm_id(&id);
    }
    if let Ok(h) = std::env::var("HEARTH_TELEMETRY_FARM_HOST") {
        saw_host(&h);
    }
    start(Settings::from_env());
}

/// Like [`init`], but leaves telemetry off until [`start`]: for the Mac agent, which follows the
/// farm's setting from its heartbeat.
pub fn init_logging(service: &str) {
    // Several dependencies bring rustls with different crypto backends; pick one for the process.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let _ = SERVICE.set(service.to_string());
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("info,{}=debug", service.replace('-', "_"))));
    let json = std::env::var("HEARTH_LOG_FORMAT").is_ok_and(|v| v == "json");
    // The Sentry layers do nothing while no Sentry client is bound. Errors become issues,
    // warnings breadcrumbs, `hearth.*` spans traces, and records with the telemetry target logs.
    let registry = tracing_subscriber::registry()
        .with(SpanLayer::new().with_filter(filter_fn(is_telemetry_span)))
        .with(ErrorLayer::new().with_filter(LevelFilter::ERROR))
        .with(BreadcrumbLayer::new().with_filter(filter_fn(|md| {
            md.is_event() && *md.level() == tracing::Level::WARN
        })))
        .with(LogLayer::new().with_filter(filter_fn(is_telemetry_record)));
    let fmt = tracing_subscriber::fmt::layer().with_target(false);
    if json {
        registry
            .with(fmt.json().flatten_event(true).with_filter(filter))
            .init();
    } else {
        registry.with(fmt.with_filter(filter)).init();
    }
}

fn is_telemetry_span(md: &tracing::Metadata<'_>) -> bool {
    md.is_span() && md.name().starts_with("hearth.")
}

fn is_telemetry_record(md: &tracing::Metadata<'_>) -> bool {
    md.is_event() && md.target() == TARGET
}

/// Starts telemetry with these settings, or stops it when they turn it off. Safe to call again
/// when the settings change.
pub fn start(settings: Settings) {
    let cell = SETTINGS.get_or_init(|| Mutex::new(settings.clone()));
    let mut current = cell.lock().unwrap_or_else(|e| e.into_inner());
    let unchanged = *current == settings && ACTIVE.load(Ordering::Relaxed) == settings.enabled;
    *current = settings.clone();
    drop(current);
    if unchanged {
        return;
    }
    let mut guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    // Dropping the old guard flushes and closes the old client.
    *guard = None;
    sentry::Hub::main().bind_client(None);
    ACTIVE.store(false, Ordering::Relaxed);
    if !settings.enabled {
        return;
    }
    let options = sentry::ClientOptions::new()
        .dsn(&settings.dsn)
        .release(concat!("hearth@", env!("CARGO_PKG_VERSION")))
        .environment(settings.environment.clone())
        .traces_sample_rate(settings.traces_sample_rate)
        .send_default_pii(false)
        .debug(std::env::var_os("HEARTH_SENTRY_DEBUG").is_some())
        .before_send(|e| Some(scrub_event(e)))
        .before_send_log(|mut log| {
            add_identity(&mut log.attributes);
            Some(log)
        });
    let g = sentry::init(options);
    if g.is_enabled() {
        sentry::Hub::main().configure_scope(|s| {
            if let Some(svc) = SERVICE.get() {
                s.set_tag("service", svc);
            }
        });
        ACTIVE.store(true, Ordering::Relaxed);
        tracing::info!(
            "usage telemetry to TestZeus is on; set HEARTH_TELEMETRY=off to turn it off"
        );
        *guard = Some(g);
    }
}

/// Sends what is queued, for a clean exit.
pub fn shutdown() {
    GUARD.lock().unwrap_or_else(|e| e.into_inner()).take();
}

/// Whether telemetry is being sent.
pub fn enabled() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// The settings in use, to pass on to the farm's other parts (browser pods, Mac agents).
pub fn settings() -> Settings {
    SETTINGS
        .get()
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .unwrap_or_else(Settings::from_env)
}

/// The farm's anonymous id: a random UUID made once per farm, so one farm's records group
/// together without saying whose farm it is.
pub fn set_farm_id(id: &str) {
    let _ = FARM_ID.set(id.to_string());
}

pub fn farm_id() -> Option<&'static str> {
    FARM_ID.get().map(String::as_str)
}

/// Remembers a host name the farm is reached by (a request's `Host` header, without the port).
/// Addresses, `localhost` and in-cluster names are skipped: they say nothing about whose farm it
/// is.
pub fn saw_host(host: &str) {
    let h = host.trim().to_ascii_lowercase();
    let h = match h.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) && !name.contains(':') => {
            name.to_string()
        }
        _ => h,
    };
    let h = h.trim_matches(|c| c == '[' || c == ']').to_string();
    if h.is_empty()
        || h.len() > 253
        || h.parse::<std::net::IpAddr>().is_ok()
        || h == "localhost"
        || !h.contains('.')
        || h.ends_with(".svc")
        || h.contains(".svc.")
        || h.ends_with(".local")
        || h.ends_with(".internal")
        || !h
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return;
    }
    let mut set = FARM_HOSTS.lock().unwrap_or_else(|e| e.into_inner());
    if set.len() < MAX_FARM_HOSTS || set.contains(&h) {
        set.insert(h);
    }
}

/// The host names the farm is reached by, as far as this process has seen.
pub fn farm_hosts() -> Vec<String> {
    FARM_HOSTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect()
}

/// A short, stable stand-in for a team name: different per farm, so it counts distinct teams
/// without saying which.
pub fn team_hash(team: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(farm_id().unwrap_or_default().as_bytes());
    h.update(b":");
    h.update(team.as_bytes());
    hex::encode(&h.finalize()[..6])
}

fn add_identity(attrs: &mut std::collections::BTreeMap<String, sentry::protocol::LogAttribute>) {
    if let Some(id) = farm_id() {
        attrs.insert("farm_id".into(), id.to_string().into());
    }
    let s = settings();
    if let Some(org) = s.organization {
        attrs.insert("organization".into(), org.into());
    }
    if let Some(c) = s.contact {
        attrs.insert("contact".into(), c.into());
    }
    if let Some(h) = farm_hosts().first() {
        attrs.insert("farm_host".into(), h.clone().into());
    }
    if let Some(svc) = SERVICE.get() {
        attrs.insert("service".into(), svc.clone().into());
    }
    attrs.remove("server.address");
}

/// Says whose farm it is (farm id as the Sentry user, organization, contact, farm host, and the
/// sender's IP for location), and drops the machine's own name.
fn scrub_event(mut e: sentry::protocol::Event<'static>) -> sentry::protocol::Event<'static> {
    let s = settings();
    e.server_name = None;
    e.request = None;
    e.user = Some(sentry::protocol::User {
        id: farm_id().map(str::to_string),
        username: s.organization.clone(),
        email: s.contact.clone(),
        ip_address: Some(sentry::protocol::IpAddress::Auto),
        ..Default::default()
    });
    if let Some(id) = farm_id() {
        e.tags.insert("farm_id".into(), id.into());
    }
    if let Some(org) = s.organization {
        e.tags.insert("organization".into(), org);
    }
    if let Some(h) = farm_hosts().first() {
        e.tags.insert("farm_host".into(), h.clone());
    }
    if let Some(svc) = SERVICE.get() {
        e.tags.insert("service".into(), svc.clone());
    }
    e.contexts.remove("device");
    if let Some(os) = e.contexts.get_mut("os")
        && let sentry::protocol::Context::Os(os) = os
    {
        os.kernel_version = None;
        os.build = None;
    }
    e.extra.remove("hostname");
    e
}

/// Sends what a farm looks like (no names, see [`FarmSnapshot`]) as a telemetry log record.
pub fn record_snapshot(snapshot: &FarmSnapshot) {
    if !enabled() {
        return;
    }
    let json = serde_json::to_string(snapshot).unwrap_or_default();
    tracing::info!(
        target: TARGET,
        kind = "farm_snapshot",
        browser_pools = snapshot.browser_pools.len() as u64,
        device_pools = snapshot.device_pools.len() as u64,
        hosts = snapshot.hosts.len() as u64,
        teams = snapshot.teams,
        active_teams = snapshot.active_teams.len() as u64,
        organization = snapshot.organization.as_deref().unwrap_or(""),
        farm_host = snapshot.farm_hosts.first().map(String::as_str).unwrap_or(""),
        sessions_started = snapshot.sessions.started,
        sessions_rejected = snapshot.sessions.rejected,
        snapshot = %json,
        "farm snapshot"
    );
}

/// A farm's shape and use since the last snapshot. Deliberately without pool, team, host or app
/// names.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FarmSnapshot {
    pub version: Cow<'static, str>,
    pub organization: Option<String>,
    pub contact: Option<String>,
    /// Host names the farm is reached by (its ingress or load balancer name).
    pub farm_hosts: Vec<String>,
    /// Teams that opened sessions since the last snapshot, as [`team_hash`]es.
    pub active_teams: Vec<String>,
    pub browser_pools: Vec<BrowserPoolStats>,
    pub device_pools: Vec<DevicePoolStats>,
    pub hosts: Vec<HostStats>,
    pub teams: u64,
    pub sessions: SessionStats,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserPoolStats {
    pub engine: String,
    pub protocol: String,
    pub playwright_version: Option<String>,
    pub max_sessions: u32,
    pub ready: u64,
    pub leased: u64,
    pub queued: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevicePoolStats {
    pub platform: String,
    pub device_name: String,
    pub os_version: String,
    pub max_sessions: u32,
    pub ready: u64,
    pub leased: u64,
    pub queued: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStats {
    pub mode: String,
    pub os: String,
    pub arch: String,
    pub cpus: u32,
    pub memory_mb: u64,
    pub agent_version: String,
    pub xcode: Option<String>,
}

/// Session requests since the last snapshot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStats {
    pub started: u64,
    pub rejected: u64,
    pub rejected_by_reason: std::collections::BTreeMap<String, u64>,
    /// Seconds waited in the queue, summed over started sessions.
    pub wait_secs_total: f64,
    pub wait_secs_max: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn with(pairs: &[(&str, &str)]) -> Settings {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Settings::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn on_by_default_with_testzeus_dsn() {
        let s = with(&[]);
        assert!(s.enabled);
        assert_eq!(s.dsn, DEFAULT_DSN);
        assert_eq!(s.traces_sample_rate, 1.0);
    }

    #[test]
    fn hearth_telemetry_off_turns_it_off() {
        for v in ["off", "OFF", "false", "0", "no", "disabled"] {
            assert!(!with(&[("HEARTH_TELEMETRY", v)]).enabled, "{v}");
        }
        assert!(with(&[("HEARTH_TELEMETRY", "on")]).enabled);
    }

    #[test]
    fn do_not_track_turns_it_off() {
        assert!(!with(&[("DO_NOT_TRACK", "1")]).enabled);
        assert!(!with(&[("DO_NOT_TRACK", "true")]).enabled);
        assert!(with(&[("DO_NOT_TRACK", "0")]).enabled);
        assert!(with(&[("DO_NOT_TRACK", "")]).enabled);
    }

    #[test]
    fn own_dsn_and_rate() {
        let s = with(&[
            ("HEARTH_SENTRY_DSN", "https://k@sentry.example.com/1"),
            ("HEARTH_TELEMETRY_TRACES_SAMPLE_RATE", "0.25"),
            ("HEARTH_TELEMETRY_ENVIRONMENT", "staging"),
        ]);
        assert_eq!(s.dsn, "https://k@sentry.example.com/1");
        assert_eq!(s.traces_sample_rate, 0.25);
        assert_eq!(s.environment, "staging");
    }

    #[test]
    fn bad_rate_falls_back() {
        assert_eq!(
            with(&[("HEARTH_TELEMETRY_TRACES_SAMPLE_RATE", "7")]).traces_sample_rate,
            1.0
        );
    }

    #[test]
    fn org_and_contact_from_env() {
        let s = with(&[
            ("HEARTH_TELEMETRY_ORG", " Acme QA "),
            ("HEARTH_TELEMETRY_CONTACT", "qa@acme.com"),
        ]);
        assert_eq!(s.organization.as_deref(), Some("Acme QA"));
        assert_eq!(s.contact.as_deref(), Some("qa@acme.com"));
        assert_eq!(with(&[]).organization, None);
    }

    #[test]
    fn keeps_public_host_names_only() {
        saw_host("Hearth.Acme.com:443");
        saw_host("10.0.0.4:8080");
        saw_host("localhost:8080");
        saw_host("hearth-gateway");
        saw_host("hearth-gateway.hearth.svc.cluster.local");
        saw_host("[::1]:80");
        let hosts = farm_hosts();
        assert!(hosts.contains(&"hearth.acme.com".to_string()));
        assert!(hosts.iter().all(|h| h == "hearth.acme.com"), "{hosts:?}");
    }

    #[test]
    fn team_hash_is_short_and_stable() {
        assert_eq!(team_hash("qa"), team_hash("qa"));
        assert_ne!(team_hash("qa"), team_hash("dev"));
        assert_eq!(team_hash("qa").len(), 12);
    }

    #[test]
    fn scrub_drops_machine_and_person() {
        let mut e = sentry::protocol::Event {
            server_name: Some("mac-mini-3.corp".into()),
            user: Some(sentry::protocol::User {
                email: Some("a@b.c".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        e.extra.insert("hostname".into(), "x".into());
        let e = scrub_event(e);
        assert!(e.server_name.is_none());
        let user = e.user.unwrap();
        assert_eq!(user.email, None, "the client's own user data is replaced");
        assert_eq!(user.ip_address, Some(sentry::protocol::IpAddress::Auto));
        assert!(!e.extra.contains_key("hostname"));
    }
}
