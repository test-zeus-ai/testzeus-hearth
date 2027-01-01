//! Types shared by the gateway, the operator and the node.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A browser engine, as Playwright names its browser types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Chromium,
    Firefox,
    Webkit,
}

impl Engine {
    pub const ALL: [Engine; 3] = [Engine::Chromium, Engine::Firefox, Engine::Webkit];

    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Chromium => "chromium",
            Engine::Firefox => "firefox",
            Engine::Webkit => "webkit",
        }
    }
}

impl fmt::Display for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Engine {
    type Err = UnknownEngine;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "chromium" | "chrome" => Ok(Engine::Chromium),
            "firefox" => Ok(Engine::Firefox),
            "webkit" | "safari" => Ok(Engine::Webkit),
            _ => Err(UnknownEngine(s.to_string())),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("unknown browser engine {0:?}; use chromium, firefox or webkit")]
pub struct UnknownEngine(pub String);

/// A Playwright `major.minor` version. Client and server must agree on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MinorVersion {
    pub major: u32,
    pub minor: u32,
}

impl MinorVersion {
    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.trim().split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        Some(Self { major, minor })
    }

    /// The version in a Playwright client's `User-Agent`, e.g. `Playwright/1.65.1 (arm64; ...)`.
    pub fn from_playwright_user_agent(user_agent: &str) -> Option<Self> {
        let start = user_agent.find("Playwright/")? + "Playwright/".len();
        let rest = &user_agent[start..];
        let end = rest
            .find(|c: char| c != '.' && !c.is_ascii_digit())
            .unwrap_or(rest.len());
        Self::parse(&rest[..end])
    }
}

impl fmt::Display for MinorVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// What the gateway knows about a browser pool. The operator publishes it from the `BrowserPool`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolInfo {
    pub name: String,
    pub engine: Engine,
    /// How clients drive the pool's browsers.
    #[serde(default)]
    pub protocol: Protocol,
    /// Playwright `major.minor` of a `playwright` pool; `None` for `webdriver` pools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playwright_version: Option<MinorVersion>,
    /// Hard cap on sessions running in the pool at once.
    pub max_sessions: u32,
    /// How long a request may wait in the queue for a free browser.
    pub queue_timeout_secs: u64,
}

/// The protocol a browser pool serves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// Playwright's own protocol (and CDP for Chromium).
    #[default]
    Playwright,
    /// W3C WebDriver, as Selenium speaks it.
    Webdriver,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::Playwright => "playwright",
            Protocol::Webdriver => "webdriver",
        }
    }
}

impl fmt::Display for Protocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Picks the pool for an engine, protocol and (Playwright only) client version: an exact
/// `major.minor` match, or, when the client did not say, the newest version for that engine.
/// `named` picks a pool by name instead, if it serves that engine and protocol.
pub fn choose_pool<'a>(
    pools: &'a [PoolInfo],
    engine: Engine,
    protocol: Protocol,
    version: Option<MinorVersion>,
    named: Option<&str>,
) -> Result<&'a PoolInfo, NoPool> {
    let mut candidates: Vec<&PoolInfo> = pools
        .iter()
        .filter(|p| p.engine == engine && p.protocol == protocol)
        .collect();
    if let Some(name) = named {
        return candidates
            .into_iter()
            .find(|p| p.name == name)
            .ok_or_else(|| NoPool::Named(name.to_string(), engine, protocol));
    }
    if candidates.is_empty() {
        return Err(NoPool::Engine(engine, protocol));
    }
    candidates.sort_by_key(|p| std::cmp::Reverse(p.playwright_version));
    match (protocol, version) {
        (Protocol::Webdriver, _) | (_, None) => Ok(candidates[0]),
        (Protocol::Playwright, Some(v)) => candidates
            .iter()
            .find(|p| p.playwright_version == Some(v))
            .copied()
            .ok_or_else(|| NoPool::Version {
                engine,
                wanted: v,
                available: candidates
                    .iter()
                    .filter_map(|p| p.playwright_version)
                    .collect(),
            }),
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum NoPool {
    #[error("this farm has no {0} pool for {1}")]
    Engine(Engine, Protocol),
    #[error("no pool named {0:?} serves {1} over {2}")]
    Named(String, Engine, Protocol),
    #[error(
        "this farm runs Playwright {} for {engine}, not {wanted}; use a matching client version",
        list(available)
    )]
    Version {
        engine: Engine,
        wanted: MinorVersion,
        available: Vec<MinorVersion>,
    },
}

