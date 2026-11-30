//! Prometheus metrics, served at `/metrics`.

use std::sync::Arc;
use std::time::Duration;

use hearth_core::model::PoolInfo;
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

    pub fn started(&self, pool: &PoolInfo) {
        self.count(pool, "started");
    }

    pub fn rejected(&self, pool: &PoolInfo, why: &str) {
        self.count(pool, why);
    }

    fn count(&self, pool: &PoolInfo, outcome: &str) {
        self.sessions
            .get_or_create(&OutcomeLabels {
                pool: pool.name.clone(),
                outcome: outcome.into(),
            })
            .inc();
    }

    pub fn observe_wait(&self, pool: &PoolInfo, waited: Duration) {
        self.wait
            .get_or_create(&PoolLabels {
                pool: pool.name.clone(),
            })
            .observe(waited.as_secs_f64());
    }

    pub fn encode(&self) -> String {
        let mut out = String::new();
        let _ = prometheus_client::encoding::text::encode(&mut out, &self.registry);
        out
    }
}
