//! WebDriverAgent warm-up: one throw-away Appium session per reset, so WDA is built, launched
//! and configured before a client arrives. WDA keeps running after the session ends and the next
//! session on the same `wdaLocalPort` reuses it.

use std::time::Duration;

use anyhow::{Context, Result};
use reqwest::Method;
use serde_json::{Map, Value, json};

use crate::appium::Appium;
use crate::config::Orientation;
use crate::process::wait_until;

/// Opens a session, applies live-view settings and orientation, and closes it again.
pub async fn warm_up(
    appium: &Appium,
    device_caps: &Map<String, Value>,
    orientation: Orientation,
    launch_timeout: Duration,
) -> Result<()> {
    let mut caps = device_caps.clone();
    caps.insert(
        "appium:wdaLaunchTimeout".into(),
        json!(launch_timeout.as_millis() as u64),
    );
    caps.insert("appium:newCommandTimeout".into(), json!(120));
    let id = appium
        .create_session(&caps, launch_timeout + Duration::from_secs(60))
        .await
        .context("WebDriverAgent warm-up session")?;
    let result = configure(appium, &id, orientation).await;
    let _ = appium.delete_session(&id).await;
    result
}

async fn configure(appium: &Appium, id: &str, orientation: Orientation) -> Result<()> {
    appium
        .command(
            id,
            Method::POST,
            "appium/settings",
            Some(json!({ "settings": { "mjpegFixOrientation": true } })),
        )
        .await
        .context("setting mjpegFixOrientation")?;
    if orientation == Orientation::Landscape {
        rotate(appium, id, orientation).await?;
    }
    Ok(())
}

/// Sets the orientation and waits until the window has actually turned.
pub async fn rotate(appium: &Appium, id: &str, orientation: Orientation) -> Result<()> {
    let name = match orientation {
        Orientation::Landscape => "LANDSCAPE",
        Orientation::Portrait => "PORTRAIT",
    };
    appium
        .command(
            id,
            Method::POST,
            "orientation",
            Some(json!({ "orientation": name })),
        )
        .await
        .with_context(|| format!("rotating to {name}"))?;
    wait_until(
        "the window to turn",
        Duration::from_secs(15),
        Duration::from_millis(300),
        || async {
            appium
                .command(id, Method::GET, "window/rect", None)
                .await
                .is_ok_and(|rect| matches_orientation(&rect, orientation))
        },
    )
    .await
}

/// True when a W3C window rect has the shape of `orientation`.
pub fn matches_orientation(rect: &Value, orientation: Orientation) -> bool {
    let (Some(w), Some(h)) = (rect["width"].as_f64(), rect["height"].as_f64()) else {
        return false;
    };
    match orientation {
        Orientation::Landscape => w > h,
        Orientation::Portrait => h > w,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orientation_from_rect() {
        let land = json!({"x": 0, "y": 0, "width": 1180, "height": 820});
        let port = json!({"x": 0, "y": 0, "width": 820, "height": 1180});
        assert!(matches_orientation(&land, Orientation::Landscape));
        assert!(!matches_orientation(&port, Orientation::Landscape));
        assert!(matches_orientation(&port, Orientation::Portrait));
        assert!(!matches_orientation(&json!({}), Orientation::Portrait));
    }
}
