use crate::admin::{self, Tarefa};
use crate::classify::{AppGroup, Kind, group_by_app};
use crate::cleanup::{self, CleanResult};
use crate::history::{self, DiskSample, HistoryEntry};
use crate::idle::{DeadProcess, IdleTracker, find_dead, separar_presos};
use crate::kill::{self, KillError};
use crate::metrics::{MetricsRing, Sampler, SystemMetrics};
use crate::notify::{AcaoBotao, Notificacao, Notifier};
use crate::procs::{ProcessInfo, Snapshotter};
use crate::rules::Rules;
use crate::space::{self, CacheInfo};
use crate::triggers::{self, Cooldowns, Trigger};
use chrono::{DateTime, Duration, Utc};
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration as Mono, Instant, SystemTime};
use windows::Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, SetPriorityClass};

const GIB: f64 = (1u64 << 30) as f64;
const TICK: Mono = Mono::from_secs(5);
pub const SIM_PREFIXO: &str = "[simulação] ";
const ACAO_MATOU: &str = "matou processo";
const ACAO_CACHE: &str = "limpou cache";
const ACAO_ERRO: &str = "erro interno";
const MAX_AUTO: usize = 100;
const LOG_ERRO_A_CADA: Mono = Mono::from_secs(600);
const TETO_REPETE: Mono = Mono::from_secs(24 * 3600);
const TETO_CRESCEU_GB: f64 = 2.0;

pub struct Estado {
    pub atual: Option<SystemMetrics>,
    pub ring: MetricsRing,
    pub procs: Vec<ProcessInfo>,
    pub grupos: Vec<AppGroup>,
    pub mortos: Vec<DeadProcess>,
    pub presos: Vec<DeadProcess>,
    pub ultimo_auto: Vec<HistoryEntry>,
    pub regras: Rules,
    pub resumo: String,
    pub teto_encolheu_em: Option<DateTime<Utc>>,
    pub freados: usize,
}

impl Estado {
    pub fn novo(regras: Rules) -> Estado {
        Estado {
            atual: None,
            ring: MetricsRing::new(MetricsRing::SIX_HOURS_AT_5S),
            procs: Vec::new(),
            grupos: Vec::new(),
            mortos: Vec::new(),
            presos: Vec::new(),
            ultimo_auto: Vec::new(),
            regras: regras.sanitized(),
            resumo: "tudo ok".into(),
            teto_encolheu_em: None,
            freados: 0,
        }
    }
}

fn purgar_quarentena() {
    let r = crate::controle::sid_atual().and_then(|sid| {
        crate::quarentena::purgar(
            &crate::quarentena::raizes(&sid),
            &sid,
            chrono::Local::now().naive_local(),
            Some(crate::quarentena::DIAS),
        )
    });
    match r {
        Ok(f) if f.itens > 0 => crate::diag!("quarentena: {} cópias vencidas apagadas", f.itens),
        Ok(_) => {}
        Err(e) => crate::diag!("falha ao esvaziar a quarentena: {e}"),
    }
}

pub fn atualizar_regras(estado: &Arc<RwLock<Estado>>, regras: Rules) {
    escrever(estado).regras = regras.sanitized();
}

fn ler(e: &Arc<RwLock<Estado>>) -> std::sync::RwLockReadGuard<'_, Estado> {
    e.read().unwrap_or_else(|p| p.into_inner())
}

fn escrever(e: &Arc<RwLock<Estado>>) -> std::sync::RwLockWriteGuard<'_, Estado> {
    e.write().unwrap_or_else(|p| p.into_inner())
}

pub trait Fontes {
    fn metrics(&mut self) -> anyhow::Result<SystemMetrics>;
    fn procs(&mut self) -> anyhow::Result<Vec<ProcessInfo>>;
}

pub trait Acoes: Send + Sync {
    fn matar(&self, pid: u32, name: &str, created: DateTime<Utc>) -> Result<u64, KillError>;
    fn encerrando(&self, _pid: u32, _created: DateTime<Utc>) -> bool {
        false
    }
    fn frear(&self, _pid: u32, _created: DateTime<Utc>, _livres: u32) -> Result<bool, String> {
        Ok(false)
    }
    fn limpar(&self, rules: &Rules) -> Vec<(String, CleanResult)>;
    fn caches(&self, rules: &Rules) -> Vec<CacheInfo>;
}

pub struct RealFontes {
    sampler: Sampler,
    snap: Snapshotter,
}

impl RealFontes {
    pub fn new() -> anyhow::Result<RealFontes> {
        Ok(RealFontes { sampler: Sampler::new()?, snap: Snapshotter::new()? })
    }
}

impl Fontes for RealFontes {
    fn metrics(&mut self) -> anyhow::Result<SystemMetrics> {
        self.sampler.sample()
    }

    fn procs(&mut self) -> anyhow::Result<Vec<ProcessInfo>> {
        self.snap.snapshot()
    }
}

pub struct RealAcoes;

impl Acoes for RealAcoes {
    fn matar(&self, pid: u32, name: &str, created: DateTime<Utc>) -> Result<u64, KillError> {
        kill::kill_verified(pid, name, created)
    }

    fn encerrando(&self, pid: u32, created: DateTime<Utc>) -> bool {
        kill::encerrando(pid, created)
    }

    fn frear(&self, pid: u32, created: DateTime<Utc>, livres: u32) -> Result<bool, String> {
        crate::freio::aplicar(pid, created, livres)
    }

    fn limpar(&self, rules: &Rules) -> Vec<(String, CleanResult)> {
        cleanup::run_targets(&cleanup::auto_targets(rules), SystemTime::now())
    }

    fn caches(&self, rules: &Rules) -> Vec<CacheInfo> {
        space::known_caches(rules)
    }
}

#[derive(Default)]
pub struct SimAcoes {
    pub registro: Mutex<Vec<String>>,
}

impl SimAcoes {
    fn anotar(&self, linha: String) {
        self.registro.lock().unwrap_or_else(|p| p.into_inner()).push(linha);
    }
}

impl Acoes for SimAcoes {
    fn matar(&self, pid: u32, name: &str, _created: DateTime<Utc>) -> Result<u64, KillError> {
        self.anotar(format!("matar {name} {pid}"));
        Ok(0)
    }

    fn encerrando(&self, pid: u32, created: DateTime<Utc>) -> bool {
        kill::encerrando(pid, created)
    }

    fn limpar(&self, _rules: &Rules) -> Vec<(String, CleanResult)> {
        self.anotar("limpar".into());
        Vec::new()
    }

    fn caches(&self, _rules: &Rules) -> Vec<CacheInfo> {
        self.anotar("caches".into());
        Vec::new()
    }
}

pub struct Simulacao {
    inicio: DateTime<Utc>,
    snap: Option<Snapshotter>,
}

impl Simulacao {
    pub fn new(inicio: DateTime<Utc>) -> Simulacao {
        Simulacao { inicio, snap: None }
    }

    pub fn metrics_at(&self, now: DateTime<Utc>) -> SystemMetrics {
        let frac = ((now - self.inicio).num_milliseconds().clamp(0, 120_000) as f64) / 120_000.0;
        let pct = 80.0 + 15.0 * frac;
        let limit = (48.0 * GIB) as u64;
        SystemMetrics {
            ts: now,
            commit_bytes: (limit as f64 * pct / 100.0) as u64,
            commit_limit_bytes: limit,
            phys_total_bytes: (16.0 * GIB) as u64,
            phys_avail_bytes: (2.0 * GIB) as u64,
            pagefile_bytes: (32.0 * GIB) as u64,
            page_reads_per_sec: 0.0,
            c_free_bytes: (18.0 * GIB) as u64,
            c_total_bytes: (500.0 * GIB) as u64,
            nonpaged_pool_bytes: 0,
        }
    }
}

