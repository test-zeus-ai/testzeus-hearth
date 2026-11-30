//! How many pods a pool should have. Pure, so it is easy to test.

/// Most pods created for one pool in one pass, so a burst does not flood the API server.
pub const MAX_CREATE_PER_PASS: u64 = 10;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Observed {
    /// Pods that exist and are not shutting down.
    pub alive: u64,
    /// Registered and waiting for a session.
    pub ready: u64,
    /// Serving a session.
    pub leased: u64,
    /// Session requests waiting for a pod.
    pub queued: u64,
}

impl Observed {
    /// Pods still booting (not yet registered).
    pub fn starting(&self) -> u64 {
        self.alive.saturating_sub(self.ready + self.leased)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub warm: u64,
    pub max_sessions: u64,
    pub scale_down_delay_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Create(u64),
    Retire(u64),
    Hold,
}

/// Decides the next step. `over_since` is when the pool first had more idle pods than wanted;
/// the returned value replaces it.
pub fn plan(
    limits: Limits,
    obs: Observed,
    over_since: Option<u64>,
    now_ms: u64,
) -> (Action, Option<u64>) {
    let idle = obs.ready + obs.starting();
    let wanted = limits.warm + obs.queued;
    let room = limits.max_sessions.saturating_sub(obs.alive);
    if idle < wanted {
        let n = (wanted - idle).min(room).min(MAX_CREATE_PER_PASS);
        return (
            if n > 0 {
                Action::Create(n)
            } else {
                Action::Hold
            },
            None,
        );
    }
    if idle > wanted && obs.ready > 0 {
        let since = over_since.unwrap_or(now_ms);
        if now_ms.saturating_sub(since) >= limits.scale_down_delay_ms {
            return (Action::Retire((idle - wanted).min(obs.ready)), None);
        }
        return (Action::Hold, Some(since));
    }
    (Action::Hold, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Limits = Limits {
        warm: 2,
        max_sessions: 20,
        scale_down_delay_ms: 1000,
    };

    fn obs(alive: u64, ready: u64, leased: u64, queued: u64) -> Observed {
        Observed {
            alive,
            ready,
            leased,
            queued,
        }
    }

    #[test]
    fn fills_the_warm_pool_from_empty() {
        assert_eq!(plan(L, obs(0, 0, 0, 0), None, 0).0, Action::Create(2));
    }

    #[test]
    fn counts_booting_pods_as_idle() {
        assert_eq!(plan(L, obs(2, 0, 0, 0), None, 0).0, Action::Hold);
    }

    #[test]
    fn adds_a_pod_per_queued_request_up_to_the_cap() {
        assert_eq!(plan(L, obs(4, 0, 4, 3), None, 0).0, Action::Create(5));
        let tight = Limits {
            max_sessions: 6,
            ..L
        };
        assert_eq!(plan(tight, obs(4, 0, 4, 3), None, 0).0, Action::Create(2));
        assert_eq!(plan(tight, obs(6, 0, 6, 3), None, 0).0, Action::Hold);
    }

    #[test]
    fn bounds_creation_per_pass() {
        assert_eq!(
            plan(L, obs(0, 0, 0, 50), None, 0).0,
            Action::Create(MAX_CREATE_PER_PASS)
        );
    }

    #[test]
    fn waits_before_removing_extra_idle_pods() {
        let (a, since) = plan(L, obs(5, 5, 0, 0), None, 100);
        assert_eq!((a, since), (Action::Hold, Some(100)));
        let (a, since) = plan(L, obs(5, 5, 0, 0), since, 600);
        assert_eq!((a, since), (Action::Hold, Some(100)));
        let (a, since) = plan(L, obs(5, 5, 0, 0), since, 1100);
        assert_eq!((a, since), (Action::Retire(3), None));
    }

    #[test]
    fn never_retires_booting_pods() {
        // Five pods booting, none registered yet: nothing to retire.
        assert_eq!(plan(L, obs(5, 0, 0, 0), Some(0), 10_000).0, Action::Hold);
        // One ready, four booting: only the ready one can go.
        assert_eq!(
            plan(L, obs(5, 1, 0, 0), Some(0), 10_000).0,
            Action::Retire(1)
        );
    }

    #[test]
    fn demand_resets_the_scale_down_clock() {
        let (_, since) = plan(L, obs(2, 2, 0, 1), Some(5), 10_000);
        assert_eq!(since, None);
    }
}
