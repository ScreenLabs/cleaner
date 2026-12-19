use crate::procs::ProcessInfo;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "tipo", content = "nome")]
pub enum Kind {
    GradleDaemon,
    KotlinDaemon,
    GradleWorker,
    Git,
    Claude,
    App(String),
    System,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppGroup {
    pub label: String,
    pub agente: bool,
    pub kind: Kind,
    pub count: usize,
    pub private_bytes: u64,
    pub pids: Vec<u32>,
}

const SYSTEM_NAMES: [&str; 8] = [
    "svchost.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "dwm.exe",
    "explorer.exe",
    "audiodg.exe",
];

pub fn classify(p: &ProcessInfo) -> Kind {
    let name = p.name.to_lowercase();
    let app = |label: &str| Kind::App(label.to_string());
    match name.as_str() {
        "java.exe" | "javaw.exe" => {
            let cmd = p.cmdline.to_lowercase();
            if cmd.contains("gradledaemon") {
                return Kind::GradleDaemon;
            }
            if cmd.contains("kotlincompiledaemon") {
                return Kind::KotlinDaemon;
            }
            if cmd.contains("gradleworkermain") {
                return Kind::GradleWorker;
            }
            if name == "javaw.exe"
                && (cmd.contains("minecraft") || cmd.contains("lwjgl") || cmd.contains("prism"))
            {
                return app("Minecraft");
            }
            if p.session_id == 0 { Kind::System } else { Kind::Other }
        }
        "git.exe" => Kind::Git,
        "claude.exe" => {
            let exe = p.exe.to_lowercase();
            if exe.contains("\\anthropicclaude\\") || p.cmdline.contains("--type=") {
                app("Claude Desktop")
            } else if exe.is_empty() {
                app("Claude (não identificado)")
            } else {
                Kind::Claude
            }
        }
        "obs64.exe" | "obs-browser-page.exe" => app("OBS"),
        "chrome.exe" => app("Chrome"),
        "spotify.exe" => app("Spotify"),
        "discord.exe" => app("Discord"),
        "msedge.exe" => app("Edge"),
        "code.exe" => app("VS Code"),
        "copilotapp.exe" => app("Copilot"),
        "orca.exe" => app("Orca"),
        n if n.starts_with("whatsapp") && n.ends_with(".exe") => app("WhatsApp"),
        n if n.starts_with("lghub") && n.ends_with(".exe") => app("Logitech G Hub"),
        n if SYSTEM_NAMES.contains(&n) => Kind::System,
        _ if p.session_id == 0 => Kind::System,
        _ => Kind::Other,
    }
}

impl Kind {
    pub fn agente(&self) -> bool {
        matches!(
            self,
            Kind::GradleDaemon | Kind::KotlinDaemon | Kind::GradleWorker | Kind::Claude | Kind::Git
        )
    }
}

fn label_of(kind: &Kind, p: &ProcessInfo) -> String {
    rotulo(kind, &p.name)
}

pub fn rotulo(kind: &Kind, name: &str) -> String {
    match kind {
        Kind::GradleDaemon | Kind::KotlinDaemon | Kind::GradleWorker => "Gradle/Kotlin daemons".into(),
        Kind::Claude => "Claude".into(),
        Kind::Git => "git".into(),
        Kind::App(label) => label.clone(),
        Kind::System => "Sistema".into(),
        Kind::Other => name.to_lowercase(),
    }
}

pub fn group_by_app(procs: &[ProcessInfo]) -> Vec<AppGroup> {
    let mut groups: Vec<AppGroup> = Vec::new();
    for p in procs {
        let kind = classify(p);
        let label = label_of(&kind, p);
        match groups.iter_mut().find(|g| g.label == label) {
            Some(g) => {
                g.count += 1;
                g.private_bytes += p.private_bytes;
                g.pids.push(p.pid);
            }
            None => groups.push(AppGroup {
                label,
                agente: kind.agente(),
                kind,
                count: 1,
                private_bytes: p.private_bytes,
                pids: vec![p.pid],
            }),
        }
    }
    groups.sort_by(|a, b| b.private_bytes.cmp(&a.private_bytes).then_with(|| a.label.cmp(&b.label)));
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    const GIB: u64 = 1 << 30;

    fn p(pid: u32, name: &str, cmd: &str, bytes: u64) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid: 0,
            name: name.into(),
            exe: String::new(),
            session_id: 1,
            cmdline: cmd.into(),
            created: Utc::now(),
            cpu_secs: 0.0,
            private_bytes: bytes,
        }
    }

    #[test]
    fn classifies_gradle_daemon() {
        let x = p(1, "java.exe", "java -cp x org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.14.5", 0);
        assert_eq!(classify(&x), Kind::GradleDaemon);
    }

    #[test]
    fn classifies_kotlin_daemon() {
        let x = p(1, "java.exe", "java org.jetbrains.kotlin.daemon.KotlinCompileDaemon --x", 0);
        assert_eq!(classify(&x), Kind::KotlinDaemon);
    }

    #[test]
    fn classifies_gradle_worker() {
        let x = p(1, "java.exe", "java worker.org.gradle.process.internal.worker.GradleWorkerMain 'Gradle Test Executor 1'", 0);
        assert_eq!(classify(&x), Kind::GradleWorker);
    }

    #[test]
    fn classifies_minecraft_javaw() {
        let x = p(1, "javaw.exe", "javaw -Dminecraft.launcher.brand=x -cp lwjgl.jar", 0);
        assert_eq!(classify(&x), Kind::App("Minecraft".into()));
    }

    #[test]
    fn classifies_obs_browser_page_as_obs() {
        let x = p(1, "obs-browser-page.exe", "", 0);
        assert_eq!(classify(&x), Kind::App("OBS".into()));
    }

    #[test]
    fn session0_unknown_is_system() {
        let mut x = p(1, "weird.exe", "", 0);
        x.session_id = 0;
        assert_eq!(classify(&x), Kind::System);
        let mut g = p(2, "git.exe", "", 0);
        g.session_id = 0;
        assert_eq!(classify(&g), Kind::Git);
    }

    #[test]
    fn claude_cli_is_claude() {
        let mut x = p(1, "claude.exe", "claude --resume", 0);
        x.exe = "C:\\Users\\a\\.local\\bin\\claude.exe".into();
        assert_eq!(classify(&x), Kind::Claude);
    }

    #[test]
    fn claude_unknown_exe_is_app() {
        let x = p(1, "claude.exe", "claude --resume", 0);
        assert_eq!(classify(&x), Kind::App("Claude (não identificado)".into()));
    }

    #[test]
    fn claude_cli_and_unknown_claude_never_share_a_group() {
        let mut cli = p(1, "claude.exe", "claude", GIB);
        cli.exe = "C:\\Users\\a\\.local\\bin\\claude.exe".into();
        let unknown = p(2, "claude.exe", "claude", GIB);
        let g = group_by_app(&[cli, unknown]);
        assert_eq!(g.len(), 2);
        assert!(g.iter().all(|x| x.count == 1));
        assert!(g.iter().any(|x| x.label == "Claude" && x.kind == Kind::Claude));
    }

    #[test]
    fn claude_desktop_is_app() {
        let mut x = p(1, "claude.exe", "claude.exe", 0);
        x.exe = "C:\\Users\\a\\AppData\\Local\\AnthropicClaude\\app-1\\claude.exe".into();
        assert_eq!(classify(&x), Kind::App("Claude Desktop".into()));
        let mut y = p(2, "claude.exe", "claude.exe --type=renderer", 0);
        y.exe = "C:\\x\\claude.exe".into();
        assert_eq!(classify(&y), Kind::App("Claude Desktop".into()));
    }

    #[test]
    fn classifies_misc() {
        assert_eq!(classify(&p(1, "GIT.exe", "", 0)), Kind::Git);
        assert_eq!(classify(&p(1, "WhatsAppBeta.exe", "", 0)), Kind::App("WhatsApp".into()));
        assert_eq!(classify(&p(1, "lghub_agent.exe", "", 0)), Kind::App("Logitech G Hub".into()));
        assert_eq!(classify(&p(1, "svchost.exe", "", 0)), Kind::System);
        assert_eq!(classify(&p(1, "notepad.exe", "", 0)), Kind::Other);
    }

    #[test]
    fn groups_sum_and_sort() {
        let v = vec![
            p(1, "chrome.exe", "", GIB),
            p(2, "Spotify.exe", "", GIB / 2),
            p(3, "chrome.exe", "", 2 * GIB),
        ];
        let g = group_by_app(&v);
        assert_eq!(g[0].label, "Chrome");
        assert_eq!(g[0].count, 2);
        assert_eq!(g[0].private_bytes, 3 * GIB);
        assert_eq!(g[1].label, "Spotify");
    }
}
