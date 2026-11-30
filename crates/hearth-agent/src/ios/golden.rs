//! Golden simulators: one per template (device type + runtime), booted once so first-boot work
//! is done, then shut down and APFS-cloned for every device. A golden is never deleted while a
//! clone made from it exists.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use tokio::sync::Mutex;

use super::simctl;

/// Every simulator the agent creates has a name starting with this.
pub const NAME_PREFIX: &str = "hearth-";

pub struct Golden {
    pub name: String,
    device_type: String,
    runtime: String,
    setup: GoldenSetup,
    inner: Mutex<GoldenState>,
}

/// How goldens are made.
#[derive(Debug, Clone, Default)]
pub struct GoldenSetup {
    /// How long a new golden runs before it is shut down.
    pub settle: Duration,
    pub boot_timeout: Duration,
}

#[derive(Default)]
struct GoldenState {
    udid: Option<String>,
    clones: usize,
}

impl Golden {
    /// Clones `self` into a new simulator called `name`; creates the golden on first use.
    pub async fn make_clone(&self, name: &str) -> Result<String> {
        let mut st = self.inner.lock().await;
        let golden = match &st.udid {
            Some(u) => u.clone(),
            None => {
                let u = self.find_or_create().await?;
                st.udid = Some(u.clone());
                u
            }
        };
        let udid = simctl::clone(&golden, name).await?;
        st.clones += 1;
        Ok(udid)
    }

    /// Marks one clone as deleted.
    pub async fn clone_deleted(&self) {
        let mut st = self.inner.lock().await;
        st.clones = st.clones.saturating_sub(1);
    }

    /// Deletes the golden, but only when no clone of it exists.
    pub async fn retire(&self) -> Result<()> {
        let mut st = self.inner.lock().await;
        if !may_delete(st.clones) {
            bail!("golden {} still has {} clone(s)", self.name, st.clones);
        }
        if let Some(u) = st.udid.take() {
            simctl::shutdown(&u).await?;
            simctl::delete(&u).await?;
        }
        Ok(())
    }

    async fn find_or_create(&self) -> Result<String> {
        if let Some(existing) = simctl::find_by_name(&self.name).await?.into_iter().next() {
            tracing::info!(golden = %self.name, udid = %existing.udid, "using existing golden");
            if existing.state != "Shutdown" {
                simctl::shutdown(&existing.udid).await?;
            }
            return Ok(existing.udid);
        }
        tracing::info!(golden = %self.name, "creating golden; first boot takes a while");
        let udid = simctl::create(&self.name, &self.device_type, &self.runtime).await?;
        let prepared = async {
            simctl::boot(&udid, self.setup.boot_timeout).await?;
            tokio::time::sleep(self.setup.settle).await;
            simctl::shutdown(&udid).await
        };
        if let Err(e) = prepared.await {
            // A half-made golden would be reused next time; throw it away.
            let _ = simctl::shutdown(&udid).await;
            let _ = simctl::delete(&udid).await;
            return Err(e);
        }
        tracing::info!(golden = %self.name, %udid, "golden ready");
        Ok(udid)
    }
}

pub fn may_delete(clones: usize) -> bool {
    clones == 0
}

/// Goldens shared by every device of the same template.
#[derive(Default)]
pub struct Goldens {
    by_name: std::sync::Mutex<HashMap<String, Arc<Golden>>>,
}

impl Goldens {
    pub fn get(
        &self,
        device_type: &simctl::DeviceType,
        runtime: &simctl::Runtime,
        setup: &GoldenSetup,
    ) -> Arc<Golden> {
        let name = golden_name(&device_type.name, &runtime.name);
        let mut map = match self.by_name.lock() {
            Ok(m) => m,
            Err(poisoned) => poisoned.into_inner(),
        };
        map.entry(name.clone())
            .or_insert_with(|| {
                Arc::new(Golden {
                    name,
                    device_type: device_type.identifier.clone(),
                    runtime: runtime.identifier.clone(),
                    setup: setup.clone(),
                    inner: Mutex::new(GoldenState::default()),
                })
            })
            .clone()
    }
}

/// `hearth-golden-<device type>-<runtime>`, lowercased with dashes.
pub fn golden_name(device_type: &str, runtime: &str) -> String {
    format!(
        "{NAME_PREFIX}golden-{}-{}",
        slug(device_type),
        slug(runtime)
    )
}

/// Name of the clone that backs a device.
pub fn clone_name(device_id: &str) -> String {
    format!("{NAME_PREFIX}{device_id}")
}

pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(
            golden_name("iPad Air 11-inch (M4)", "iOS 27.2"),
            "hearth-golden-ipad-air-11-inch-m4-ios-27-2"
        );
        assert_eq!(clone_name("mac-01-iphone-1"), "hearth-mac-01-iphone-1");
    }

    #[test]
    fn goldens_with_clones_are_kept() {
        assert!(may_delete(0));
        assert!(!may_delete(1));
    }

    #[tokio::test]
    async fn retire_refuses_while_clones_exist() {
        let g = Golden {
            name: "hearth-golden-test".into(),
            device_type: "t".into(),
            runtime: "r".into(),
            setup: GoldenSetup::default(),
            inner: Mutex::new(GoldenState {
                udid: Some("U".into()),
                clones: 1,
            }),
        };
        assert!(g.retire().await.is_err());
        g.clone_deleted().await;
        g.inner.lock().await.udid = None; // nothing to delete on the host in a unit test
        assert!(g.retire().await.is_ok());
    }
}
