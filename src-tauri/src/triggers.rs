use crate::metrics::{MetricsRing, SystemMetrics, commit_limit_shrink};
use crate::rules::Rules;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

const GIB: f64 = (1u64 << 30) as f64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Trigger {
    CommitAlto { pct: f64 },
    DiscoBaixo { livre_gb: f64 },
    TetoEncolheu { gb: f64 },
}

#[derive(Debug, Default)]
pub struct Cooldowns {
    commit: Option<DateTime<Utc>>,
    disk: Option<DateTime<Utc>>,
    shrink: Option<DateTime<Utc>>,
}

fn gate(
    slot: &mut Option<DateTime<Utc>>,
    active: bool,
    now: DateTime<Utc>,
    cooldown: Duration,
) -> bool {
    if !active {
        *slot = None;
        return false;
    }
    if slot.is_some_and(|last| now - last < cooldown) {
        return false;
    }
    *slot = Some(now);
    true
}

pub fn evaluate(
    m: &SystemMetrics,
    day_ring: &MetricsRing,
    rules: &Rules,
    cd: &mut Cooldowns,
    now: DateTime<Utc>,
) -> Vec<Trigger> {
    let cooldown = Duration::minutes(rules.notify_cooldown_min);
    let mut out = Vec::new();

    let pct = m.commit_pct();
    if gate(&mut cd.commit, pct >= rules.commit_trigger_pct, now, cooldown) {
        out.push(Trigger::CommitAlto { pct });
    }

    let livre_gb = m.c_free_bytes as f64 / GIB;
    if gate(&mut cd.disk, livre_gb < rules.disk_trigger_gb, now, cooldown) {
        out.push(Trigger::DiscoBaixo { livre_gb });
    }

    let shrink_gb = commit_limit_shrink(day_ring, now, Duration::hours(24)) as f64 / GIB;
    if gate(&mut cd.shrink, shrink_gb > rules.commit_shrink_gb, now, cooldown) {
        out.push(Trigger::TetoEncolheu { gb: shrink_gb });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: u64 = 1 << 30;

    fn t0() -> DateTime<Utc> {
        "2026-12-18T12:00:00Z".parse().unwrap()
    }

    fn m(ts: DateTime<Utc>, commit_pct: u64, limit: u64, c_free: u64) -> SystemMetrics {
        SystemMetrics {
            ts,
            commit_bytes: limit / 100 * commit_pct,
            commit_limit_bytes: limit,
            phys_total_bytes: 0,
            phys_avail_bytes: 0,
            pagefile_bytes: 0,
            page_reads_per_sec: 0.0,
            c_free_bytes: c_free,
            c_total_bytes: 500 * G,
            nonpaged_pool_bytes: 0,
        }
    }

    fn ring_of(items: Vec<SystemMetrics>) -> MetricsRing {
        let mut r = MetricsRing::new(MetricsRing::DAY_AT_1MIN);
        for i in items {
            r.push(i);
        }
        r
    }

    fn run(x: &SystemMetrics, cd: &mut Cooldowns, now: DateTime<Utc>) -> Vec<Trigger> {
        let ring = ring_of(vec![x.clone()]);
        evaluate(x, &ring, &Rules::default(), cd, now)
    }

    #[test]
    fn commit_93_fires() {
        let x = m(t0(), 93, 100 * G, 100 * G);
        let out = run(&x, &mut Cooldowns::default(), t0());
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0], Trigger::CommitAlto { pct } if (pct - 93.0).abs() < 0.01));
    }

    #[test]
    fn commit_89_silent() {
        let x = m(t0(), 89, 100 * G, 100 * G);
        assert!(run(&x, &mut Cooldowns::default(), t0()).is_empty());
    }

    #[test]
    fn disk_18gb_fires() {
        let x = m(t0(), 50, 100 * G, 18 * G);
        let out = run(&x, &mut Cooldowns::default(), t0());
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0], Trigger::DiscoBaixo { livre_gb } if (livre_gb - 18.0).abs() < 0.01));
    }

    #[test]
    fn cooldown_suppresses_repeat() {
        let x = m(t0(), 93, 100 * G, 100 * G);
        let mut cd = Cooldowns::default();
        assert_eq!(run(&x, &mut cd, t0()).len(), 1);
        assert!(run(&x, &mut cd, t0() + Duration::minutes(10)).is_empty());
        assert_eq!(run(&x, &mut cd, t0() + Duration::minutes(31)).len(), 1);
    }

    #[test]
    fn rearms_after_clearing() {
        let hot = m(t0(), 93, 100 * G, 100 * G);
        let cool = m(t0(), 50, 100 * G, 100 * G);
        let mut cd = Cooldowns::default();
        assert_eq!(run(&hot, &mut cd, t0()).len(), 1);
        assert!(run(&cool, &mut cd, t0() + Duration::minutes(1)).is_empty());
        assert_eq!(run(&hot, &mut cd, t0() + Duration::minutes(2)).len(), 1);
    }

    fn shrink_case(drop_gb: u64) -> Vec<Trigger> {
        let old = m(t0() - Duration::hours(2), 10, 40 * G, 100 * G);
        let now_m = m(t0(), 10, 40 * G - drop_gb * G, 100 * G);
        let ring = ring_of(vec![old, now_m.clone()]);
        evaluate(&now_m, &ring, &Rules::default(), &mut Cooldowns::default(), t0())
    }

    #[test]
    fn shrink_6gb_fires() {
        let out = shrink_case(6);
        assert_eq!(out.len(), 1);
        assert!(matches!(out[0], Trigger::TetoEncolheu { gb } if (gb - 6.0).abs() < 0.01));
    }

    #[test]
    fn shrink_3gb_silent() {
        assert!(shrink_case(3).is_empty());
    }
}