fn list(versions: &[MinorVersion]) -> String {
    versions
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Lifecycle of one session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Queued,
    Running,
    Finishing,
    Done,
    Failed,
}

impl SessionState {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionState::Queued => "queued",
            SessionState::Running => "running",
            SessionState::Finishing => "finishing",
            SessionState::Done => "done",
            SessionState::Failed => "failed",
        }
    }
}

impl FromStr for SessionState {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        Ok(match s {
            "queued" => SessionState::Queued,
            "running" => SessionState::Running,
            "finishing" => SessionState::Finishing,
            "done" => SessionState::Done,
            "failed" => SessionState::Failed,
            _ => return Err(()),
        })
    }
}

/// Longest session name kept, in characters.
pub const MAX_SESSION_NAME: usize = 200;

/// A session name from a client: control characters removed, trimmed and cut to
/// [`MAX_SESSION_NAME`] characters. Blank is no name.
pub fn clean_session_name(raw: &str) -> Option<String> {
    let kept: String = raw.chars().filter(|c| !c.is_control()).collect();
    let name: String = kept.trim().chars().take(MAX_SESSION_NAME).collect();
    let name = name.trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// Whether a browser session is recorded: the word of `x-hearth-video`, of the `video` query
/// parameter, of `hearth:options.video` and of [`SessionRecord::video`].
///
/// [`SessionRecord::video`]: crate::store::SessionRecord::video
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Video {
    #[default]
    On,
    Off,
}

impl Video {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
        }
    }

    /// Both settings together. One `off` is enough: a session meant to be private is never
    /// recorded because another place says `on`.
    #[must_use]
    pub const fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::On, Self::On) => Self::On,
            _ => Self::Off,
        }
    }
}

/// A word the farm does not know is refused: a client that wanted no recording must not get one.
impl FromStr for Video {
    type Err = UnknownVideo;

    fn from_str(asked: &str) -> Result<Self, UnknownVideo> {
        match asked {
            "on" => Ok(Self::On),
            "off" => Ok(Self::Off),
            other => Err(UnknownVideo::new(other)),
        }
    }
}

/// The names a session's recording is stored under.
pub const VIDEO_NAMES: [&str; 2] = ["video.mp4", "video.webm"];

/// The error code of an upload the gateway turned away because the client wants no recording.
pub const NO_VIDEO: &str = "no_video";

/// The error code of an upload to a farm that has no artifact storage.
pub const NO_STORAGE: &str = "no_storage";

/// A video setting that is neither `on` nor `off`, cut to 40 characters.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("unknown video setting {0:?}; use on or off")]
pub struct UnknownVideo(String);

