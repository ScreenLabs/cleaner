use crate::copias;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REPARSE_POINT: u32 = 0x400;
const GIT_TIMEOUT: Duration = Duration::from_secs(20);
const RECENT: Duration = Duration::from_secs(6 * 3600);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum WtStatus {
    SemGit { mexido_recente: bool },
    WorktreeLimpo,
    CloneLimpo,
    Alteracoes,
    SemPush { commits: u32 },
    SemUpstream { branch: String },
    TemStash,
    TemWorktreesLigados,
    ArquivoLocal { nome: String },
    Quebrado { erro: String },
    ContemRepos { n: u32 },
    TemSubmodulos,
    OperacaoEmAndamento { qual: String },
    WorktreeTravado,
    RemotoSumiu { nome: String },
    ConfigSuspeita { chave: String },
    ObjetosDeFora,
}

impl WtStatus {
    pub fn removivel(&self) -> bool {
        matches!(self, WtStatus::WorktreeLimpo | WtStatus::CloneLimpo)
    }

    pub fn motivo(&self) -> String {
        match self {
            WtStatus::SemGit { mexido_recente: true } => "pasta sem git mexida nas últimas 6 horas".into(),
            WtStatus::SemGit { mexido_recente: false } => "pasta sem git, parada há mais de 6 horas".into(),
            WtStatus::WorktreeLimpo => "worktree limpo e enviado".into(),
            WtStatus::CloneLimpo => "clone limpo e enviado".into(),
            WtStatus::Alteracoes => "tem alterações não commitadas".into(),
            WtStatus::SemPush { commits } => format!("tem {commits} commit(s) sem push"),
            WtStatus::SemUpstream { branch } => format!("o branch {branch} não tem upstream"),
            WtStatus::TemStash => "tem stash guardado".into(),
            WtStatus::TemWorktreesLigados => "tem outros worktrees ligados a ele".into(),
            WtStatus::ArquivoLocal { nome } => format!("tem arquivo local ignorado ({nome})"),
            WtStatus::Quebrado { erro } => format!("não foi possível verificar: {erro}"),
            WtStatus::ContemRepos { n } => format!("contém {n} repositório(s) git dentro dele"),
            WtStatus::TemSubmodulos => "tem submódulos".into(),
            WtStatus::OperacaoEmAndamento { qual } => format!("tem uma operação git em andamento ({qual})"),
            WtStatus::WorktreeTravado => "o worktree está travado".into(),
            WtStatus::RemotoSumiu { nome } => format!("o remoto local {nome} não existe mais"),
            WtStatus::ConfigSuspeita { chave } => format!("config local não confiável ({chave})"),
            WtStatus::ObjetosDeFora => "usa objetos de outro repositório".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WtItem {
    pub caminho: PathBuf,
    pub nome: String,
    pub status: WtStatus,
}

pub fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Result<String, String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| format!("não foi possível iniciar: {e}"))?;
    let out = child.stdout.take();
    let err = child.stderr.take();
    let t_out = thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(mut s) = out {
            let _ = s.read_to_end(&mut b);
        }
        b
    });
    let t_err = thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(mut s) = err {
            let _ = s.read_to_end(&mut b);
        }
        b
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("não respondeu em {} s", timeout.as_secs()));
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    let stdout = String::from_utf8_lossy(&t_out.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&t_err.join().unwrap_or_default()).into_owned();
    if status.success() {
        Ok(stdout)
    } else {
        let msg = stderr.trim();
        Err(if msg.is_empty() { format!("saiu com {status}") } else { msg.to_string() })
    }
}

fn comando_git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.args([
        "--no-optional-locks",
        "-c",
        "core.hooksPath=NUL",
        "-c",
        "log.showSignature=false",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.quotepath=off",
        "-C",
    ])
    .arg(dir);
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY",
        "GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT", "GIT_NAMESPACE", "GIT_CEILING_DIRECTORIES"] {
        cmd.env_remove(var);
    }
    if let Some(pai) = dir.parent() {
        cmd.env("GIT_CEILING_DIRECTORIES", pai);
    }
    cmd
}

pub fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    if !crate::copias::ANALISE_COPIAS && !cfg!(test) {
        return Err(crate::copias::INDISPONIVEL.into());
    }
    let mut cmd = comando_git(dir);
    cmd.args(args);
    run_with_timeout(cmd, GIT_TIMEOUT)
}

struct PastaVazia(PathBuf);

impl PastaVazia {
    fn nova() -> Result<Self, String> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let base = std::env::temp_dir();
        for _ in 0..100 {
            let p = base.join(format!("cleaner-git-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            if fs::create_dir(&p).is_ok() {
                return Ok(PastaVazia(p));
            }
        }
        Err("não foi possível criar uma pasta vazia para o git".into())
    }
}

