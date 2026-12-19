use crate::admin::{self, Tarefa, TarefaResultado};
use crate::classify::{self, AppGroup, Kind};
use crate::cleanup::{self, CleanResult};
use crate::dups::{self, DupGroup};
use crate::history::{self, HistoryEntry};
use crate::idle::DeadProcess;
use crate::kill;
use crate::metrics::{MetricsRing, SystemMetrics};
use crate::monitor::{self, Estado, SIM_PREFIXO};
use crate::notify::AcaoBotao;
use crate::pool::{self, PoolTag};
use crate::progresso::{Progresso, ProgressoDto};
use crate::procs::ProcessInfo;
use crate::rules::Rules;
use crate::space::{self, CacheInfo, ModoCache};
use crate::copias::{self, Copia};
use crate::wiztree::{self, SituacaoWiz, WizEstado, WizTree};
use crate::worktrees;
use crate::quarentena::{self, QuarentenaEstado};
use crate::wtjob::{self, Portao, WtEstado, WtJob};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::SystemTime;
use tauri::State;

const GIB: f64 = (1u64 << 30) as f64;
const MIB: f64 = (1u64 << 20) as f64;
const MAX_PONTOS: usize = 360;
const DIAS_DISCO: i64 = 7;
const MIN_DUP_BYTES: u64 = 1 << 20;
const TOP_TAGS: usize = 20;
const ETAPA_CACHES: u64 = 1;

#[derive(Default)]
pub struct DupsEstado {
    rodando: bool,
    grupos: Vec<DupGroup>,
}

struct GuardaDups(Arc<Mutex<DupsEstado>>);

impl Drop for GuardaDups {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).rodando = false;
    }
}

#[derive(Clone)]
pub struct AppState {
    pub estado: Arc<RwLock<Estado>>,
    pub data_dir: PathBuf,
    pub dups: Arc<Mutex<DupsEstado>>,
    pub dups_cancel: Arc<AtomicBool>,
    pub dups_lidos: Arc<AtomicU64>,
    pub dups_fases: Arc<Progresso>,
    pub varredura: Arc<Progresso>,
    pub wt: Arc<WtJob>,
    pub wiz: Arc<WizTree>,
    pub aba_pendente: Arc<Mutex<Option<String>>>,
    pub simulacao: bool,
    pub origem: &'static str,
}

impl AppState {
    pub fn new(estado: Arc<RwLock<Estado>>, data_dir: PathBuf, simulacao: bool) -> AppState {
        AppState {
            wt: Arc::new(WtJob::default()),
            wiz: Arc::new(WizTree::default()),
            estado,
            data_dir,
            dups: Arc::new(Mutex::new(DupsEstado::default())),
            dups_cancel: Arc::new(AtomicBool::new(false)),
            dups_lidos: Arc::new(AtomicU64::new(0)),
            dups_fases: Arc::new(Progresso::default()),
            varredura: Arc::new(Progresso::default()),
            aba_pendente: Arc::new(Mutex::new(None)),
            simulacao,
            origem: "",
        }
    }

    pub(crate) fn ler(&self) -> std::sync::RwLockReadGuard<'_, Estado> {
        self.estado.read().unwrap_or_else(|p| p.into_inner())
    }

    fn dups(&self) -> MutexGuard<'_, DupsEstado> {
        self.dups.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn regras(&self) -> Rules {
        self.ler().regras.clone()
    }

    pub fn descartar_dups(&self) {
        self.dups_cancel.store(true, Ordering::Relaxed);
        self.dups().grupos = Vec::new();
        self.dups_lidos.store(0, Ordering::Relaxed);
        self.dups_fases.zerar();
    }

    pub fn resumo(&self) -> String {
        self.ler().resumo.clone()
    }

    pub fn nivel(&self) -> Nivel {
        let e = self.ler();
        nivel(e.atual.as_ref(), &e.regras)
    }

    fn registrar(&self, acao: &str, alvo: String, bytes: u64) {
        let acao = if self.simulacao { format!("{SIM_PREFIXO}{acao}{}", self.origem) } else { format!("{acao}{}", self.origem) };
        let e = HistoryEntry { ts: Utc::now(), acao, alvo, liberado_bytes: bytes, automatico: false };
        if let Err(err) = history::append(&self.data_dir, &e) {
            crate::diag!("não foi possível gravar o histórico: {err}");
        }
    }

    fn simulado(&self, acao: &str, alvo: &str, nada: &str) -> String {
        self.registrar(acao, alvo.to_string(), 0);
        format!("{SIM_PREFIXO}{alvo}: {nada}")
    }
}

const FOLGA_MEMORIA_PCT: f64 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nivel {
    Ok,
    Atencao,
    Perigo,
    Sem,
}