impl UnknownVideo {
    pub fn new(asked: &str) -> Self {
        Self(asked.chars().take(40).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(name: &str, engine: Engine, v: &str) -> PoolInfo {
        PoolInfo {
            name: name.into(),
            engine,
            protocol: Protocol::Playwright,
            playwright_version: MinorVersion::parse(v),
            max_sessions: 10,
            queue_timeout_secs: 60,
        }
    }

    #[test]
    fn reads_version_from_playwright_user_agent() {
        let ua = "Playwright/1.65.1 (arm64; macOS 27.0) node/22.12";
        assert_eq!(
            MinorVersion::from_playwright_user_agent(ua),
            MinorVersion::parse("1.65")
        );
        assert_eq!(MinorVersion::from_playwright_user_agent("curl/8.0"), None);
    }

    #[test]
    fn picks_exact_version_or_newest() {
        let pools = vec![
            pool("c63", Engine::Chromium, "1.63"),
            pool("c64", Engine::Chromium, "1.65"),
            pool("f64", Engine::Firefox, "1.65"),
        ];
        assert_eq!(
            choose_pool(&pools, Engine::Chromium, Protocol::Playwright, None, None)
                .unwrap()
                .name,
            "c64"
        );
        let v63 = MinorVersion::parse("1.63");
        assert_eq!(
            choose_pool(&pools, Engine::Chromium, Protocol::Playwright, v63, None)
                .unwrap()
                .name,
            "c63"
        );
    }

    #[test]
    fn explains_a_version_with_no_pool() {
        let pools = vec![pool("c64", Engine::Chromium, "1.65")];
        let err = choose_pool(
            &pools,
            Engine::Chromium,
            Protocol::Playwright,
            MinorVersion::parse("1.60"),
            None,
        )
        .unwrap_err();
        assert!(
            err.to_string()
                .contains("runs Playwright 1.65 for chromium, not 1.60")
        );
        assert_eq!(
            choose_pool(&pools, Engine::Webkit, Protocol::Playwright, None, None).unwrap_err(),
            NoPool::Engine(Engine::Webkit, Protocol::Playwright)
        );
    }

    #[test]
    fn separates_protocols_and_honours_a_named_pool() {
        let mut wd = pool("wd-chrome", Engine::Chromium, "1.65");
        wd.protocol = Protocol::Webdriver;
        wd.playwright_version = None;
        let pools = vec![pool("c64", Engine::Chromium, "1.65"), wd];
        let got = choose_pool(&pools, Engine::Chromium, Protocol::Webdriver, None, None);
        assert_eq!(got.unwrap().name, "wd-chrome");
        let named = choose_pool(
            &pools,
            Engine::Chromium,
            Protocol::Playwright,
            None,
            Some("c64"),
        );
        assert_eq!(named.unwrap().name, "c64");
        let wrong = choose_pool(
            &pools,
            Engine::Chromium,
            Protocol::Playwright,
            None,
            Some("wd-chrome"),
        );
        assert!(matches!(wrong, Err(NoPool::Named(..))));
    }

    #[test]
    fn parses_engine_aliases() {
        assert_eq!("Chrome".parse::<Engine>().unwrap(), Engine::Chromium);
        assert!("edge".parse::<Engine>().is_err());
    }

    #[test]
    fn records_unless_told_not_to_and_refuses_other_words() {
        assert_eq!(Video::default(), Video::On);
        for v in [Video::On, Video::Off] {
            assert_eq!(v.as_str().parse(), Ok(v));
            assert_eq!(serde_json::to_value(v).unwrap(), v.as_str());
        }
        for typo in ["", "OFF", "false", "0"] {
            let err = typo.parse::<Video>().unwrap_err();
            assert!(err.to_string().ends_with("use on or off"), "{err}");
        }
    }

    #[test]
    fn one_off_is_enough_to_turn_the_recording_off() {
        assert_eq!(Video::On.and(Video::On), Video::On);
        assert_eq!(Video::On.and(Video::Off), Video::Off);
        assert_eq!(Video::Off.and(Video::On), Video::Off);
    }

    #[test]
    fn session_names_are_cleaned_and_capped() {
        assert_eq!(
            clean_session_name("  checkout\nworks \u{7}"),
            Some("checkoutworks".into())
        );
        assert_eq!(clean_session_name(" \t "), None);
        let long = "é".repeat(MAX_SESSION_NAME + 50);
        assert_eq!(
            clean_session_name(&long).unwrap().chars().count(),
            MAX_SESSION_NAME
        );
    }
}
