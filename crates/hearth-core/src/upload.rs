//! How a browser pod or a device's agent hands a session's file to the gateway: a few attempts,
//! each given up once it stands still, and one plain sentence for the user if none worked.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::Deserialize;
use tokio::time::Instant;

use crate::model::{NO_STORAGE, NO_VIDEO};

/// How hard to try.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub attempts: u32,
    /// Wait before the second attempt; doubles each time.
    pub backoff: Duration,
    /// How long an attempt may stand still, for a small file.
    pub patience: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            attempts: 3,
            backoff: Duration::from_secs(1),
            patience: Duration::from_secs(60),
        }
    }
}

/// The gateway holds back at most about this much of a file while it waits for the storage.
const BUFFERED: u64 = 80 * 1024 * 1024;
/// A storage slower than this counts as standing still, in bytes per second.
const SLOWEST: u64 = 512 * 1024;

impl Policy {
    /// How long an upload of `len` bytes may stand still. There is no limit on the whole upload:
    /// a slow one that moves is fine.
    fn patience_for(&self, len: u64) -> Duration {
        self.patience + Duration::from_secs(len.min(BUFFERED) / SLOWEST)
    }
}

/// Counts the bytes an attempt has sent.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<AtomicU64>);

impl Progress {
    pub fn sent(&self, bytes: usize) {
        self.0.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    /// Returns once nothing was sent for `patience`.
    async fn stalled(&self, patience: Duration) {
        let (mut seen, mut since) = (self.0.load(Ordering::Relaxed), Instant::now());
        loop {
            tokio::time::sleep(patience / 20).await;
            let now = self.0.load(Ordering::Relaxed);
            if now != seen {
                (seen, since) = (now, Instant::now());
            } else if since.elapsed() >= patience {
                return;
            }
        }
    }
}

/// The gateway's answer to one attempt.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uploaded {
    Stored,
    /// The farm keeps no such file: the client turned the recording off, or there is no storage.
    NotKept,
}