impl Drop for PastaVazia {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

pub fn config_do_arquivo(arquivo: &Path) -> Result<String, String> {
    let vazia = PastaVazia::nova()?;
    let mut cmd = comando_git(&vazia.0);
    cmd.args(["config", "--file"]).arg(arquivo).args(["--list", "--no-includes", "-z"]);
    run_with_timeout(cmd, GIT_TIMEOUT)
}

pub struct Liberado {
    pub gitdir: PathBuf,
    pub comum: PathBuf,
    pub ligado: bool,
}

pub fn liberar_git(path: &Path) -> Result<Liberado, WtStatus> {
    if !crate::copias::ANALISE_COPIAS && !cfg!(test) {
        return Err(broken(crate::copias::INDISPONIVEL));
    }
    let meta = fs::symlink_metadata(path.join(".git")).map_err(broken)?;
    if meta.file_attributes() & REPARSE_POINT != 0 {
        return Err(broken("é um atalho"));
    }
    let ligado = meta.is_file();
    if !ligado && !meta.is_dir() {
        return Err(broken("estrutura .git desconhecida"));
    }
    let (gitdir, comum) = copias::git_local(path).map_err(broken)?;
    copias::atalho_no_git(&gitdir, &comum).map_err(broken)?;
    if fs::symlink_metadata(comum.join("objects").join("info").join("alternates")).is_ok() {
        return Err(WtStatus::ObjetosDeFora);
    }
    copias::worktrees_registrados(&comum).map_err(broken)?;
    if let Some(chave) = copias::config_suspeita_nos_arquivos(path) {
        return Err(WtStatus::ConfigSuspeita { chave });
    }
    for arquivo in copias::configs_git(path) {
        if fs::symlink_metadata(&arquivo).is_err() {
            continue;
        }
        let saida = config_do_arquivo(&arquivo).map_err(|_| WtStatus::ConfigSuspeita { chave: arquivo.display().to_string() })?;
        if let Some(chave) = copias::arriscada_na_config(&saida) {
            return Err(WtStatus::ConfigSuspeita { chave });
        }
    }
    Ok(Liberado { gitdir, comum, ligado })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Remoto {
    NaoLocal,
    Local(PathBuf),
}

pub fn remoto_local(url: &str, dir: &Path) -> Remoto {
    let url = url.trim();
    let candidato = if let Some(r) = url.strip_prefix("file://") {
        let r = r.replace('/', "\\");
        let r = match r.strip_prefix('\\') {
            Some(resto) if copias::forma_local(Path::new(resto)) => resto.to_string(),
            _ => r,
        };
        PathBuf::from(r)
    } else if url.contains("://") {
        return Remoto::NaoLocal;
    } else if copias::forma_local(Path::new(url)) {
        PathBuf::from(url.replace('/', "\\"))
    } else if url.contains(':') || url.starts_with('\\') || url.starts_with('/') {
        return Remoto::NaoLocal;
    } else {
        dir.join(url.replace('/', "\\"))
    };
    if copias::forma_local(&candidato) { Remoto::Local(candidato) } else { Remoto::NaoLocal }
}

fn is_reparse(path: &Path) -> bool {
    fs::symlink_metadata(path).map(|m| m.file_attributes() & REPARSE_POINT != 0).unwrap_or(false)
}

fn broken(e: impl ToString) -> WtStatus {
    WtStatus::Quebrado { erro: e.to_string() }
}

struct Branch {
    name: String,
    upstream: String,
    track: String,
}

fn branches(dir: &Path, pattern: &str) -> Result<Vec<Branch>, String> {
    let out = git(
        dir,
        &["for-each-ref", pattern, "--format=%(refname:short)|%(upstream:short)|%(upstream:track)"],
    )?;
    Ok(out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let mut p = l.trim_end().rsplitn(3, '|');
            let track = p.next().unwrap_or("").to_string();
            let upstream = p.next().unwrap_or("").to_string();
            let name = p.next().unwrap_or("").to_string();
            Branch { name, upstream, track }
        })
        .collect())
}

fn check_branch(b: &Branch) -> Option<WtStatus> {
    if b.upstream.is_empty() || b.track.contains("gone") {
        return Some(WtStatus::SemUpstream { branch: b.name.clone() });
    }
    let ahead = b
        .track
        .split("ahead ")
        .nth(1)
        .map(|r| r.chars().take_while(|c| c.is_ascii_digit()).collect::<String>())
        .and_then(|d| d.parse::<u32>().ok());
    ahead.filter(|n| *n > 0).map(|commits| WtStatus::SemPush { commits })
}

fn is_local_secret(name: &str) -> bool {
    let name = name.to_lowercase();
    name.starts_with(".env")
        || name.contains(".local")
        || name == "local.properties"
        || name.ends_with(".pem")
        || name.ends_with(".key")
}

const SKIP_DIRS: [&str; 7] = ["node_modules", ".git", "build", "target", ".gradle", "out", "dist"];

fn find_secret(root: &Path, dir: &Path, tracked: &HashSet<String>) -> Result<Option<String>, String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if meta.is_dir() {
            if SKIP_DIRS.iter().any(|s| name.eq_ignore_ascii_case(s)) {
                continue;
            }
            if let Some(f) = find_secret(root, &path, tracked)? {
                return Ok(Some(f));
            }
        } else if is_local_secret(&name) {
            let rel = path
                .strip_prefix(root)
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or(name);
            if !tracked.contains(&rel.to_lowercase()) {
                return Ok(Some(rel));
            }
        }
    }
    Ok(None)
}

fn looks_like_git_dir(dir: &Path) -> bool {
    let m = |n: &str| fs::symlink_metadata(dir.join(n)).ok();
    let (head, objetos, refs) = (m("HEAD"), m("objects"), m("refs"));
    let Some(head) = head else { return false };
    let atalho = |m: &fs::Metadata| m.file_attributes() & REPARSE_POINT != 0;
    if atalho(&head) || objetos.as_ref().is_some_and(atalho) || refs.as_ref().is_some_and(atalho) {
        return true;
    }
    head.is_file() && objetos.is_some_and(|m| m.is_dir()) && refs.is_some_and(|m| m.is_dir())
}

fn presente(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn count_repos(dir: &Path, top: bool) -> u32 {
    let Ok(rd) = fs::read_dir(dir) else { return 1 };
    let mut n = 0;
    for entry in rd {
        let Ok(entry) = entry else {
            n += 1;
            continue;
        };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            n += 1;
            continue;
        };
        let ponto_git = entry.file_name().to_string_lossy().eq_ignore_ascii_case(".git");
        if meta.file_attributes() & REPARSE_POINT != 0 {
            if ponto_git && !top {
                n += 1;
            }
            continue;
        }
        if ponto_git {
            if !top {
                n += 1;
            }
            continue;
        }
        if meta.is_dir() {
            if looks_like_git_dir(&path) {
                n += 1;
            } else {
                n += count_repos(&path, false);
            }
        }
    }
    n
}