impl Fontes for Simulacao {
    fn metrics(&mut self) -> anyhow::Result<SystemMetrics> {
        Ok(self.metrics_at(Utc::now()))
    }

    fn procs(&mut self) -> anyhow::Result<Vec<ProcessInfo>> {
        if self.snap.is_none() {
            self.snap = Some(Snapshotter::new()?);
        }
        match self.snap.as_mut() {
            Some(s) => s.snapshot(),
            None => Ok(Vec::new()),
        }
    }
}

fn dec1(x: f64) -> String {
    format!("{x:.1}").replace('.', ",")
}

fn gb(bytes: u64) -> String {
    dec1(bytes as f64 / GIB)
}

fn humano(d: Duration) -> String {
    let s = d.num_seconds().max(0);
    if s < 60 { format!("{s} s") } else { format!("{} min", s / 60) }
}

fn ligado(kind: &Kind, rules: &Rules) -> bool {
    match kind {
        Kind::GradleDaemon | Kind::GradleWorker => rules.auto_gradle,
        Kind::KotlinDaemon => rules.auto_kotlin,
        Kind::Git => rules.auto_git,
        Kind::Claude => rules.auto_claude,
        _ => false,
    }
}

fn entrada(now: DateTime<Utc>, acao: String, alvo: String, bytes: u64) -> HistoryEntry {
    HistoryEntry { ts: now, acao, alvo, liberado_bytes: bytes, automatico: true }
}

struct Abate {
    pid: u32,
    ok: bool,
    entrada: HistoryEntry,
}

type Chave = (u32, DateTime<Utc>);

fn matar_mortos(
    mortos: &[DeadProcess],
    rules: &Rules,
    acoes: &dyn Acoes,
    simulacao: bool,
    now: DateTime<Utc>,
) -> Vec<Abate> {
    let mut out = Vec::new();
    for d in mortos.iter().filter(|d| ligado(&d.kind, rules)) {
        let alvo = format!("{} (pid {}): {}", d.name, d.pid, d.reason);
        out.push(match acoes.matar(d.pid, &d.name, d.created) {
            Ok(bytes) => {
                let bytes = if simulacao { d.private_bytes } else { bytes };
                Abate { pid: d.pid, ok: true, entrada: entrada(now, ACAO_MATOU.into(), alvo, bytes) }
            }
            Err(e) => Abate {
                pid: d.pid,
                ok: false,
                entrada: entrada(now, format!("falhou: {e}"), format!("{} (pid {})", d.name, d.pid), 0),
            },
        });
    }
    out
}

pub fn auto_kill(
    estado: &Estado,
    rules: &Rules,
    acoes: &dyn Acoes,
    simulacao: bool,
    now: DateTime<Utc>,
) -> Vec<HistoryEntry> {
    matar_mortos(&estado.mortos, rules, acoes, simulacao, now).into_iter().map(|a| a.entrada).collect()
}

fn due(last: &mut Option<Mono>, mono: Mono, every: Mono) -> bool {
    if last.is_none_or(|l| mono.saturating_sub(l) >= every) {
        *last = Some(mono);
        return true;
    }
    false
}

struct ResultadoJob {
    limpeza: Vec<(String, CleanResult)>,
    caches: Vec<CacheInfo>,
}

pub struct Motor {
    dir: PathBuf,
    estado: Arc<RwLock<Estado>>,
    fontes: Box<dyn Fontes>,
    acoes: Arc<dyn Acoes>,
    notifier: Box<dyn Notifier>,
    simulacao: bool,
    day_ring: MetricsRing,
    cd: Cooldowns,
    tracker: IdleTracker,
    procs_ok: bool,
    job: Option<Receiver<ResultadoJob>>,
    tentados: HashSet<Chave>,
    freados: HashSet<Chave>,
    liberou_pendente: (usize, u64),
    teto_avisado: Option<(Mono, f64)>,
    ultimo_envio: HashMap<&'static str, Mono>,
    last_procs: Option<Mono>,
    last_day: Option<Mono>,
    last_hour: Option<Mono>,
    last_erro: Option<Mono>,
    last_erro_metricas: Option<Mono>,
}

impl Motor {
    pub fn new(
        dir: PathBuf,
        estado: Arc<RwLock<Estado>>,
        fontes: Box<dyn Fontes>,
        acoes: Arc<dyn Acoes>,
        notifier: Box<dyn Notifier>,
        simulacao: bool,
    ) -> Motor {
        let acoes: Arc<dyn Acoes> = if simulacao { Arc::new(SimAcoes::default()) } else { acoes };
        Motor {
            dir,
            estado,
            fontes,
            acoes,
            notifier,
            simulacao,
            day_ring: MetricsRing::new(MetricsRing::DAY_AT_1MIN),
            cd: Cooldowns::default(),
            tracker: IdleTracker::new(),
            procs_ok: true,
            job: None,
            tentados: HashSet::new(),
            freados: HashSet::new(),
            liberou_pendente: (0, 0),
            teto_avisado: None,
            ultimo_envio: HashMap::new(),
            last_procs: None,
            last_day: None,
            last_hour: None,
            last_erro: None,
            last_erro_metricas: None,
        }
    }

