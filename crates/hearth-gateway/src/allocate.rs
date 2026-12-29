//! Getting a browser pod for a new session: team limit, fair queue, claim.

use std::time::{Duration, Instant};

use axum::http::StatusCode;
use hearth_core::model::{SessionState, Video};
use hearth_core::store::{Claim, PodInfo, SessionRecord, Store, now_ms};

use crate::error::ApiError;
use crate::metrics::Metrics;

const POLL: Duration = Duration::from_millis(250);

/// A session that has a pod. From here on the node owns the team slot and the outcome.
pub struct Allocated {
    pub session: SessionRecord,
    pub pod: PodInfo,
    pub waited: Duration,
}

/// Cleans up a session that never got a pod, including when the client hangs up mid-queue and
/// the request future is dropped.
struct Pending {
    store: Store,
    pool: String,
    session: String,
    team: String,
    armed: bool,
}

impl Pending {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let (store, pool, session, team) = (
            self.store.clone(),
            self.pool.clone(),
            self.session.clone(),
            self.team.clone(),
        );
        let _ = team;
        tokio::spawn(async move {
            let _ = store.leave_queue(&pool, &session).await;
            let _ = store.unmark_waiting(&session).await;
            // Atomic: frees the slot only if the session had not already ended elsewhere.
            let _ = store
                .end_session(&session, SessionState::Failed, Some("never got a browser"))
                .await;
        });
    }
}

/// Who opened a session, and what it said about it: the client's `User-Agent`, the name it gave
/// the session, and whether it wants a recording.
#[derive(Debug)]
pub struct Client {
    pub user_agent: Option<String>,
    pub name: Option<String>,
    pub video: Video,
}

/// The record of a session that starts to wait for a pod or a device.
fn queued(id: &str, team: &str, pool: &Want, protocol: &str, client: Client) -> SessionRecord {
    SessionRecord {
        id: id.to_string(),
        team: team.to_string(),
        pool: pool.pool.to_string(),
        engine: pool.kind.to_string(),
        protocol: protocol.to_string(),
        state: SessionState::Queued.as_str().into(),
        client: client.user_agent,
        name: client.name,
        video: Some(client.video).filter(|v| *v == Video::Off),
        created_ms: now_ms(),
        ..Default::default()
    }
}

/// The pool a session waits for: a browser pool or a device pool.
pub struct Want<'a> {
    pub pool: &'a str,
    /// Engine or platform, for listings.
    pub kind: &'a str,
    pub queue_timeout_secs: u64,
}

#[tracing::instrument(
    name = "hearth.session.allocate",
    skip_all,
    fields(kind = pool.kind, protocol = protocol, team = %hearth_core::telemetry::team_hash(team))
)]
pub async fn allocate(
    store: &Store,
    metrics: &Metrics,
    pool: &Want<'_>,
    team: &str,
    protocol: &str,
    client: Client,
) -> Result<Allocated, ApiError> {
    crate::usage::team_active(team);
    if !store.reserve_team_slot(team).await? {
        metrics.rejected(pool.pool, "team_limit");
        let max = store.team_limit(team).await?;
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "team_limit",
            format!("your team is already running its limit of {max} sessions"),
        )
        .retry_after(10));
    }
    let id = uuid::Uuid::now_v7().simple().to_string();
    let mut session = queued(&id, team, pool, protocol, client);
    let guard = Pending {
        store: store.clone(),
        pool: pool.pool.to_string(),
        session: id.clone(),
        team: team.to_string(),
        armed: true,
    };
    store.save_session(&session).await?;
    store.mark_waiting(&id).await?;
    store.enqueue(pool.pool, team, &id).await?;

    let started = Instant::now();
    let deadline = started + Duration::from_secs(pool.queue_timeout_secs);
    let pod_name = loop {
        match store.claim(pool.pool, &id, &id).await? {
            Claim::Pod(name) => break name,
            Claim::Waiting { position } => {
                if Instant::now() >= deadline {
                    metrics.rejected(pool.pool, "queue_timeout");
                    return Err(ApiError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "pool_busy",
                        format!(
                            "no {} became free within {}s (you were number {} in line)",
                            pool.kind,
                            pool.queue_timeout_secs,
                            position + 1
                        ),
                    )
                    .retry_after(15));
                }
                tokio::time::sleep(POLL).await;
            }
        }
    };
    let waited = started.elapsed();
    metrics.observe_wait(pool.pool, waited);
    let pod = store
        .pod(&pod_name)
        .await?
        .ok_or_else(|| anyhow::anyhow!("claimed pod {pod_name} has no record"))?;
    store.unmark_waiting(&id).await?;
    store.mark_pod_used(&pod_name).await?;
    store
        .update_session(&id, &[("pod", pod_name.clone())])
        .await?;
    // From here the pod (its claim timeout) or the device code owns the session's outcome.
    guard.disarm();
    session.pod = Some(pod_name);
    Ok(Allocated {
        session,
        pod,
        waited,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_keeps_that_no_recording_was_wanted() {
        let pool = Want {
            pool: "c65",
            kind: "chromium",
            queue_timeout_secs: 1,
        };
        let video = |video| {
            let client = Client {
                user_agent: None,
                name: None,
                video,
            };
            queued("s1", "t", &pool, "cdp", client).video
        };
        assert_eq!(video(Video::Off), Some(Video::Off));
        assert_eq!(video(Video::On), None);
    }
}