fn newest_time(meta: &fs::Metadata) -> Option<SystemTime> {
    match (meta.modified().ok(), meta.created().ok()) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

fn recently_touched(dir: &Path, now: SystemTime) -> bool {
    let Ok(rd) = fs::read_dir(dir) else { return true };
    for entry in rd {
        let Ok(entry) = entry else { return true };
        let Ok(meta) = fs::symlink_metadata(entry.path()) else { return true };
        if meta.file_attributes() & REPARSE_POINT != 0 {
            continue;
        }
        if meta.is_dir() {
            if recently_touched(&entry.path(), now) {
                return true;
            }
        } else {
            match newest_time(&meta) {
                Some(m) if now.duration_since(m).map(|d| d >= RECENT).unwrap_or(false) => {}
                _ => return true,
            }
        }
    }
    false
}

fn exit_only(e: &str) -> bool {
    e.starts_with("saiu com")
}

fn missing_local_remote(dir: &Path) -> Result<Option<String>, String> {
    let out = git(dir, &["remote", "-v"])?;
    for line in out.lines() {
        let Some((name, rest)) = line.split_once('\t') else { continue };
        let url = rest.rsplit_once(' ').map(|(u, _)| u).unwrap_or(rest).trim();
        if let Remoto::Local(p) = remoto_local(url, dir) {
            if !copias::disco_fixo(&p) || !p.exists() {
                return Ok(Some(name.to_string()));
            }
        }
    }
    Ok(None)
}

fn classify_inner(path: &Path, now: SystemTime) -> Result<WtStatus, String> {
    if looks_like_git_dir(path) {
        return Ok(WtStatus::ContemRepos { n: 1 });
    }
    match fs::symlink_metadata(path.join(".git")) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let n = count_repos(path, true);
            if n > 0 {
                return Ok(WtStatus::ContemRepos { n });
            }
            if let Some(nome) = find_secret(path, path, &HashSet::new())? {
                return Ok(WtStatus::ArquivoLocal { nome });
            }
            return Ok(WtStatus::SemGit { mexido_recente: recently_touched(path, now) });
        }
        Err(e) => return Err(e.to_string()),
    }
    let Liberado { gitdir, comum, ligado: linked } = match liberar_git(path) {
        Ok(l) => l,
        Err(s) => return Ok(s),
    };
    if linked {
        if presente(&gitdir.join("locked")) {
            return Ok(WtStatus::WorktreeTravado);
        }
    } else if !copias::worktrees_registrados(&comum)?.is_empty() {
        return Ok(WtStatus::TemWorktreesLigados);
    }
    if presente(&path.join(".gitmodules")) {
        return Ok(WtStatus::TemSubmodulos);
    }
    let top = git(path, &["rev-parse", "--show-toplevel"])?;
    if !copias::disco_fixo(Path::new(top.trim())) {
        return Err("a raiz do repositório fica fora de um disco local".into());
    }
    let same = match (fs::canonicalize(top.trim()), fs::canonicalize(path)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same {
        return Err("a pasta não é a raiz do repositório".into());
    }
    let status = git(
        path,
        &["status", "--porcelain=v1", "--untracked-files=all", "--ignore-submodules=all"],
    )?;
    if !status.trim().is_empty() {
        return Ok(WtStatus::Alteracoes);
    }
    let listing = git(path, &["ls-files", "-v", "-z"])?;
    let mut tracked = HashSet::new();
    for entry in listing.split('\0').filter(|e| e.len() > 2) {
        let tag = entry.as_bytes()[0];
        if tag.is_ascii_lowercase() || tag == b'S' {
            return Ok(WtStatus::Alteracoes);
        }
        tracked.insert(entry[2..].to_lowercase());
    }
    for marker in ["rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_LOG"] {
        if presente(&gitdir.join(marker)) {
            return Ok(WtStatus::OperacaoEmAndamento { qual: marker.to_string() });
        }
    }
    if git(path, &["ls-files", "--stage", "-z"])?.split('\0').any(|e| e.starts_with("160000 ")) {
        return Ok(WtStatus::TemSubmodulos);
    }
    if let Some(msg) = missing_local_remote(path)? {
        return Ok(WtStatus::RemotoSumiu { nome: msg });
    }
    let head = match git(path, &["symbolic-ref", "-q", "--short", "HEAD"]) {
        Ok(b) => Some(b.trim().to_string()),
        Err(e) if exit_only(&e) => None,
        Err(e) => return Err(e),
    };
    if linked {
        if let Some(head) = &head {
            let own = branches(path, &format!("refs/heads/{head}"))?;
            if let Some(b) = own.first() {
                if let Some(s) = check_branch(b) {
                    return Ok(s);
                }
            }
        }
    } else {
        if !git(path, &["stash", "list"])?.trim().is_empty() {
            return Ok(WtStatus::TemStash);
        }
        for b in branches(path, "refs/heads")? {
            if let Some(s) = check_branch(&b) {
                return Ok(s);
            }
        }
    }
    let has_head = match git(path, &["rev-parse", "--verify", "-q", "HEAD"]) {
        Ok(_) => true,
        Err(e) if exit_only(&e) => false,
        Err(e) => return Err(e),
    };
    if has_head {
        let n = count(path, &["rev-list", "--count", "HEAD", "--not", "--remotes"])?;
        if n > 0 {
            return Ok(WtStatus::SemPush { commits: n });
        }
    }
    let n = count(path, &["rev-list", "--count", "--tags", "--not", "--remotes"])?;
    if n > 0 {
        return Ok(WtStatus::SemPush { commits: n });
    }
    let n = count_repos(path, true);
    if n > 0 {
        return Ok(WtStatus::ContemRepos { n });
    }
    if let Some(nome) = find_secret(path, path, &tracked)? {
        return Ok(WtStatus::ArquivoLocal { nome });
    }
    Ok(if linked { WtStatus::WorktreeLimpo } else { WtStatus::CloneLimpo })
}

fn count(dir: &Path, args: &[&str]) -> Result<u32, String> {
    git(dir, args)?.trim().parse::<u32>().map_err(|e| e.to_string())
}

pub fn classify(path: &Path, now: SystemTime) -> WtStatus {
    if is_reparse(path) {
        return broken("é um atalho");
    }
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return broken("não é uma pasta"),
        Err(e) => return broken(e),
    }
    classify_inner(path, now).unwrap_or_else(broken)
}

pub fn ler_item(caminho: &Path, perfil: Option<&Path>, now: SystemTime) -> Result<WtItem, String> {
    let negado = || "caminho não permitido".to_string();
    if is_reparse(caminho) {
        return Err(negado());
    }
    let real = fs::canonicalize(caminho).map(copias::sem_prefixo).map_err(|_| negado())?;
    if copias::chave(&real) != copias::chave(caminho)
        || !copias::disco_fixo(&real)
        || is_reparse(&real)
        || copias::proibido(&real, perfil)
    {
        return Err(negado());
    }
    match fs::symlink_metadata(&real) {
        Ok(m) if m.is_dir() && m.file_attributes() & REPARSE_POINT == 0 => {}
        _ => return Err(negado()),
    }
    let nome = real.file_name().ok_or_else(negado)?.to_string_lossy().into_owned();
    Ok(WtItem { status: classify(&real, now), caminho: real, nome })
}

