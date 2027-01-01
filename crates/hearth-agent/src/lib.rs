//! hearth-agent: runs next to Android emulators and iOS simulators and makes them available to a
//! Hearth farm. It heartbeats its devices to the gateway, and the gateway calls it back to
//! prepare a device for a session, release it, and show its screen.

pub mod agent;
pub mod android;
pub mod appium;
pub mod apps;
pub mod config;
pub mod device;
pub mod facts;
pub mod gateway;
#[cfg(target_os = "macos")]
pub mod ios;
pub mod mjpeg;
pub mod model;
pub mod process;
pub mod server;
pub mod service;
pub mod unsent;
pub mod unzip;