pub fn nivel(m: Option<&SystemMetrics>, r: &Rules) -> Nivel {
    let Some(m) = m else { return Nivel::Sem };
    let pct = m.commit_pct();
    if pct >= r.commit_trigger_pct || (m.c_free_bytes as f64 / GIB) < r.disk_trigger_gb {
        Nivel::Perigo
    } else if pct >= r.commit_trigger_pct - FOLGA_MEMORIA_PCT {
        Nivel::Atencao
    } else {
        Nivel::Ok
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AgoraDto {
    pub resumo: String,
    pub atual: Option<SystemMetrics>,
    pub serie_memoria: Vec<(i64, f64, f64)>,
    pub serie_disco: Vec<(i64, f64)>,
    pub grupos: Vec<AppGroup>,
    pub teto_encolheu_24h: bool,
    pub presos: usize,
    pub presos_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DupsStatus {
    pub rodando: bool,
    pub arquivos_lidos: u64,
    pub fase: u64,
    pub feitos: u64,
    pub total: u64,
    pub grupos: Vec<DupGroup>,
}

fn indices(len: usize, max: usize) -> Vec<usize> {
    if max == 0 || len == 0 {
        return Vec::new();
    }
    if len <= max {
        return (0..len).collect();
    }
    if max == 1 {
        return vec![len - 1];
    }
    (0..max).map(|i| i * (len - 1) / (max - 1)).collect()
}

pub fn downsample(ring: &MetricsRing, max: usize) -> Vec<(i64, f64, f64)> {
    let all: Vec<&SystemMetrics> = ring.iter().collect();
    indices(all.len(), max)
        .into_iter()
        .map(|i| {
            let m = all[i];
            (m.ts.timestamp_millis(), m.commit_bytes as f64 / GIB, m.commit_limit_bytes as f64 / GIB)
        })
        .collect()
}

fn disk_series(dir: &Path, now: DateTime<Utc>, max: usize) -> Vec<(i64, f64)> {
    let samples = history::read_disk(dir, now - Duration::days(DIAS_DISCO));
    indices(samples.len(), max)
        .into_iter()
        .map(|i| (samples[i].ts.timestamp_millis(), samples[i].livre_bytes as f64 / GIB))
        .collect()
}

fn teto_recente(em: Option<DateTime<Utc>>, agora: DateTime<Utc>) -> bool {
    em.is_some_and(|t| agora - t < Duration::hours(24))
}

fn montar_agora(s: &AppState) -> AgoraDto {
    let agora = Utc::now();
    let (resumo, atual, serie_memoria, grupos, teto_encolheu_24h, presos, presos_bytes) = {
        let e = s.ler();
        (
            e.resumo.clone(),
            e.atual.clone(),
            downsample(&e.ring, MAX_PONTOS),
            e.grupos.clone(),
            teto_recente(e.teto_encolheu_em, agora),
            e.presos.len(),
            e.presos.iter().map(|d| d.private_bytes).sum(),
        )
    };
    AgoraDto {
        resumo,
        atual,
        serie_memoria,
        serie_disco: disk_series(&s.data_dir, Utc::now(), MAX_PONTOS),
        grupos,
        teto_encolheu_24h,
        presos,
        presos_bytes,
    }
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / MIB)
}

#[derive(Debug, Clone, Serialize)]
pub struct FecharDto {
    pub mensagem: String,
    pub sobreviventes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MortoDto {
    #[serde(flatten)]
    pub processo: DeadProcess,
    pub rotulo: String,
    pub agente: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PresoDto {
    pub pid: u32,
    pub rotulo: String,
    pub private_bytes: u64,
    pub idade: String,
}

pub fn montar_presos(presos: &[DeadProcess], now: DateTime<Utc>) -> Vec<PresoDto> {
    presos
        .iter()
        .map(|d| PresoDto {
            pid: d.pid,
            rotulo: classify::rotulo(&d.kind, &d.name),
            private_bytes: d.private_bytes,
            idade: crate::idle::human(now - d.created),
        })
        .collect()
}

pub fn alvos_fechar(procs: &[ProcessInfo], label: &str) -> Vec<(u32, DateTime<Utc>, String)> {
    procs
        .iter()
        .filter(|p| matches!(classify::classify(p), Kind::App(l) if l == label))
        .map(|p| (p.pid, p.created, p.name.clone()))
        .collect()
}

pub fn fechar(s: &AppState, label: &str, forcar: bool) -> String {
    fechar_detalhado(s, label, forcar).mensagem
}

pub(crate) fn fechar_detalhado(s: &AppState, label: &str, forcar: bool) -> FecharDto {
    let (procs, outro_tipo) = {
        let e = s.ler();
        let outro = e.procs.iter().any(|p| {
            let k = classify::classify(p);
            !matches!(k, Kind::App(_)) && classify::rotulo(&k, &p.name) == label
        });
        (alvos_fechar(&e.procs, label), outro)
    };
    if procs.is_empty() {
        let mensagem = if outro_tipo {
            format!("{label} não é um app que o Cleaner possa fechar")
        } else {
            format!("{label} não está mais aberto")
        };
        return FecharDto { mensagem, sobreviventes: 0 };
    }
    let alvos: Vec<(u32, DateTime<Utc>)> = procs.iter().map(|(pid, created, _)| (*pid, *created)).collect();
    if s.simulacao {
        let acao = if forcar { "forçou fechamento" } else { "fechou app" };
        return FecharDto { mensagem: s.simulado(acao, label, "nada foi fechado"), sobreviventes: 0 };
    }
    let r = kill::close_app(&alvos);
    let mut sobrou = r.survivors.clone();
    let mut liberado = 0u64;
    let mut forcados = 0usize;
    if forcar && !r.survivors.is_empty() {
        sobrou.clear();
        for (pid, created, name) in procs.iter().filter(|p| r.survivors.contains(&p.0)) {
            match kill::kill_verified(*pid, name, *created) {
                Ok(b) => {
                    liberado += b;
                    forcados += 1;
                }
                Err(_) => sobrou.push(*pid),
            }
        }
    }
    s.registrar(if forcar { "forçou fechamento" } else { "fechou app" }, label.to_string(), liberado);
    let mut partes = vec![format!("{label}: {} processos fechados", r.closed.len() + forcados)];
    if !sobrou.is_empty() {
        partes.push(format!("{} não fecharam", sobrou.len()));
    }
    if !r.mudaram.is_empty() {
        partes.push(format!("{} já eram outros processos", r.mudaram.len()));
    }
    FecharDto { mensagem: partes.join("; "), sobreviventes: sobrou.len() }
}

pub fn limpar_caches_listados(s: &AppState, caches: &[CacheInfo], caminhos: &[PathBuf]) -> Vec<String> {
    let permitidos: Vec<CacheInfo> = caches.iter().filter(|c| c.limpavel_por_aviso()).cloned().collect();
    caminhos
        .iter()
        .map(|c| {
            let nome = c.display().to_string();
            let rotulo = match resolver_cache(&permitidos, c) {
                Ok(e) => e.rotulo.clone(),
                Err(e) => return format!("{nome}: {e}"),
            };
            if s.simulacao {
                return s.simulado("limpou cache", &rotulo, "nada foi apagado");
            }
            match limpar_cache_em(&permitidos, c) {
                Ok((e, r)) => {
                    s.registrar("limpou cache", e.rotulo.clone(), r.bytes);
                    format!("{}: {} liberados", e.rotulo, mb(r.bytes))
                }
                Err(e) => format!("{nome}: {e}"),
            }
        })
        .collect()
}

pub fn executar_tarefa(s: &AppState, t: Tarefa) -> Result<TarefaResultado, String> {
    if s.simulacao {
        let mensagem = s.simulado("tarefa admin", t.as_arg(), "nada foi executado");
        return Ok(TarefaResultado { ok: true, mensagem, precisa_reiniciar: false });
    }
    let r = admin::run_elevated(t);
    let texto = match &r {
        Ok(res) => res.mensagem.clone(),
        Err(e) => e.clone(),
    };
    s.registrar("tarefa admin", format!("{}: {texto}", t.as_arg()), 0);
    r
}

fn canonico(p: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(p).ok()
}

fn resolver_cache<'a>(caches: &'a [CacheInfo], caminho: &Path) -> Result<&'a CacheInfo, String> {
    let negado = || "caminho não permitido".to_string();
    if caminho.as_os_str().is_empty() {
        return caches.iter().find(|c| c.modo == ModoCache::Lixeira).ok_or_else(negado);
    }
    let pedido = canonico(caminho).ok_or_else(negado)?;
    caches
        .iter()
        .find(|c| {
            c.modo != ModoCache::Lixeira && !c.caminho.as_os_str().is_empty() && canonico(&c.caminho) == Some(pedido.clone())
        })
        .ok_or_else(negado)
}

pub fn limpar_cache_em(caches: &[CacheInfo], caminho: &Path) -> Result<(CacheInfo, CleanResult), String> {
    let entrada = resolver_cache(caches, caminho)?;
    let resultado = match &entrada.modo {
        ModoCache::Tudo => cleanup::clean_all(&entrada.caminho, SystemTime::now()),
        ModoCache::MaisVelhoQue(d) => {
            let skip: Vec<&str> = entrada.skip.iter().map(|s| s.as_str()).collect();
            cleanup::clean_older_than(&entrada.caminho, *d, &skip, SystemTime::now())
        }
        ModoCache::Lixeira => {
            let bytes = space::recycle_bin_bytes();
            space::empty_recycle_bin()?;
            CleanResult { arquivos: 0, bytes, falhas: 0 }
        }
    };
    Ok((entrada.clone(), resultado))
}

fn mesma_criacao(a: DateTime<Utc>, b: DateTime<Utc>) -> bool {
    (a - b).num_milliseconds().abs() <= 1000
}

pub fn filtrar_mortos(
    mortos: &[DeadProcess],
    pedidos: &[(u32, String, DateTime<Utc>)],
) -> Vec<Result<(u32, String, DateTime<Utc>), String>> {
    pedidos
        .iter()
        .map(|(pid, _, created)| {
            mortos
                .iter()
                .find(|m| m.pid == *pid && mesma_criacao(m.created, *created))
                .map(|m| (m.pid, m.name.clone(), m.created))
                .ok_or_else(|| format!("{pid}: não permitido"))
        })
        .collect()
}

fn validar_apagar_dups(grupos: &[DupGroup], caminhos: &[PathBuf]) -> Result<(), String> {
    for c in caminhos {
        if !grupos.iter().any(|g| g.arquivos.iter().any(|f| &f.caminho == c)) {
            return Err("caminho não permitido".into());
        }
    }
    for g in grupos {
        if g.arquivos.iter().all(|f| caminhos.contains(&f.caminho)) {
            return Err("não é possível apagar todas as cópias de um arquivo".into());
        }
    }
    Ok(())
}

pub fn matar_pedidos(s: &AppState, alvos: &[(u32, String, DateTime<Utc>)]) -> Vec<String> {
    let mortos = s.ler().mortos.clone();
    filtrar_mortos(&mortos, alvos)
        .into_iter()
        .map(|r| match r {
            Err(msg) => msg,
            Ok((pid, nome, _)) if s.simulacao => {
                s.simulado("matou processo", &format!("{nome} ({pid})"), "nada foi encerrado")
            }
            Ok((pid, nome, created)) => match kill::kill_verified(pid, &nome, created) {
                Ok(bytes) => {
                    s.registrar("matou processo", format!("{nome} ({pid})"), bytes);
                    format!("{nome} ({pid}): encerrado, {} liberados", mb(bytes))
                }
                Err(e) => format!("{nome} ({pid}): {e}"),
            },
        })
        .collect()
}

fn perfil() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

pub fn raizes_projetos(regras: &Rules) -> Vec<PathBuf> {
    let escolhidas: Vec<PathBuf> = regras
        .pastas_projetos
        .iter()
        .filter(|p| !p.trim().is_empty())
        .map(|p| Rules::expand(p.trim()))
        .collect();
    if !escolhidas.is_empty() {
        return escolhidas;
    }
    match perfil() {
        Some(pf) => copias::raizes_padrao(&pf, &copias::discos_fixos()),
        None => Vec::new(),
    }
}

pub fn descobrir_copias(regras: &Rules, wiz: Option<&wiztree::Resultado>) -> Vec<Copia> {
    let raizes = raizes_projetos(regras);
    let sistema = crate::paths::disco_do_sistema();
    let mut repos: Vec<PathBuf> = Vec::new();
    let mut ja_vistos: Vec<Copia> = Vec::new();
    let a_varrer: Vec<PathBuf> = match wiz {
        Some(r) => {
            ja_vistos = r.copias.clone();
            raizes.into_iter().filter(|p| !copias::mesmo_disco(p, &sistema)).collect()
        }
        None => raizes,
    };
    repos.extend(copias::varrer(&a_varrer, copias::PROFUNDIDADE_VARREDURA));
    let mut todas = ja_vistos;
    let vistos: std::collections::HashSet<String> = todas.iter().map(|c| copias::chave(&c.caminho)).collect();
    todas.extend(copias::de_repos(&repos).into_iter().filter(|c| !vistos.contains(&copias::chave(&c.caminho))));
    let ignorar: Vec<PathBuf> = regras.ignorar_projetos.iter().filter(|p| !p.trim().is_empty()).map(|p| Rules::expand(p.trim())).collect();
    todas.retain(|c| !copias::ignorado(&c.caminho, &ignorar) && c.caminho.exists());
    todas.sort_by(|a, b| copias::chave(&a.repo).cmp(&copias::chave(&b.repo)).then_with(|| copias::chave(&a.caminho).cmp(&copias::chave(&b.caminho))));
    todas
}

pub fn iniciar_copias(s: &AppState) -> Result<u64, String> {
    if !copias::ANALISE_COPIAS {
        return Err(copias::INDISPONIVEL.into());
    }
    let regras = s.regras();
    let wiz = s.wiz.clone();
    s.wt.iniciar(Portao::de(&regras), move || {
        let r = wiz.resultado();
        descobrir_copias(&regras, r.as_deref())
    })
}

pub fn estado_copias(s: &AppState) -> WtEstado {
    if !copias::ANALISE_COPIAS {
        return WtEstado::default();
    }
    let mut e = s.wt.ler();
    if let Some(r) = s.wiz.resultado() {
        e.medido_em = r.quando;
        for l in &mut e.itens {
            l.bytes = r.tamanhos.get(&copias::chave(&l.caminho)).copied();
        }
    }
    e
}

pub fn listar_wt(s: &AppState, espera: std::time::Duration) -> Result<WtEstado, String> {
    if !copias::ANALISE_COPIAS {
        return Err(copias::INDISPONIVEL.into());
    }
    let e = s.wt.ler();
    if !e.rodando && e.concluido_em.is_none() {
        iniciar_copias(s)?;
    }
    let inicio = std::time::Instant::now();
    while s.wt.ler().rodando && inicio.elapsed() < espera {
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Ok(estado_copias(s))
}

fn liga_outros_worktrees(caminho: &Path) -> bool {
    !copias::worktrees_de(caminho).is_empty()
}

pub fn remover_wt(s: &AppState, caminhos: &[PathBuf]) -> Vec<String> {
    if !copias::ANALISE_COPIAS {
        return vec![copias::INDISPONIVEL.to_string()];
    }
    remover_wt_com(s, caminhos, SystemTime::now(), quarentena::raiz_de)
}

pub fn remover_wt_com(
    s: &AppState,
    caminhos: &[PathBuf],
    agora: SystemTime,
    raiz_de: impl Fn(&Path) -> Option<PathBuf>,
) -> Vec<String> {
    let pf = perfil();
    let portao = Portao::de(&s.regras());
    let tamanhos = s.wiz.resultado();
    let r = caminhos
        .iter()
        .map(|c| {
            let Some(linha) = s.wt.permitido(c) else {
                return format!("{}: não está na última lista de cópias", c.display());
            };
            let item = match worktrees::ler_item(c, pf.as_deref(), agora) {
                Ok(i) => i,
                Err(e) => return format!("{}: {e}", c.display()),
            };
            if liga_outros_worktrees(&item.caminho) {
                return format!("{}: outros worktrees ainda dependem dele", item.nome);
            }
            let copia = Copia { caminho: item.caminho.clone(), repo: linha.repo.clone(), tipo: linha.tipo, travado: false };
            let ultimo = if item.status.removivel() { wtjob::ultimo_commit(&item.caminho) } else { None };
            if let Err(m) = wtjob::portao(&copia, &item.status, ultimo, &portao, agora) {
                return format!("{}: {m}", item.nome);
            }
            if copia.tipo == copias::Tipo::Worktree {
                match worktrees::admin_do_worktree(&item.caminho).map(|(_, p)| p) {
                    Ok(p) if copias::chave(&p) == copias::chave(&copia.repo) => {}
                    _ => return format!("{}: o repositório principal não confere", item.nome),
                }
            }
            if s.simulacao {
                return s.simulado("moveu cópia de projeto para a quarentena", &item.nome, "nada foi movido");
            }
            let Some(raiz) = raiz_de(&item.caminho) else {
                return format!("{}: só dá pra remover cópias em discos locais", item.nome);
            };
            let sid = match crate::controle::sid_atual() {
                Ok(sid) => sid,
                Err(e) => return format!("{}: {e}", item.nome),
            };
            let bytes = tamanhos
                .as_ref()
                .and_then(|r| r.tamanhos.get(&copias::chave(&item.caminho)).copied())
                .unwrap_or_else(|| space::dir_size(&item.caminho));
            match worktrees::mover_para_quarentena(&item, &raiz, &sid, bytes) {
                Ok(_) => {
                    s.registrar("moveu cópia de projeto para a quarentena", item.nome.clone(), bytes);
                    format!("{}: na quarentena por {} dias, {} liberados depois", item.nome, quarentena::DIAS, mb(bytes))
                }
                Err(e) => format!("{}: {e}", item.nome),
            }
        })
        .collect();
    s.wt.esquecer_sumidas();
    r
}

pub fn estado_quarentena() -> QuarentenaEstado {
    match crate::controle::sid_atual() {
        Ok(sid) => quarentena::estado(&quarentena::raizes(&sid), &sid),
        Err(_) => QuarentenaEstado::default(),
    }
}

pub fn esvaziar_quarentena(s: &AppState) -> Result<String, String> {
    if s.simulacao {
        return Ok(s.simulado("esvaziou a quarentena", "quarentena", "nada foi apagado"));
    }
    let sid = crate::controle::sid_atual()?;
    let r = quarentena::purgar(&quarentena::raizes(&sid), &sid, chrono::Local::now().naive_local(), None)?;
    s.registrar("esvaziou a quarentena", format!("{} cópias", r.itens), r.bytes);
    Ok(format!("{} cópias apagadas, {} liberados", r.itens, mb(r.bytes)))
}

pub fn limpar_cache_pedido(s: &AppState, caminho: &Path) -> Result<CleanResult, String> {
    let caches = space::known_cache_entries(&s.regras());
    if s.simulacao {
        let entrada = resolver_cache(&caches, caminho)?;
        return Err(s.simulado("limpou cache", &entrada.rotulo, "nada foi apagado"));
    }
    let (entrada, r) = limpar_cache_em(&caches, caminho)?;
    s.registrar("limpou cache", entrada.rotulo, r.bytes);
    Ok(r)
}

pub fn limpar_docker(s: &AppState) -> Result<String, String> {
    if s.simulacao {
        return Ok(s.simulado("limpou docker", "Docker", "nada foi apagado"));
    }
    let texto = space::docker_prune()?;
    s.registrar("limpou docker", texto.replace('\n', "; "), 0);
    Ok(texto)
}

pub fn apagar_dups(s: &AppState, caminhos: &[PathBuf]) -> Result<String, String> {
    let grupos = s.dups().grupos.clone();
    validar_apagar_dups(&grupos, caminhos)?;
    if s.simulacao {
        return Ok(s.simulado("apagou duplicados", &format!("{} arquivos", caminhos.len()), "nada foi para a Lixeira"));
    }
    let mut feitos: Vec<PathBuf> = Vec::new();
    let mut bytes = 0u64;
    let mut falha: Option<String> = None;
    let mut ausentes: Vec<PathBuf> = Vec::new();
    for c in caminhos {
        if std::fs::symlink_metadata(c).is_err() {
            ausentes.push(c.clone());
            continue;
        }
        match dups::delete_to_recycle(std::slice::from_ref(c)) {
            Ok(b) => {
                bytes += b;
                feitos.push(c.clone());
            }
            Err(e) => {
                falha = Some(e);
                break;
            }
        }
    }
    if !feitos.is_empty() {
        s.registrar("apagou duplicados", format!("{} arquivos", feitos.len()), bytes);
    }
    if !feitos.is_empty() || !ausentes.is_empty() {
        let mut d = s.dups();
        for g in d.grupos.iter_mut() {
            g.arquivos.retain(|f| !feitos.contains(&f.caminho) && !ausentes.contains(&f.caminho));
        }
        d.grupos.retain(|g| g.arquivos.len() > 1);
    }
    let sumiram = if ausentes.is_empty() { String::new() } else { format!("; {} já não existiam", ausentes.len()) };
    match falha {
        Some(e) => Err(format!("{e}; {} arquivos foram para a Lixeira{sumiram}", feitos.len())),
        None => Ok(format!("{} arquivos na Lixeira, {} liberados{sumiram}", feitos.len(), mb(bytes))),
    }
}

async fn bloquear<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| format!("a tarefa foi interrompida: {e}"))
}

async fn bloquear_baixo<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    bloquear(move || {
        let _fundo = space::ModoFundo::entrar();
        f()
    })
    .await
}