    pub fn tick_seguro(&mut self, now: DateTime<Utc>, mono: Mono) {
        let r = catch_unwind(AssertUnwindSafe(|| self.tick(now, mono)));
        let Err(p) = r else { return };
        if !due(&mut self.last_erro, mono, LOG_ERRO_A_CADA) {
            return;
        }
        let msg = p
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "falha desconhecida".into());
        self.gravar(entrada(now, ACAO_ERRO.into(), msg, 0));
    }

    pub fn tick(&mut self, now: DateTime<Utc>, mono: Mono) {
        self.drenar(now);
        let rules = ler(&self.estado).regras.clone();
        let m = match self.fontes.metrics() {
            Ok(m) => m,
            Err(e) => {
                self.sem_metricas(now, mono, &e.to_string());
                return;
            }
        };
        self.registrar_metricas(&m);
        if due(&mut self.last_day, mono, Mono::from_secs(60)) {
            self.day_ring.push(m.clone());
        }
        let escaneou = due(&mut self.last_procs, mono, Mono::from_secs(15));
        if escaneou {
            self.atualizar_procs(now, &rules);
        }
        if !self.simulacao && due(&mut self.last_hour, mono, Mono::from_secs(3600)) {
            if let Err(e) = history::append_disk(&self.dir, &DiskSample { ts: m.ts, livre_bytes: m.c_free_bytes }) {
                crate::diag!("falha ao gravar amostra de disco: {e}");
            }
            if let Err(e) = history::prune(&self.dir, now) {
                crate::diag!("falha ao podar o histórico: {e}");
            }
            if let Err(e) = history::prune_disk(&self.dir, now) {
                crate::diag!("falha ao podar as amostras de disco: {e}");
            }
            purgar_quarentena();
        }
        let gatilhos = triggers::evaluate(&m, &self.day_ring, &rules, &mut self.cd, now);
        let disparou = gatilhos.iter().any(|g| matches!(g, Trigger::CommitAlto { .. }));
        if m.commit_pct() >= rules.commit_trigger_pct && (escaneou || disparou) {
            self.commit_alto(&m, &rules, now, mono, escaneou);
        } else {
            self.avisar_liberou(m.commit_pct(), mono, &rules);
        }
        for g in gatilhos {
            match g {
                Trigger::CommitAlto { .. } => {}
                Trigger::DiscoBaixo { .. } => {
                    if self.liberado("disco", mono, &rules) {
                        self.iniciar_job(&rules, now);
                    }
                }
                Trigger::TetoEncolheu { gb } => {
                    escrever(&self.estado).teto_encolheu_em = Some(now);
                    let repetir = self
                        .teto_avisado
                        .is_none_or(|(t, g)| mono.saturating_sub(t) >= TETO_REPETE || gb >= g + TETO_CRESCEU_GB);
                    if repetir {
                        self.teto_avisado = Some((mono, gb));
                        self.teto_encolheu(&m, gb);
                    }
                }
            }
        }
        self.atualizar_resumo(&rules);
    }

    fn liberado(&mut self, tipo: &'static str, mono: Mono, rules: &Rules) -> bool {
        let cooldown = Mono::from_secs(rules.notify_cooldown_min.max(1) as u64 * 60);
        if self.ultimo_envio.get(tipo).is_some_and(|l| mono.saturating_sub(*l) < cooldown) {
            return false;
        }
        self.ultimo_envio.insert(tipo, mono);
        true
    }

    fn sem_metricas(&mut self, now: DateTime<Utc>, mono: Mono, erro: &str) {
        if due(&mut self.last_erro_metricas, mono, LOG_ERRO_A_CADA) {
            self.gravar(entrada(now, ACAO_ERRO.into(), format!("métricas indisponíveis: {erro}"), 0));
        }
        let mut e = escrever(&self.estado);
        let idade = e.atual.as_ref().map(|a| now - a.ts);
        match idade {
            Some(i) if i > Duration::seconds(30) => e.resumo = format!("sem dados há {}", humano(i)),
            None => e.resumo = "sem dados".into(),
            _ => {}
        }
    }

    fn registrar_metricas(&self, m: &SystemMetrics) {
        let mut e = escrever(&self.estado);
        e.ring.push(m.clone());
        e.atual = Some(m.clone());
    }

    fn resample(&mut self) -> Option<SystemMetrics> {
        let m = self.fontes.metrics().ok()?;
        self.registrar_metricas(&m);
        Some(m)
    }

    fn atualizar_procs(&mut self, now: DateTime<Utc>, rules: &Rules) {
        match self.fontes.procs() {
            Ok(p) => {
                self.tracker.record(now, &p);
                let (mortos, presos) =
                    separar_presos(find_dead(&self.tracker, &p, rules, now), |pid, c| self.acoes.encerrando(pid, c));
                let novos: Vec<DeadProcess> = presos
                    .iter()
                    .filter(|d| ligado(&d.kind, rules) && !self.tentados.contains(&(d.pid, d.created)))
                    .cloned()
                    .collect();
                let grupos = group_by_app(&p);
                let vivos: HashSet<Chave> = p.iter().map(|x| (x.pid, x.created)).collect();
                self.tentados.retain(|k| vivos.contains(k));
                self.freados.retain(|k| vivos.contains(k));
                if rules.freio_compilacao {
                    self.frear_compilacoes(&p, rules);
                }
                let mut e = escrever(&self.estado);
                e.freados = self.freados.len();
                e.procs = p;
                e.grupos = grupos;
                e.mortos = mortos;
                e.presos = presos;
                drop(e);
                for d in novos {
                    self.tentados.insert((d.pid, d.created));
                    let alvo = format!("{} (pid {})", d.name, d.pid);
                    self.gravar(entrada(now, format!("falhou: {}", KillError::Preso), alvo, 0));
                }
                self.procs_ok = true;
            }
            Err(_) => self.procs_ok = false,
        }
    }

    fn frear_compilacoes(&mut self, procs: &[ProcessInfo], rules: &Rules) {
        let livres = rules.nucleos_livres.clamp(1, 32) as u32;
        for p in procs.iter().filter(|p| crate::freio::alvo(p, &rules.never_touch)) {
            if !self.freados.insert((p.pid, p.created)) {
                continue;
            }
            if let Err(e) = self.acoes.frear(p.pid, p.created, livres) {
                crate::diag!("não foi possível segurar {} (pid {}): {e}", p.name, p.pid);
            }
        }
    }

    fn atualizar_resumo(&self, rules: &Rules) {
        let mut e = escrever(&self.estado);
        let Some(m) = e.atual.clone() else { return };
        e.resumo = if m.commit_pct() >= rules.commit_trigger_pct {
            "memória no limite"
        } else if (m.c_free_bytes as f64 / GIB) < rules.disk_trigger_gb {
            "disco quase cheio"
        } else {
            "tudo ok"
        }
        .into();
    }

    fn gravar(&self, mut e: HistoryEntry) {
        if self.simulacao && !e.acao.starts_with(SIM_PREFIXO) {
            e.acao = format!("{SIM_PREFIXO}{}", e.acao);
        }
        if let Err(err) = history::append(&self.dir, &e) {
            crate::diag!("falha ao gravar histórico: {err}");
        }
        let mut s = escrever(&self.estado);
        s.ultimo_auto.push(e);
        let excesso = s.ultimo_auto.len().saturating_sub(MAX_AUTO);
        s.ultimo_auto.drain(..excesso);
    }

    fn avisar(&self, titulo: String, texto: String, botoes: Vec<(String, AcaoBotao)>) {
        let titulo = if self.simulacao { format!("{SIM_PREFIXO}{titulo}") } else { titulo };
        self.notifier.enviar(Notificacao { titulo, texto, botoes });
    }

    fn commit_alto(&mut self, m: &SystemMetrics, rules: &Rules, now: DateTime<Utc>, mono: Mono, escaneou: bool) {
        let mut depois = m.clone();
        if !escaneou {
            self.atualizar_procs(now, rules);
        }
        let mortos: Vec<DeadProcess> = ler(&self.estado)
            .mortos
            .iter()
            .filter(|d| !self.tentados.contains(&(d.pid, d.created)))
            .cloned()
            .collect();
        let abates = if self.procs_ok {
            matar_mortos(&mortos, rules, &*self.acoes, self.simulacao, now)
        } else {
            Vec::new()
        };
        let houve = !abates.is_empty();
        for a in &abates {
            if let Some(d) = mortos.iter().find(|d| d.pid == a.pid) {
                self.tentados.insert((d.pid, d.created));
            }
        }
        let mortos_ok: Vec<u32> = abates.iter().filter(|a| a.ok).map(|a| a.pid).collect();
        self.liberou_pendente.0 += mortos_ok.len();
        self.liberou_pendente.1 += abates.iter().filter(|a| a.ok).map(|a| a.entrada.liberado_bytes).sum::<u64>();
        for a in abates {
            self.gravar(a.entrada);
        }
        if !self.simulacao {
            escrever(&self.estado).mortos.retain(|d| !mortos_ok.contains(&d.pid));
        }
        if houve {
            depois = self.resample().unwrap_or(depois);
        }
        let pct = depois.commit_pct();
        self.avisar_liberou(pct, mono, rules);
        if pct >= rules.commit_trigger_pct && self.liberado("commit", mono, rules) {
            let apps: Vec<AppGroup> = ler(&self.estado)
                .grupos
                .iter()
                .filter(|g| matches!(g.kind, Kind::App(_)))
                .take(2)
                .cloned()
                .collect();
            let mut botoes: Vec<(String, AcaoBotao)> = apps
                .iter()
                .map(|g| (format!("Fechar {}", g.label), AcaoBotao::FecharApp { label: g.label.clone() }))
                .collect();
            let texto = if apps.is_empty() {
                botoes.push(("Ver na janela".into(), AcaoBotao::AbrirAba { aba: "agora".into() }));
                "Nenhum app grande aberto. Veja quem mais consome na janela.".to_string()
            } else {
                let lista: Vec<String> =
                    apps.iter().map(|g| format!("{} {} GB", g.label, gb(g.private_bytes))).collect();
                format!("Maiores: {}.", lista.join(", "))
            };
            self.avisar(format!("Memória em {pct:.0}%, vai travar"), texto, botoes);
        }
    }

    fn avisar_liberou(&mut self, pct: f64, mono: Mono, rules: &Rules) {
        let (feitos, liberado) = self.liberou_pendente;
        if feitos == 0 || !self.liberado("liberou", mono, rules) {
            return;
        }
        self.liberou_pendente = (0, 0);
        let alvo = if feitos == 1 { "processo parado" } else { "processos parados" };
        self.avisar(
            format!("Cleaner liberou {} GB", gb(liberado)),
            format!("Matou {feitos} {alvo}. Memória em {pct:.0}%."),
            Vec::new(),
        );
    }

    fn iniciar_job(&mut self, rules: &Rules, now: DateTime<Utc>) {
        if self.job.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let acoes = self.acoes.clone();
        let rules = rules.clone();
        let lancado = space::spawn_background(move || {
            let limpeza = if rules.auto_caches { acoes.limpar(&rules) } else { Vec::new() };
            let caches = acoes.caches(&rules);
            let _ = tx.send(ResultadoJob { limpeza, caches });
        });
        match lancado {
            Ok(_) => self.job = Some(rx),
            Err(e) => {
                crate::diag!("não foi possível iniciar a limpeza: {e}");
                self.gravar(entrada(now, ACAO_ERRO.into(), format!("limpeza não iniciou: {e}"), 0));
            }
        }
    }

    pub fn drenar(&mut self, now: DateTime<Utc>) {
        let Some(rx) = &self.job else { return };
        let r = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.job = None;
                self.gravar(entrada(now, ACAO_ERRO.into(), "a limpeza de caches parou antes de terminar".into(), 0));
                return;
            }
        };
        self.job = None;
        let rules = ler(&self.estado).regras.clone();
        self.concluir_job(r, &rules, now);
    }

    fn concluir_job(&mut self, r: ResultadoJob, rules: &Rules, now: DateTime<Utc>) {
        for (rotulo, res) in r.limpeza {
            if res.bytes > 0 || res.arquivos > 0 {
                self.gravar(entrada(now, ACAO_CACHE.into(), rotulo, res.bytes));
            }
        }
        if self.simulacao && rules.auto_caches {
            self.gravar(entrada(now, ACAO_CACHE.into(), "caches e temporários".into(), 0));
        }
        let atual = self.resample().or_else(|| ler(&self.estado).atual.clone());
        let Some(depois) = atual else { return };
        let livre_gb = depois.c_free_bytes as f64 / GIB;
        if livre_gb >= rules.disk_trigger_gb {
            return;
        }
        let mut caches: Vec<CacheInfo> = r.caches.into_iter().filter(|c| c.bytes > 0 && c.limpavel_por_aviso()).collect();
        caches.sort_by(|a, b| b.bytes.cmp(&a.bytes));
        let total: u64 = caches.iter().map(|c| c.bytes).sum();
        let mut botoes = Vec::new();
        let texto = if total == 0 {
            "Nada óbvio para apagar sozinho. Veja a aba Espaço.".to_string()
        } else {
            let caminhos = caches.iter().map(|c| c.caminho.clone()).collect();
            botoes.push(("Limpar agora".to_string(), AcaoBotao::LimparCaches { caminhos }));
            let lista: Vec<String> =
                caches.iter().take(3).map(|c| format!("{} {} GB", c.rotulo, gb(c.bytes))).collect();
            format!("Dá pra liberar {} GB: {}.", gb(total), lista.join(", "))
        };
        botoes.push(("Ver espaço".to_string(), AcaoBotao::AbrirAba { aba: "espaco".into() }));
        self.avisar(format!("C: com {} GB livres", dec1(livre_gb)), texto, botoes);
    }

    fn teto_encolheu(&mut self, m: &SystemMetrics, encolheu_gb: f64) {
        let mut texto =
            "O pagefile está diminuindo sozinho. Fixar em 16–48 GB evita isso (precisa reiniciar).".to_string();
        let mut botoes = Vec::new();
        match admin::pagefile_preflight(m.c_free_bytes) {
            Ok(()) => botoes.push(("Fixar pagefile".to_string(), AcaoBotao::Tarefa(Tarefa::PagefileFixo))),
            Err(motivo) => {
                texto.push_str(&format!(" Para fixar, {motivo}."));
                botoes.push(("Ver espaço".to_string(), AcaoBotao::AbrirAba { aba: "espaco".into() }));
            }
        }
        self.avisar(format!("O teto de memória encolheu {} GB", dec1(encolheu_gb)), texto, botoes);
    }
}