pub fn admin_do_worktree(caminho: &Path) -> Result<(PathBuf, PathBuf), String> {
    let invalido = |m: &str| format!("registro do worktree inválido: {m}");
    if !fs::symlink_metadata(caminho.join(".git")).is_ok_and(|m| m.is_file()) {
        return Err(invalido("não é um worktree ligado"));
    }
    let (dir, comum) = copias::git_local(caminho)?;
    let canon = |p: &Path| fs::canonicalize(p).map(copias::sem_prefixo).map_err(|e| invalido(&e.to_string()));
    if is_reparse(&dir) || !dir.is_dir() {
        return Err(invalido("pasta suspeita"));
    }
    let dir = canon(&dir)?;
    let comum = canon(&comum)?;
    if dir.parent().map(copias::chave) != Some(copias::chave(&comum.join("worktrees"))) {
        return Err(invalido("fora da pasta worktrees do repositório"));
    }
    let volta = copias::ler_gitdir(&dir.join("gitdir")).ok_or_else(|| invalido("sem gitdir"))?;
    if copias::chave(&canon(&volta)?) != copias::chave(&canon(&caminho.join(".git"))?) {
        return Err(invalido("não aponta de volta para esta pasta"));
    }
    if comum.file_name().is_none_or(|n| !n.eq_ignore_ascii_case(".git")) {
        return Err(invalido("repositório principal sem .git"));
    }
    let principal = comum.parent().ok_or_else(|| invalido("sem repositório principal"))?.to_path_buf();
    Ok((dir, principal))
}

pub fn mover_para_quarentena(item: &WtItem, raiz: &Path, sid: &str, bytes: u64) -> Result<PathBuf, String> {
    let path = &item.caminho;
    if is_reparse(path) {
        return Err("é um atalho".into());
    }
    let status = classify(path, SystemTime::now());
    if !status.removivel() {
        return Err(format!("não pode remover: {}", status.motivo()));
    }
    let admin = match status {
        WtStatus::WorktreeLimpo => Some(admin_do_worktree(path)?.0),
        _ => None,
    };
    let destino = crate::quarentena::mover(path, raiz, sid, bytes)?;
    if let Some(admin) = admin {
        fs::remove_dir_all(&admin).map_err(|e| format!("pasta movida, mas o registro do worktree ficou: {e}"))?;
    }
    Ok(destino)
}

#[cfg(test)]
pub(crate) mod apoio {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    pub fn g(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main", "-C"])
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {:?} falhou: {}", args, String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    pub struct Env {
        _tmp: tempfile::TempDir,
        pub base: PathBuf,
        pub remote: PathBuf,
    }

    pub fn env() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).map(crate::copias::sem_prefixo).unwrap().join("Usuário");
        fs::create_dir_all(&base).unwrap();
        let remote = base.join("remote.git");
        fs::create_dir_all(&remote).unwrap();
        g(&remote, &["init", "--bare"]);
        Env { _tmp: tmp, base, remote }
    }

    pub fn clone_pushed(e: &Env, name: &str) -> PathBuf {
        let seed = e.base.join(format!("seed-{name}"));
        fs::create_dir_all(&seed).unwrap();
        g(&seed, &["init"]);
        fs::write(seed.join("a.txt"), "a").unwrap();
        g(&seed, &["add", "."]);
        g(&seed, &["commit", "-m", "init"]);
        g(&seed, &["remote", "add", "origin", e.remote.to_str().unwrap()]);
        g(&seed, &["push", "-u", "origin", "main"]);
        let dest = e.base.join(name);
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "clone"])
            .arg(&e.remote)
            .arg(&dest)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        dest
    }

}