#[tauri::command]
pub async fn agora(state: State<'_, AppState>) -> Result<AgoraDto, String> {
    let s = state.inner().clone();
    bloquear(move || montar_agora(&s)).await
}

#[tauri::command]
pub async fn mortos(state: State<'_, AppState>) -> Result<Vec<MortoDto>, String> {
    Ok(state
        .ler()
        .mortos
        .iter()
        .map(|m| MortoDto {
            rotulo: classify::rotulo(&m.kind, &m.name),
            agente: m.kind.agente(),
            processo: m.clone(),
        })
        .collect())
}

#[tauri::command]
pub async fn presos(state: State<'_, AppState>) -> Result<Vec<PresoDto>, String> {
    Ok(montar_presos(&state.ler().presos, Utc::now()))
}

#[tauri::command]
pub async fn matar(
    state: State<'_, AppState>,
    alvos: Vec<(u32, String, DateTime<Utc>)>,
) -> Result<Vec<String>, String> {
    let s = state.inner().clone();
    bloquear(move || matar_pedidos(&s, &alvos)).await
}

#[tauri::command]
pub async fn fechar_app(state: State<'_, AppState>, label: String, forcar: bool) -> Result<FecharDto, String> {
    let s = state.inner().clone();
    bloquear(move || fechar_detalhado(&s, &label, forcar)).await
}

