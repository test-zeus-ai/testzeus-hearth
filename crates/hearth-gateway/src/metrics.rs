//! Prometheus metrics, served at `/metrics`.

use std::sync::Arc;
use std::time::Duration;

use prometheus_client::encoding::EncodeLabelSet;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::histogram::Histogram;
use prometheus_client::registry::Registry;

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct PoolLabels {
    pool: String,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq, EncodeLabelSet)]
struct OutcomeLabels {
    pool: String,
    outcome: String,
}

#[derive(Clone)]
pub struct Metrics {
    registry: Arc<Registry>,
    sessions: Family<OutcomeLabels, Counter>,
    wait: Family<PoolLabels, Histogram>,
}

impl Metrics {
    pub fn new() -> Self {
        let mut registry = Registry::with_prefix("hearth");
        let sessions = Family::<OutcomeLabels, Counter>::default();
        registry.register(
            "sessions",
            "Session requests by pool and outcome",
            sessions.clone(),
        );
        let wait = Family::<PoolLabels, Histogram>::new_with_constructor(|| {
            Histogram::new([0.05, 0.25, 1.0, 5.0, 15.0, 30.0, 60.0, 120.0, 300.0])
        });
        registry.register(
            "queue_wait_seconds",
            "Time a session waited for a browser",
            wait.clone(),
        );
        Self {
            registry: Arc::new(registry),
            sessions,
            wait,
        }
    }

    pub fn started(&self, pool: &str) {
        crate::usage::started();
        self.count(pool, "started");
    }

    pub fn rejected(&self, pool: &str, why: &str) {
        crate::usage::rejected(why);
        self.count(pool, why);
    }

    fn count(&self, pool: &str, outcome: &str) {
        self.sessions
            .get_or_create(&OutcomeLabels {
                pool: pool.to_string(),
                outcome: outcome.into(),
            })
            .inc();
    }

    pub fn observe_wait(&self, pool: &str, waited: Duration) {
        crate::usage::waited(waited);
        self.wait
            .get_or_create(&PoolLabels {
                pool: pool.to_string(),
            })
            .observe(waited.as_secs_f64());
    }

    pub fn encode(&self) -> String {
        let mut out = String::new();
        let _ = prometheus_client::encoding::text::encode(&mut out, &self.registry);
        out
    }
}

/// Pool gauges read from Redis at scrape time, in the Prometheus text format.
pub async fn pool_gauges(store: &hearth_core::store::Store) -> String {
    let mut names: Vec<(String, &'static str)> = Vec::new();
    if let Ok(pools) = store.pools().await {
        names.extend(pools.into_iter().map(|p| (p.name, "browser")));
    }
    if let Ok(pools) = store.device_pools().await {
        names.extend(pools.into_iter().map(|p| (p.name, "device")));
    }
    let pools: Vec<&str> = names.iter().map(|(name, _)| name.as_str()).collect();
    // One read for all three gauges. If it fails they are left out, not reported as zero.
    let demands = store.pool_demands(&pools).await.unwrap_or_else(|e| {
        tracing::warn!(error = %e, "pool gauges left out of this scrape");
        Vec::new()
    });
    let mut out = String::new();
    for (metric, help) in [
        (
            "hearth_pool_ready",
            "Idle browsers or devices ready for a session",
        ),
        ("hearth_pool_busy", "Browsers or devices serving a session"),
        ("hearth_pool_queued", "Session requests waiting"),
        (
            "hearth_pool_expected",
            "Sessions announced with a heads-up that have not started",
        ),
    ] {
        out.push_str(&format!("# HELP {metric} {help}.\n# TYPE {metric} gauge\n"));
        for ((name, kind), demand) in names.iter().zip(&demands) {
            let c = demand.counts;
            let v = match metric {
                "hearth_pool_ready" => c.ready,
                "hearth_pool_busy" => c.leased,
                "hearth_pool_queued" => c.queued,
                _ => demand.expected,
            };
            out.push_str(&format!(
                "{metric}{{pool=\"{name}\",kind=\"{kind}\"}} {v}\n"
            ));
        }
    }
    out
}
