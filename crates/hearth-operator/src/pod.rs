//! The browser pod the operator creates for a pool.

use std::collections::BTreeMap;

use k8s_openapi::api::core::v1::{
    Capabilities, Container, ContainerPort, EmptyDirVolumeSource, EnvVar, EnvVarSource,
    HTTPGetAction, ObjectFieldSelector, Pod, PodSpec, Probe, ResourceRequirements, SeccompProfile,
    SecurityContext, Toleration, Volume, VolumeMount,
};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use kube::Resource;
use kube::api::ObjectMeta;

use crate::crd::{BrowserPool, PodToleration, ProtocolName};

pub const POOL_LABEL: &str = "hearth.testzeus.com/pool";
pub const COMPONENT_LABEL: &str = "app.kubernetes.io/component";
const NODE_PORT: i32 = 3000;

/// Settings that are the same for every pod of the farm.
#[derive(Debug, Clone)]
pub struct PodDefaults {
    /// Image used when a pool names none; `{version}` is replaced by the pool's Playwright version.
    pub image: String,
    /// Image for `webdriver` pools that name none.
    pub webdriver_image: String,
    /// Image for in-cluster Android emulators.
    pub android_image: String,
    /// Where in-cluster agents reach the gateway.
    pub gateway_url: String,
    /// Secret holding the in-cluster agent token (`token`).
    pub agent_secret: String,
    /// Secret with the node's Redis and storage settings, loaded as environment.
    pub env_secret: String,
    pub redis_prefix: String,
    pub image_pull_policy: Option<String>,
    /// Telemetry settings passed on to browser pods (`HEARTH_TELEMETRY`, DSN, farm id).
    pub telemetry_env: Vec<EnvVar>,
}

/// The environment that gives browser pods the farm's telemetry setting.
pub fn telemetry_env(s: &hearth_core::telemetry::Settings, farm_id: Option<&str>) -> Vec<EnvVar> {
    let mut out = vec![env(
        "HEARTH_TELEMETRY",
        if s.enabled { "on" } else { "off" },
    )];
    if s.enabled {
        out.push(env("HEARTH_SENTRY_DSN", s.dsn.clone()));
        out.push(env(
            "HEARTH_TELEMETRY_TRACES_SAMPLE_RATE",
            s.traces_sample_rate.to_string(),
        ));
        out.push(env("HEARTH_TELEMETRY_ENVIRONMENT", s.environment.clone()));
        if let Some(org) = &s.organization {
            out.push(env("HEARTH_TELEMETRY_ORG", org.clone()));
        }
        if let Some(c) = &s.contact {
            out.push(env("HEARTH_TELEMETRY_CONTACT", c.clone()));
        }
        if let Some(id) = farm_id {
            out.push(env("HEARTH_FARM_ID", id));
        }
    }
    out
}

pub fn env(name: &str, value: impl Into<String>) -> EnvVar {
    EnvVar {
        name: name.into(),
        value: Some(value.into()),
        ..Default::default()
    }
}

