use crate::classify::{classify, Kind};
use crate::procs::ProcessInfo;
use crate::rules::Rules;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

const KEEP: i64 = 2400;
const MIN_GAP: i64 = 10;
const MIN_SAMPLES: usize = 3;

type Key = (u32, DateTime<Utc>);

#[derive(Debug, Default)]
pub struct IdleTracker {
    samples: HashMap<Key, Vec<(DateTime<Utc>, f64)>>,
}

impl IdleTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, now: DateTime<Utc>, procs: &[ProcessInfo]) {
        let alive: HashSet<Key> = procs.iter().map(|p| (p.pid, p.created)).collect();
        self.samples.retain(|k, _| alive.contains(k));
        let cutoff = now - Duration::seconds(KEEP);
        for p in procs {
            let list = self.samples.entry((p.pid, p.created)).or_default();
            list.push((now, p.cpu_secs));
            list.retain(|(t, _)| *t >= cutoff);
        }
    }

    pub fn is_idle(
        &self,
        pid: u32,
        created: DateTime<Utc>,
        now: DateTime<Utc>,
        max_cpu_delta: f64,
        min_span: Duration,
    ) -> bool {
        self.idle_span(pid, created, now, max_cpu_delta, min_span).is_some()
    }

    fn idle_span(
        &self,
        pid: u32,
        created: DateTime<Utc>,
        now: DateTime<Utc>,
        max_cpu_delta: f64,
        min_span: Duration,
    ) -> Option<Duration> {
        let list = self.samples.get(&(pid, created))?;
        let cutoff = now - Duration::seconds(KEEP);
        let s: Vec<&(DateTime<Utc>, f64)> = list.iter().filter(|(t, _)| *t >= cutoff).collect();
        if s.len() < MIN_SAMPLES {
            return None;
        }
        let gap = Duration::seconds(MIN_GAP);
        let last = s[s.len() - 1];
        let mut start = s[0].0;
        for (i, a) in s.iter().enumerate() {
            if let Some(b) = s[i + 1..].iter().find(|b| b.0 - a.0 >= gap) {
                if b.1 - a.1 >= max_cpu_delta && b.0 > start {
                    start = b.0;
                }
            }
        }
        if let Some(a) = s.iter().rev().find(|a| last.0 - a.0 >= gap) {
            if last.1 - a.1 >= max_cpu_delta {
                start = last.0;
            }
        }
        let quiet = s.iter().filter(|(t, _)| *t >= start).count();
        let span = last.0 - start;
        (quiet >= MIN_SAMPLES && span >= min_span).then_some(span)
    }

    pub fn tree_active(&self, root: u32, procs: &[ProcessInfo], now: DateTime<Utc>, window: Duration) -> bool {
        let by_pid: HashMap<u32, &ProcessInfo> = procs.iter().map(|p| (p.pid, p)).collect();
        let Some(root_proc) = by_pid.get(&root) else {
            return false;
        };
        let mut seen: HashSet<u32> = HashSet::from([root]);
        let mut stack: Vec<&ProcessInfo> = vec![root_proc];
        let since = now - window;
        while let Some(parent) = stack.pop() {
            for child in procs.iter().filter(|c| c.ppid == parent.pid && c.created >= parent.created) {
                if !seen.insert(child.pid) {
                    continue;
                }
                if self.gained_cpu(child, since) {
                    return true;
                }
                stack.push(child);
            }
        }
        false
    }

    fn gained_cpu(&self, p: &ProcessInfo, since: DateTime<Utc>) -> bool {
        let Some(list) = self.samples.get(&(p.pid, p.created)) else {
            return true;
        };
        if list.len() < 2 {
            return true;
        }
        let baseline = list
            .iter()
            .rev()
            .find(|(t, _)| *t <= since)
            .unwrap_or(&list[0]);
        let latest = &list[list.len() - 1];
        latest.1 > baseline.1
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DeadProcess {
    pub pid: u32,
    pub created: DateTime<Utc>,
    pub name: String,
    pub kind: Kind,
    pub reason: String,
    pub private_bytes: u64,
}

pub fn separar_presos(
    mortos: Vec<DeadProcess>,
    encerrando: impl Fn(u32, DateTime<Utc>) -> bool,
) -> (Vec<DeadProcess>, Vec<DeadProcess>) {
    mortos.into_iter().partition(|d| !encerrando(d.pid, d.created))
}

pub(crate) fn human(d: Duration) -> String {
    if d.num_days() >= 1 {
        let n = d.num_days();
        format!("{} {}", n, if n == 1 { "dia" } else { "dias" })
    } else if d.num_hours() >= 1 {
        format!("{} h", d.num_hours())
    } else {
        format!("{} min", d.num_minutes().max(1))
    }
}

fn git_de_longa_duracao(cmdline: &str) -> bool {
    let c = cmdline.to_lowercase();
    c.contains("fsmonitor--daemon") || c.contains("cat-file --batch")
}

fn idle_span_of(
    tracker: &IdleTracker,
    p: &ProcessInfo,
    now: DateTime<Utc>,
    max: f64,
    min_span: Duration,
) -> Option<Duration> {
    tracker.idle_span(p.pid, p.created, now, max, min_span)
}

pub fn find_dead(tracker: &IdleTracker, procs: &[ProcessInfo], rules: &Rules, now: DateTime<Utc>) -> Vec<DeadProcess> {
    let never: HashSet<String> = rules.never_touch.iter().map(|n| n.to_lowercase()).collect();
    let by_pid: HashMap<u32, &ProcessInfo> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut out = Vec::new();
    for p in procs {
        if never.contains(&p.name.to_lowercase()) {
            continue;
        }
        let kind = classify(p);
        let age = now - p.created;
        let daemon_min = Duration::minutes(rules.daemon_idle_min);
        let daemon_idle = idle_span_of(tracker, p, now, rules.idle_cpu_secs, daemon_min);
        let reason = match kind {
            Kind::GradleDaemon | Kind::KotlinDaemon => daemon_idle
                .filter(|_| !tracker.tree_active(p.pid, procs, now, Duration::seconds(60)))
                .map(|span| format!("parado há {}", human(span))),
            Kind::GradleWorker => {
                let orphan = match by_pid.get(&p.ppid) {
                    None => Some("órfão: processo pai não existe mais"),
                    Some(parent) if parent.created > p.created => Some("órfão: processo pai foi substituído"),
                    Some(_) => None,
                };
                orphan.zip(daemon_idle).map(|(why, span)| format!("{why}, parado há {}", human(span)))
            }
            Kind::Git => daemon_idle
                .filter(|_| {
                    age > Duration::minutes(rules.git_min_age_min)
                        && !git_de_longa_duracao(&p.cmdline)
                        && !tracker.tree_active(p.pid, procs, now, Duration::seconds(60))
                })
                .map(|span| format!("parado há {} (git travado há {})", human(span), human(age))),
            Kind::Claude => {
                let span = idle_span_of(
                    tracker,
                    p,
                    now,
                    rules.idle_cpu_secs,
                    Duration::minutes(rules.claude_idle_min),
                );
                span.filter(|_| {
                    age > Duration::days(rules.claude_min_age_days)
                        && !tracker.tree_active(p.pid, procs, now, Duration::seconds(60))
                })
                .map(|span| format!("ocioso há {} (aberto há {})", human(span), human(age)))
            }
            _ => None,
        };
        if let Some(reason) = reason {
            out.push(DeadProcess {
                pid: p.pid,
                created: p.created,
                name: p.name.clone(),
                kind,
                reason,
                private_bytes: p.private_bytes,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn separar_presos_splits_by_predicate() {
        let now = Utc::now();
        let mk = |pid: u32| DeadProcess {
            pid,
            created: now,
            name: "git.exe".into(),
            kind: Kind::Other,
            reason: "x".into(),
            private_bytes: 1,
        };
        let (vivos, presos) = separar_presos(vec![mk(1), mk(2), mk(3)], |pid, _| pid == 2);
        assert_eq!(vivos.iter().map(|d| d.pid).collect::<Vec<_>>(), vec![1, 3]);
        assert_eq!(presos.iter().map(|d| d.pid).collect::<Vec<_>>(), vec![2]);
        let (vivos, presos) = separar_presos(vec![mk(1)], |_, _| false);
        assert_eq!(vivos.len(), 1);
        assert!(presos.is_empty());
    }

    use super::*;

    fn proc_(pid: u32, ppid: u32, name: &str, cmd: &str, created: DateTime<Utc>, cpu: f64) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid,
            name: name.into(),
            exe: format!("C:\\tools\\{name}"),
            cmdline: cmd.into(),
            created,
            cpu_secs: cpu,
            private_bytes: 1000,
            session_id: 1,
        }
    }

    fn feed(t: &mut IdleTracker, t0: DateTime<Utc>, steps: &[(i64, f64)], base: &ProcessInfo) {
        for (secs, cpu) in steps {
            let mut p = base.clone();
            p.cpu_secs = *cpu;
            t.record(t0 + Duration::seconds(*secs), &[p]);
        }
    }

    #[test]
    fn idle_needs_three_samples_over_30s() {
        let t0 = Utc::now();
        let base = proc_(1, 0, "x.exe", "", t0 - Duration::hours(1), 0.0);
        let mut t = IdleTracker::new();
        feed(&mut t, t0, &[(0, 1.0), (15, 1.01)], &base);
        assert!(!t.is_idle(1, base.created, t0 + Duration::seconds(15), 0.05, Duration::seconds(30)));
        feed(&mut t, t0, &[(30, 1.02)], &base);
        assert!(t.is_idle(1, base.created, t0 + Duration::seconds(30), 0.05, Duration::seconds(30)));
    }

    #[test]
    fn busy_sample_breaks_idle() {
        let t0 = Utc::now();
        let base = proc_(1, 0, "x.exe", "", t0 - Duration::hours(1), 0.0);
        let mut t = IdleTracker::new();
        feed(&mut t, t0, &[(0, 1.0), (15, 3.0), (30, 3.01)], &base);
        assert!(!t.is_idle(1, base.created, t0 + Duration::seconds(30), 0.05, Duration::seconds(30)));
    }

    #[test]
    fn burst_in_last_sample_breaks_idle() {
        let t0 = Utc::now();
        let base = proc_(1, 0, "x.exe", "", t0 - Duration::hours(1), 0.0);
        let mut t = IdleTracker::new();
        feed(&mut t, t0, &[(0, 1.0), (15, 1.0), (30, 1.0), (35, 4.0)], &base);
        assert!(!t.is_idle(1, base.created, t0 + Duration::seconds(35), 0.05, Duration::seconds(30)));
    }

    #[test]
    fn old_burst_then_quiet_is_idle() {
        let t0 = Utc::now();
        let base = proc_(1, 0, "x.exe", "", t0 - Duration::hours(1), 0.0);
        let mut t = IdleTracker::new();
        let mut steps = vec![(0, 1.0)];
        steps.extend((1..=28).map(|i| (i * 15, 10.0)));
        feed(&mut t, t0, &steps, &base);
        let now = t0 + Duration::minutes(7);
        assert!(t.is_idle(1, base.created, now, 0.05, Duration::minutes(5)));
        let span = t.idle_span(1, base.created, now, 0.05, Duration::minutes(5)).unwrap();
        assert_eq!(span, Duration::seconds(405));
    }

    #[test]
    fn recent_burst_is_not_idle() {
        let t0 = Utc::now();
        let base = proc_(1, 0, "x.exe", "", t0 - Duration::hours(1), 0.0);
        let mut t = IdleTracker::new();
        let steps: Vec<(i64, f64)> =
            (0..=28).map(|i| (i * 15, if i >= 27 { 20.0 } else { 10.0 })).collect();
        feed(&mut t, t0, &steps, &base);
        let now = t0 + Duration::minutes(7);
        assert!(!t.is_idle(1, base.created, now, 0.05, Duration::minutes(5)));
    }

    #[test]
    fn dense_samples_still_detect_busy() {
        let t0 = Utc::now();
        let base = proc_(1, 0, "x.exe", "", t0 - Duration::hours(1), 0.0);
        let mut t = IdleTracker::new();
        let steps: Vec<(i64, f64)> = (0..=8).map(|i| (i * 5, i as f64)).collect();
        feed(&mut t, t0, &steps, &base);
        assert!(!t.is_idle(1, base.created, t0 + Duration::seconds(40), 0.05, Duration::seconds(30)));
    }

    #[test]
    fn unseen_keys_are_dropped() {
        let t0 = Utc::now();
        let base = proc_(1, 0, "x.exe", "", t0 - Duration::hours(1), 0.0);
        let mut t = IdleTracker::new();
        feed(&mut t, t0, &[(0, 1.0), (15, 1.0), (30, 1.0)], &base);
        t.record(t0 + Duration::seconds(45), &[]);
        assert!(!t.is_idle(1, base.created, t0 + Duration::seconds(45), 0.05, Duration::seconds(30)));
    }

    fn tracker_idle_for(base: &ProcessInfo, t0: DateTime<Utc>, mins: i64) -> IdleTracker {
        let mut t = IdleTracker::new();
        let steps: Vec<(i64, f64)> = (0..=mins * 4).map(|i| (-mins * 60 + i * 15, 1.0)).collect();
        feed(&mut t, t0, &steps, base);
        t
    }

    #[test]
    fn git_older_than_hour_is_dead() {
        let now = Utc::now();
        let g = proc_(1, 0, "git.exe", "git gc", now - Duration::days(3), 0.0);
        let t = tracker_idle_for(&g, now, 5);
        let dead = find_dead(&t, &[g], &Rules::default(), now);
        assert_eq!(dead.len(), 1);
        assert_eq!(dead[0].reason, "parado há 5 min (git travado há 3 dias)");
    }

    #[test]
    fn git_old_but_busy_is_not_dead() {
        let now = Utc::now();
        let g = proc_(1, 0, "git.exe", "git gc", now - Duration::days(3), 0.0);
        let mut t = IdleTracker::new();
        let steps: Vec<(i64, f64)> = (0..=20).map(|i| (-300 + i * 15, i as f64)).collect();
        feed(&mut t, now, &steps, &g);
        assert!(find_dead(&t, &[g], &Rules::default(), now).is_empty());
    }

    #[test]
    fn git_long_lived_helpers_are_never_dead() {
        let now = Utc::now();
        for cmd in ["git fsmonitor--daemon run", "\"C:\\git\\git.exe\" cat-file --batch-check", "git cat-file --batch"] {
            let g = proc_(1, 0, "git.exe", cmd, now - Duration::days(3), 0.0);
            let t = tracker_idle_for(&g, now, 5);
            assert!(find_dead(&t, &[g], &Rules::default(), now).is_empty(), "{cmd}");
        }
    }

    #[test]
    fn git_with_busy_child_not_dead() {
        let now = Utc::now();
        let g = proc_(1, 0, "git.exe", "git fetch", now - Duration::days(3), 1.0);
        let child = proc_(2, 1, "git-remote-https.exe", "git-remote-https origin", now - Duration::days(3), 0.0);
        let mut t = IdleTracker::new();
        for i in 0..=20 {
            let mut gg = g.clone();
            gg.cpu_secs = 1.0;
            let mut ch = child.clone();
            ch.cpu_secs = i as f64;
            t.record(now + Duration::seconds(-300 + i * 15), &[gg, ch]);
        }
        let mut ch = child.clone();
        ch.cpu_secs = 20.0;
        assert!(find_dead(&t, &[g, ch], &Rules::default(), now).iter().all(|x| x.pid != 1));
    }

    #[test]
    fn git_30_min_is_not() {
        let now = Utc::now();
        let g = proc_(1, 0, "git.exe", "git gc", now - Duration::minutes(30), 0.0);
        let t = tracker_idle_for(&g, now, 5);
        assert!(find_dead(&t, &[g], &Rules::default(), now).is_empty());
    }

    #[test]
    fn claude_2_days_not_dead() {
        let now = Utc::now();
        let c = proc_(1, 0, "claude.exe", "claude", now - Duration::days(2), 1.0);
        let t = tracker_idle_for(&c, now, 31);
        assert!(find_dead(&t, &[c], &Rules::default(), now).is_empty());
    }

    #[test]
    fn claude_4_days_idle_dead() {
        let now = Utc::now();
        let c = proc_(1, 0, "claude.exe", "claude", now - Duration::days(4), 1.0);
        let t = tracker_idle_for(&c, now, 31);
        let dead = find_dead(&t, &[c], &Rules::default(), now);
        assert_eq!(dead.len(), 1);
        assert_eq!(dead[0].reason, "ocioso há 31 min (aberto há 4 dias)");
        assert_eq!(dead[0].kind, Kind::Claude);
    }

    #[test]
    fn claude_4_days_with_busy_child_not_dead() {
        let now = Utc::now();
        let c = proc_(1, 0, "claude.exe", "claude", now - Duration::days(4), 1.0);
        let child = proc_(2, 1, "node.exe", "node", now - Duration::days(4), 0.0);
        let mut t = IdleTracker::new();
        for i in 0..=124 {
            let mut cc = c.clone();
            cc.cpu_secs = 1.0;
            let mut ch = child.clone();
            ch.cpu_secs = (i as f64) * 0.01;
            t.record(now + Duration::seconds(-1860 + i * 15), &[cc, ch]);
        }
        let mut ch = child.clone();
        ch.cpu_secs = 1.0;
        assert!(find_dead(&t, &[c, ch], &Rules::default(), now).is_empty());
    }

    #[test]
    fn orphan_worker_dead() {
        let now = Utc::now();
        let w = proc_(
            5,
            999,
            "java.exe",
            "java worker.org.gradle.process.internal.worker.GradleWorkerMain",
            now - Duration::minutes(5),
            0.0,
        );
        let t = tracker_idle_for(&w, now, 5);
        let dead = find_dead(&t, &[w.clone()], &Rules::default(), now);
        assert_eq!(dead.len(), 1);
        assert!(dead[0].reason.contains("órfão"));
        assert!(find_dead(&IdleTracker::new(), &[w], &Rules::default(), now).is_empty());
    }

    #[test]
    fn worker_with_live_parent_is_kept() {
        let now = Utc::now();
        let d = proc_(1, 0, "java.exe", "java GradleDaemon", now - Duration::minutes(10), 0.0);
        let w = proc_(5, 1, "java.exe", "java GradleWorkerMain", now - Duration::minutes(5), 0.0);
        assert!(find_dead(&IdleTracker::new(), &[d, w], &Rules::default(), now).is_empty());
    }

    #[test]
    fn worker_with_newer_parent_is_orphan() {
        let now = Utc::now();
        let d = proc_(1, 0, "java.exe", "java GradleDaemon", now - Duration::minutes(2), 0.0);
        let w = proc_(5, 1, "java.exe", "java GradleWorkerMain", now - Duration::minutes(5), 0.0);
        let t = tracker_idle_for(&w, now, 5);
        let dead = find_dead(&t, &[d, w], &Rules::default(), now);
        assert_eq!(dead.len(), 1);
        assert_eq!(dead[0].pid, 5);
    }

    #[test]
    fn idle_gradle_daemon_is_dead() {
        let now = Utc::now();
        let d = proc_(1, 0, "java.exe", "java GradleDaemon", now - Duration::hours(2), 1.0);
        let t = tracker_idle_for(&d, now, 5);
        let dead = find_dead(&t, &[d], &Rules::default(), now);
        assert_eq!(dead.len(), 1);
        assert_eq!(dead[0].reason, "parado há 5 min");
    }

    #[test]
    fn daemon_with_busy_child_not_dead() {
        let now = Utc::now();
        let d = proc_(1, 0, "java.exe", "java GradleDaemon", now - Duration::hours(2), 1.0);
        let w = proc_(5, 1, "java.exe", "java GradleWorkerMain", now - Duration::hours(1), 0.0);
        let mut t = IdleTracker::new();
        for i in 0..=20 {
            let mut dd = d.clone();
            dd.cpu_secs = 1.0;
            let mut ww = w.clone();
            ww.cpu_secs = i as f64;
            t.record(now + Duration::seconds(-300 + i * 15), &[dd, ww]);
        }
        let mut dd = d.clone();
        dd.cpu_secs = 1.0;
        let mut ww = w.clone();
        ww.cpu_secs = 20.0;
        assert!(find_dead(&t, &[dd, ww], &Rules::default(), now).iter().all(|x| x.pid != 1));
    }

    #[test]
    fn find_dead_skips_claude_desktop_and_unknown_exe() {
        let now = Utc::now();
        let mut desktop = proc_(1, 0, "claude.exe", "claude.exe", now - Duration::days(4), 1.0);
        desktop.exe = "C:\\Users\\a\\AppData\\Local\\AnthropicClaude\\app-1\\claude.exe".into();
        let mut unknown = proc_(2, 0, "claude.exe", "claude", now - Duration::days(4), 1.0);
        unknown.exe = String::new();
        let mut t = tracker_idle_for(&desktop, now, 31);
        let u = tracker_idle_for(&unknown, now, 31);
        t.samples.extend(u.samples);
        assert!(find_dead(&t, &[desktop, unknown], &Rules::default(), now).is_empty());
    }

    #[test]
    fn never_touch_excluded() {
        let now = Utc::now();
        let g = proc_(1, 0, "git.exe", "git gc", now - Duration::days(3), 0.0);
        let rules = Rules { never_touch: vec!["GIT.EXE".into()], ..Rules::default() };
        assert!(find_dead(&IdleTracker::new(), &[g], &rules, now).is_empty());
    }
}
