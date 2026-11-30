//! The browser and device sessions this server opened, so tools can default to the latest one
//! and the server can end the ones the agent forgot when it exits.

use std::sync::{Arc, Mutex, PoisonError};

use reqwest::Method;

use crate::client::{FarmClient, FarmError, FarmResult};

/// What a session drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Browser,
    Device,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Kind::Browser => "browser",
            Kind::Device => "device",
        }
    }
}

/// Open sessions, oldest first.
#[derive(Clone, Default)]
pub struct Sessions {
    open: Arc<Mutex<Vec<(String, Kind)>>>,
}

impl Sessions {
    fn with<T>(&self, f: impl FnOnce(&mut Vec<(String, Kind)>) -> T) -> T {
        let mut guard = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut guard)
    }

    pub fn add(&self, id: &str, kind: Kind) {
        self.with(|open| {
            open.retain(|(o, _)| o != id);
            open.push((id.to_owned(), kind));
        });
    }

    pub fn remove(&self, id: &str) {
        self.with(|open| open.retain(|(o, _)| o != id));
    }

    /// The session to act on: the one given, or the latest of this kind this server opened.
    pub fn resolve(&self, kind: Kind, given: Option<&str>) -> FarmResult<String> {
        if let Some(id) = given.map(str::trim).filter(|id| !id.is_empty()) {
            return check_id(id).map(str::to_owned);
        }
        self.with(|open| {
            open.iter()
                .rev()
                .find(|(_, k)| *k == kind)
                .map(|(id, _)| id.clone())
        })
        .ok_or_else(|| {
            FarmError::Invalid(format!(
                "no open {0} session; call {0}_open first or pass session_id",
                kind.noun()
            ))
        })
    }

    /// Ends every session still open. Best effort: the farm ends idle ones on its own too.
    pub async fn close_all(&self, farm: &FarmClient) {
        let open = self.with(std::mem::take);
        for (id, _) in open {
            if let Err(e) = farm
                .wd(Method::DELETE, &format!("/session/{id}"), None)
                .await
            {
                tracing::debug!(session = %id, error = %e, "could not end a session on exit");
            }
        }
    }
}

/// Session ids go into URL paths, so only plain ids are accepted.
pub fn check_id(id: &str) -> FarmResult<&str> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(id)
    } else {
        Err(FarmError::Invalid(format!("{id:?} is not a session id")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_the_latest_of_the_kind() {
        let s = Sessions::default();
        s.add("b1", Kind::Browser);
        s.add("d1", Kind::Device);
        s.add("b2", Kind::Browser);
        assert_eq!(s.resolve(Kind::Browser, None).expect("b"), "b2");
        assert_eq!(s.resolve(Kind::Device, None).expect("d"), "d1");
        s.remove("b2");
        assert_eq!(s.resolve(Kind::Browser, None).expect("b"), "b1");
    }

    #[test]
    fn an_explicit_id_wins() {
        let s = Sessions::default();
        s.add("b1", Kind::Browser);
        assert_eq!(
            s.resolve(Kind::Browser, Some(" other ")).expect("id"),
            "other"
        );
    }

    #[test]
    fn says_what_to_do_without_a_session() {
        let e = Sessions::default().resolve(Kind::Device, None).unwrap_err();
        assert!(e.to_string().contains("device_open"));
    }

    #[test]
    fn refuses_ids_that_could_change_the_path() {
        assert!(check_id("0193c1d2e3f4").is_ok());
        for bad in ["../x", "a/b", "a?b", "a%2f", "", "a b"] {
            assert!(check_id(bad).is_err(), "{bad}");
        }
    }
}
