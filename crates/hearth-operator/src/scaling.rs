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
    /// Sessions announced but not asked for yet; one that is asked for counts as queued instead.
    pub expected: u64,
    /// Pods whose session is over and that are on their way out.
    pub finishing: u64,
}

impl Observed {
    /// Pods still booting (not yet registered).
    pub fn starting(&self) -> u64 {
        self.alive
            .saturating_sub(self.ready + self.leased + self.finishing)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub warm: u64,
    /// Idle pods kept for every 100 busy ones, when that is more than `warm`.
    pub warm_busy_percent: u64,
    pub max_sessions: u64,
    pub scale_down_delay_ms: u64,
    /// Most pods to create now: [`MAX_CREATE_PER_PASS`], or what is left of it (see [`left_after`]).
    pub max_create: u64,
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
    let follow = (obs.leased * limits.warm_busy_percent).div_ceil(100);
    let wanted = limits.warm.max(follow) + obs.queued + obs.expected;
    let room = limits.max_sessions.saturating_sub(obs.alive);
    if idle < wanted {
        let n = (wanted - idle).min(room).min(limits.max_create);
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

/// What is left of [`MAX_CREATE_PER_PASS`] until the next full pass, after one that created
/// `created` pods. A pass costs at least 1, so early passes are limited in number as well.
pub fn left_after(left: u64, created: u64) -> u64 {
    left.saturating_sub(created.max(1))
}

/// Demand as Redis has it: what can be looked at often, without asking Kubernetes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Demand {
    pub ready: u64,
    pub leased: u64,
    pub queued: u64,
    pub expected: u64,
}

impl Demand {
    /// True if the pool may need more pods than it did at `before`. Everything else (a pod that
    /// became ready, a session that ended) can wait for the next full pass.
    pub fn grew_since(&self, before: &Demand) -> bool {
        self.ready < before.ready
            || self.leased > before.leased
            || self.queued > before.queued
            || self.expected > before.expected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Limits = Limits {
        warm: 2,
        warm_busy_percent: 0,
        max_sessions: 20,
        scale_down_delay_ms: 1000,
        max_create: MAX_CREATE_PER_PASS,
    };

    fn obs(alive: u64, ready: u64, leased: u64, queued: u64) -> Observed {
        Observed {
            alive,
            ready,
            leased,
            queued,
            ..Default::default()
        }
    }

    #[test]
    fn keeps_idle_pods_in_step_with_busy_ones() {
        let l = Limits {
            warm: 0,
            warm_busy_percent: 50,
            ..L
        };
        assert_eq!(plan(l, obs(0, 0, 0, 0), None, 0).0, Action::Hold);
        assert_eq!(plan(l, obs(1, 0, 1, 0), None, 0).0, Action::Create(1));
        assert_eq!(plan(l, obs(6, 0, 6, 0), None, 0).0, Action::Create(3));
        // `warm` is the floor, not an addition.
        assert_eq!(
            plan(Limits { warm: 2, ..l }, obs(2, 0, 2, 0), None, 0).0,
            Action::Create(2)
        );
    }

    #[test]
    fn makes_pods_for_announced_sessions_once() {
        let l = Limits { warm: 0, ..L };
        let o = |alive, ready, queued, expected| Observed {
            expected,
            ..obs(alive, ready, 0, queued)
        };
        assert_eq!(plan(l, o(0, 0, 0, 4), None, 0).0, Action::Create(4));
        assert_eq!(plan(l, o(4, 4, 0, 4), None, 0).0, Action::Hold);
        // Two of them ask, and are not counted twice.
        assert_eq!(plan(l, o(4, 4, 2, 2), None, 0).0, Action::Hold);
    }

    #[test]
    fn only_growing_demand_is_worth_an_early_pass() {
        let was = Demand {
            ready: 2,
            leased: 2,
            queued: 1,
            expected: 1,
        };
        assert!(!was.grew_since(&was));
        let grew = |f: fn(&mut Demand)| {
            let mut now = was;
            f(&mut now);
            now.grew_since(&was)
        };
        assert!(grew(|d| d.queued += 1));
        assert!(grew(|d| d.expected += 1));
        assert!(grew(|d| d.leased += 1));
        assert!(grew(|d| d.ready -= 1));
        assert!(!grew(|d| d.ready += 1));
        assert!(!grew(|d| d.leased -= 1));
        assert!(!grew(|d| d.queued -= 1));
    }

    #[test]
    fn early_passes_share_the_limit_of_a_full_one() {
        let mut left = MAX_CREATE_PER_PASS;
        let mut made = 0;
        let mut passes = 0;
        // A burst that never stops growing.
        while left > 0 {
            let l = Limits {
                max_create: left,
                max_sessions: 1000,
                ..L
            };
            let Action::Create(n) = plan(l, obs(made, 0, 0, made + 2), None, 0).0 else {
                panic!("nothing created with {left} left");
            };
            made += n;
            left = left_after(left, n);
            passes += 1;
        }
        assert_eq!(made, MAX_CREATE_PER_PASS);
        assert!(passes <= MAX_CREATE_PER_PASS);
        // Passes that find nothing to do run out too.
        assert_eq!(
            (0..MAX_CREATE_PER_PASS).fold(MAX_CREATE_PER_PASS, |l, _| left_after(l, 0)),
            0
        );
    }

    #[test]
    fn a_finishing_pod_is_not_a_starting_one() {
        let o = Observed {
            finishing: 2,
            ..obs(2, 0, 0, 0)
        };
        assert_eq!(plan(L, o, None, 0).0, Action::Create(2));
        // It still takes its place under the cap.
        let full = Limits {
            max_sessions: 3,
            ..L
        };
        assert_eq!(plan(full, o, None, 0).0, Action::Create(1));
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
