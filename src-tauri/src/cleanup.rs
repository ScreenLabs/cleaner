use crate::rules::Rules;
use serde::{Deserialize, Serialize};
use std::ops::{Add, AddAssign};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanResult {
    pub arquivos: u64,
    pub bytes: u64,
    pub falhas: u64,
}

impl Add for CleanResult {
    type Output = CleanResult;
    fn add(self, o: CleanResult) -> CleanResult {
        CleanResult {
            arquivos: self.arquivos + o.arquivos,
            bytes: self.bytes + o.bytes,
            falhas: self.falhas + o.falhas,
        }
    }
}

impl AddAssign for CleanResult {
    fn add_assign(&mut self, o: CleanResult) {
        *self = *self + o;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modo {
    MaisVelhoQue(Duration),
    Tudo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanTarget {
    pub rotulo: String,
    pub raiz: PathBuf,
    pub modo: Modo,
    pub skip: Vec<String>,
}

const IDADE_MINIMA_TUDO: Duration = Duration::from_secs(3600);
const REPARSE_POINT: u32 = 0x400;
const DIRECTORY: u32 = 0x10;

fn attrs(meta: &std::fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes()
}

fn remove_file(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let meta = std::fs::symlink_metadata(path)?;
            if attrs(&meta) & REPARSE_POINT != 0 || !meta.permissions().readonly() {
                return std::fs::remove_file(path);
            }
            let mut perm = meta.permissions();
            perm.set_readonly(false);
            std::fs::set_permissions(path, perm)?;
            std::fs::remove_file(path)
        }
    }
}

fn is_old(meta: &std::fs::Metadata, cutoff: SystemTime) -> bool {
    meta.modified().map(|m| m < cutoff).unwrap_or(false)
}

fn sweep(dir: &Path, cutoff: SystemTime, skip: &[&str], top: bool, res: &mut CleanResult) -> bool {
    let Ok(read) = std::fs::read_dir(dir) else {
        res.falhas += 1;
        return false;
    };
    let mut empty = true;
    for entry in read {
        let Ok(entry) = entry else {
            res.falhas += 1;
            empty = false;
            continue;
        };
        let path = entry.path();
        if top && skip.iter().any(|s| entry.file_name().to_string_lossy().eq_ignore_ascii_case(s)) {
            empty = false;
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            res.falhas += 1;
            empty = false;
            continue;
        };
        let a = attrs(&meta);
        if a & REPARSE_POINT != 0 {
            if !is_old(&meta, cutoff) {
                empty = false;
                continue;
            }
            let r = if a & DIRECTORY != 0 {
                std::fs::remove_dir(&path)
            } else {
                remove_file(&path)
            };
            if r.is_err() {
                res.falhas += 1;
                empty = false;
            }
        } else if meta.is_dir() {
            let sub_empty = sweep(&path, cutoff, skip, false, res);
            if sub_empty && is_old(&meta, cutoff) {
                match std::fs::remove_dir(&path) {
                    Ok(()) => continue,
                    Err(_) => res.falhas += 1,
                }
            }
            empty = false;
        } else if is_old(&meta, cutoff) {
            match remove_file(&path) {
                Ok(()) => {
                    res.arquivos += 1;
                    res.bytes += meta.len();
                }
                Err(_) => {
                    res.falhas += 1;
                    empty = false;
                }
            }
        } else {
            empty = false;
        }
    }
    empty
}

fn canon(p: &Path) -> Option<PathBuf> {
    let c = std::fs::canonicalize(p).ok()?;
    let text = c.to_string_lossy().into_owned();
    let stripped = text.strip_prefix("\\\\?\\")?;
    if stripped.to_lowercase().starts_with("unc\\") {
        return None;
    }
    Some(PathBuf::from(stripped))
}

fn lower_parts(p: &Path) -> Vec<String> {
    use std::path::Component;
    p.components()
        .filter_map(|c| match c {
            Component::Prefix(x) => Some(x.as_os_str().to_string_lossy().to_lowercase()),
            Component::Normal(x) => Some(x.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .collect()
}

fn allowed_bases() -> Vec<(PathBuf, bool)> {
    let mut v: Vec<(String, bool)> = Vec::new();
    for var in ["LOCALAPPDATA", "APPDATA"] {
        if let Ok(x) = std::env::var(var) {
            v.push((x, false));
        }
    }
    if let Ok(x) = std::env::var("TEMP") {
        v.push((x, true));
    }
    if let Ok(up) = std::env::var("USERPROFILE") {
        for d in [".gradle", ".gemini", ".claude"] {
            v.push((format!("{}\\{}", up.trim_end_matches('\\'), d), false));
        }
    }
    v.push(("C:\\gradle-tmp".into(), true));
    if let Ok(pd) = std::env::var("ProgramData") {
        v.push((format!("{}\\NVIDIA Corporation", pd.trim_end_matches('\\')), false));
    }
    v.into_iter()
        .filter(|(s, _)| !s.trim().is_empty())
        .filter_map(|(s, eq)| canon(Path::new(&s)).map(|c| (c, eq)))
        .collect()
}

fn canonical_safe(p: &Path) -> Option<PathBuf> {
    use std::path::Component;
    if !p.is_absolute() {
        return None;
    }
    let plain = p.components().all(|c| match c {
        Component::ParentDir | Component::CurDir => false,
        Component::Prefix(x) => matches!(x.kind(), std::path::Prefix::Disk(_)),
        _ => true,
    });
    if !plain {
        return None;
    }
    let meta = std::fs::symlink_metadata(p).ok()?;
    if attrs(&meta) & REPARSE_POINT != 0 {
        return None;
    }
    let real = canon(p)?;
    let rp = lower_parts(&real);
    for (base, allow_equal) in allowed_bases() {
        let bp = lower_parts(&base);
        if rp.starts_with(&bp) && (rp.len() > bp.len() || allow_equal) {
            return Some(real);
        }
    }
    None
}

pub fn safe_root(p: &Path) -> bool {
    canonical_safe(p).is_some()
}

fn run(root: &Path, cutoff: SystemTime, skip: &[&str]) -> CleanResult {
    let mut res = CleanResult::default();
    if std::fs::symlink_metadata(root).is_err() {
        return res;
    }
    let Some(real) = canonical_safe(root) else {
        res.falhas = 1;
        return res;
    };
    if !real.is_dir() {
        return res;
    }
    sweep(&real, cutoff, skip, true, &mut res);
    res
}

pub fn clean_older_than(
    root: &Path,
    older_than: Duration,
    skip_names: &[&str],
    now: SystemTime,
) -> CleanResult {
    let cutoff = now.checked_sub(older_than).unwrap_or(SystemTime::UNIX_EPOCH);
    run(root, cutoff, skip_names)
}

pub fn clean_all(root: &Path, now: SystemTime) -> CleanResult {
    let cutoff = now.checked_sub(IDADE_MINIMA_TUDO).unwrap_or(SystemTime::UNIX_EPOCH);
    run(root, cutoff, &[])
}

fn days(n: i64) -> Option<Duration> {
    if n < 1 {
        return None;
    }
    Some(Duration::from_secs((n as u64).saturating_mul(86400)))
}

pub fn auto_targets(rules: &Rules) -> Vec<CleanTarget> {
    let mut out = Vec::new();
    let mut push = |rotulo: &str, raw: &str, modo: Option<Modo>, skip: &[&str]| {
        let Some(modo) = modo else { return };
        let raiz = Rules::expand(raw);
        if raiz.is_dir() && safe_root(&raiz) {
            out.push(CleanTarget {
                rotulo: rotulo.to_string(),
                raiz,
                modo,
                skip: skip.iter().map(|s| s.to_string()).collect(),
            });
        }
    };
    let older = |n: i64| days(n).map(Modo::MaisVelhoQue);
    push("Temp", "%TEMP%", older(rules.temp_days), &["claude"]);
    push("Gradle tmp", "C:\\gradle-tmp", older(rules.gradle_tmp_days), &[]);
    push("Logs do Claude CLI", "%LOCALAPPDATA%\\claude-cli-nodejs", older(rules.agent_logs_days), &[]);
    push("Temp do Gemini", "%USERPROFILE%\\.gemini\\tmp", older(rules.agent_logs_days), &[]);
    for c in &rules.full_caches {
        push(c, c, Some(Modo::Tudo), &[]);
    }
    out
}

pub fn run_targets(targets: &[CleanTarget], now: SystemTime) -> Vec<(String, CleanResult)> {
    targets
        .iter()
        .map(|t| {
            let r = match t.modo {
                Modo::MaisVelhoQue(d) => {
                    let skip: Vec<&str> = t.skip.iter().map(|s| s.as_str()).collect();
                    clean_older_than(&t.raiz, d, &skip, now)
                },
                Modo::Tudo => clean_all(&t.raiz, now),
            };
            (t.rotulo.clone(), r)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::os::windows::fs::OpenOptionsExt;
    use std::process::Command;

    const DAY: Duration = Duration::from_secs(86400);

    fn write_aged(path: &Path, age: Duration, now: SystemTime) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"12345").unwrap();
        let f = File::options().write(true).open(path).unwrap();
        f.set_modified(now - age).unwrap();
    }

    fn age_dirs(dir: &Path, age: Duration, now: SystemTime) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                age_dirs(&e.path(), age, now);
                let f = File::options()
                    .write(true)
                    .custom_flags(0x0200_0000)
                    .open(e.path())
                    .unwrap();
                f.set_modified(now - age).unwrap();
            }
        }
    }

    fn depois() -> SystemTime {
        SystemTime::now() + 2 * Duration::from_secs(3600)
    }

    fn root() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("Usuário");
        fs::create_dir_all(&r).unwrap();
        (t, r)
    }

