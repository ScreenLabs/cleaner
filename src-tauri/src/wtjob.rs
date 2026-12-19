use crate::copias::{self, Copia, Tipo};
use crate::rules::Rules;
use crate::worktrees::{self, WtStatus};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FaseWt {
    #[default]
    Parado,
    Procurando,
    Classificando,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WtLinha {
    pub caminho: PathBuf,
    pub nome: String,
    pub repo: PathBuf,
    pub repo_nome: String,
    pub tipo: Tipo,
    pub removivel: bool,
    pub motivo: String,
    pub ultimo_commit: Option<i64>,
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct WtEstado {
    pub rodando: bool,
    pub geracao: u64,
    pub fase: FaseWt,
    pub total: usize,
    pub classificadas: usize,
    pub atual: Option<String>,
    pub itens: Vec<WtLinha>,
    pub concluido_em: Option<DateTime<Utc>>,
    pub medido_em: Option<DateTime<Utc>>,
}

#[derive(Default)]
pub struct WtJob {
    estado: Mutex<WtEstado>,
}

fn nome_de(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

pub const RECONSTRUIVEIS: [&str; 13] =
    ["node_modules", "target", "build", "dist", "out", ".gradle", ".venv", "venv", "__pycache__", ".next", ".turbo", "bin", "obj"];
const DIA: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Portao {
    pub permitir_clones: bool,
    pub dias: i64,
}

impl Portao {
    pub fn de(r: &Rules) -> Portao {
        let r = r.sanitized();
        Portao { permitir_clones: r.permitir_remover_clones, dias: r.copias_inatividade_dias }
    }
}

impl Default for Portao {
    fn default() -> Self {
        Portao::de(&Rules::default())
    }
}

pub fn ultimo_commit(p: &Path) -> Option<i64> {
    worktrees::liberar_git(p).ok()?;
    worktrees::git(p, &["log", "-1", "--no-mailmap", "--format=%ct"]).ok()?.trim().parse().ok()
}

fn modificado(p: &Path) -> Option<SystemTime> {
    std::fs::symlink_metadata(p).ok()?.modified().ok()
}

pub const LIMITE_ENTRADAS: usize = 20_000;
pub const PROFUNDIDADE_MTIME: usize = 4;
pub const GRANDE_DEMAIS: &str = "pasta grande demais para conferir";

fn andar(dir: &Path, nivel: usize, conta: &mut usize, limite: usize, max: &mut Option<SystemTime>) -> Result<bool, String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Ok(false) };
    for e in rd {
        let Ok(e) = e else { return Ok(false) };
        *conta += 1;
        if *conta > limite {
            return Err(GRANDE_DEMAIS.into());
        }
        let caminho = e.path();
        let Ok(m) = std::fs::symlink_metadata(&caminho) else { return Ok(false) };
        if m.is_dir() && reconstruivel(&e.file_name().to_string_lossy()) {
            continue;
        }
        let Ok(t) = m.modified() else { return Ok(false) };
        *max = Some(max.map_or(t, |x| x.max(t)));
        let atalho = m.file_attributes() & 0x400 != 0;
        let eh_git = nivel == 1 && e.file_name().eq_ignore_ascii_case(".git");
        if m.is_dir() && !atalho && !eh_git && nivel < PROFUNDIDADE_MTIME && !andar(&caminho, nivel + 1, conta, limite, max)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn mais_recente_com(pasta: &Path, limite: usize) -> Result<Option<SystemTime>, String> {
    let mut max = None;
    if let Some(g) = copias::dir_git(pasta) {
        for f in ["index", "HEAD"] {
            if let Some(t) = modificado(&g.join(f)) {
                max = Some(max.map_or(t, |x: SystemTime| x.max(t)));
            }
        }
    }
    let mut conta = 0;
    Ok(if andar(pasta, 1, &mut conta, limite, &mut max)? { max } else { None })
}

pub fn mais_recente(pasta: &Path) -> Result<Option<SystemTime>, String> {
    mais_recente_com(pasta, LIMITE_ENTRADAS)
}

pub fn inativa(ultimo: Option<i64>, recente: Option<SystemTime>, agora: SystemTime, dias: i64) -> bool {
    let Some(limite) = agora.checked_sub(std::time::Duration::from_secs(dias.max(0) as u64 * DIA)) else { return false };
    let limite_s = limite.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    ultimo.is_some_and(|c| c <= limite_s) && recente.is_some_and(|m| m <= limite)
}

pub fn reconstruivel(nome: &str) -> bool {
    RECONSTRUIVEIS.iter().any(|r| nome.eq_ignore_ascii_case(r))
}

pub fn ignorados_que_bloqueiam(saida: &str) -> Vec<String> {
    saida
        .split('\0')
        .filter_map(|e| e.strip_prefix("!! "))
        .filter(|p| !p.trim_end_matches('/').is_empty())
        .filter(|p| !(p.ends_with('/') && reconstruivel(p.trim_end_matches('/').rsplit('/').next().unwrap_or(""))))
        .map(|p| p.trim_end_matches('/').to_string())
        .collect()
}

pub fn portao(c: &Copia, status: &WtStatus, ultimo: Option<i64>, p: &Portao, agora: SystemTime) -> Result<(), String> {
    match (c.tipo, status) {
        (_, WtStatus::SemGit { .. }) => return Err("a pasta não tem mais git".into()),
        (Tipo::Worktree, WtStatus::WorktreeLimpo) => {
            if !copias::eh_repo(&c.repo) {
                return Err("o repositório principal não existe mais".into());
            }
        }
        (Tipo::Clone, WtStatus::CloneLimpo) => {
            if !p.permitir_clones {
                return Err("clone completo; para remover, ligue \"Permitir remover clones completos\" em Ajustes".into());
            }
        }
        (_, s) if !s.removivel() => return Err(s.motivo()),
        _ => return Err("o tipo da cópia não confere com o que foi encontrado".into()),
    }
    if !inativa(ultimo, mais_recente(&c.caminho)?, agora, p.dias) {
        return Err(format!("usada nos últimos {} dias", p.dias));
    }
    worktrees::liberar_git(&c.caminho).map_err(|s| s.motivo())?;
    let saida = worktrees::git(
        &c.caminho,
        &["status", "--porcelain=v1", "--untracked-files=normal", "--ignored=matching", "--ignore-submodules=all", "-z"],
    )?;
    let bloqueiam = ignorados_que_bloqueiam(&saida);
    if !bloqueiam.is_empty() {
        let mais = if bloqueiam.len() > 3 { format!(" e mais {}", bloqueiam.len() - 3) } else { String::new() };
        return Err(format!("tem arquivos ignorados que não se recriam: {}{mais}", bloqueiam[..bloqueiam.len().min(3)].join(", ")));
    }
    Ok(())
}

pub fn classificar(c: &Copia, p: &Portao, agora: SystemTime) -> WtLinha {
    let status = if c.travado {
        match worktrees::liberar_git(&c.caminho) {
            Ok(_) => WtStatus::WorktreeTravado,
            Err(s) => s,
        }
    } else {
        worktrees::classify(&c.caminho, agora)
    };
    let ultimo = if status.removivel() { ultimo_commit(&c.caminho) } else { None };
    let (removivel, motivo) = match portao(c, &status, ultimo, p, agora) {
        Ok(()) => (true, status.motivo()),
        Err(m) => (false, m),
    };
    WtLinha {
        caminho: c.caminho.clone(),
        nome: nome_de(&c.caminho),
        repo: c.repo.clone(),
        repo_nome: nome_de(&c.repo),
        tipo: c.tipo,
        removivel,
        motivo,
        ultimo_commit: ultimo,
        bytes: None,
    }
}

impl WtJob {
    fn e(&self) -> MutexGuard<'_, WtEstado> {
        self.estado.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn ler(&self) -> WtEstado {
        self.e().clone()
    }

    fn reservar(&self) -> Option<u64> {
        let mut e = self.e();
        if e.rodando {
            return None;
        }
        e.rodando = true;
        e.geracao += 1;
        e.fase = FaseWt::Procurando;
        e.total = 0;
        e.classificadas = 0;
        e.atual = None;
        e.itens.clear();
        Some(e.geracao)
    }

    pub fn iniciar<F>(self: &Arc<Self>, portao: Portao, descobrir: F) -> Result<u64, String>
    where
        F: FnOnce() -> Vec<Copia> + Send + 'static,
    {
        let Some(geracao) = self.reservar() else { return Ok(self.e().geracao) };
        let job = self.clone();
        let lancado = std::thread::Builder::new().name("cleaner-copias".into()).spawn(move || job.rodar(descobrir(), &portao));
        if let Err(e) = lancado {
            let mut e2 = self.e();
            e2.rodando = false;
            e2.fase = FaseWt::Parado;
            return Err(format!("não foi possível procurar as cópias de projetos: {e}"));
        }
        Ok(geracao)
    }

    pub fn rodar(&self, copias: Vec<Copia>, portao: &Portao) {
        {
            let mut e = self.e();
            e.fase = FaseWt::Classificando;
            e.total = copias.len();
        }
        let agora = SystemTime::now();
        for c in &copias {
            self.e().atual = Some(nome_de(&c.caminho));
            let linha = classificar(c, portao, agora);
            let mut e = self.e();
            e.itens.push(linha);
            e.classificadas += 1;
        }
        let mut e = self.e();
        e.rodando = false;
        e.fase = FaseWt::Parado;
        e.atual = None;
        e.concluido_em = Some(Utc::now());
    }

    pub fn permitido(&self, caminho: &Path) -> Option<WtLinha> {
        let real = std::fs::canonicalize(caminho).map(copias::sem_prefixo).unwrap_or_else(|_| caminho.to_path_buf());
        let k = copias::chave(&real);
        self.e().itens.iter().find(|l| copias::chave(&l.caminho) == k).cloned()
    }

    pub fn esquecer_sumidas(&self) {
        self.e().itens.retain(|l| std::fs::symlink_metadata(&l.caminho).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git_init(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        let ok = Command::new("git").args(["init", "-q"]).current_dir(dir).status().unwrap();
        assert!(ok.success());
    }

    #[test]
    fn rodar_classifica_todas_e_lembra_so_as_da_varredura() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        git_init(&a);
        git_init(&b);
        let job = Arc::new(WtJob::default());
        assert_eq!(job.reservar(), Some(1));
        assert_eq!(job.reservar(), None);
        assert_eq!(job.ler().fase, FaseWt::Procurando);
        job.rodar(copias::de_repos(&[a.clone(), b.clone()]), &Portao::default());
        let e = job.ler();
        assert!(!e.rodando);
        assert_eq!(e.fase, FaseWt::Parado);
        assert_eq!((e.total, e.classificadas), (2, 2));
        assert_eq!(e.itens.iter().map(|l| l.nome.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(e.itens.iter().all(|l| l.tipo == Tipo::Clone && l.ultimo_commit.is_none() && l.bytes.is_none()));
        assert!(e.concluido_em.is_some());
        assert!(job.permitido(&d.path().join("A")).is_some());
        assert!(job.permitido(&d.path().join("c")).is_none());

        std::fs::remove_dir_all(&a).unwrap();
        job.esquecer_sumidas();
        assert_eq!(job.ler().itens.len(), 1);
        assert!(job.permitido(&a).is_none());
    }

    #[test]
    fn worktree_travado_nunca_e_removivel() {
        use crate::worktrees::apoio::*;
        use crate::worktrees::WtStatus;
        let e = env();
        let c = clone_pushed(&e, "c1");
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        g(&wt, &["push", "-u", "origin", "feat"]);
        g(&c, &["worktree", "lock", wt.to_str().unwrap()]);
        let travado = Copia { caminho: wt.clone(), repo: c.clone(), tipo: Tipo::Worktree, travado: true };
        let solto = Copia { travado: false, ..travado.clone() };
        for copia in [&travado, &solto] {
            let l = classificar(copia, &Portao::default(), SystemTime::now() + DIAS_8);
            assert!(!l.removivel);
            assert_eq!(l.motivo, WtStatus::WorktreeTravado.motivo());
            assert_eq!(l.ultimo_commit, None);
        }
        let info = c.join(".git").join("objects").join("info");
        std::fs::create_dir_all(&info).unwrap();
        std::fs::write(info.join("alternates"), "//host/share/objects\n").unwrap();
        let l = classificar(&travado, &Portao::default(), SystemTime::now() + DIAS_8);
        assert_eq!(l.motivo, WtStatus::ObjetosDeFora.motivo());
        assert_eq!(l.ultimo_commit, None);
        assert_eq!(ultimo_commit(&wt), None);
        assert_eq!(ultimo_commit(&c), None);
        std::fs::remove_file(info.join("alternates")).unwrap();
        assert!(ultimo_commit(&c).is_some());
    }

    #[test]
    fn ultimo_commit_so_depois_do_portao_de_arquivos() {
        use crate::worktrees::apoio::*;
        use crate::worktrees::WtStatus;
        let e = env();
        let c = clone_pushed(&e, "c1");
        assert!(ultimo_commit(&c).is_some());
        let cfg = c.join(".git").join("config");
        let original = std::fs::read_to_string(&cfg).unwrap();
        for extra in [
            "[mailmap]\n\tfile = //host/share/m\n",
            "[mailmap]\n\tblob = HEAD:.mailmap\n",
            "[x]\n\ty = \\\\\\\\host\\\\share\n",
            "[x]\n\ty = file://host/share\n",
        ] {
            std::fs::write(&cfg, format!("{original}{extra}")).unwrap();
            assert_eq!(ultimo_commit(&c), None, "{extra}");
            assert!(matches!(worktrees::classify(&c, SystemTime::now()), WtStatus::ConfigSuspeita { .. }), "{extra}");
        }
        std::fs::write(&cfg, &original).unwrap();
        let copia = Copia { caminho: c.clone(), repo: c.clone(), tipo: Tipo::Clone, travado: false };
        std::fs::write(c.join("novo.txt"), "x").unwrap();
        let l = classificar(&copia, &Portao::default(), SystemTime::now() + DIAS_8);
        assert_eq!(l.motivo, WtStatus::Alteracoes.motivo());
        assert_eq!(l.ultimo_commit, None);
    }

    const DIAS_8: std::time::Duration = std::time::Duration::from_secs(8 * 86_400);

    #[test]
    fn inatividade_exige_commit_e_arquivos_velhos() {
        let agora = SystemTime::now();
        let s = |t: SystemTime| t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let velho = agora - DIAS_8;
        assert!(inativa(Some(s(velho)), Some(velho), agora, 7));
        assert!(!inativa(Some(s(agora)), Some(velho), agora, 7));
        assert!(!inativa(Some(s(velho)), Some(agora), agora, 7));
        assert!(!inativa(None, Some(velho), agora, 7));
        assert!(!inativa(Some(s(velho)), None, agora, 7));
        assert!(!inativa(Some(s(velho)), Some(velho), agora, 9));
    }

    fn mudar_hora(p: &Path, t: SystemTime) {
        use std::os::windows::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new().access_mode(0x100).custom_flags(0x0200_0000 | 0x0020_0000).open(p).unwrap();
        f.set_modified(t).unwrap();
    }

    fn envelhecer(p: &Path, t: SystemTime) {
        for e in std::fs::read_dir(p).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                envelhecer(&e.path(), t);
            }
            mudar_hora(&e.path(), t);
        }
    }

    #[test]
    fn mtime_olha_ate_4_niveis_e_tem_limite() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let fundo = r.join("a").join("b").join("c");
        std::fs::create_dir_all(fundo.join("d").join("e")).unwrap();
        std::fs::write(fundo.join("n4.txt"), b"x").unwrap();
        std::fs::write(fundo.join("d").join("n5.txt"), b"x").unwrap();
        let velho = SystemTime::now() - DIAS_8 - DIAS_8;
        let novo = SystemTime::now() + DIAS_8;
        envelhecer(r, velho);
        assert_eq!(mais_recente(r).unwrap(), Some(velho));
        mudar_hora(&fundo.join("d").join("n5.txt"), novo);
        assert_eq!(mais_recente(r).unwrap(), Some(velho));
        mudar_hora(&fundo.join("n4.txt"), novo);
        assert_eq!(mais_recente(r).unwrap(), Some(novo));
        assert_eq!(mais_recente_com(r, 3).unwrap_err(), GRANDE_DEMAIS);
        assert!(mais_recente_com(r, 6).is_ok());
    }

    #[test]
    fn pastas_reconstruiveis_nao_contam_no_mtime_nem_no_limite() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::write(r.join("a.txt"), b"x").unwrap();
        for nome in ["node_modules", "app\\target"] {
            let p = r.join(nome).join("pkg");
            std::fs::create_dir_all(&p).unwrap();
            for i in 0..25 {
                std::fs::write(p.join(format!("{i}.js")), b"").unwrap();
            }
        }
        let velho = SystemTime::now() - DIAS_8 - DIAS_8;
        envelhecer(r, velho);
        mudar_hora(&r.join("node_modules"), SystemTime::now());
        mudar_hora(&r.join("node_modules").join("pkg").join("0.js"), SystemTime::now());
        assert_eq!(mais_recente_com(r, 10).unwrap(), Some(velho));
        let fora = r.join("muitos");
        std::fs::create_dir_all(&fora).unwrap();
        for i in 0..25 {
            std::fs::write(fora.join(format!("{i}")), b"").unwrap();
        }
        assert_eq!(mais_recente_com(r, 10).unwrap_err(), GRANDE_DEMAIS);
    }

    #[test]
    fn pasta_grande_demais_nao_sai() {
        let d = tempfile::tempdir().unwrap();
        let c = Copia { caminho: d.path().to_path_buf(), repo: d.path().to_path_buf(), tipo: Tipo::Clone, travado: false };
        for i in 0..(LIMITE_ENTRADAS + 1) {
            std::fs::write(d.path().join(format!("{i}")), b"").unwrap();
        }
        let p = Portao { permitir_clones: true, dias: 7 };
        assert_eq!(portao(&c, &WtStatus::CloneLimpo, Some(0), &p, SystemTime::now() + DIAS_8).unwrap_err(), GRANDE_DEMAIS);
    }

    #[test]
    fn so_ignorados_reconstruiveis_passam() {
        let saida = "!! node_modules/\0!! app/build/\0!! .venv/\0!! src/Obj/\0";
        assert!(ignorados_que_bloqueiam(saida).is_empty());
        let saida = "!! .env\0!! node_modules/\0!! .idea/\0!! notas.txt\0!! dados/x.db\0?? novo.txt\0";
        assert_eq!(ignorados_que_bloqueiam(saida), [".env", ".idea", "notas.txt", "dados/x.db"]);
        assert_eq!(ignorados_que_bloqueiam("!! bin/.env\0!! node_modules/a.js\0!! build\0"), ["bin/.env", "node_modules/a.js", "build"]);
    }

    #[test]
    fn tipo_tem_que_bater_com_o_status() {
        let d = tempfile::tempdir().unwrap();
        let p = Portao { permitir_clones: true, dias: 7 };
        let agora = SystemTime::now();
        let clone = Copia { caminho: d.path().to_path_buf(), repo: d.path().to_path_buf(), tipo: Tipo::Clone, travado: false };
        let wt = Copia { tipo: Tipo::Worktree, repo: d.path().join("sumiu"), ..clone.clone() };
        assert!(portao(&clone, &WtStatus::WorktreeLimpo, None, &p, agora).unwrap_err().contains("não confere"));
        assert!(portao(&wt, &WtStatus::CloneLimpo, None, &p, agora).unwrap_err().contains("não confere"));
        assert_eq!(portao(&clone, &WtStatus::SemGit { mexido_recente: false }, None, &p, agora).unwrap_err(), "a pasta não tem mais git");
        assert_eq!(portao(&wt, &WtStatus::WorktreeLimpo, None, &p, agora).unwrap_err(), "o repositório principal não existe mais");
        assert_eq!(portao(&clone, &WtStatus::Alteracoes, None, &p, agora).unwrap_err(), WtStatus::Alteracoes.motivo());
    }

    #[test]
    fn clone_completo_so_com_a_chave_e_depois_de_parado() {
        use crate::worktrees::apoio::*;
        let e = env();
        let c = clone_pushed(&e, "c1");
        let copia = Copia { caminho: c.clone(), repo: c.clone(), tipo: Tipo::Clone, travado: false };
        let agora = SystemTime::now();
        let l = classificar(&copia, &Portao::default(), agora + DIAS_8);
        assert!(!l.removivel);
        assert!(l.motivo.contains("Permitir remover clones completos"), "{}", l.motivo);
        let liberado = Portao { permitir_clones: true, dias: 7 };
        let l = classificar(&copia, &liberado, agora);
        assert!(!l.removivel);
        assert_eq!(l.motivo, "usada nos últimos 7 dias");
        let l = classificar(&copia, &liberado, agora + DIAS_8);
        assert!(l.removivel, "{}", l.motivo);
        assert!(l.ultimo_commit.is_some());

        std::fs::write(c.join(".gitignore"), "*.log\nbuild/\n").unwrap();
        g(&c, &["add", "."]);
        g(&c, &["commit", "-m", "ignore"]);
        g(&c, &["push"]);
        std::fs::create_dir_all(c.join("build")).unwrap();
        std::fs::write(c.join("build").join("x.bin"), b"x").unwrap();
        assert!(classificar(&copia, &liberado, agora + DIAS_8).removivel);
        std::fs::write(c.join("debug.log"), b"x").unwrap();
        let l = classificar(&copia, &liberado, agora + DIAS_8);
        assert!(!l.removivel);
        assert_eq!(l.motivo, "tem arquivos ignorados que não se recriam: debug.log");
        g(&c, &["config", "status.showUntrackedFiles", "no"]);
        let l = classificar(&copia, &liberado, agora + DIAS_8);
        assert!(!l.removivel);
        assert_eq!(l.motivo, "tem arquivos ignorados que não se recriam: debug.log");
        std::fs::remove_file(c.join("debug.log")).unwrap();
        assert!(classificar(&copia, &liberado, agora + DIAS_8).removivel);
        std::fs::write(c.join(".gitignore"), "*.log\nbuild/\nnode_modules/\n").unwrap();
        std::fs::create_dir_all(c.join("pkg")).unwrap();
        std::fs::write(c.join("pkg").join("package.json"), b"{}").unwrap();
        g(&c, &["add", "."]);
        g(&c, &["commit", "-m", "nm"]);
        g(&c, &["push"]);
        let nm = c.join("pkg").join("node_modules").join("a").join("b");
        std::fs::create_dir_all(&nm).unwrap();
        std::fs::write(nm.join("c.js"), b"x").unwrap();
        std::fs::write(c.join("pkg").join("node_modules").join("d.js"), b"x").unwrap();
        let saida = worktrees::git(&c, &["status", "--porcelain=v1", "--untracked-files=normal", "--ignored=matching", "-z"]).unwrap();
        let ignorados: Vec<&str> = saida.split('\0').filter(|e| e.starts_with("!! ")).collect();
        assert!(ignorados.contains(&"!! pkg/node_modules/"), "{ignorados:?}");
        assert!(!ignorados.iter().any(|e| e.contains("c.js") || e.contains("d.js")), "{ignorados:?}");
        assert!(classificar(&copia, &liberado, agora + DIAS_8).removivel);
        std::fs::write(c.join(".gitignore"), "*.log\nbuild/\nnode_modules/\n.env\n*.key\n").unwrap();
        g(&c, &["add", "."]);
        g(&c, &["commit", "-m", "env"]);
        g(&c, &["push"]);
        assert!(classificar(&copia, &liberado, agora + DIAS_8).removivel);
        std::fs::create_dir_all(c.join("bin")).unwrap();
        std::fs::write(c.join("bin").join(".env"), b"SEGREDO=1").unwrap();
        let l = classificar(&copia, &liberado, agora + DIAS_8);
        assert!(!l.removivel);
        assert!(l.motivo.contains("bin/.env"), "{}", l.motivo);
        let st = ["status", "--porcelain=v1", "--untracked-files=normal", "--ignored=matching", "--ignore-submodules=all", "-z"];
        assert_eq!(ignorados_que_bloqueiam(&worktrees::git(&c, &st).unwrap()), ["bin/.env"]);
        std::fs::remove_dir_all(c.join("bin")).unwrap();
        std::fs::create_dir_all(c.join("out")).unwrap();
        std::fs::write(c.join("out").join("prod.key"), b"k").unwrap();
        let l = classificar(&copia, &liberado, agora + DIAS_8);
        assert_eq!(l.motivo, "tem arquivos ignorados que não se recriam: out/prod.key");
    }

    #[test]
    fn worktree_ligado_limpo_passa_sem_a_chave() {
        use crate::worktrees::apoio::*;
        let e = env();
        let c = clone_pushed(&e, "c1");
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        g(&wt, &["push", "-u", "origin", "feat"]);
        let copia = Copia { caminho: wt.clone(), repo: c.clone(), tipo: Tipo::Worktree, travado: false };
        let l = classificar(&copia, &Portao::default(), SystemTime::now() + DIAS_8);
        assert!(l.removivel, "{}", l.motivo);
        let l = classificar(&copia, &Portao::default(), SystemTime::now());
        assert!(!l.removivel);
    }
}
