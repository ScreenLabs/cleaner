use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

const FILE: &str = "regras.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub commit_trigger_pct: f64,
    pub disk_trigger_gb: f64,
    pub notify_cooldown_min: i64,
    pub commit_shrink_gb: f64,
    pub auto_gradle: bool,
    pub auto_kotlin: bool,
    pub auto_git: bool,
    pub auto_claude: bool,
    pub auto_caches: bool,
    pub git_min_age_min: i64,
    pub claude_min_age_days: i64,
    pub idle_cpu_secs: f64,
    pub daemon_idle_min: i64,
    pub claude_idle_min: i64,
    pub temp_days: i64,
    pub gradle_tmp_days: i64,
    pub agent_logs_days: i64,
    pub full_caches: Vec<String>,
    pub never_touch: Vec<String>,
    pub pastas_projetos: Vec<String>,
    pub ignorar_projetos: Vec<String>,
    pub permitir_remover_clones: bool,
    pub copias_inatividade_dias: i64,
    pub freio_compilacao: bool,
    pub nucleos_livres: i64,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            commit_trigger_pct: 90.0,
            disk_trigger_gb: 20.0,
            notify_cooldown_min: 30,
            commit_shrink_gb: 4.0,
            auto_gradle: true,
            auto_kotlin: true,
            auto_git: true,
            auto_claude: true,
            auto_caches: true,
            git_min_age_min: 60,
            claude_min_age_days: 3,
            idle_cpu_secs: 0.05,
            daemon_idle_min: 5,
            claude_idle_min: 30,
            temp_days: 2,
            gradle_tmp_days: 3,
            agent_logs_days: 30,
            full_caches: vec![
                "%LOCALAPPDATA%\\npm-cache".into(),
                "%LOCALAPPDATA%\\Yarn\\Cache".into(),
                "%USERPROFILE%\\.gradle\\caches\\build-cache-1".into(),
                "%LOCALAPPDATA%\\NVIDIA\\DXCache".into(),
                "%LOCALAPPDATA%\\NVIDIA\\GLCache".into(),
            ],
            never_touch: Vec::new(),
            pastas_projetos: Vec::new(),
            ignorar_projetos: Vec::new(),
            permitir_remover_clones: false,
            copias_inatividade_dias: 7,
            freio_compilacao: true,
            nucleos_livres: 4,
        }
    }
}

fn fclamp(v: f64, lo: f64, hi: f64, default: f64) -> f64 {
    if v.is_nan() { default } else { v.clamp(lo, hi) }
}

impl Rules {
    pub fn sanitized(&self) -> Rules {
        let d = Rules::default();
        Rules {
            commit_trigger_pct: fclamp(self.commit_trigger_pct, 50.0, 99.0, d.commit_trigger_pct),
            disk_trigger_gb: fclamp(self.disk_trigger_gb, 1.0, 500.0, d.disk_trigger_gb),
            notify_cooldown_min: self.notify_cooldown_min.clamp(1, 1440),
            commit_shrink_gb: fclamp(self.commit_shrink_gb, 1.0, 64.0, d.commit_shrink_gb),
            git_min_age_min: self.git_min_age_min.clamp(1, 1440),
            claude_min_age_days: self.claude_min_age_days.clamp(1, 3650),
            idle_cpu_secs: fclamp(self.idle_cpu_secs, 0.001, 5.0, d.idle_cpu_secs),
            daemon_idle_min: self.daemon_idle_min.clamp(1, 1440),
            claude_idle_min: self.claude_idle_min.clamp(1, 1440),
            temp_days: self.temp_days.clamp(1, 3650),
            gradle_tmp_days: self.gradle_tmp_days.clamp(1, 3650),
            agent_logs_days: self.agent_logs_days.clamp(1, 3650),
            copias_inatividade_dias: self.copias_inatividade_dias.clamp(1, 3650),
            nucleos_livres: self.nucleos_livres.clamp(1, 32),
            ..self.clone()
        }
    }

    pub fn load(dir: &Path) -> Rules {
        let path = dir.join(FILE);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Rules::default();
        };
        match serde_json::from_str(&text) {
            Ok(r) => r,
            Err(_) => {
                let _ = std::fs::rename(&path, dir.join("regras.json.bak"));
                Rules::default()
            }
        }
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = dir.join("regras.json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, dir.join(FILE))
    }