    #[test]
    fn deletes_only_old_files() {
        let (_t, r) = root();
        let now = SystemTime::now();
        write_aged(&r.join("old.txt"), 3 * DAY, now);
        write_aged(&r.join("new.txt"), Duration::ZERO, now);
        let res = clean_older_than(&r, 2 * DAY, &[], now);
        assert_eq!(res.arquivos, 1);
        assert_eq!(res.bytes, 5);
        assert_eq!(res.falhas, 0);
        assert!(!r.join("old.txt").exists());
        assert!(r.join("new.txt").exists());
    }

    #[test]
    fn removes_emptied_dirs_keeps_root() {
        let (_t, r) = root();
        let now = SystemTime::now();
        write_aged(&r.join("a/b/old.txt"), 5 * DAY, now);
        write_aged(&r.join("keep/new.txt"), Duration::ZERO, now);
        age_dirs(&r, 5 * DAY, now);
        clean_older_than(&r, 2 * DAY, &[], now);
        assert!(!r.join("a").exists());
        assert!(r.join("keep/new.txt").exists());
        let (_t2, r2) = root();
        write_aged(&r2.join("x/old.txt"), 5 * DAY, now);
        age_dirs(&r2, 5 * DAY, now);
        clean_older_than(&r2, 2 * DAY, &[], now);
        assert!(r2.exists());
        assert!(!r2.join("x").exists());
    }