#[tauri::command]
pub async fn wt_iniciar(state: State<'_, AppState>) -> Result<u64, String> {
    iniciar_copias(&state)
}

#[tauri::command]
pub async fn wt_estado(state: State<'_, AppState>) -> Result<WtEstado, String> {
    let s = state.inner().clone();
    bloquear(move || estado_copias(&s)).await
}

#[tauri::command]
pub async fn wiz_situacao() -> Result<SituacaoWiz, String> {
    bloquear(wiztree::situacao).await
}

#[tauri::command]
pub async fn wiz_estado(state: State<'_, AppState>) -> Result<WizEstado, String> {
    let s = state.inner().clone();
    bloquear(move || s.wiz.estado()).await
}

#[tauri::command]
pub async fn wiz_iniciar(state: State<'_, AppState>) -> Result<(), String> {
    if state.simulacao {
        return Err(state.simulado("leu o disco", "WizTree", "nada foi lido"));
    }
    state.wiz.iniciar()
}

#[tauri::command]
pub async fn wiz_abrir(caminho: String) -> Result<(), String> {
    bloquear(move || {
        let alvo = if caminho.trim().is_empty() { crate::paths::disco_do_sistema() } else { PathBuf::from(caminho) };
        wiztree::abrir(&alvo)
    })
    .await?
}

#[tauri::command]
pub async fn wiz_site() -> Result<(), String> {
    bloquear(abrir_site).await?
}

fn abrir_site() -> Result<(), String> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, w};
    let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(wiztree::SITE), None, None, SW_SHOWNORMAL) };
    if r.0 as usize > 32 { Ok(()) } else { Err("não foi possível abrir o navegador".into()) }
}

#[tauri::command]
pub async fn raizes_dups() -> Result<Vec<PathBuf>, String> {
    let sistema = copias::chave(&crate::paths::disco_do_sistema());
    Ok(copias::discos_fixos().into_iter().filter(|d| copias::chave(d) != sistema).collect())
}

#[tauri::command]
pub async fn pastas_projetos_padrao(state: State<'_, AppState>) -> Result<Vec<PathBuf>, String> {
    let regras = Rules { pastas_projetos: Vec::new(), ..state.regras() };
    bloquear(move || raizes_projetos(&regras)).await
}

#[tauri::command]
pub async fn quarentena_estado() -> Result<QuarentenaEstado, String> {
    bloquear(estado_quarentena).await
}

#[tauri::command]
pub async fn quarentena_esvaziar(state: State<'_, AppState>) -> Result<String, String> {
    let s = state.inner().clone();
    bloquear_baixo(move || esvaziar_quarentena(&s)).await?
}

#[tauri::command]
pub async fn wt_remover(state: State<'_, AppState>, caminhos: Vec<PathBuf>) -> Result<Vec<String>, String> {
    let s = state.inner().clone();
    bloquear_baixo(move || remover_wt(&s, &caminhos)).await
}

#[tauri::command]
pub async fn espaco_caches(state: State<'_, AppState>) -> Result<Vec<CacheInfo>, String> {
    let regras = state.regras();
    let prog = state.varredura.clone();
    bloquear_baixo(move || {
        prog.zerar();
        prog.etapa(ETAPA_CACHES, 0);
        space::known_caches_com(&regras, Some(&prog))
    })
    .await
}

#[tauri::command]
pub async fn varredura_status(state: State<'_, AppState>) -> Result<ProgressoDto, String> {
    Ok(state.varredura.ler())
}

#[tauri::command]
pub async fn limpar_cache(state: State<'_, AppState>, caminho: PathBuf) -> Result<CleanResult, String> {
    let s = state.inner().clone();
    bloquear_baixo(move || limpar_cache_pedido(&s, &caminho)).await?
}