    pub fn expand(s: &str) -> PathBuf {
        let mut out = String::new();
        let mut rest = s;
        while let Some(start) = rest.find('%') {
            out.push_str(&rest[..start]);
            let after = &rest[start + 1..];
            match after.find('%') {
                Some(end) => {
                    let name = &after[..end];
                    match std::env::var(name) {
                        Ok(v) => out.push_str(&v),
                        Err(_) => {
                            out.push('%');
                            out.push_str(name);
                            out.push('%');
                        }
                    }
                    rest = &after[end + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        PathBuf::from(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_default_values() {
        let r = Rules::default();
        assert_eq!(r.commit_trigger_pct, 90.0);
        assert_eq!(r.disk_trigger_gb, 20.0);
        assert_eq!(r.claude_min_age_days, 3);
        assert_eq!(r.git_min_age_min, 60);
        assert_eq!(r.daemon_idle_min, 5);
        assert_eq!(r.claude_idle_min, 30);
    }

    #[test]
    fn rules_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let r = Rules { disk_trigger_gb: 15.0, ..Rules::default() };
        r.save(d.path()).unwrap();
        assert_eq!(Rules::load(d.path()).disk_trigger_gb, 15.0);
    }

    #[test]
    fn rules_corrupt_file_falls_back() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("regras.json"), "{oops").unwrap();
        assert_eq!(Rules::load(d.path()).disk_trigger_gb, 20.0);
        assert!(d.path().join("regras.json.bak").exists());
    }

    #[test]
    fn rules_expand_env() {
        let real = std::env::var("LOCALAPPDATA").unwrap();
        let p = Rules::expand("%LOCALAPPDATA%\\x");
        assert!(p.to_string_lossy().starts_with(&real));
    }

    #[test]
    fn rules_save_replaces_atomically() {
        let d = tempfile::tempdir().unwrap();
        Rules::default().save(d.path()).unwrap();
        let r = Rules { disk_trigger_gb: 7.0, ..Rules::default() };
        r.save(d.path()).unwrap();
        let text = std::fs::read_to_string(d.path().join("regras.json")).unwrap();
        let parsed: Rules = serde_json::from_str(&text).unwrap();
        assert_eq!(parsed.disk_trigger_gb, 7.0);
        let names: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1);
    }

    #[test]
    fn sanitized_clamps_extremes() {
        let r = Rules {
            commit_trigger_pct: 5.0,
            disk_trigger_gb: -3.0,
            notify_cooldown_min: i64::MAX,
            commit_shrink_gb: 9999.0,
            git_min_age_min: i64::MIN,
            claude_min_age_days: i64::MAX,
            idle_cpu_secs: 0.0,
            daemon_idle_min: 0,
            claude_idle_min: i64::MAX,
            temp_days: 0,
            gradle_tmp_days: -1,
            agent_logs_days: i64::MAX,
            copias_inatividade_dias: 0,
            nucleos_livres: 0,
            ..Rules::default()
        }
        .sanitized();
        assert_eq!(r.nucleos_livres, 1);
        assert_eq!(Rules { nucleos_livres: 999, ..Rules::default() }.sanitized().nucleos_livres, 32);
        assert!(Rules::default().freio_compilacao);
        assert_eq!(Rules::default().nucleos_livres, 4);
        assert_eq!(r.copias_inatividade_dias, 1);
        assert!(!Rules::default().permitir_remover_clones);
        assert_eq!(Rules::default().copias_inatividade_dias, 7);
        assert_eq!(r.commit_trigger_pct, 50.0);
        assert_eq!(r.disk_trigger_gb, 1.0);
        assert_eq!(r.notify_cooldown_min, 1440);
        assert_eq!(r.commit_shrink_gb, 64.0);
        assert_eq!(r.git_min_age_min, 1);
        assert_eq!(r.claude_min_age_days, 3650);
        assert_eq!(r.idle_cpu_secs, 0.001);
        assert_eq!(r.daemon_idle_min, 1);
        assert_eq!(r.claude_idle_min, 1440);
        assert_eq!(r.temp_days, 1);
        assert_eq!(r.gradle_tmp_days, 1);
        assert_eq!(r.agent_logs_days, 3650);
        let hi = Rules { commit_trigger_pct: 150.0, disk_trigger_gb: 9000.0, idle_cpu_secs: 99.0, ..Rules::default() }
            .sanitized();
        assert_eq!(hi.commit_trigger_pct, 99.0);
        assert_eq!(hi.disk_trigger_gb, 500.0);
        assert_eq!(hi.idle_cpu_secs, 5.0);
    }

    #[test]
    fn sanitized_keeps_defaults_and_lists() {
        let r = Rules { never_touch: vec!["x.exe".into()], ..Rules::default() };
        assert_eq!(r.sanitized(), r);
    }

    #[test]
    fn sanitized_handles_nan_and_infinity() {
        let r = Rules { commit_trigger_pct: f64::NAN, idle_cpu_secs: f64::INFINITY, ..Rules::default() }.sanitized();
        assert_eq!(r.commit_trigger_pct, 90.0);
        assert_eq!(r.idle_cpu_secs, 5.0);
    }
}