pub fn field_env(name: &str, path: &str) -> EnvVar {
    EnvVar {
        name: name.into(),
        value_from: Some(EnvVarSource {
            field_ref: Some(ObjectFieldSelector {
                field_path: path.into(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

pub fn image_for(pool: &BrowserPool, defaults: &PodDefaults) -> String {
    pool.spec
        .image
        .clone()
        .unwrap_or_else(|| match pool.spec.protocol {
            ProtocolName::Playwright => defaults
                .image
                .replace("{version}", &pool.spec.playwright_version),
            ProtocolName::Webdriver => defaults.webdriver_image.clone(),
        })
}

impl From<&PodToleration> for Toleration {
    fn from(t: &PodToleration) -> Self {
        Self {
            key: t.key.clone(),
            operator: t.operator.map(|o| o.as_str().to_string()),
            value: t.value.clone(),
            effect: t.effect.map(|e| e.as_str().to_string()),
            toleration_seconds: t.toleration_seconds,
        }
    }
}

pub fn browser_pod(pool: &BrowserPool, defaults: &PodDefaults) -> Pod {
    let name = pool.pool_name();
    let spec = &pool.spec;
    let labels = BTreeMap::from([
        (POOL_LABEL.to_string(), name.clone()),
        (COMPONENT_LABEL.to_string(), "browser".to_string()),
        ("app.kubernetes.io/name".to_string(), "hearth".to_string()),
    ]);
    let annotations = BTreeMap::from([
        // A node with a live session must not be drained by the autoscaler.
        (
            "cluster-autoscaler.kubernetes.io/safe-to-evict".to_string(),
            "false".to_string(),
        ),
        (
            "karpenter.sh/do-not-disrupt".to_string(),
            "true".to_string(),
        ),
    ]);
    let quantities = BTreeMap::from([
        ("cpu".to_string(), Quantity(spec.resources.cpu.clone())),
        (
            "memory".to_string(),
            Quantity(spec.resources.memory.clone()),
        ),
    ]);
    let container = Container {
        name: "browser".into(),
        image: Some(image_for(pool, defaults)),
        image_pull_policy: defaults.image_pull_policy.clone(),
        ports: Some(vec![ContainerPort {
            container_port: NODE_PORT,
            name: Some("node".into()),
            ..Default::default()
        }]),
        env: Some(
            vec![
                field_env("HEARTH_POD_NAME", "metadata.name"),
                field_env("HEARTH_POD_IP", "status.podIP"),
                env("HEARTH_POOL", name.clone()),
                env("HEARTH_ENGINE", crate::engine_str(spec.engine)),
                env(
                    "HEARTH_PROTOCOL",
                    match spec.protocol {
                        ProtocolName::Playwright => "playwright",
                        ProtocolName::Webdriver => "webdriver",
                    },
                ),
                env("HEARTH_GATEWAY_URL", defaults.gateway_url.clone()),
                // The root filesystem is read-only; everything writable lives in /tmp.
                env("HOME", "/tmp"),
                env("XDG_CACHE_HOME", "/tmp/.cache"),
                env("XDG_CONFIG_HOME", "/tmp/.config"),
                env(
                    "HEARTH_MAX_SESSION_SECS",
                    spec.max_session_seconds.to_string(),
                ),
            ]
            .into_iter()
            .chain(defaults.telemetry_env.iter().cloned())
            .collect(),
        ),
        resources: Some(ResourceRequirements {
            requests: Some(quantities.clone()),
            limits: Some(BTreeMap::from([(
                "memory".to_string(),
                Quantity(spec.resources.memory.clone()),
            )])),
            ..Default::default()
        }),
        readiness_probe: Some(Probe {
            http_get: Some(HTTPGetAction {
                path: Some("/healthz".into()),
                port: IntOrString::Int(NODE_PORT),
                ..Default::default()
            }),
            period_seconds: Some(2),
            ..Default::default()
        }),
        security_context: Some(SecurityContext {
            allow_privilege_escalation: Some(false),
            run_as_non_root: Some(true),
            read_only_root_filesystem: Some(true),
            seccomp_profile: Some(SeccompProfile {
                type_: "RuntimeDefault".into(),
                ..Default::default()
            }),
            capabilities: Some(Capabilities {
                drop: Some(vec!["ALL".into()]),
                ..Default::default()
            }),
            ..Default::default()
        }),
        volume_mounts: Some(vec![
            VolumeMount {
                name: "shm".into(),
                mount_path: "/dev/shm".into(),
                ..Default::default()
            },
            VolumeMount {
                name: "tmp".into(),
                mount_path: "/tmp".into(),
                ..Default::default()
            },
        ]),
        ..Default::default()
    };
    let owner = pool.controller_owner_ref(&()).into_iter().collect();
    Pod {
        metadata: ObjectMeta {
            generate_name: Some(format!("{name}-")),
            labels: Some(labels),
            annotations: Some(annotations),
            owner_references: Some(owner),
            ..Default::default()
        },
        spec: Some(PodSpec {
            containers: vec![container],
            restart_policy: Some("Never".into()),
            automount_service_account_token: Some(false),
            enable_service_links: Some(false),
            termination_grace_period_seconds: Some(spec.max_session_seconds as i64 + 120),
            node_selector: (!spec.node_selector.is_empty()).then(|| spec.node_selector.clone()),
            tolerations: (!spec.tolerations.is_empty())
                .then(|| spec.tolerations.iter().map(Into::into).collect()),
            volumes: Some(vec![
                Volume {
                    name: "shm".into(),
                    empty_dir: Some(EmptyDirVolumeSource {
                        medium: Some("Memory".into()),
                        size_limit: Some(Quantity(spec.resources.shm.clone())),
                    }),
                    ..Default::default()
                },
                Volume {
                    name: "tmp".into(),
                    empty_dir: Some(EmptyDirVolumeSource::default()),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crd::BrowserPoolSpec;
    use crate::reconcile::template_hash;

    fn pool(image: Option<&str>) -> BrowserPool {
        let spec: BrowserPoolSpec = serde_json::from_value(serde_json::json!({
            "engine": "firefox", "playwrightVersion": "1.65", "image": image
        }))
        .unwrap();
        let mut p = BrowserPool::new("firefox-1-65", spec);
        p.metadata.uid = Some("uid-1".into());
        p
    }

    fn defaults() -> PodDefaults {
        PodDefaults {
            image: "ghcr.io/example/hearth-browser:{version}".into(),
            webdriver_image: "ghcr.io/example/hearth-browser-webdriver:1".into(),
            android_image: "ghcr.io/example/hearth-android:35".into(),
            gateway_url: "http://hearth-gateway".into(),
            agent_secret: "hearth-agent-cluster".into(),
            env_secret: "hearth-node".into(),
            redis_prefix: "hearth".into(),
            image_pull_policy: None,
            telemetry_env: Vec::new(),
        }
    }

    #[test]
    fn telemetry_env_says_off_and_nothing_else_when_off() {
        let off = hearth_core::telemetry::Settings {
            enabled: false,
            ..Default::default()
        };
        let e = telemetry_env(&off, Some("abc"));
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].value.as_deref(), Some("off"));
        let on = telemetry_env(&hearth_core::telemetry::Settings::default(), Some("abc"));
        assert!(
            on.iter()
                .any(|v| v.name == "HEARTH_FARM_ID" && v.value.as_deref() == Some("abc"))
        );
    }

    #[test]
    fn fills_the_default_image_with_the_pool_version() {
        assert_eq!(
            image_for(&pool(None), &defaults()),
            "ghcr.io/example/hearth-browser:1.65"
        );
        assert_eq!(image_for(&pool(Some("my/img:1")), &defaults()), "my/img:1");
        let mut wd = pool(None);
        wd.spec.protocol = ProtocolName::Webdriver;
        assert_eq!(
            image_for(&wd, &defaults()),
            "ghcr.io/example/hearth-browser-webdriver:1"
        );
    }

    #[test]
    fn a_pool_can_keep_its_browsers_on_reserved_nodes() {
        let plain = browser_pod(&pool(None), &defaults());
        let before = plain.spec.clone().unwrap();
        assert_eq!((before.node_selector, before.tolerations), (None, None));

        let mut p = pool(None);
        p.spec.node_selector = BTreeMap::from([("example.com/browsers".into(), "true".into())]);
        p.spec.tolerations = serde_json::from_value(serde_json::json!([
            {"key": "example.com/browsers", "operator": "Exists", "effect": "NoSchedule"},
            {"key": "spot", "value": "yes", "effect": "NoExecute", "tolerationSeconds": 30}
        ]))
        .unwrap();
        let pod = browser_pod(&p, &defaults());
        let spec = pod.spec.clone().unwrap();
        assert_eq!(spec.node_selector.unwrap()["example.com/browsers"], "true");
        assert_eq!(
            serde_json::to_value(spec.tolerations).unwrap(),
            serde_json::json!([
                {"key": "example.com/browsers", "operator": "Exists", "effect": "NoSchedule"},
                {"key": "spot", "value": "yes", "effect": "NoExecute", "tolerationSeconds": 30}
            ])
        );
        // Idle pods made before the change are replaced.
        assert_ne!(template_hash(&pod), template_hash(&plain));
    }

    #[test]
    fn a_toleration_kubernetes_would_refuse_is_refused_in_the_pool() {
        let bad =
            serde_json::json!({"engine": "chromium", "tolerations": [{"operator": "exists"}]});
        assert!(serde_json::from_value::<BrowserPoolSpec>(bad).is_err());
    }

    #[test]
    fn pod_is_single_use_isolated_and_owned_by_its_pool() {
        let pod = browser_pod(&pool(None), &defaults());
        let spec = pod.spec.unwrap();
        assert_eq!(spec.restart_policy.as_deref(), Some("Never"));
        assert_eq!(spec.automount_service_account_token, Some(false));
        assert_eq!(pod.metadata.generate_name.as_deref(), Some("firefox-1-65-"));
        assert_eq!(pod.metadata.labels.unwrap()[POOL_LABEL], "firefox-1-65");
        assert_eq!(
            pod.metadata.owner_references.unwrap()[0].kind,
            "BrowserPool"
        );
        let env = spec.containers[0].env.clone().unwrap();
        assert!(
            env.iter()
                .any(|e| e.name == "HEARTH_ENGINE" && e.value.as_deref() == Some("firefox"))
        );
    }
}