#[tauri::command]
pub async fn docker_prune(state: State<'_, AppState>) -> Result<String, String> {
    let s = state.inner().clone();
    bloquear(move || limpar_docker(&s)).await?
}

#[tauri::command]
pub async fn dups_iniciar(state: State<'_, AppState>, raizes: Vec<PathBuf>) -> Result<(), String> {
    {
        let mut d = state.dups();
        if d.rodando {
            return Err("a busca de duplicados já está rodando".into());
        }
        *d = DupsEstado { rodando: true, ..DupsEstado::default() };
    }
    state.dups_cancel.store(false, Ordering::Relaxed);
    state.dups_lidos.store(0, Ordering::Relaxed);
    state.dups_fases.zerar();
    let s = state.inner().clone();
    let lancado = space::spawn_background(move || {
        let _guarda = GuardaDups(s.dups.clone());
        let achados = dups::find_counting(&raizes, MIN_DUP_BYTES, &s.dups_cancel, &s.dups_lidos, Some(&s.dups_fases));
        let mut d = s.dups();
        if !s.dups_cancel.load(Ordering::Relaxed) {
            d.grupos = achados;
        }
    });
    if let Err(e) = lancado {
        state.dups().rodando = false;
        return Err(format!("não foi possível iniciar a busca: {e}"));
    }
    Ok(())
}

#[tauri::command]
pub async fn dups_status(state: State<'_, AppState>) -> Result<DupsStatus, String> {
    let d = state.dups();
    let f = state.dups_fases.ler();
    Ok(DupsStatus {
        rodando: d.rodando,
        arquivos_lidos: state.dups_lidos.load(Ordering::Relaxed),
        fase: f.etapa,
        feitos: f.feitos,
        total: f.total,
        grupos: d.grupos.clone(),
    })
}

#[tauri::command]
pub async fn dups_cancelar(state: State<'_, AppState>) -> Result<(), String> {
    state.descartar_dups();
    Ok(())
}

#[tauri::command]
pub async fn dups_apagar(state: State<'_, AppState>, caminhos: Vec<PathBuf>) -> Result<String, String> {
    let s = state.inner().clone();
    bloquear(move || apagar_dups(&s, &caminhos)).await?
}

#[tauri::command]
pub async fn historico(state: State<'_, AppState>, limite: usize) -> Result<Vec<HistoryEntry>, String> {
    let dir = state.data_dir.clone();
    bloquear(move || history::read(&dir, limite)).await
}

#[tauri::command]
pub async fn regras(state: State<'_, AppState>) -> Result<Rules, String> {
    Ok(state.regras())
}

#[tauri::command]
pub async fn salvar_regras(state: State<'_, AppState>, r: Rules) -> Result<(), String> {
    let s = state.inner().clone();
    bloquear(move || {
        let r = r.sanitized();
        r.save(&s.data_dir).map_err(|e| format!("não foi possível salvar as regras: {e}"))?;
        monitor::atualizar_regras(&s.estado, r);
        Ok(())
    })
    .await?
}

#[tauri::command]
pub async fn tarefa(state: State<'_, AppState>, nome: String) -> Result<TarefaResultado, String> {
    let t = Tarefa::from_arg(&nome).ok_or_else(|| format!("tarefa desconhecida: {nome}"))?;
    let s = state.inner().clone();
    bloquear(move || executar_tarefa(&s, t)).await?
}

#[tauri::command]
pub async fn pool_tags() -> Result<Vec<PoolTag>, String> {
    bloquear(|| pool::top_tags(TOP_TAGS).map_err(|e| format!("não foi possível ler o pool do kernel: {e}"))).await?
}

#[tauri::command]
pub async fn aba_pendente(state: State<'_, AppState>) -> Result<Option<String>, String> {
    Ok(state.aba_pendente.lock().unwrap_or_else(|p| p.into_inner()).take())
}

#[tauri::command]
pub async fn abrir_painel(app: tauri::AppHandle, aba: Option<String>) -> Result<(), String> {
    match aba {
        Some(a) => crate::tray::abrir_aba(&app, a),
        None => {
            crate::tray::abrir_janela(&app);
        }
    }
    crate::tray::fechar_cartao(&app);
    Ok(())
}

#[tauri::command]
pub async fn fechar_cartao(app: tauri::AppHandle) -> Result<(), String> {
    crate::tray::fechar_cartao(&app);
    Ok(())
}