#[cfg(test)]
mod tests {
    use super::apoio::*;
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant, SystemTime};
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    fn now() -> SystemTime {
        SystemTime::now()
    }

    fn suspeita(c: &Path) -> Option<String> {
        match liberar_git(c) {
            Err(WtStatus::ConfigSuspeita { chave }) => Some(chave),
            _ => None,
        }
    }

    fn eu() -> String {
        crate::controle::sid_atual().unwrap()
    }

    fn quarentena(e: &Env, item: &WtItem) -> Result<PathBuf, String> {
        mover_para_quarentena(item, &e.base.join(".q"), &eu(), 0)
    }

    #[test]
    fn git_desliga_hooks_assinatura_e_fsmonitor() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        assert_eq!(git(&c, &["config", "--get", "core.hooksPath"]).unwrap().trim(), "NUL");
        assert_eq!(git(&c, &["config", "--get", "log.showSignature"]).unwrap().trim(), "false");
        assert_eq!(git(&c, &["config", "--get", "core.fsmonitor"]).unwrap().trim(), "false");
    }

    #[test]
    fn config_com_bom_ou_include_e_pega_pelo_git() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let cfg = c.join(".git").join("config");
        let original = fs::read_to_string(&cfg).unwrap();
        fs::write(&cfg, format!("\u{feff}[filter \"x\"]\n\tclean = calc\n{original}")).unwrap();
        assert_eq!(classify(&c, now()), WtStatus::ConfigSuspeita { chave: "filter.x.clean".into() });
        let extra = e.base.join("extra.cfg");
        fs::write(&extra, "[core]\n\tpager = less\n").unwrap();
        fs::write(&cfg, format!("{original}[include]\n\tpath = {}\n", extra.display().to_string().replace('\\', "/"))).unwrap();
        assert_eq!(classify(&c, now()), WtStatus::ConfigSuspeita { chave: "include.path".into() });
        fs::write(&cfg, &original).unwrap();
        assert_eq!(classify(&c, now()), WtStatus::CloneLimpo);
        assert_eq!(suspeita(&c), None);
    }

    #[test]
    fn gitdir_de_rede_nao_chega_no_git() {
        let e = env();
        let d = e.base.join("falso");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(".git"), "gitdir: \\\\host\\share\\x\n").unwrap();
        let s = classify(&d, now());
        assert_eq!(s, WtStatus::Quebrado { erro: "o .git aponta para fora de um disco local".into() });
        assert!(admin_do_worktree(&d).is_err());
    }

    #[test]
    fn registro_de_worktree_de_rede_quebra_antes_do_git() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        let rede = c.join(".git").join("worktrees").join("rede");
        fs::create_dir_all(&rede).unwrap();
        fs::write(rede.join("gitdir"), "//host/share/wt/.git\n").unwrap();
        let quebrado = WtStatus::Quebrado { erro: "um worktree registrado aponta para fora de um disco local".into() };
        assert_eq!(classify(&c, now()), quebrado);
        assert_eq!(classify(&wt, now()), quebrado);
        assert!(liberar_git(&wt).is_err());
        fs::remove_dir_all(&rede).unwrap();
        assert_eq!(classify(&c, now()), WtStatus::TemWorktreesLigados);
        fs::remove_dir_all(&wt).unwrap();
        assert_ne!(classify(&c, now()), WtStatus::TemWorktreesLigados);
    }

    #[test]
    fn git_nao_sobe_acima_da_pasta() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let sub = c.join("sub");
        fs::create_dir_all(&sub).unwrap();
        assert!(git(&c, &["rev-parse", "--show-toplevel"]).is_ok());
        assert!(git(&sub, &["rev-parse", "--show-toplevel"]).is_err());
    }

    #[test]
    fn valor_de_rede_na_config_bloqueia() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let cfg = c.join(".git").join("config");
        let original = fs::read_to_string(&cfg).unwrap();
        fs::write(&cfg, format!("{original}[x]\n\ty = \\\n//host/share\n")).unwrap();
        assert_eq!(copias::config_suspeita_nos_arquivos(&c), None);
        assert_eq!(suspeita(&c).as_deref(), Some("x.y"));
        assert_eq!(classify(&c, now()), WtStatus::ConfigSuspeita { chave: "x.y".into() });
        fs::write(&cfg, format!("{original}[mailmap]\n\tfile = m\n")).unwrap();
        assert_eq!(classify(&c, now()), WtStatus::ConfigSuspeita { chave: "mailmap.file".into() });
        fs::write(&cfg, &original).unwrap();
        assert_eq!(classify(&c, now()), WtStatus::CloneLimpo);
    }

    #[test]
    fn config_e_lida_sem_o_git_abrir_o_repositorio() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let cfg = c.join(".git").join("config");
        let original = fs::read_to_string(&cfg).unwrap();
        fs::write(&cfg, original.replace("repositoryformatversion = 0", "repositoryformatversion = 99")).unwrap();
        assert!(git(&c, &["rev-parse", "--git-dir"]).is_err());
        let vazia = PastaVazia::nova().unwrap();
        assert!(fs::read_dir(&vazia.0).unwrap().next().is_none());
        assert!(git(&vazia.0, &["rev-parse", "--git-dir"]).is_err());
        let usada = vazia.0.clone();
        drop(vazia);
        assert!(fs::symlink_metadata(&usada).is_err());
        let saida = config_do_arquivo(&cfg).unwrap();
        assert!(saida.contains("core.repositoryformatversion\n99\0"));
        assert_eq!(copias::arriscada_na_config(&saida), None);
        fs::write(&cfg, format!("{original}[x] [core] worktree = /\\\\192.0.2.1/nada\n")).unwrap();
        assert_eq!(copias::arriscada_na_config(&config_do_arquivo(&cfg).unwrap()).as_deref(), Some("core.worktree"));
        assert_eq!(
            classify(&c, now()),
            WtStatus::ConfigSuspeita { chave: "[x] [core] worktree = /\\\\192.0.2.1/nada".into() }
        );
        assert_eq!(wtjob_ultimo(&c), None);
        fs::write(&cfg, format!("{original}[x]\n\ty = bad \\h\n")).unwrap();
        assert!(config_do_arquivo(&cfg).is_err());
        assert_eq!(suspeita(&c), Some(cfg.display().to_string()));
        fs::write(&cfg, &original).unwrap();
        assert_eq!(classify(&c, now()), WtStatus::CloneLimpo);
    }

    fn wtjob_ultimo(c: &Path) -> Option<i64> {
        crate::wtjob::ultimo_commit(c)
    }

    #[test]
    fn atalhos_no_repositorio_nao_sao_seguidos() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let fora = e.base.join("fora");
        fs::create_dir(&fora).unwrap();
        let junction = |link: &Path| {
            let ok = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(&fora).output().unwrap();
            assert!(ok.status.success());
        };
        let tags = c.join(".git").join("refs").join("tags");
        fs::remove_dir_all(&tags).ok();
        junction(&tags);
        assert_eq!(classify(&c, now()), WtStatus::Quebrado { erro: "o .git tem um atalho dentro".into() });
        assert_eq!(crate::wtjob::ultimo_commit(&c), None);
        fs::remove_dir(&tags).unwrap();
        assert_eq!(classify(&c, now()), WtStatus::CloneLimpo);

        junction(&c.join(".gitmodules"));
        assert_eq!(classify(&c, now()), WtStatus::TemSubmodulos);
        fs::remove_dir(c.join(".gitmodules")).unwrap();

        let falso = e.base.join("falso");
        fs::create_dir_all(falso.join("objects")).unwrap();
        fs::create_dir_all(falso.join("refs")).unwrap();
        junction(&falso.join("HEAD"));
        assert!(looks_like_git_dir(&falso));
        assert_eq!(classify(&falso, now()), WtStatus::ContemRepos { n: 1 });

        let pai = e.base.join("pai");
        fs::create_dir_all(pai.join("sub")).unwrap();
        fs::write(pai.join("a.txt"), "a").unwrap();
        junction(&pai.join("sub").join(".git"));
        assert_eq!(count_repos(&pai, true), 1);
        junction(&pai.join("outro"));
        assert_eq!(count_repos(&pai, true), 1);
    }

    #[test]
    fn remoto_de_rede_nunca_e_lido() {
        let dir = Path::new("C:\\repo");
        for url in [
            "//host/share/r",
            "\\\\host\\share\\r",
            "file:////host/share",
            "file://host/share/r",
            "file:///\\\\host\\share",
            "https://github.com/a/b",
            "git@github.com:a/b",
            "\\raiz",
            "/raiz",
        ] {
            assert_eq!(remoto_local(url, dir), Remoto::NaoLocal, "{url}");
        }
        assert_eq!(remoto_local("file:///C:/r", dir), Remoto::Local(PathBuf::from("C:\\r")));
        assert_eq!(remoto_local("D:/r.git", dir), Remoto::Local(PathBuf::from("D:\\r.git")));
        assert_eq!(remoto_local("../r.git", dir), Remoto::Local(PathBuf::from("C:\\repo\\..\\r.git")));
    }

    #[test]
    fn alternates_bloqueia_antes_do_git() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        fs::write(c.join(".git").join("objects").join("info").join("alternates"), "//host/share/objects\n").unwrap();
        let s = classify(&c, now());
        assert_eq!(s, WtStatus::ObjetosDeFora);
        assert_eq!(s.motivo(), "usa objetos de outro repositório");
        assert!(!s.removivel());
    }

    #[test]
    fn include_nunca_e_seguido_pelo_git() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let cfg = c.join(".git").join("config");
        let original = fs::read_to_string(&cfg).unwrap();
        fs::write(&cfg, format!("{original}[include]\n\tpath = //host/share/x.cfg\n")).unwrap();
        assert_eq!(suspeita(&c).as_deref(), Some("include.path"));
        fs::write(&cfg, format!("{original}[core]\n\texcludesFile = //host/share/ign\n")).unwrap();
        assert_eq!(classify(&c, now()), WtStatus::ConfigSuspeita { chave: "core.excludesfile".into() });
    }

    #[test]
    fn gitlink_sem_gitmodules_bloqueia() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let head = g(&c, &["rev-parse", "HEAD"]);
        g(&c, &["update-index", "--add", "--cacheinfo", &format!("160000,{head},sub")]);
        g(&c, &["commit", "-m", "gitlink"]);
        g(&c, &["push"]);
        assert_eq!(classify(&c, now()), WtStatus::TemSubmodulos);
    }

    #[test]
    fn registro_do_worktree_precisa_estar_no_lugar_certo() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        let (admin, principal) = admin_do_worktree(&wt).unwrap();
        assert_eq!(copias::chave(&principal), copias::chave(&c));
        assert_eq!(copias::chave(admin.parent().unwrap()), copias::chave(&c.join(".git").join("worktrees")));
        let fora = e.base.join("fora");
        fs::create_dir_all(&fora).unwrap();
        fs::write(fora.join("gitdir"), format!("{}\n", wt.join(".git").display())).unwrap();
        let original = fs::read_to_string(wt.join(".git")).unwrap();
        fs::write(wt.join(".git"), format!("gitdir: {}\n", fora.display())).unwrap();
        assert!(admin_do_worktree(&wt).unwrap_err().contains("fora da pasta worktrees"));
        fs::write(wt.join(".git"), original).unwrap();
        fs::write(admin.join("gitdir"), format!("{}\n", e.base.join("outro").join(".git").display())).unwrap();
        fs::create_dir_all(e.base.join("outro")).unwrap();
        fs::write(e.base.join("outro").join(".git"), "x").unwrap();
        assert!(admin_do_worktree(&wt).unwrap_err().contains("não aponta de volta"));
        assert!(admin_do_worktree(&c).is_err());
    }

    #[test]
    fn config_local_suspeita_bloqueia_antes_do_git() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let marca = e.base.join("rodou.txt");
        let cfg = c.join(".git").join("config");
        let mut texto = fs::read_to_string(&cfg).unwrap();
        texto.push_str(&format!("[filter \"x\"]\n\tclean = cmd /c echo x> \"{}\"\n", marca.display()));
        fs::write(&cfg, texto).unwrap();
        fs::write(c.join(".gitattributes"), "*.txt filter=x\n").unwrap();
        let s = classify(&c, now());
        assert_eq!(s, WtStatus::ConfigSuspeita { chave: "filter.x.clean".into() });
        assert!(!s.removivel());
        assert_eq!(s.motivo(), "config local não confiável (filter.x.clean)");
        assert!(!marca.exists());
    }

    #[test]
    fn ler_item_accepts_only_real_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).map(copias::sem_prefixo).unwrap();
        let raiz = base.join("wt");
        let fora = base.join("fora");
        fs::create_dir_all(raiz.join("a").join("b")).unwrap();
        fs::create_dir_all(fora.join("dentro")).unwrap();
        fs::write(raiz.join("f.txt"), b"x").unwrap();
        let st = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(raiz.join("j")).arg(&fora).output().unwrap();
        assert!(st.status.success());
        let item = ler_item(&raiz.join("a"), None, now()).unwrap();
        assert_eq!(item.caminho, raiz.join("a"));
        assert_eq!(item.nome, "a");
        assert!(ler_item(&raiz.join("a").join("b"), None, now()).is_ok());
        for ruim in [
            raiz.join("j"),
            raiz.join("j").join("dentro"),
            raiz.join("f.txt"),
            raiz.join("nao-existe"),
            PathBuf::from("C:\\"),
            PathBuf::from("C:\\Windows\\System32"),
        ] {
            assert_eq!(ler_item(&ruim, None, now()).unwrap_err(), "caminho não permitido", "{ruim:?}");
        }
        assert!(ler_item(&raiz, Some(&raiz), now()).is_err());
    }

    #[test]
    fn clean_pushed_clone_is_removable() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let s = classify(&c, now());
        assert_eq!(s, WtStatus::CloneLimpo);
        assert!(s.removivel());
    }

    #[test]
    fn dirty_clone_is_alteracoes() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        fs::write(c.join("a.txt"), "changed").unwrap();
        assert_eq!(classify(&c, now()), WtStatus::Alteracoes);
        fs::write(c.join("new.txt"), "x").unwrap();
        assert!(!classify(&c, now()).removivel());
    }

    #[test]
    fn ahead_branch_is_sempush_1() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        fs::write(c.join("b.txt"), "b").unwrap();
        g(&c, &["add", "."]);
        g(&c, &["commit", "-m", "b"]);
        assert_eq!(classify(&c, now()), WtStatus::SemPush { commits: 1 });
    }

    #[test]
    fn branch_without_upstream_is_semupstream() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        g(&c, &["branch", "feature"]);
        assert_eq!(classify(&c, now()), WtStatus::SemUpstream { branch: "feature".into() });
    }

    #[test]
    fn stash_blocks() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        fs::write(c.join("a.txt"), "changed").unwrap();
        g(&c, &["stash"]);
        assert_eq!(classify(&c, now()), WtStatus::TemStash);
    }

    #[test]
    fn linked_worktree_clean_is_removable_and_remove_keeps_branch() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        g(&wt, &["push", "-u", "origin", "feat"]);
        let s = classify(&wt, now());
        assert_eq!(s, WtStatus::WorktreeLimpo);
        let item = WtItem { caminho: wt.clone(), nome: "wt1".into(), status: s };
        let destino = quarentena(&e, &item).unwrap();
        assert!(!wt.exists());
        assert!(destino.join("a.txt").exists());
        let branches = g(&c, &["branch", "--list", "feat"]);
        assert!(branches.contains("feat"));
        assert!(!g(&c, &["worktree", "list", "--porcelain"]).contains("wt1"));
    }

    #[test]
    fn linked_worktree_ahead_is_sempush() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        g(&wt, &["push", "-u", "origin", "feat"]);
        fs::write(wt.join("z.txt"), "z").unwrap();
        g(&wt, &["add", "."]);
        g(&wt, &["commit", "-m", "z"]);
        assert_eq!(classify(&wt, now()), WtStatus::SemPush { commits: 1 });
    }

    #[test]
    fn clone_with_linked_worktree_blocks() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        assert_eq!(classify(&c, now()), WtStatus::TemWorktreesLigados);
    }

    #[test]
    fn ignored_env_file_blocks() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        fs::write(c.join(".gitignore"), ".env\n").unwrap();
        g(&c, &["add", "."]);
        g(&c, &["commit", "-m", "ignore"]);
        g(&c, &["push"]);
        fs::write(c.join(".env"), "SECRET=1").unwrap();
        assert_eq!(classify(&c, now()), WtStatus::ArquivoLocal { nome: ".env".into() });
    }

    #[test]
    fn ignored_build_dir_does_not_block() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        fs::write(c.join(".gitignore"), "build/\n").unwrap();
        g(&c, &["add", "."]);
        g(&c, &["commit", "-m", "ignore"]);
        g(&c, &["push"]);
        fs::create_dir_all(c.join("build")).unwrap();
        fs::write(c.join("build").join("out.bin"), "x").unwrap();
        assert_eq!(classify(&c, now()), WtStatus::CloneLimpo);
    }

    #[test]
    fn nogit_recent_not_removable() {
        let e = env();
        let d = e.base.join("plain");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("f.txt"), "x").unwrap();
        let s = classify(&d, now());
        assert_eq!(s, WtStatus::SemGit { mexido_recente: true });
        assert!(!s.removivel());
    }

    #[test]
    fn nogit_old_is_never_removable() {
        let e = env();
        let d = e.base.join("plain");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("f.txt"), "x").unwrap();
        let s = classify(&d, now() + Duration::from_secs(7 * 3600));
        assert_eq!(s, WtStatus::SemGit { mexido_recente: false });
        assert!(!s.removivel());
    }

    #[test]
    fn timeout_kills_hung_command() {
        let mut cmd = Command::new("ping");
        cmd.args(["-n", "60", "127.0.0.1"]);
        let start = Instant::now();
        let r = run_with_timeout(cmd, Duration::from_secs(1));
        assert!(start.elapsed() < Duration::from_secs(3));
        assert!(r.unwrap_err().contains("não respondeu"));
        std::thread::sleep(Duration::from_millis(300));
        let mut sys = System::new().unwrap();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always));
        let alive = sys.processes().values().any(|p| {
            let cmd = p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ");
            p.name().to_string_lossy().eq_ignore_ascii_case("ping.exe") && cmd.contains("-n 60 127.0.0.1")
        });
        assert!(!alive);
    }

    #[test]
    fn remove_rechecks() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let item = WtItem { caminho: c.clone(), nome: "c1".into(), status: classify(&c, now()) };
        assert!(item.status.removivel());
        fs::write(c.join("a.txt"), "dirty").unwrap();
        assert!(quarentena(&e, &item).is_err());
        assert!(c.exists());
    }

    #[test]
    fn clone_goes_to_quarantine_on_the_same_volume() {
        let e = env();
        let c = clone_pushed(&e, "c1");
        let item = WtItem { caminho: c.clone(), nome: "c1".into(), status: classify(&c, now()) };
        let destino = quarentena(&e, &item).unwrap();
        assert!(!c.exists());
        assert!(destino.starts_with(e.base.join(".q")));
        assert!(destino.join(".git").is_dir());
    }

    #[test]
    fn junction_is_broken() {
        let e = env();
        let target = e.base.join("target");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.txt"), "x").unwrap();
        let link = e.base.join("link");
        let st = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&target).output().unwrap();
        assert!(st.status.success());
        let s = classify(&link, now());
        assert_eq!(s, WtStatus::Quebrado { erro: "é um atalho".into() });
        assert!(!s.removivel());
        assert!(target.join("keep.txt").exists());
    }

    #[test]
    fn remove_does_not_follow_junction_inside_nogit() {
        let e = env();
        let target = e.base.join("target");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.txt"), "x").unwrap();
        let d = e.base.join("plain");
        fs::create_dir_all(&d).unwrap();
        let link = d.join("lnk");
        let st = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&target).output().unwrap();
        assert!(st.status.success());
        let item = WtItem { caminho: d.clone(), nome: "plain".into(), status: WtStatus::SemGit { mexido_recente: false } };
        assert!(quarentena(&e, &item).is_err());
        assert!(d.exists());
        fs::remove_dir_all(&d).unwrap();
        assert!(!d.exists());
        assert!(target.join("keep.txt").exists());
    }

    fn ready_clone(e: &Env) -> PathBuf {
        clone_pushed(e, "c1")
    }

    fn commit_push(c: &Path, msg: &str) {
        g(c, &["add", "."]);
        g(c, &["commit", "-m", msg]);
        g(c, &["push"]);
    }

    #[test]
    fn nogit_folder_with_nested_clone_blocks() {
        let e = env();
        let d = e.base.join("plain");
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("f.txt"), "x").unwrap();
        g(&d.join("sub"), &["init"]);
        let s = classify(&d, now() + Duration::from_secs(7 * 3600));
        assert_eq!(s, WtStatus::ContemRepos { n: 1 });
        assert!(!s.removivel());
    }

    #[test]
    fn detached_head_commits_block() {
        let e = env();
        let c = ready_clone(&e);
        g(&c, &["checkout", "--detach"]);
        fs::write(c.join("d.txt"), "d").unwrap();
        g(&c, &["add", "."]);
        g(&c, &["commit", "-m", "d"]);
        assert_eq!(classify(&c, now()), WtStatus::SemPush { commits: 1 });
    }

    #[test]
    fn detached_head_at_pushed_commit_is_clean() {
        let e = ready_env();
        assert_eq!(classify(&e.1, now()), WtStatus::CloneLimpo);
    }

    fn ready_env() -> (Env, PathBuf) {
        let e = env();
        let c = clone_pushed(&e, "c1");
        g(&c, &["checkout", "--detach"]);
        (e, c)
    }

    #[test]
    fn rebase_in_progress_blocks() {
        let e = env();
        let c = ready_clone(&e);
        fs::create_dir(c.join(".git").join("rebase-merge")).unwrap();
        assert!(matches!(classify(&c, now()), WtStatus::OperacaoEmAndamento { .. }));
    }

    #[test]
    fn unpushed_tag_blocks() {
        let e = env();
        let c = ready_clone(&e);
        g(&c, &["checkout", "--detach"]);
        fs::write(c.join("t.txt"), "t").unwrap();
        g(&c, &["add", "."]);
        g(&c, &["commit", "-m", "t"]);
        g(&c, &["tag", "v1"]);
        g(&c, &["checkout", "main"]);
        assert_eq!(classify(&c, now()), WtStatus::SemPush { commits: 1 });
    }

    #[test]
    fn submodule_blocks() {
        let e = env();
        let c = ready_clone(&e);
        fs::write(c.join(".gitmodules"), "[submodule \"x\"]\n\tpath = x\n\turl = ../x\n").unwrap();
        commit_push(&c, "mods");
        assert_eq!(classify(&c, now()), WtStatus::TemSubmodulos);
    }

    #[test]
    fn nested_repo_in_ignored_dir_blocks() {
        let e = env();
        let c = ready_clone(&e);
        fs::write(c.join(".gitignore"), "vendor/\n").unwrap();
        commit_push(&c, "ignore");
        fs::create_dir_all(c.join("vendor").join("inner")).unwrap();
        g(&c.join("vendor").join("inner"), &["init"]);
        assert_eq!(classify(&c, now()), WtStatus::ContemRepos { n: 1 });
    }

    #[test]
    fn skip_worktree_blocks() {
        let e = env();
        let c = ready_clone(&e);
        g(&c, &["update-index", "--skip-worktree", "a.txt"]);
        assert_eq!(classify(&c, now()), WtStatus::Alteracoes);
    }

    #[test]
    fn deleted_local_remote_blocks() {
        let e = env();
        let c = ready_clone(&e);
        fs::remove_dir_all(&e.remote).unwrap();
        let s = classify(&c, now());
        assert_eq!(s, WtStatus::RemotoSumiu { nome: "origin".into() });
        assert!(!s.removivel());
    }

    #[test]
    fn locked_worktree_blocks() {
        let e = env();
        let c = ready_clone(&e);
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        g(&wt, &["push", "-u", "origin", "feat"]);
        g(&c, &["worktree", "lock", wt.to_str().unwrap()]);
        assert_eq!(classify(&wt, now()), WtStatus::WorktreeTravado);
    }

    #[test]
    fn local_json_secret_blocks_but_tracked_env_does_not() {
        let e = env();
        let c = ready_clone(&e);
        fs::write(c.join(".env.example"), "A=1").unwrap();
        commit_push(&c, "env example");
        assert_eq!(classify(&c, now()), WtStatus::CloneLimpo);
        fs::write(c.join(".gitignore"), "*.local.json\n").unwrap();
        commit_push(&c, "ignore");
        fs::write(c.join("settings.local.json"), "{}").unwrap();
        assert_eq!(classify(&c, now()), WtStatus::ArquivoLocal { nome: "settings.local.json".into() });
    }

    #[test]
    fn bare_repo_folder_blocks() {
        let e = env();
        assert_eq!(classify(&e.remote, now() + Duration::from_secs(7 * 3600)), WtStatus::ContemRepos { n: 1 });
    }

    #[test]
    fn nogit_with_env_blocks() {
        let e = env();
        let d = e.base.join("plain");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(".env"), "A=1").unwrap();
        let s = classify(&d, now() + Duration::from_secs(7 * 3600));
        assert_eq!(s, WtStatus::ArquivoLocal { nome: ".env".into() });
    }

    #[test]
    fn junction_inside_worktree_target_survives() {
        let e = env();
        let c = ready_clone(&e);
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        fs::write(wt.join(".gitignore"), "cache/\n").unwrap();
        g(&wt, &["add", "."]);
        g(&wt, &["commit", "-m", "ignore"]);
        g(&wt, &["push", "-u", "origin", "feat"]);
        let target = e.base.join("outside");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("keep.txt"), "x").unwrap();
        fs::create_dir_all(wt.join("cache")).unwrap();
        let st = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(wt.join("cache").join("lnk")).arg(&target).output().unwrap();
        assert!(st.status.success());
        let s = classify(&wt, now());
        assert_eq!(s, WtStatus::WorktreeLimpo);
        let item = WtItem { caminho: wt.clone(), nome: "wt1".into(), status: s };
        let destino = quarentena(&e, &item).unwrap();
        assert!(!wt.exists());
        fs::remove_dir_all(&destino).unwrap();
        assert!(target.join("keep.txt").exists());
        assert!(g(&c, &["branch", "--list", "feat"]).contains("feat"));
        assert!(!g(&c, &["worktree", "list", "--porcelain"]).contains("wt1"));
    }
}
