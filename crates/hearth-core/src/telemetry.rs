//! Logging setup shared by every binary.

use tracing_subscriber::EnvFilter;

/// Sets up TLS and logging. JSON logs when `HEARTH_LOG_FORMAT=json`, readable text otherwise. Level from `RUST_LOG`.
pub fn init(service: &str) {
    // Several dependencies bring rustls with different crypto backends; pick one for the process.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("info,{}=debug", service.replace('-', "_"))));
    let json = std::env::var("HEARTH_LOG_FORMAT").is_ok_and(|v| v == "json");
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false);
    if json {
        builder.json().flatten_event(true).init();
    } else {
        builder.init();
    }
}