pub fn tratar_botao(s: &AppState, acao: AcaoBotao) -> Option<String> {
    match acao {
        AcaoBotao::FecharApp { label } => {
            fechar(s, &label, false);
            None
        }
        AcaoBotao::LimparCaches { caminhos } => {
            limpar_caches_listados(s, &space::known_cache_entries(&s.regras()), &caminhos);
            None
        }
        AcaoBotao::Tarefa(t) => {
            let _ = executar_tarefa(s, t);
            None
        }
        AcaoBotao::AbrirAba { aba } => Some(aba),
        AcaoBotao::Ignorar => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metricas(pct: f64, livre_gb: f64) -> SystemMetrics {
        SystemMetrics {
            ts: Utc::now(),
            commit_bytes: (pct * GIB) as u64,
            commit_limit_bytes: (100.0 * GIB) as u64,
            phys_total_bytes: 0,
            phys_avail_bytes: 0,
            pagefile_bytes: 0,
            page_reads_per_sec: 0.0,
            c_free_bytes: (livre_gb * GIB) as u64,
            c_total_bytes: (953.0 * GIB) as u64,
            nonpaged_pool_bytes: 0,
        }
    }

    #[test]
    fn nivel_segue_os_limites() {
        let r = Rules::default();
        assert_eq!(nivel(None, &r), Nivel::Sem);
        assert_eq!(nivel(Some(&metricas(50.0, 300.0)), &r), Nivel::Ok);
        assert_eq!(nivel(Some(&metricas(80.0, 300.0)), &r), Nivel::Atencao);
        assert_eq!(nivel(Some(&metricas(90.0, 300.0)), &r), Nivel::Perigo);
        assert_eq!(nivel(Some(&metricas(10.0, 19.0)), &r), Nivel::Perigo);
    }

    #[test]
    fn teto_recente_boundary() {
        let agora: DateTime<Utc> = "2026-12-18T12:00:00Z".parse().unwrap();
        assert!(!teto_recente(None, agora));
        assert!(teto_recente(Some(agora - Duration::hours(23)), agora));
        assert!(!teto_recente(Some(agora - Duration::hours(24)), agora));
        assert!(!teto_recente(Some(agora - Duration::hours(25)), agora));
    }

    fn ring(n: usize) -> MetricsRing {
        let t0: DateTime<Utc> = "2026-12-18T12:00:00Z".parse().unwrap();
        let mut r = MetricsRing::new(MetricsRing::SIX_HOURS_AT_5S);
        for i in 0..n {
            r.push(SystemMetrics {
                ts: t0 + Duration::seconds(5 * i as i64),
                commit_bytes: (i as u64 + 1) << 20,
                commit_limit_bytes: 64 << 30,
                phys_total_bytes: 16 << 30,
                phys_avail_bytes: 8 << 30,
                pagefile_bytes: 0,
                page_reads_per_sec: 0.0,
                c_free_bytes: 0,
                c_total_bytes: 0,
                nonpaged_pool_bytes: 0,
            });
        }
        r
    }

    #[test]
    fn downsample_keeps_max_360_points() {
        let r = ring(MetricsRing::SIX_HOURS_AT_5S);
        let d = downsample(&r, 360);
        assert_eq!(d.len(), 360);
        assert!(d.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(downsample(&ring(100), 360).len(), 100);
    }

    #[test]
    fn downsample_keeps_last_point() {
        let r = ring(MetricsRing::SIX_HOURS_AT_5S);
        let ultimo = r.iter().last().unwrap().ts.timestamp_millis();
        let d = downsample(&r, 360);
        assert_eq!(d.last().unwrap().0, ultimo);
        assert_eq!(d.first().unwrap().0, r.iter().next().unwrap().ts.timestamp_millis());
    }

    fn cache(caminho: PathBuf) -> CacheInfo {
        CacheInfo { rotulo: "x".into(), caminho, bytes: 0, automatico: false, modo: ModoCache::Tudo, skip: Vec::new() }
    }

    #[test]
    fn limpar_cache_rejects_unknown_path() {
        let permitido = tempfile::tempdir().unwrap();
        let outro = tempfile::tempdir().unwrap();
        std::fs::write(outro.path().join("a.txt"), b"x").unwrap();
        let caches = vec![cache(permitido.path().to_path_buf())];
        let r = limpar_cache_em(&caches, outro.path());
        assert_eq!(r.unwrap_err(), "caminho não permitido");
        assert!(outro.path().join("a.txt").exists());
        assert_eq!(limpar_cache_em(&caches, Path::new("")).unwrap_err(), "caminho não permitido");
        assert_eq!(limpar_cache_em(&caches, Path::new("C:\\nao\\existe")).unwrap_err(), "caminho não permitido");
    }

    #[test]
    fn limpar_cache_applies_known_entry() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), b"hello").unwrap();
        velho(&d.path().join("a.txt"));
        let caches = vec![cache(d.path().to_path_buf())];
        let (_, r) = limpar_cache_em(&caches, d.path()).unwrap();
        assert_eq!(r.bytes, 5);
        assert!(!d.path().join("a.txt").exists());
    }

    fn morto(pid: u32, nome: &str, created: DateTime<Utc>) -> DeadProcess {
        DeadProcess {
            pid,
            created,
            name: nome.into(),
            kind: crate::classify::Kind::Other,
            reason: "x".into(),
            private_bytes: 1,
        }
    }

    #[test]
    fn matar_filter_only_allows_listed_dead_processes() {
        let t: DateTime<Utc> = "2026-12-18T12:00:00Z".parse().unwrap();
        let mortos = vec![morto(10, "java.exe", t)];
        let pedidos = vec![
            (10, "evil.exe".to_string(), t),
            (11, "java.exe".to_string(), t),
            (10, "java.exe".to_string(), t + Duration::seconds(60)),
        ];
        let r = filtrar_mortos(&mortos, &pedidos);
        assert_eq!(r[0], Ok((10, "java.exe".to_string(), t)));
        assert_eq!(r[1], Err("11: não permitido".to_string()));
        assert_eq!(r[2], Err("10: não permitido".to_string()));
    }

    #[test]
    fn presos_dto_lists_label_size_and_age() {
        let t: DateTime<Utc> = "2026-12-10T12:00:00Z".parse().unwrap();
        let mut p = morto(7, "git.exe", t);
        p.private_bytes = 38 << 20;
        let r = montar_presos(&[p], t + Duration::days(8));
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].pid, 7);
        assert_eq!(r[0].private_bytes, 38 << 20);
        assert_eq!(r[0].idade, "8 dias");
        assert!(montar_presos(&[], t).is_empty());
    }

    fn grupo(paths: &[&str]) -> DupGroup {
        let t: DateTime<Utc> = "2026-12-18T12:00:00Z".parse().unwrap();
        DupGroup {
            bytes: 1,
            arquivos: paths.iter().map(|p| dups::DupFile { caminho: PathBuf::from(p), modificado: t, bytes: 1 }).collect(),
            manter: 0,
            tipo: dups::TipoGrupo::Conteudo,
        }
    }

    #[test]
    fn validar_apagar_dups_rules() {
        let grupos = vec![grupo(&["a", "b", "c"])];
        assert!(validar_apagar_dups(&grupos, &[PathBuf::from("zzz")]).is_err());
        let todos = ["a", "b", "c"].map(PathBuf::from);
        assert!(validar_apagar_dups(&grupos, &todos).is_err());
        assert!(validar_apagar_dups(&grupos, &[PathBuf::from("b"), PathBuf::from("c")]).is_ok());
    }

    #[test]
    fn limpar_cache_keeps_skip_subfolder() {
        let d = tempfile::tempdir().unwrap();
        let claude = d.path().join("claude");
        std::fs::create_dir_all(&claude).unwrap();
        let f = claude.join("old.txt");
        std::fs::write(&f, b"x").unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(90 * 86400);
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(old).unwrap();
        let outro = d.path().join("outro.txt");
        std::fs::write(&outro, b"y").unwrap();
        std::fs::File::options().write(true).open(&outro).unwrap().set_modified(old).unwrap();
        let mut c = cache(d.path().to_path_buf());
        c.modo = ModoCache::MaisVelhoQue(std::time::Duration::from_secs(86400));
        c.skip = vec!["claude".into()];
        limpar_cache_em(&[c], d.path()).unwrap();
        assert!(f.exists());
        assert!(!outro.exists());
    }

    fn estado_sim(dir: &Path, regras: Rules) -> AppState {
        let mut e = Estado::novo(Rules::default());
        e.regras = regras;
        AppState::new(Arc::new(RwLock::new(e)), dir.to_path_buf(), true)
    }

    fn so_temp(raiz: &Path) -> Rules {
        Rules {
            temp_days: 0,
            gradle_tmp_days: 0,
            agent_logs_days: 0,
            full_caches: vec![raiz.to_string_lossy().into_owned()],
            ..Rules::default()
        }
    }

    fn historico_simulado(dir: &Path) -> Vec<HistoryEntry> {
        let h = history::read(dir, 100);
        assert!(!h.is_empty());
        assert!(h.iter().all(|e| e.acao.starts_with("[simulação] ") && !e.automatico), "{h:?}");
        h
    }

    fn velho(p: &Path) {
        let old = SystemTime::now() - std::time::Duration::from_secs(3 * 3600);
        std::fs::File::options().write(true).open(p).unwrap().set_modified(old).unwrap();
    }

    struct Filho(std::process::Child);

    impl Drop for Filho {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn simulation_matar_keeps_process_alive() {
        let dir = tempfile::tempdir().unwrap();
        let mut filho = Filho(
            std::process::Command::new("ping")
                .args(["-n", "60", "127.0.0.1"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let pid = filho.0.id();
        let p = crate::procs::snapshot().unwrap().into_iter().find(|p| p.pid == pid).expect("filho");
        let s = estado_sim(dir.path(), Rules::default());
        s.estado.write().unwrap().mortos = vec![morto(pid, &p.name, p.created)];
        let r = matar_pedidos(&s, &[(pid, p.name.clone(), p.created)]);
        assert_eq!(r.len(), 1);
        assert!(r[0].starts_with("[simulação] "), "{r:?}");
        assert!(filho.0.try_wait().unwrap().is_none());
        let h = historico_simulado(dir.path());
        assert_eq!(h[0].acao, "[simulação] matou processo");
        assert_eq!(h[0].liberado_bytes, 0);
    }

    #[test]
    fn simulation_fechar_closes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let s = estado_sim(dir.path(), Rules::default());
        let created: DateTime<Utc> = "2001-01-01T00:00:00Z".parse().unwrap();
        let pid = 0xFFFF_FFF0;
        let p = crate::procs::ProcessInfo {
            pid,
            ppid: 0,
            name: "chrome.exe".into(),
            exe: "C:\\chrome.exe".into(),
            cmdline: String::new(),
            created,
            cpu_secs: 0.0,
            private_bytes: 1,
            session_id: 1,
        };
        {
            let mut e = s.estado.write().unwrap();
            e.grupos = classify::group_by_app(std::slice::from_ref(&p));
            e.procs = vec![p];
        }
        let r = fechar_detalhado(&s, "Chrome", true);
        assert!(r.mensagem.starts_with("[simulação] "), "{}", r.mensagem);
        assert_eq!(r.sobreviventes, 0);
        historico_simulado(dir.path());
    }

    #[test]
    fn simulation_limpar_cache_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let f = cache.path().join("a.txt");
        std::fs::write(&f, b"x").unwrap();
        velho(&f);
        let s = estado_sim(dir.path(), so_temp(cache.path()));
        let r = limpar_cache_pedido(&s, cache.path());
        assert!(r.as_ref().is_err_and(|e| e.starts_with("[simulação] ")), "{r:?}");
        assert!(f.exists());
        assert_eq!(historico_simulado(dir.path())[0].acao, "[simulação] limpou cache");
        assert_eq!(limpar_cache_pedido(&s, Path::new("C:\\nao\\existe")).unwrap_err(), "caminho não permitido");
    }

    fn cache_aviso(rotulo: &str, caminho: &Path, automatico: bool, modo: ModoCache) -> CacheInfo {
        CacheInfo { rotulo: rotulo.into(), caminho: caminho.to_path_buf(), bytes: 1, automatico, modo, skip: Vec::new() }
    }

    fn com_arquivo_velho(d: &Path) -> PathBuf {
        let f = d.join("a.txt");
        std::fs::write(&f, b"x").unwrap();
        velho(&f);
        f
    }

    #[test]
    fn toast_cleanup_only_cleans_listed_manual_full_caches() {
        let dir = tempfile::tempdir().unwrap();
        let [manual, transcripts, auto] = [0; 3].map(|_| tempfile::tempdir().unwrap());
        let fm = com_arquivo_velho(manual.path());
        let ft = com_arquivo_velho(transcripts.path());
        let fa = com_arquivo_velho(auto.path());
        let caches = vec![
            cache_aviso("Spotify", manual.path(), false, ModoCache::Tudo),
            cache_aviso("Transcripts do Claude", transcripts.path(), false, ModoCache::MaisVelhoQue(std::time::Duration::from_secs(1))),
            cache_aviso("npm", auto.path(), true, ModoCache::Tudo),
            cache_aviso("Lixeira", Path::new(""), false, ModoCache::Lixeira),
        ];
        let s = AppState::new(Arc::new(RwLock::new(Estado::novo(Rules::default()))), dir.path().to_path_buf(), false);
        let pedidos = [manual.path(), transcripts.path(), auto.path(), Path::new("")].map(Path::to_path_buf);
        let r = limpar_caches_listados(&s, &caches, &pedidos);
        assert!(r[0].starts_with("Spotify: "), "{r:?}");
        assert!(r[1..].iter().all(|m| m.ends_with("caminho não permitido")), "{r:?}");
        assert!(!fm.exists());
        assert!(ft.exists() && fa.exists());
        let h = history::read(dir.path(), 10);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].alvo, "Spotify");
    }

    #[test]
    fn simulation_toast_cleanup_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let manual = tempfile::tempdir().unwrap();
        let f = com_arquivo_velho(manual.path());
        let s = estado_sim(dir.path(), Rules::default());
        let caches = vec![cache_aviso("Spotify", manual.path(), false, ModoCache::Tudo)];
        let r = limpar_caches_listados(&s, &caches, &[manual.path().to_path_buf()]);
        assert!(r[0].starts_with("[simulação] "), "{r:?}");
        assert!(f.exists());
        historico_simulado(dir.path());
        assert_eq!(tratar_botao(&s, AcaoBotao::LimparCaches { caminhos: vec![PathBuf::from("C:\\nao\\existe")] }), None);
    }

    #[test]
    fn simulation_dups_apagar_keeps_files() {
        let dir = tempfile::tempdir().unwrap();
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.bin");
        let b = d.path().join("b.bin");
        std::fs::write(&a, b"same").unwrap();
        std::fs::write(&b, b"same").unwrap();
        let s = estado_sim(dir.path(), Rules::default());
        let g = grupo(&[a.to_str().unwrap(), b.to_str().unwrap()]);
        s.dups().grupos = vec![g.clone()];
        let r = apagar_dups(&s, std::slice::from_ref(&b)).unwrap();
        assert!(r.starts_with("[simulação] "), "{r}");
        assert!(a.exists() && b.exists());
        assert_eq!(s.dups().grupos, vec![g]);
        historico_simulado(dir.path());
        assert!(apagar_dups(&s, &[a.clone(), b.clone()]).is_err());
    }

    const DIAS_8: std::time::Duration = std::time::Duration::from_secs(8 * 86_400);

    fn copia_clone(c: &Path) -> Copia {
        Copia { caminho: c.to_path_buf(), repo: c.to_path_buf(), tipo: copias::Tipo::Clone, travado: false }
    }

    #[test]
    fn analise_de_copias_desligada_recusa_as_entradas() {
        let dir = tempfile::tempdir().unwrap();
        let s = estado_sim(dir.path(), Rules::default());
        let desligada = !copias::ANALISE_COPIAS;
        let pasta = dir.path().join("p");
        assert_eq!(iniciar_copias(&s).err().as_deref() == Some(copias::INDISPONIVEL), desligada);
        assert_eq!(listar_wt(&s, std::time::Duration::ZERO).err().as_deref() == Some(copias::INDISPONIVEL), desligada);
        assert_eq!(remover_wt(&s, std::slice::from_ref(&pasta)) == [copias::INDISPONIVEL], desligada);
        assert!(wiztree::copias_de(std::slice::from_ref(&dir.path().to_path_buf())).is_empty());
        if desligada {
            assert!(!s.wt.ler().rodando && s.wt.ler().concluido_em.is_none());
            assert!(estado_copias(&s).itens.is_empty());
            for p in [crate::controle::Pedido::Wt, crate::controle::Pedido::WtRemover { caminhos: vec![pasta.clone()] }] {
                assert!(crate::controle::indisponivel(&p));
                assert_eq!(crate::controle::atender(&s, p).unwrap_err(), copias::INDISPONIVEL);
            }
            assert!(!crate::controle::indisponivel(&crate::controle::Pedido::Status));
        }
    }

    #[test]
    fn flag_de_copias_igual_no_front() {
        let ts = include_str!("../../src/recursos.ts");
        assert!(ts.contains(&format!("export const ANALISE_COPIAS = {};", copias::ANALISE_COPIAS)), "{ts}");
    }

    #[test]
    fn simulation_wt_remover_keeps_folder() {
        use crate::worktrees::apoio::*;
        let dir = tempfile::tempdir().unwrap();
        let e = env();
        let c = clone_pushed(&e, "c1");
        let regras = Rules { permitir_remover_clones: true, ..Rules::default() };
        let s = estado_sim(dir.path(), regras.clone());
        let r = remover_wt_com(&s, std::slice::from_ref(&c), SystemTime::now(), |_| None);
        assert!(r[0].contains("não está na última lista"), "{r:?}");
        s.wt.rodar(vec![copia_clone(&c)], &Portao::de(&regras));
        let r = remover_wt_com(&s, std::slice::from_ref(&c), SystemTime::now() + DIAS_8, |_| None);
        assert_eq!(r.len(), 1);
        assert!(r[0].starts_with("[simulação] "), "{r:?}");
        assert!(c.join("a.txt").exists());
        historico_simulado(dir.path());
    }

    #[test]
    fn wt_remover_respeita_portao_e_move_para_quarentena() {
        use crate::worktrees::apoio::*;
        let dir = tempfile::tempdir().unwrap();
        let e = env();
        let c = clone_pushed(&e, "c1");
        let q = e.base.join(".q");
        let futuro = SystemTime::now() + DIAS_8;
        let mut est = Estado::novo(Rules::default());
        est.regras = Rules::default();
        let s = AppState::new(Arc::new(RwLock::new(est)), dir.path().to_path_buf(), false);
        s.wt.rodar(vec![copia_clone(&c)], &Portao::default());
        let r = remover_wt_com(&s, std::slice::from_ref(&c), futuro, |_| Some(q.clone()));
        assert!(r[0].contains("Permitir remover clones completos"), "{r:?}");
        crate::monitor::atualizar_regras(&s.estado, Rules { permitir_remover_clones: true, ..Rules::default() });
        let r = remover_wt_com(&s, std::slice::from_ref(&c), SystemTime::now(), |_| Some(q.clone()));
        assert!(r[0].contains("usada nos últimos 7 dias"), "{r:?}");
        assert!(c.exists());
        let r = remover_wt_com(&s, std::slice::from_ref(&c), futuro, |_| Some(q.clone()));
        assert!(r[0].contains("na quarentena por 7 dias"), "{r:?}");
        assert!(!c.exists());
        assert_eq!(quarentena::estado(std::slice::from_ref(&q), &crate::controle::sid_atual().unwrap()).itens, 1);
        assert!(s.wt.ler().itens.is_empty());
    }

    #[test]
    fn wt_remover_move_worktree_ligado_sem_a_chave_de_clones() {
        use crate::worktrees::apoio::*;
        let dir = tempfile::tempdir().unwrap();
        let e = env();
        let c = clone_pushed(&e, "c1");
        let wt = e.base.join("wt1");
        g(&c, &["worktree", "add", "-b", "feat", wt.to_str().unwrap(), "origin/main"]);
        g(&wt, &["push", "-u", "origin", "feat"]);
        let q = e.base.join(".q");
        let s = AppState::new(Arc::new(RwLock::new(Estado::novo(Rules::default()))), dir.path().to_path_buf(), false);
        s.wt.rodar(copias::de_repos(std::slice::from_ref(&c)), &Portao::default());
        let r = remover_wt_com(&s, std::slice::from_ref(&c), SystemTime::now() + DIAS_8, |_| Some(q.clone()));
        assert!(r[0].contains("outros worktrees") || r[0].contains("Permitir"), "{r:?}");
        let r = remover_wt_com(&s, std::slice::from_ref(&wt), SystemTime::now() + DIAS_8, |_| Some(q.clone()));
        assert!(r[0].contains("na quarentena"), "{r:?}");
        assert!(!wt.exists());
        assert!(!g(&c, &["worktree", "list", "--porcelain"]).contains("wt1"));
        assert!(c.exists());
    }

    #[test]
    fn wt_remover_recusa_semgit_e_tipo_trocado() {
        use crate::worktrees::apoio::*;
        let dir = tempfile::tempdir().unwrap();
        let e = env();
        let c = clone_pushed(&e, "c1");
        let plain = e.base.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let regras = Rules { permitir_remover_clones: true, ..Rules::default() };
        let s = estado_sim(dir.path(), regras.clone());
        let trocado = Copia { tipo: copias::Tipo::Worktree, ..copia_clone(&c) };
        s.wt.rodar(vec![trocado, copia_clone(&plain)], &Portao::de(&regras));
        let futuro = SystemTime::now() + DIAS_8;
        let r = remover_wt_com(&s, &[c.clone(), plain.clone()], futuro, |_| None);
        assert!(r[0].contains("não confere"), "{r:?}");
        assert!(r[1].contains("não tem mais git"), "{r:?}");
        assert!(c.exists() && plain.exists());
    }

    #[test]
    fn simulation_tarefa_and_docker_do_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let s = estado_sim(dir.path(), Rules::default());
        assert!(s.simulacao);
        let t = executar_tarefa(&s, Tarefa::PagefileFixo).unwrap();
        assert!(t.mensagem.starts_with("[simulação] ") && !t.precisa_reiniciar, "{t:?}");
        assert_eq!(tratar_botao(&s, AcaoBotao::Tarefa(Tarefa::Dism)), None);
        assert!(limpar_docker(&s).unwrap().starts_with("[simulação] "));
        assert_eq!(historico_simulado(dir.path()).len(), 3);
    }

    fn processo(pid: u32, nome: &str, exe: &str, cmd: &str) -> crate::procs::ProcessInfo {
        crate::procs::ProcessInfo {
            pid,
            ppid: 0,
            name: nome.into(),
            exe: exe.into(),
            cmdline: cmd.into(),
            created: "2001-01-01T00:00:00Z".parse().unwrap(),
            cpu_secs: 0.0,
            private_bytes: 1,
            session_id: 1,
        }
    }

    #[test]
    fn fechar_targets_only_app_processes_of_that_label() {
        let procs = vec![
            processo(0xFFFF_FF00, "claude.exe", "C:\\Users\\a\\.local\\bin\\claude.exe", "claude"),
            processo(0xFFFF_FF04, "claude.exe", "", "claude"),
            processo(0xFFFF_FF08, "chrome.exe", "C:\\chrome.exe", ""),
            processo(0xFFFF_FF0C, "explorer.exe", "C:\\Windows\\explorer.exe", ""),
            processo(0xFFFF_FF10, "chrome.exe", "C:\\chrome.exe", ""),
        ];
        let pids = |label: &str| alvos_fechar(&procs, label).iter().map(|a| a.0).collect::<Vec<u32>>();
        assert_eq!(pids("Chrome"), vec![0xFFFF_FF08, 0xFFFF_FF10]);
        assert_eq!(pids("Claude (não identificado)"), vec![0xFFFF_FF04]);
        assert!(pids("Claude").is_empty());
        assert!(pids("Sistema").is_empty());
        assert!(pids("git").is_empty());
    }

    #[test]
    fn fechar_rejects_non_app_labels() {
        let dir = tempfile::tempdir().unwrap();
        let s = AppState::new(Arc::new(RwLock::new(Estado::novo(Rules::default()))), dir.path().to_path_buf(), false);
        let mut cli = processo(0xFFFF_FF00, "claude.exe", "C:\\Users\\a\\.local\\bin\\claude.exe", "claude");
        cli.session_id = 1;
        let mut explorer = processo(0xFFFF_FF0C, "explorer.exe", "C:\\Windows\\explorer.exe", "");
        explorer.session_id = 1;
        {
            let mut e = s.estado.write().unwrap();
            e.procs = vec![cli, explorer];
            e.grupos = classify::group_by_app(&e.procs);
        }
        for label in ["Claude", "Sistema"] {
            let r = fechar_detalhado(&s, label, true);
            assert_eq!(r.mensagem, format!("{label} não é um app que o Cleaner possa fechar"));
            assert_eq!(r.sobreviventes, 0);
        }
        assert_eq!(fechar_detalhado(&s, "Chrome", true).mensagem, "Chrome não está mais aberto");
        assert!(history::read(dir.path(), 10).is_empty());
    }

    #[test]
    fn descartar_dups_cancels_and_frees_groups() {
        let dir = tempfile::tempdir().unwrap();
        let s = AppState::new(Arc::new(RwLock::new(Estado::novo(Rules::default()))), dir.path().to_path_buf(), false);
        s.dups().grupos = vec![grupo(&["a", "b"])];
        s.dups_lidos.store(5, Ordering::Relaxed);
        s.dups_fases.etapa(3, 10);
        s.descartar_dups();
        assert_eq!(s.dups_fases.ler().total, 0);
        assert!(s.dups().grupos.is_empty());
        assert!(s.dups_cancel.load(Ordering::Relaxed));
        assert_eq!(s.dups_lidos.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn bloquear_baixo_runs_in_background_mode() {
        let dentro = tauri::async_runtime::block_on(bloquear_baixo(space::tests::em_fundo)).unwrap();
        assert!(dentro);
        let fora = tauri::async_runtime::block_on(bloquear(space::tests::em_fundo)).unwrap();
        assert!(!fora);
    }

    #[test]
    fn unsafe_full_caches_never_become_cache_targets() {
        let r = Rules {
            full_caches: vec!["C:\\Windows".into(), "C:\\Windows\\System32".into(), "C:\\".into()],
            ..Rules::default()
        };
        let alvos = cleanup::auto_targets(&r);
        assert!(alvos.iter().all(|t| !t.raiz.starts_with("C:\\Windows") && t.raiz != Path::new("C:\\")));
        let caches = space::known_cache_entries(&r);
        assert!(caches.iter().all(|c| !c.caminho.starts_with("C:\\Windows")));
    }
}