    #[test]
    fn skips_named_top_level() {
        let (_t, r) = root();
        let now = SystemTime::now();
        write_aged(&r.join("claude/old.txt"), 5 * DAY, now);
        write_aged(&r.join("other/old.txt"), 5 * DAY, now);
        age_dirs(&r, 5 * DAY, now);
        let res = clean_older_than(&r, 2 * DAY, &["claude"], now);
        assert_eq!(res.arquivos, 1);
        assert!(r.join("claude/old.txt").exists());
        assert!(!r.join("other").exists());
    }

    #[test]
    fn locked_file_counts_failure() {
        let (_t, r) = root();
        let now = SystemTime::now();
        write_aged(&r.join("free.txt"), Duration::ZERO, now);
        let locked = r.join("locked.txt");
        fs::write(&locked, b"x").unwrap();
        let _h = File::options()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();
        let res = clean_all(&r, depois());
        assert_eq!(res.falhas, 1);
        assert_eq!(res.arquivos, 1);
        assert!(!r.join("free.txt").exists());
        assert!(locked.exists());
    }

    #[test]
    fn does_not_follow_junction() {
        let (t, r) = root();
        let now = SystemTime::now();
        let outside = t.path().join("outside");
        write_aged(&outside.join("old.txt"), 5 * DAY, now);
        let link = r.join("link");
        let st = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(st.status.success(), "{:?}", st);
        clean_all(&r, depois());
        assert!(outside.join("old.txt").exists());
        assert!(!link.exists());
        let again = t.path().join("r2");
        fs::create_dir_all(&again).unwrap();
        let link2 = again.join("link");
        let st2 = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link2)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(st2.status.success(), "{:?}", st2);
        clean_older_than(&again, DAY, &[], now);
        assert!(outside.join("old.txt").exists());
    }

    #[test]
    fn full_mode_skips_last_hour() {
        let (_t, r) = root();
        let now = SystemTime::now();
        write_aged(&r.join("old.bin"), Duration::from_secs(2 * 3600), now);
        write_aged(&r.join("fresh.bin"), Duration::from_secs(10 * 60), now);
        write_aged(&r.join("sub/fresh.bin"), Duration::from_secs(10 * 60), now);
        let res = clean_all(&r, now);
        assert_eq!(res.arquivos, 1);
        assert!(!r.join("old.bin").exists());
        assert!(r.join("fresh.bin").exists());
        assert!(r.join("sub/fresh.bin").exists());
        let out = run_targets(&[CleanTarget { rotulo: "x".into(), raiz: r.clone(), modo: Modo::Tudo, skip: vec![] }], now);
        assert_eq!(out[0].1.arquivos, 0);
        assert!(r.join("fresh.bin").exists());
    }

    #[test]
    fn missing_root_is_empty_result() {
        let (_t, r) = root();
        let res = clean_older_than(&r.join("nope"), DAY, &[], SystemTime::now());
        assert_eq!(res, CleanResult::default());
        assert_eq!(clean_all(&r.join("nope"), depois()), CleanResult::default());
    }

    #[test]
    fn readonly_file_is_deleted() {
        let (_t, r) = root();
        let p = r.join("ro.txt");
        fs::write(&p, b"x").unwrap();
        let mut perm = fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&p, perm).unwrap();
        let res = clean_all(&r, depois());
        assert_eq!(res.arquivos, 1);
        assert!(!p.exists());
    }

    #[test]
    fn auto_targets_skip_unexpanded() {
        let mut rules = Rules::default();
        rules.full_caches = vec!["%CLEANER_NOPE_X%\\cache".into()];
        let t = auto_targets(&rules);
        assert!(t.iter().all(|x| !x.raiz.to_string_lossy().contains('%')));
        assert!(t.iter().any(|x| x.rotulo.to_lowercase().contains("temp") || x.raiz.ends_with("gradle-tmp")));
    }

    #[test]
    fn run_targets_reports_each() {
        let (_t, r) = root();
        let now = SystemTime::now();
        write_aged(&r.join("a.txt"), Duration::from_secs(2 * 3600), now);
        let out = run_targets(
            &[CleanTarget { rotulo: "x".into(), raiz: r.clone(), modo: Modo::Tudo, skip: vec![] }],
            now,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "x");
        assert_eq!(out[0].1.arquivos, 1);
    }

    #[test]
    fn fresh_empty_dir_kept_in_age_mode() {
        let (_t, r) = root();
        let now = SystemTime::now();
        fs::create_dir_all(r.join("fresh")).unwrap();
        write_aged(&r.join("gone/old.txt"), 5 * DAY, now);
        age_dirs(&r.join("gone"), 5 * DAY, now);
        let f = File::options().write(true).custom_flags(0x0200_0000).open(r.join("gone")).unwrap();
        f.set_modified(now - 5 * DAY).unwrap();
        drop(f);
        clean_older_than(&r, 2 * DAY, &[], now);
        assert!(r.join("fresh").exists());
        assert!(!r.join("gone").exists());
    }

    fn tmp_under(base_var: &str, name: &str) -> Option<PathBuf> {
        let base = std::env::var(base_var).ok()?;
        let d = Path::new(&base).join(format!("{}-{}", name, std::process::id()));
        fs::create_dir_all(&d).ok()?;
        Some(d)
    }

    #[test]
    fn unsafe_roots_rejected() {
        assert!(!safe_root(Path::new("C:\\")));
        assert!(!safe_root(Path::new("relative\\dir\\x")));
        assert!(!safe_root(Path::new("\\.gemini\\tmp")));
        assert!(!safe_root(Path::new("C:\\Windows")));
        assert!(!safe_root(Path::new("C:\\gradle-tmp\\..\\Users\\X")));
        assert!(!safe_root(Path::new("C:\\a\\b\\..\\..")));
        assert!(!safe_root(Path::new("C:\\x\\..\\Windows")));
        assert!(!safe_root(Path::new("\\\\?\\C:\\Users\\X")));
        assert!(!safe_root(Path::new("\\\\server\\share\\x")));
        assert!(!safe_root(Path::new("C:\\Program Files (x86)")));
        let up = std::env::var("USERPROFILE").unwrap();
        let upp = Path::new(&up);
        assert!(!safe_root(upp));
        assert!(!safe_root(&upp.join(".")));
        assert!(!safe_root(Path::new(&format!("{}.", up))));
        assert!(!safe_root(Path::new(&format!("{}\\.\\Documents", up))));
        assert!(!safe_root(Path::new(&format!("{}\\\\Documents", up))));
        assert!(!safe_root(&upp.join("Documents")));
        assert!(!safe_root(&Path::new(&up.to_uppercase()).join("DOWNLOADS")));
        let la = std::env::var("LOCALAPPDATA").unwrap();
        assert!(!safe_root(Path::new(&la)));
        let res = clean_all(upp, depois());
        assert_eq!(res.falhas, 1);
        assert_eq!(res.arquivos, 0);
        let res = clean_older_than(Path::new("C:\\"), DAY, &[], SystemTime::now());
        assert_eq!(res.falhas, 1);
    }

    #[test]
    fn localappdata_child_allowed() {
        let d = tmp_under("LOCALAPPDATA", "cleaner-test").unwrap();
        let ok = safe_root(&d);
        let _ = fs::remove_dir_all(&d);
        assert!(ok);
    }

    #[test]
    fn ancestor_junction_rejected() {
        let up = std::env::var("USERPROFILE").unwrap();
        let outside = Path::new(&up).join(format!("cleaner-outside-{}", std::process::id()));
        fs::create_dir_all(outside.join("sub")).unwrap();
        let (_t, r) = root();
        let link = r.join("link");
        let st = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(st.status.success(), "{:?}", st);
        let via = link.join("sub");
        let ok = safe_root(&via);
        let res = clean_all(&via, depois());
        let _ = fs::remove_dir_all(&outside);
        assert!(!ok);
        assert_eq!(res.falhas, 1);
    }

    #[test]
    fn gradle_tmp_allowed() {
        let g = Path::new("C:\\gradle-tmp");
        if g.exists() {
            assert!(safe_root(g));
        }
        let temp = std::env::var("TEMP").unwrap();
        assert!(safe_root(Path::new(&temp)));
        assert!(!safe_root(Path::new("C:\\other")));
    }

    #[test]
    fn zero_days_target_skipped() {
        let mut rules = Rules::default();
        rules.temp_days = 0;
        rules.gradle_tmp_days = -3;
        let t = auto_targets(&rules);
        assert!(t.iter().all(|x| x.rotulo != "Temp" && x.rotulo != "Gradle tmp"));
        rules.temp_days = i64::MAX;
        let t = auto_targets(&rules);
        assert!(t.iter().any(|x| x.rotulo == "Temp"));
    }

    #[test]
    fn old_junction_removed_as_link_in_age_mode() {
        let (t, r) = root();
        let now = SystemTime::now();
        let outside = t.path().join("outside");
        write_aged(&outside.join("old.txt"), 5 * DAY, now);
        let link = r.join("link");
        let st = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(st.status.success(), "{:?}", st);
        clean_older_than(&r, DAY, &[], now + 3 * DAY);
        assert!(!link.exists());
        assert!(outside.join("old.txt").exists());
    }

    #[test]
    fn junction_root_rejected() {
        let (t, r) = root();
        let outside = t.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let link = r.join("link");
        let st = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(st.status.success(), "{:?}", st);
        assert!(!safe_root(&link));
        assert_eq!(clean_all(&link, depois()).falhas, 1);
    }
}