/// What the gateway answers when it refuses: `{"error": {"code", "message"}}`.
#[derive(Debug, Deserialize, Default)]
struct Refusal {
    error: RefusalReason,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct RefusalReason {
    code: String,
    message: String,
}

enum Verdict {
    Done(Uploaded),
    Retry(String),
    Failed(String),
}

fn judge(answer: &Answer) -> Verdict {
    if (200..300).contains(&answer.status) {
        return Verdict::Done(Uploaded::Stored);
    }
    let reason = serde_json::from_str::<Refusal>(&answer.body)
        .unwrap_or_default()
        .error;
    if matches!(reason.code.as_str(), NO_VIDEO | NO_STORAGE) {
        return Verdict::Done(Uploaded::NotKept);
    }
    let said = match reason.message.as_str() {
        "" => format!("the farm answered {}", answer.status),
        message => format!("{message} ({})", answer.status),
    };
    match answer.status {
        408 | 425 | 429 | 500.. => Verdict::Retry(said),
        _ => Verdict::Failed(said),
    }
}

/// Uploads the `len` bytes of `name`. `attempt` sends the file once from its start, telling
/// [`Progress`] what it has sent. The error is one sentence for the session's user.
pub async fn upload<F, Fut, E>(
    policy: Policy,
    name: &str,
    len: u64,
    mut attempt: F,
) -> Result<Uploaded, String>
where
    F: FnMut(Progress) -> Fut,
    Fut: Future<Output = Result<Answer, E>>,
    E: std::fmt::Display,
{
    let patience = policy.patience_for(len);
    let mut backoff = policy.backoff;
    let mut tried = 0;
    loop {
        tried += 1;
        let progress = Progress::default();
        let verdict = tokio::select! {
            answer = attempt(progress.clone()) => match answer {
                Ok(answer) => judge(&answer),
                Err(e) => {
                    tracing::warn!(file = name, error = %format!("{e:#}"), "upload broke off");
                    Verdict::Retry("the connection to the farm broke".into())
                }
            },
            () = progress.stalled(patience) => Verdict::Retry("the farm stopped taking it".into()),
        };
        let why = match verdict {
            Verdict::Done(uploaded) => return Ok(uploaded),
            Verdict::Retry(why) if tried < policy.attempts => {
                tracing::warn!(file = name, attempt = tried, error = %why, "upload failed; retrying");
                tokio::time::sleep(backoff).await;
                backoff *= 2;
                continue;
            }
            Verdict::Retry(why) | Verdict::Failed(why) => why,
        };
        return Err(format!("{name} was not saved: {why}"));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    const FAST: Policy = Policy {
        attempts: 3,
        backoff: Duration::from_millis(1),
        patience: Duration::from_millis(200),
    };

    fn refusal(status: u16, code: &str) -> Answer {
        let body = serde_json::json!({"error": {"code": code, "message": "said so"}});
        Answer {
            status,
            body: body.to_string(),
        }
    }

    /// Uploads to a farm that gives these answers, and counts the attempts it took.
    async fn answered(answers: Vec<Answer>) -> (Result<Uploaded, String>, usize) {
        let all = answers.len();
        let mut left = VecDeque::from(answers);
        let got = upload(FAST, "video.mp4", 1, |_| {
            std::future::ready(left.pop_front().ok_or("no more answers"))
        })
        .await;
        (got, all - left.len())
    }

    #[tokio::test]
    async fn a_passing_failure_is_retried() {
        let created = refusal(201, "");
        let (got, tries) =
            answered(vec![refusal(500, "internal"), refusal(503, ""), created]).await;
        assert_eq!((got, tries), (Ok(Uploaded::Stored), 3));
    }

    #[tokio::test]
    async fn a_lasting_failure_is_explained() {
        let (got, tries) = answered(vec![refusal(500, "internal"); 5]).await;
        assert_eq!(tries, 3);
        assert_eq!(got.unwrap_err(), "video.mp4 was not saved: said so (500)");
        let html = Answer {
            status: 502,
            body: "<html>".into(),
        };
        let (got, _) = answered(vec![html; 3]).await;
        assert_eq!(
            got.unwrap_err(),
            "video.mp4 was not saved: the farm answered 502"
        );
    }

    #[tokio::test]
    async fn a_refusal_is_not_repeated() {
        let (got, tries) = answered(vec![refusal(413, "too_large"); 5]).await;
        assert_eq!(tries, 1);
        assert!(got.is_err());
    }

    #[tokio::test]
    async fn what_the_farm_does_not_keep_is_no_failure() {
        for answer in [refusal(409, "no_video"), refusal(503, "no_storage")] {
            let (got, tries) = answered(vec![answer; 5]).await;
            assert_eq!((got, tries), (Ok(Uploaded::NotKept), 1));
        }
        // Another conflict is one.
        assert!(answered(vec![refusal(409, "other")]).await.0.is_err());
    }

    #[tokio::test]
    async fn an_upload_that_stands_still_is_given_up() {
        let mut tries = 0;
        let got = upload(FAST, "video.mp4", 1, |_| {
            tries += 1;
            std::future::pending::<Result<Answer, String>>()
        })
        .await;
        assert_eq!(tries, 3);
        assert_eq!(
            got.unwrap_err(),
            "video.mp4 was not saved: the farm stopped taking it"
        );
    }

    #[tokio::test]
    async fn a_slow_upload_that_moves_is_left_alone() {
        let got = upload(FAST, "video.mp4", 1, |progress| async move {
            for _ in 0..12 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                progress.sent(1);
            }
            Ok::<_, String>(refusal(201, ""))
        })
        .await;
        assert_eq!(got, Ok(Uploaded::Stored));
    }

    #[test]
    fn larger_files_get_more_patience_up_to_a_limit() {
        let p = Policy::default();
        assert_eq!(p.patience_for(1000), Duration::from_secs(60));
        assert_eq!(p.patience_for(10 * 1024 * 1024), Duration::from_secs(80));
        assert_eq!(p.patience_for(u64::MAX), Duration::from_secs(220));
    }
}
