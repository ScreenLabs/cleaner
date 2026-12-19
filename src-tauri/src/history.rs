use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;

const HISTORY: &str = "historico.jsonl";
const DISK: &str = "disco.jsonl";
const RETENTION_DAYS: i64 = 90;
const DISK_RETENTION_DAYS: i64 = 7;

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub ts: DateTime<Utc>,
    pub acao: String,
    pub alvo: String,
    pub liberado_bytes: u64,
    pub automatico: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiskSample {
    pub ts: DateTime<Utc>,
    pub livre_bytes: u64,
}

fn append_line<T: Serialize>(dir: &Path, file: &str, v: &T) -> io::Result<()> {
    let _guard = lock();
    let mut line = serde_json::to_string(v).map_err(io::Error::other)?;
    line.push('\n');
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(file))?;
    f.write_all(line.as_bytes())
}

fn read_lines<T: for<'a> Deserialize<'a>>(dir: &Path, file: &str) -> Vec<T> {
    let Ok(text) = std::fs::read_to_string(dir.join(file)) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

pub fn append(dir: &Path, e: &HistoryEntry) -> io::Result<()> {
    append_line(dir, HISTORY, e)
}

pub fn read(dir: &Path, limit: usize) -> Vec<HistoryEntry> {
    let mut all: Vec<HistoryEntry> = read_lines(dir, HISTORY);
    all.reverse();
    all.truncate(limit);
    all
}

fn prune_file<T>(dir: &Path, file: &str, cutoff: DateTime<Utc>, ts: impl Fn(&T) -> DateTime<Utc>) -> io::Result<usize>
where
    T: Serialize + for<'a> Deserialize<'a>,
{
    let _guard = lock();
    let all: Vec<T> = read_lines(dir, file);
    let keep: Vec<&T> = all.iter().filter(|e| ts(e) >= cutoff).collect();
    let dropped = all.len() - keep.len();
    if dropped > 0 {
        let mut text = String::new();
        for e in keep {
            text.push_str(&serde_json::to_string(e).map_err(io::Error::other)?);
            text.push('\n');
        }
        let tmp = dir.join(format!("{file}.tmp"));
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, dir.join(file))?;
    }
    Ok(dropped)
}

pub fn prune(dir: &Path, now: DateTime<Utc>) -> io::Result<usize> {
    prune_file(dir, HISTORY, now - Duration::days(RETENTION_DAYS), |e: &HistoryEntry| e.ts)
}

pub fn prune_disk(dir: &Path, now: DateTime<Utc>) -> io::Result<usize> {
    prune_file(dir, DISK, now - Duration::days(DISK_RETENTION_DAYS), |s: &DiskSample| s.ts)
}

pub fn append_disk(dir: &Path, s: &DiskSample) -> io::Result<()> {
    append_line(dir, DISK, s)
}

pub fn read_disk(dir: &Path, since: DateTime<Utc>) -> Vec<DiskSample> {
    read_lines::<DiskSample>(dir, DISK)
        .into_iter()
        .filter(|s| s.ts >= since)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    fn entry(ts: chrono::DateTime<Utc>, n: &str) -> HistoryEntry {
        HistoryEntry { ts, acao: "limpar".into(), alvo: n.into(), liberado_bytes: 1, automatico: true }
    }

    #[test]
    fn history_append_read_newest_first() {
        let d = tempfile::tempdir().unwrap();
        let now = Utc::now();
        for (i, n) in ["a", "b", "c"].iter().enumerate() {
            append(d.path(), &entry(now + Duration::seconds(i as i64), n)).unwrap();
        }
        let got = read(d.path(), 2);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].alvo, "c");
        assert_eq!(got[1].alvo, "b");
    }

    #[test]
    fn history_prune_90_days() {
        let d = tempfile::tempdir().unwrap();
        let now = Utc::now();
        append(d.path(), &entry(now - Duration::days(91), "old")).unwrap();
        append(d.path(), &entry(now - Duration::days(1), "new")).unwrap();
        assert_eq!(prune(d.path(), now).unwrap(), 1);
        let got = read(d.path(), 10);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].alvo, "new");
    }

    #[test]
    fn disk_prune_7_days() {
        let d = tempfile::tempdir().unwrap();
        let now = Utc::now();
        append_disk(d.path(), &DiskSample { ts: now - Duration::days(8), livre_bytes: 1 }).unwrap();
        append_disk(d.path(), &DiskSample { ts: now - Duration::days(6), livre_bytes: 2 }).unwrap();
        assert_eq!(prune_disk(d.path(), now).unwrap(), 1);
        let got = read_disk(d.path(), now - Duration::days(365));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].livre_bytes, 2);
        assert_eq!(prune_disk(d.path(), now).unwrap(), 0);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn history_unicode_dir() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("Usuário");
        std::fs::create_dir_all(&sub).unwrap();
        append(&sub, &entry(Utc::now(), "x")).unwrap();
        assert_eq!(read(&sub, 5).len(), 1);
    }

    #[test]
    fn prune_keeps_concurrent_appends() {
        let d = tempfile::tempdir().unwrap();
        let now = Utc::now();
        for i in 0..50 {
            append(d.path(), &entry(now - Duration::days(91), &format!("old{i}"))).unwrap();
        }
        let path = d.path().to_path_buf();
        let writers: Vec<_> = (0..4)
            .map(|t| {
                let p = path.clone();
                std::thread::spawn(move || {
                    for i in 0..50 {
                        append(&p, &entry(Utc::now(), &format!("n{t}-{i}"))).unwrap();
                    }
                })
            })
            .collect();
        for _ in 0..20 {
            prune(&path, Utc::now()).unwrap();
        }
        for w in writers {
            w.join().unwrap();
        }
        prune(&path, Utc::now()).unwrap();
        assert_eq!(read(&path, 1000).len(), 200);
    }
}
