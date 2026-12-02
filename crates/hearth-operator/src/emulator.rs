//! Android emulator pods for `DevicePool`s with `cluster` set. Each pod runs one emulator, its
//! Appium and a `hearth-agent` that reports the device to the gateway like any other host.
//! Unlike browser pods they are reused: the agent resets the emulator between sessions.

use std::collections::BTreeMap;

use k8s_openapi::api::core::v1::{
    Container, ContainerPort, EmptyDirVolumeSource, EnvVar, EnvVarSource, HTTPGetAction,
    HostPathVolumeSource, Pod, PodSpec, Probe, ResourceRequirements, SecretKeySelector,
    SecurityContext, Volume, VolumeMount,
};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use kube::Resource;
use kube::api::ObjectMeta;

use crate::crd::{ClusterEmulators, DevicePool};
use crate::pod::{COMPONENT_LABEL, POOL_LABEL, PodDefaults, env, field_env};

pub const CLUSTER_HOST: &str = "cluster";
const AGENT_PORT: i32 = 4724;

pub fn emulator_pod(pool: &DevicePool, cluster: &ClusterEmulators, defaults: &PodDefaults) -> Pod {
    let name = pool.pool_name();
    let spec = &pool.spec;
    let labels = BTreeMap::from([
        (POOL_LABEL.to_string(), name.clone()),
        (COMPONENT_LABEL.to_string(), "emulator".to_string()),
        ("app.kubernetes.io/name".to_string(), "hearth".to_string()),
    ]);
    let annotations = BTreeMap::from([
        (
            "cluster-autoscaler.kubernetes.io/safe-to-evict".to_string(),
            "false".to_string(),
        ),
        (
            "karpenter.sh/do-not-disrupt".to_string(),
            "true".to_string(),
        ),
    ]);
    let token = EnvVar {
        name: "HEARTH_AGENT_TOKEN".into(),
        value_from: Some(EnvVarSource {
            secret_key_ref: Some(SecretKeySelector {
                name: defaults.agent_secret.clone(),
                key: "token".into(),
                optional: Some(false),
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let r = &cluster.resources;
    let container = Container {
        name: "emulator".into(),
        image: Some(
            cluster
                .image
                .clone()
                .unwrap_or_else(|| defaults.android_image.clone()),
        ),
        image_pull_policy: defaults.image_pull_policy.clone(),
        ports: Some(vec![ContainerPort {
            container_port: AGENT_PORT,
            name: Some("agent".into()),
            ..Default::default()
        }]),
        env: Some(vec![
            field_env("HEARTH_POD_NAME", "metadata.name"),
            field_env("HEARTH_POD_IP", "status.podIP"),
            env("HEARTH_HOST", CLUSTER_HOST),
            env("HEARTH_POOL", name.clone()),
            env("HEARTH_DEVICE_NAME", spec.device_name.clone()),
            env("HEARTH_OS_VERSION", spec.os_version.clone()),
            env("HEARTH_GATEWAY_URL", defaults.gateway_url.clone()),
            token,
        ]),
        resources: Some(ResourceRequirements {
            requests: Some(BTreeMap::from([
                ("cpu".to_string(), Quantity(r.cpu.clone())),
                ("memory".to_string(), Quantity(r.memory.clone())),
            ])),
            limits: Some(BTreeMap::from([(
                "memory".to_string(),
                Quantity(r.memory.clone()),
            )])),
            ..Default::default()
        }),
        readiness_probe: Some(Probe {
            http_get: Some(HTTPGetAction {
                path: Some("/healthz".into()),
                port: IntOrString::Int(AGENT_PORT),
                ..Default::default()
            }),
            period_seconds: Some(5),
            ..Default::default()
        }),
        // The emulator needs /dev/kvm.
        security_context: Some(SecurityContext {
            privileged: Some(true),
            ..Default::default()
        }),
        volume_mounts: Some(vec![
            VolumeMount {
                name: "kvm".into(),
                mount_path: "/dev/kvm".into(),
                ..Default::default()
            },
            VolumeMount {
                name: "shm".into(),
                mount_path: "/dev/shm".into(),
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
            restart_policy: Some("Always".into()),
            automount_service_account_token: Some(false),
            enable_service_links: Some(false),
            termination_grace_period_seconds: Some(spec.idle_timeout_seconds as i64 + 600),
            node_selector: (!cluster.node_selector.is_empty())
                .then(|| cluster.node_selector.clone()),
            volumes: Some(vec![
                Volume {
                    name: "kvm".into(),
                    host_path: Some(HostPathVolumeSource {
                        path: "/dev/kvm".into(),
                        type_: Some("CharDevice".into()),
                    }),
                    ..Default::default()
                },
                Volume {
                    name: "shm".into(),
                    empty_dir: Some(EmptyDirVolumeSource {
                        medium: Some("Memory".into()),
                        size_limit: Some(Quantity(r.shm.clone())),
                    }),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The device id an emulator pod's agent reports: its host is `cluster-<pod>` and it serves one
/// device of its pool (`<host>-<pool>-1`).
pub fn device_id(pod_name: &str, pool: &str) -> String {
    format!("{CLUSTER_HOST}-{pod_name}-{pool}-1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crd::DevicePoolSpec;

    #[test]
    fn emulator_pods_get_kvm_and_the_cluster_agent_token() {
        let spec: DevicePoolSpec = serde_json::from_value(serde_json::json!({
            "platform": "android", "deviceName": "Pixel 8", "osVersion": "15", "cluster": {}
        }))
        .unwrap();
        let mut pool = DevicePool::new("pixel8", spec);
        pool.metadata.uid = Some("u".into());
        let defaults = PodDefaults {
            image: String::new(),
            webdriver_image: String::new(),
            android_image: "img/android:35".into(),
            gateway_url: "http://gw".into(),
            agent_secret: "agent-cluster".into(),
            env_secret: String::new(),
            redis_prefix: String::new(),
            image_pull_policy: None,
            telemetry_env: Vec::new(),
        };
        let cluster = pool.spec.cluster.clone().unwrap();
        let pod = emulator_pod(&pool, &cluster, &defaults);
        let spec = pod.spec.unwrap();
        let c = &spec.containers[0];
        assert_eq!(c.image.as_deref(), Some("img/android:35"));
        assert_eq!(c.security_context.as_ref().unwrap().privileged, Some(true));
        assert!(
            spec.volumes
                .unwrap()
                .iter()
                .any(|v| v.host_path.as_ref().is_some_and(|h| h.path == "/dev/kvm"))
        );
        assert_eq!(cluster.resources.cpu, "4");
        assert_eq!(
            device_id("pixel8-abc", "pixel8"),
            "cluster-pixel8-abc-pixel8-1"
        );
    }
}