pub fn start(data_dir: PathBuf, notifier: Box<dyn Notifier>, simulacao: bool) -> Arc<RwLock<Estado>> {
    let regras = Rules::load(&data_dir).sanitized();
    let estado = Arc::new(RwLock::new(Estado::novo(regras)));
    let compartilhado = estado.clone();
    let dir = data_dir.clone();
    let lancado = std::thread::Builder::new().name("cleaner-monitor".into()).spawn(move || {
        unsafe {
            let _ = SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS);
        }
        let fontes: Box<dyn Fontes> = if simulacao {
            Box::new(Simulacao::new(Utc::now()))
        } else {
            let mut avisou = false;
            loop {
                match RealFontes::new() {
                    Ok(f) => break Box::new(f),
                    Err(e) => {
                        if !avisou {
                            avisou = true;
                            crate::diag!("fontes indisponíveis: {e}");
                            let _ = history::append(
                                &data_dir,
                                &entrada(Utc::now(), ACAO_ERRO.into(), format!("fontes indisponíveis: {e}"), 0),
                            );
                            escrever(&compartilhado).resumo = "sem dados".into();
                        }
                        std::thread::sleep(TICK);
                    }
                }
            }
        };
        let mut motor =
            Motor::new(data_dir, compartilhado, fontes, Arc::new(RealAcoes), notifier, simulacao);
        let inicio = Instant::now();
        let mut proximo = inicio;
        loop {
            motor.tick_seguro(Utc::now(), inicio.elapsed());
            proximo += TICK;
            let agora = Instant::now();
            if proximo > agora {
                std::thread::sleep(proximo - agora);
            } else {
                proximo = agora;
            }
        }
    });
    if let Err(e) = lancado {
        crate::diag!("não foi possível iniciar o monitor: {e}");
        let _ = history::append(
            &dir,
            &entrada(Utc::now(), ACAO_ERRO.into(), format!("monitor não iniciou: {e}"), 0),
        );
        escrever(&estado).resumo = "monitor parado".into();
    }
    estado
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleanup::CleanResult;
    use crate::notify::{AcaoBotao, Notificacao, Notifier};
    use crate::space::{CacheInfo, ModoCache};
    use std::collections::VecDeque;

    const G: u64 = 1 << 30;

    fn t0() -> DateTime<Utc> {
        "2026-12-18T12:00:00Z".parse().unwrap()
    }

    fn m(ts: DateTime<Utc>, pct: u64, limit_gb: u64, free_gb: u64) -> SystemMetrics {
        SystemMetrics {
            ts,
            commit_bytes: limit_gb * G / 100 * pct,
            commit_limit_bytes: limit_gb * G,
            phys_total_bytes: 16 * G,
            phys_avail_bytes: 8 * G,
            pagefile_bytes: 0,
            page_reads_per_sec: 0.0,
            c_free_bytes: free_gb * G,
            c_total_bytes: 500 * G,
            nonpaged_pool_bytes: 0,
        }
    }

    struct Fs {
        metrics: VecDeque<SystemMetrics>,
        last: SystemMetrics,
        procs: Option<Vec<ProcessInfo>>,
        panica: bool,
        falha: bool,
    }

    struct FakeFontes(Arc<Mutex<Fs>>);

    impl Fontes for FakeFontes {
        fn metrics(&mut self) -> anyhow::Result<SystemMetrics> {
            let mut fs = self.0.lock().unwrap();
            if fs.panica {
                drop(fs);
                panic!("fonte quebrada");
            }
            if fs.falha {
                anyhow::bail!("contador indisponível");
            }
            if let Some(next) = fs.metrics.pop_front() {
                fs.last = next;
            }
            Ok(fs.last.clone())
        }

        fn procs(&mut self) -> anyhow::Result<Vec<ProcessInfo>> {
            self.0.lock().unwrap().procs.clone().ok_or_else(|| anyhow::anyhow!("snapshot falhou"))
        }
    }

    #[derive(Default)]
    struct Calls {
        kills: Vec<(u32, String)>,
        limpezas: usize,
        caches: usize,
        cache_list: Vec<CacheInfo>,
        negar: bool,
        presos: Vec<u32>,
        dorme_ms: u64,
        freios: Vec<(u32, u32)>,
    }

    struct FakeAcoes(Arc<Mutex<Calls>>);

    impl Acoes for FakeAcoes {
        fn encerrando(&self, pid: u32, _created: DateTime<Utc>) -> bool {
            self.0.lock().unwrap().presos.contains(&pid)
        }

        fn matar(&self, pid: u32, name: &str, _created: DateTime<Utc>) -> Result<u64, KillError> {
            let mut c = self.0.lock().unwrap();
            c.kills.push((pid, name.to_string()));
            if c.negar { Err(KillError::Negado) } else { Ok(G) }
        }

        fn limpar(&self, _rules: &Rules) -> Vec<(String, CleanResult)> {
            let ms = self.0.lock().unwrap().dorme_ms;
            std::thread::sleep(std::time::Duration::from_millis(ms));
            self.0.lock().unwrap().limpezas += 1;
            vec![("Temp".into(), CleanResult { arquivos: 3, bytes: 2 * G, falhas: 0 })]
        }

        fn caches(&self, _rules: &Rules) -> Vec<CacheInfo> {
            let mut c = self.0.lock().unwrap();
            c.caches += 1;
            c.cache_list.clone()
        }

        fn frear(&self, pid: u32, _created: DateTime<Utc>, livres: u32) -> Result<bool, String> {
            self.0.lock().unwrap().freios.push((pid, livres));
            Ok(true)
        }
    }

    struct FakeNotifier(Arc<Mutex<Vec<Notificacao>>>);

    impl Notifier for FakeNotifier {
        fn enviar(&self, n: Notificacao) {
            self.0.lock().unwrap().push(n);
        }
    }

    struct H {
        motor: Motor,
        estado: Arc<RwLock<Estado>>,
        fontes: Arc<Mutex<Fs>>,
        calls: Arc<Mutex<Calls>>,
        notas: Arc<Mutex<Vec<Notificacao>>>,
        dir: tempfile::TempDir,
    }

    fn harness(simulacao: bool, first: SystemMetrics) -> H {
        let dir = tempfile::tempdir().unwrap();
        let estado = Arc::new(RwLock::new(Estado::novo(Rules::default())));
        let fontes = Arc::new(Mutex::new(Fs {
            metrics: VecDeque::new(),
            last: first,
            procs: Some(Vec::new()),
            panica: false,
            falha: false,
        }));
        let calls = Arc::new(Mutex::new(Calls::default()));
        let notas = Arc::new(Mutex::new(Vec::new()));
        let motor = Motor::new(
            dir.path().to_path_buf(),
            estado.clone(),
            Box::new(FakeFontes(fontes.clone())),
            Arc::new(FakeAcoes(calls.clone())),
            Box::new(FakeNotifier(notas.clone())),
            simulacao,
        );
        H { motor, estado, fontes, calls, notas, dir }
    }

    fn tk(h: &mut H, secs: u64) {
        h.motor.tick(t0() + Duration::seconds(secs as i64), Mono::from_secs(secs));
    }

    fn settle(h: &mut H, secs: u64) {
        for _ in 0..500 {
            h.motor.drenar(t0() + Duration::seconds(secs as i64));
            if h.motor.job.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("job não terminou");
    }

    fn proc_(pid: u32, name: &str, exe: &str, cmd: &str, age: Duration) -> ProcessInfo {
        ProcessInfo {
            pid,
            ppid: 1,
            name: name.into(),
            exe: exe.into(),
            cmdline: cmd.into(),
            created: t0() - age,
            cpu_secs: 1.0,
            private_bytes: G,
            session_id: 1,
        }
    }

    fn gradle(pid: u32) -> ProcessInfo {
        proc_(pid, "java.exe", "C:\\jdk\\java.exe", "java GradleDaemon", Duration::hours(5))
    }

    fn claude(pid: u32) -> ProcessInfo {
        proc_(pid, "claude.exe", "C:\\tools\\claude.exe", "claude", Duration::days(5))
    }

    fn git(pid: u32) -> ProcessInfo {
        proc_(pid, "git.exe", "C:\\git\\git.exe", "git fetch", Duration::hours(5))
    }

    fn minecraft(pid: u32) -> ProcessInfo {
        proc_(pid, "javaw.exe", "C:\\jdk\\javaw.exe", "javaw minecraft", Duration::hours(1))
    }

    fn ociosos(h: &mut H, procs: Vec<ProcessInfo>) {
        h.fontes.lock().unwrap().procs = Some(procs.clone());
        for i in (1..=38).rev() {
            h.motor.tracker.record(t0() - Duration::minutes(i), &procs);
        }
    }

    fn titulos(h: &H) -> Vec<String> {
        h.notas.lock().unwrap().iter().map(|n| n.titulo.clone()).collect()
    }

    fn rustc(pid: u32) -> ProcessInfo {
        proc_(pid, "rustc.exe", "C:\\cargo\\rustc.exe", "rustc --crate-name x", Duration::minutes(1))
    }

    #[test]
    fn throttles_build_processes_once() {
        let mut h = harness(false, m(t0(), 50, 100, 100));
        h.fontes.lock().unwrap().procs = Some(vec![gradle(1), minecraft(2), rustc(3)]);
        tk(&mut h, 0);
        tk(&mut h, 15);
        tk(&mut h, 30);
        assert_eq!(h.calls.lock().unwrap().freios, vec![(1, 4), (3, 4)]);
        assert_eq!(h.estado.read().unwrap().freados, 2);
    }

    #[test]
    fn throttle_forgets_exited_processes() {
        let mut h = harness(false, m(t0(), 50, 100, 100));
        h.fontes.lock().unwrap().procs = Some(vec![rustc(3)]);
        tk(&mut h, 0);
        h.fontes.lock().unwrap().procs = Some(Vec::new());
        tk(&mut h, 15);
        assert_eq!(h.estado.read().unwrap().freados, 0);
    }

    #[test]
    fn throttle_respects_rules() {
        let mut h = harness(false, m(t0(), 50, 100, 100));
        atualizar_regras(&h.estado, Rules { freio_compilacao: false, ..Rules::default() });
        h.fontes.lock().unwrap().procs = Some(vec![gradle(1), rustc(3)]);
        tk(&mut h, 0);
        assert!(h.calls.lock().unwrap().freios.is_empty());
        atualizar_regras(&h.estado, Rules { nucleos_livres: 6, never_touch: vec!["rustc.exe".into()], ..Rules::default() });
        tk(&mut h, 15);
        assert_eq!(h.calls.lock().unwrap().freios, vec![(1, 6)]);
    }

    #[test]
    fn simulation_never_throttles() {
        let mut h = harness(true, m(t0(), 50, 100, 100));
        h.fontes.lock().unwrap().procs = Some(vec![gradle(1), rustc(3)]);
        tk(&mut h, 0);
        assert!(h.calls.lock().unwrap().freios.is_empty());
    }

    #[test]
    fn commit_high_kills_only_enabled_kinds() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        atualizar_regras(&h.estado, Rules { auto_claude: false, ..Rules::default() });
        ociosos(&mut h, vec![gradle(1), claude(2)]);
        tk(&mut h, 0);
        assert_eq!(h.calls.lock().unwrap().kills, vec![(1, "java.exe".to_string())]);
        let e = h.estado.read().unwrap();
        assert_eq!(e.mortos.len(), 1);
        assert_eq!(e.mortos[0].pid, 2);
    }

    #[test]
    fn commit_high_logs_history_auto_true() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 0);
        let hist = history::read(h.dir.path(), 10);
        assert_eq!(hist.len(), 1);
        assert!(hist[0].automatico);
        assert_eq!(hist[0].acao, "matou processo");
        assert_eq!(hist[0].liberado_bytes, G);
        assert!(hist[0].alvo.contains("java.exe"));
        assert_eq!(h.estado.read().unwrap().ultimo_auto, hist);
    }

    #[test]
    fn freed_notification_uses_copy() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        h.fontes.lock().unwrap().metrics = VecDeque::from(vec![m(t0(), 93, 100, 100), m(t0(), 70, 100, 100)]);
        ociosos(&mut h, vec![gradle(1), git(3)]);
        tk(&mut h, 0);
        let notas = h.notas.lock().unwrap();
        assert_eq!(notas.len(), 1);
        assert_eq!(notas[0].titulo, "Cleaner liberou 2,0 GB");
        assert_eq!(notas[0].texto, "Matou 2 processos parados. Memória em 70%.");
    }

    #[test]
    fn still_high_notifies_top_apps() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        ociosos(&mut h, vec![gradle(1), minecraft(7)]);
        tk(&mut h, 0);
        let notas = h.notas.lock().unwrap();
        let alta = notas.iter().find(|n| n.titulo == "Memória em 93%, vai travar").expect("notificação");
        assert!(alta.botoes.contains(&(
            "Fechar Minecraft".to_string(),
            AcaoBotao::FecharApp { label: "Minecraft".into() }
        )));
        assert_eq!(notas.iter().filter(|n| n.titulo == "Memória em 93%, vai travar").count(), 1);
    }

    fn cache(rotulo: &str, caminho: &str, gbs: u64, automatico: bool, modo: ModoCache) -> CacheInfo {
        CacheInfo { rotulo: rotulo.into(), caminho: caminho.into(), bytes: gbs * G, automatico, modo, skip: Vec::new() }
    }

    fn dia() -> std::time::Duration {
        std::time::Duration::from_secs(86400)
    }

    #[test]
    fn disk_low_runs_cleanup_then_notifies() {
        let mut h = harness(false, m(t0(), 50, 100, 18));
        h.calls.lock().unwrap().cache_list = vec![cache("Spotify", "C:\\sp\\Data", 3, false, ModoCache::Tudo)];
        tk(&mut h, 0);
        settle(&mut h, 0);
        let calls = h.calls.lock().unwrap();
        assert_eq!(calls.limpezas, 1);
        assert_eq!(calls.caches, 1);
        let notas = h.notas.lock().unwrap();
        assert_eq!(notas.len(), 1);
        assert_eq!(notas[0].titulo, "C: com 18,0 GB livres");
        assert_eq!(notas[0].texto, "Dá pra liberar 3,0 GB: Spotify 3,0 GB.");
        assert!(notas[0].botoes.contains(&(
            "Limpar agora".to_string(),
            AcaoBotao::LimparCaches { caminhos: vec![PathBuf::from("C:\\sp\\Data")] }
        )));
        let hist = history::read(h.dir.path(), 10);
        assert!(hist.iter().any(|e| e.alvo == "Temp" && e.liberado_bytes == 2 * G && e.automatico));
    }

    #[test]
    fn disk_toast_lists_only_what_the_button_cleans() {
        let mut h = harness(false, m(t0(), 50, 100, 18));
        h.calls.lock().unwrap().cache_list = vec![
            cache("Lixeira", "", 9, false, ModoCache::Lixeira),
            cache("Transcripts do Claude", "C:\\u\\.claude\\projects", 8, false, ModoCache::MaisVelhoQue(dia())),
            cache("Temp", "C:\\t", 7, true, ModoCache::MaisVelhoQue(dia())),
            cache("npm", "C:\\npm", 6, true, ModoCache::Tudo),
            cache("Chrome (Cache)", "C:\\ch\\Cache", 1, false, ModoCache::Tudo),
            cache("Spotify", "C:\\sp\\Data", 2, false, ModoCache::Tudo),
        ];
        tk(&mut h, 0);
        settle(&mut h, 0);
        let notas = h.notas.lock().unwrap();
        assert_eq!(notas.len(), 1);
        assert_eq!(notas[0].texto, "Dá pra liberar 3,0 GB: Spotify 2,0 GB, Chrome (Cache) 1,0 GB.");
        let limpar: Vec<&AcaoBotao> =
            notas[0].botoes.iter().filter(|(_, a)| matches!(a, AcaoBotao::LimparCaches { .. })).map(|(_, a)| a).collect();
        assert_eq!(
            limpar,
            vec![&AcaoBotao::LimparCaches {
                caminhos: vec![PathBuf::from("C:\\sp\\Data"), PathBuf::from("C:\\ch\\Cache")]
            }]
        );
    }

    #[test]
    fn disk_toast_never_offers_recycle_bin_or_transcripts() {
        let mut h = harness(false, m(t0(), 50, 100, 18));
        h.calls.lock().unwrap().cache_list = vec![
            cache("Lixeira", "", 9, false, ModoCache::Lixeira),
            cache("Transcripts do Claude", "C:\\u\\.claude\\projects", 8, false, ModoCache::MaisVelhoQue(dia())),
        ];
        tk(&mut h, 0);
        settle(&mut h, 0);
        let notas = h.notas.lock().unwrap();
        assert_eq!(notas[0].texto, "Nada óbvio para apagar sozinho. Veja a aba Espaço.");
        assert!(!notas[0].botoes.iter().any(|(_, a)| matches!(a, AcaoBotao::LimparCaches { .. })));
    }

    #[test]
    fn disk_recovered_after_cleanup_stays_quiet() {
        let mut h = harness(false, m(t0(), 50, 100, 18));
        h.fontes.lock().unwrap().metrics = VecDeque::from(vec![m(t0(), 50, 100, 18), m(t0(), 50, 100, 25)]);
        tk(&mut h, 0);
        settle(&mut h, 0);
        assert!(h.notas.lock().unwrap().is_empty());
    }

    #[test]
    fn disk_job_does_not_block_ticks() {
        let mut h = harness(false, m(t0(), 50, 100, 18));
        h.calls.lock().unwrap().dorme_ms = 600;
        let antes = Instant::now();
        tk(&mut h, 0);
        assert!(antes.elapsed() < std::time::Duration::from_millis(400));
        assert!(h.motor.job.is_some());
        tk(&mut h, 5);
        tk(&mut h, 10);
        assert_eq!(h.estado.read().unwrap().ring.len(), 3);
        assert!(h.notas.lock().unwrap().is_empty());
        settle(&mut h, 10);
        assert_eq!(h.calls.lock().unwrap().limpezas, 1);
        assert_eq!(h.notas.lock().unwrap().len(), 1);
    }

    #[test]
    fn no_duplicate_notification_within_cooldown() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        let count = |h: &H| titulos(h).iter().filter(|t| t.starts_with("Memória em")).count();
        tk(&mut h, 0);
        assert_eq!(count(&h), 1);
        tk(&mut h, 60);
        tk(&mut h, 600);
        assert_eq!(count(&h), 1);
        tk(&mut h, 31 * 60);
        assert_eq!(count(&h), 2);
    }

    #[test]
    fn oscillating_commit_notifies_once() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        h.fontes.lock().unwrap().metrics = VecDeque::from(vec![
            m(t0(), 93, 100, 100),
            m(t0(), 93, 100, 100),
            m(t0(), 89, 100, 100),
            m(t0(), 91, 100, 100),
            m(t0(), 94, 100, 100),
        ]);
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 0);
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 5);
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 10);
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 15);
        assert_eq!(h.calls.lock().unwrap().kills.len(), 1);
        assert_eq!(titulos(&h).iter().filter(|t| t.starts_with("Memória em")).count(), 1);
    }

    fn contar(h: &H, prefixo: &str) -> usize {
        titulos(h).iter().filter(|t| t.starts_with(prefixo)).count()
    }

    #[test]
    fn high_commit_kills_daemon_that_goes_idle_after_first_trigger() {
        let mut h = harness(false, m(t0(), 91, 100, 100));
        for secs in (0..=15 * 60).step_by(5) {
            let mut d = gradle(1);
            d.cpu_secs = 1.0 + secs.min(360) as f64;
            h.fontes.lock().unwrap().procs = Some(vec![d]);
            tk(&mut h, secs);
        }
        assert_eq!(h.calls.lock().unwrap().kills, vec![(1, "java.exe".to_string())]);
        assert_eq!(contar(&h, "Memória em"), 1);
        assert_eq!(contar(&h, "Cleaner liberou"), 1);
    }

    #[test]
    fn freed_toast_once_per_cooldown_then_merged() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 0);
        ociosos(&mut h, vec![gradle(1), gradle(2)]);
        tk(&mut h, 300);
        ociosos(&mut h, vec![gradle(1), gradle(2), gradle(3)]);
        tk(&mut h, 600);
        let pids: Vec<u32> = h.calls.lock().unwrap().kills.iter().map(|k| k.0).collect();
        assert_eq!(pids, vec![1, 2, 3]);
        assert_eq!(contar(&h, "Cleaner liberou"), 1);
        tk(&mut h, 31 * 60);
        let notas = h.notas.lock().unwrap();
        let liberou: Vec<&Notificacao> = notas.iter().filter(|n| n.titulo.starts_with("Cleaner liberou")).collect();
        assert_eq!(liberou.len(), 2);
        assert_eq!(liberou[1].titulo, "Cleaner liberou 2,0 GB");
        assert_eq!(liberou[1].texto, "Matou 2 processos parados. Memória em 93%.");
        assert_eq!(h.calls.lock().unwrap().kills.len(), 3);
    }

    #[test]
    fn failed_kill_is_not_retried_every_scan() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        h.calls.lock().unwrap().negar = true;
        ociosos(&mut h, vec![gradle(1)]);
        for secs in [0, 15, 30, 45] {
            tk(&mut h, secs);
        }
        assert_eq!(h.calls.lock().unwrap().kills.len(), 1);
        assert_eq!(history::read(h.dir.path(), 10).len(), 1);
    }

    #[test]
    fn stuck_process_is_listed_apart_never_killed_and_logged_once() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        h.calls.lock().unwrap().presos = vec![1];
        ociosos(&mut h, vec![gradle(1), gradle(2)]);
        for secs in [0, 15, 30, 45] {
            tk(&mut h, secs);
        }
        {
            let e = h.estado.read().unwrap();
            assert_eq!(e.mortos.iter().map(|d| d.pid).collect::<Vec<_>>(), vec![2]);
            assert_eq!(e.presos.iter().map(|d| d.pid).collect::<Vec<_>>(), vec![1]);
        }
        assert!(h.calls.lock().unwrap().kills.iter().all(|(pid, _)| *pid != 1));
        let hist = history::read(h.dir.path(), 10);
        let msg = "falhou: preso no Windows — só reiniciando libera";
        assert_eq!(hist.iter().filter(|e| e.acao == msg).count(), 1, "{hist:?}");
    }

    #[test]
    fn simulation_logs_each_dead_once() {
        let mut h = harness(true, m(t0(), 93, 100, 100));
        ociosos(&mut h, vec![gradle(1)]);
        for secs in [0, 15, 30, 45] {
            tk(&mut h, secs);
        }
        let hist = history::read(h.dir.path(), 10);
        assert_eq!(hist.iter().filter(|e| e.acao == "[simulação] matou processo").count(), 1, "{hist:?}");
    }

    #[test]
    fn process_busy_after_snapshot_is_not_killed() {
        let mut h = harness(false, m(t0(), 50, 100, 100));
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 0);
        assert_eq!(h.estado.read().unwrap().mortos.len(), 1);
        let mut ocupado = gradle(1);
        ocupado.cpu_secs = 11.0;
        h.fontes.lock().unwrap().procs = Some(vec![ocupado]);
        h.fontes.lock().unwrap().last = m(t0(), 93, 100, 100);
        tk(&mut h, 5);
        assert!(h.calls.lock().unwrap().kills.is_empty());
        assert!(h.estado.read().unwrap().mortos.is_empty());
    }

    #[test]
    fn failed_kill_stays_listed_and_is_logged() {
        let mut h = harness(false, m(t0(), 93, 100, 100));
        h.calls.lock().unwrap().negar = true;
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 0);
        assert_eq!(h.estado.read().unwrap().mortos.len(), 1);
        let hist = history::read(h.dir.path(), 10);
        assert_eq!(hist.len(), 1);
        assert!(hist[0].acao.starts_with("falhou: "), "{hist:?}");
        assert!(!titulos(&h).iter().any(|t| t.starts_with("Cleaner liberou")));
    }

    #[test]
    fn simulation_never_kills() {
        let mut h = harness(true, m(t0(), 93, 100, 18));
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 0);
        settle(&mut h, 0);
        let calls = h.calls.lock().unwrap();
        assert!(calls.kills.is_empty());
        assert_eq!(calls.limpezas, 0);
        assert_eq!(calls.caches, 0);
        let hist = history::read(h.dir.path(), 10);
        assert!(hist.len() >= 2);
        assert!(hist.iter().all(|e| e.acao.starts_with("[simulação]")), "{hist:?}");
        let ts = titulos(&h);
        assert!(!ts.is_empty());
        assert!(ts.iter().all(|t| t.starts_with("[simulação]")), "{ts:?}");
        assert!(history::read_disk(h.dir.path(), t0() - Duration::days(1)).is_empty());
    }

    #[test]
    fn real_run_writes_disk_sample() {
        let mut h = harness(false, m(t0(), 50, 100, 100));
        tk(&mut h, 0);
        assert_eq!(history::read_disk(h.dir.path(), t0() - Duration::days(1)).len(), 1);
    }

    #[test]
    fn hourly_pass_prunes_old_disk_samples_outside_simulation() {
        for (simulacao, sobram) in [(false, 1), (true, 1)] {
            let mut h = harness(simulacao, m(t0(), 50, 100, 100));
            history::append_disk(h.dir.path(), &DiskSample { ts: t0() - Duration::days(8), livre_bytes: 1 }).unwrap();
            tk(&mut h, 0);
            let amostras = history::read_disk(h.dir.path(), t0() - Duration::days(365));
            assert_eq!(amostras.len(), sobram, "simulação {simulacao}");
            assert_eq!(amostras[0].livre_bytes == 1, simulacao);
        }
    }

    #[test]
    fn simulation_internal_error_is_prefixed() {
        let mut h = harness(true, m(t0(), 50, 100, 100));
        h.fontes.lock().unwrap().panica = true;
        h.motor.tick_seguro(t0(), Mono::from_secs(0));
        let hist = history::read(h.dir.path(), 10);
        assert_eq!(hist[0].acao, "[simulação] erro interno");
    }

    #[test]
    fn shrink_notifies_with_pagefile_button() {
        let mut h = harness(false, m(t0(), 10, 34, 100));
        h.motor.day_ring.push(m(t0() - Duration::hours(2), 10, 40, 100));
        tk(&mut h, 0);
        let notas = h.notas.lock().unwrap();
        assert_eq!(notas.len(), 1);
        assert_eq!(notas[0].titulo, "O teto de memória encolheu 6,0 GB");
        assert_eq!(
            notas[0].texto,
            "O pagefile está diminuindo sozinho. Fixar em 16–48 GB evita isso (precisa reiniciar)."
        );
        assert!(notas[0].botoes.iter().any(|(_, a)| *a == AcaoBotao::Tarefa(Tarefa::PagefileFixo)));
    }

    #[test]
    fn shrink_toast_once_a_day_unless_it_grows_2gb() {
        let mut h = harness(false, m(t0(), 10, 34, 100));
        h.motor.day_ring.push(m(t0() - Duration::hours(2), 10, 40, 100));
        let teto = |h: &H| contar(h, "O teto de memória encolheu");
        for secs in [0, 31 * 60, 62 * 60, 2 * 3600] {
            tk(&mut h, secs);
        }
        assert_eq!(teto(&h), 1);
        assert!(h.estado.read().unwrap().teto_encolheu_em.is_some());
        h.fontes.lock().unwrap().last = m(t0(), 10, 33, 100);
        tk(&mut h, 3 * 3600);
        assert_eq!(teto(&h), 1);
        h.fontes.lock().unwrap().last = m(t0(), 10, 32, 100);
        tk(&mut h, 4 * 3600);
        assert_eq!(teto(&h), 2);
        assert_eq!(titulos(&h).last().unwrap(), "O teto de memória encolheu 8,0 GB");
        tk(&mut h, 5 * 3600);
        assert_eq!(teto(&h), 2);
        h.motor.day_ring.push(m(t0() + Duration::hours(28), 10, 40, 100));
        h.fontes.lock().unwrap().last = m(t0() + Duration::hours(29), 10, 32, 100);
        tk(&mut h, 29 * 3600);
        assert_eq!(teto(&h), 3);
    }

    #[test]
    fn procs_failure_keeps_snapshot_and_skips_kills() {
        let mut h = harness(false, m(t0(), 50, 100, 100));
        ociosos(&mut h, vec![gradle(1)]);
        tk(&mut h, 0);
        assert_eq!(h.estado.read().unwrap().mortos.len(), 1);
        h.fontes.lock().unwrap().procs = None;
        h.fontes.lock().unwrap().last = m(t0(), 93, 100, 100);
        tk(&mut h, 15);
        assert!(h.calls.lock().unwrap().kills.is_empty());
        let e = h.estado.read().unwrap();
        assert_eq!(e.mortos.len(), 1);
        assert_eq!(e.procs.len(), 1);
    }

    #[test]
    fn procs_tick_fills_groups() {
        let mut h = harness(false, m(t0(), 50, 100, 100));
        h.fontes.lock().unwrap().procs = Some(vec![proc_(9, "chrome.exe", "C:\\chrome.exe", "", Duration::hours(1))]);
        tk(&mut h, 0);
        let e = h.estado.read().unwrap();
        assert_eq!(e.procs.len(), 1);
        assert_eq!(e.grupos[0].label, "Chrome");
        assert!(e.atual.is_some());
        assert_eq!(e.ring.len(), 1);
        assert_eq!(e.resumo, "tudo ok");
    }

    #[test]
    fn summary_reflects_state() {
        let mut h = harness(false, m(t0(), 95, 100, 100));
        tk(&mut h, 0);
        assert_eq!(h.estado.read().unwrap().resumo, "memória no limite");
        let mut h = harness(false, m(t0(), 50, 100, 5));
        tk(&mut h, 0);
        assert_eq!(h.estado.read().unwrap().resumo, "disco quase cheio");
    }

    #[test]
    fn metrics_failure_is_logged_once_and_marks_stale() {
        let mut h = harness(false, m(t0(), 50, 100, 100));
        tk(&mut h, 0);
        h.fontes.lock().unwrap().falha = true;
        tk(&mut h, 10);
        assert_eq!(h.estado.read().unwrap().resumo, "tudo ok");
        tk(&mut h, 40);
        assert_eq!(h.estado.read().unwrap().resumo, "sem dados há 40 s");
        tk(&mut h, 100);
        assert_eq!(h.estado.read().unwrap().resumo, "sem dados há 1 min");
        let hist = history::read(h.dir.path(), 10);
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].acao, "erro interno");
        assert!(hist[0].alvo.contains("contador indisponível"));
    }

    #[test]
    fn panic_in_tick_is_logged_and_survived() {
        let mut h = harness(false, m(t0(), 50, 100, 100));
        h.fontes.lock().unwrap().panica = true;
        h.motor.tick_seguro(t0(), Mono::from_secs(0));
        h.fontes.lock().unwrap().panica = false;
        h.motor.tick_seguro(t0() + Duration::seconds(5), Mono::from_secs(5));
        let hist = history::read(h.dir.path(), 10);
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].acao, "erro interno");
        assert!(h.estado.read().unwrap().atual.is_some());
    }

    #[test]
    fn sim_acoes_only_records() {
        let s = SimAcoes::default();
        assert_eq!(s.matar(1, "java.exe", t0()), Ok(0));
        assert!(s.limpar(&Rules::default()).is_empty());
        assert!(s.caches(&Rules::default()).is_empty());
        assert_eq!(s.registro.lock().unwrap().len(), 3);
    }

    #[test]
    fn atualizar_regras_sanitizes() {
        let estado = Arc::new(RwLock::new(Estado::novo(Rules::default())));
        atualizar_regras(&estado, Rules { commit_trigger_pct: 5.0, notify_cooldown_min: i64::MAX, ..Rules::default() });
        let e = estado.read().unwrap();
        assert_eq!(e.regras.commit_trigger_pct, 50.0);
        assert_eq!(e.regras.notify_cooldown_min, 1440);
    }

    #[test]
    fn simulacao_ramps_commit() {
        let s = Simulacao::new(t0());
        assert!((s.metrics_at(t0()).commit_pct() - 80.0).abs() < 0.5);
        assert!((s.metrics_at(t0() + Duration::seconds(60)).commit_pct() - 87.5).abs() < 0.5);
        assert!((s.metrics_at(t0() + Duration::seconds(120)).commit_pct() - 95.0).abs() < 0.5);
        assert!((s.metrics_at(t0() + Duration::minutes(10)).commit_pct() - 95.0).abs() < 0.5);
        assert_eq!(s.metrics_at(t0()).c_free_bytes, 18 * G);
    }
}
