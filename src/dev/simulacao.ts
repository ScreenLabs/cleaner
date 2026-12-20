const GIB = 2 ** 30;
const MIB = 2 ** 20;

const agoraTs = Date.now();
const horas = (h: number) => new Date(agoraTs - h * 3600e3).toISOString();

const grupo = (label: string, gib: number, count: number, tipo: string, agente = false) => ({
  label,
  agente,
  kind: { tipo, nome: label },
  count,
  private_bytes: gib * GIB,
  pids: [1],
});

const mortos = [
  { pid: 101, created: horas(3), name: "java.exe", kind: { tipo: "GradleDaemon" }, reason: "ocioso há 31 min (aberto há 3 h)", private_bytes: 2.1 * GIB, rotulo: "Gradle/Kotlin daemons", agente: true },
  { pid: 102, created: horas(5), name: "java.exe", kind: { tipo: "KotlinDaemon" }, reason: "ocioso há 12 min (aberto há 5 h)", private_bytes: 1.9 * GIB, rotulo: "Gradle/Kotlin daemons", agente: true },
  { pid: 103, created: horas(30), name: "git.exe", kind: { tipo: "Git" }, reason: "parado há 5 min (git travado há 1 dia)", private_bytes: 38 * MIB, rotulo: "git", agente: true },
];

const serie = Array.from({ length: 72 }, (_, i) => {
  const t = agoraTs - (72 - i) * 300e3;
  return [t, (40 + Math.sin(i / 6) * 4 + i / 10) * GIB, 52.9 * GIB] as [number, number, number];
});

const espera = <T>(ms: number, v: T) => new Promise<T>((r) => setTimeout(() => r(v), ms));
let etapaSim = 0;
let inicioEtapa = Date.now();
const marcarEtapa = (n: number) => {
  etapaSim = n;
  inicioEtapa = Date.now();
};
let inicioDups = 0;

const DIA = 86400;
const WT_SIM = [
  { nome: "app-login", repo: "app", tipo: "worktree", removivel: true, motivo: "worktree limpo e enviado", gib: 3.2, dias: 12 },
  { nome: "app", repo: "app", tipo: "clone", removivel: false, motivo: "tem outros worktrees ligados a ele", gib: 1.1, dias: 1 },
  { nome: "app-busca", repo: "app", tipo: "worktree", removivel: true, motivo: "worktree limpo e enviado", gib: 0.8, dias: 30 },
  { nome: "site", repo: "site", tipo: "clone", removivel: false, motivo: "tem 2 commit(s) sem push", gib: 2.4, dias: 3 },
];
const WT_SIM_PASSO = 1200;
const WT_SIM_MS = (WT_SIM.length + 1) * WT_SIM_PASSO;
const wtSim = { inicio: 0, geracao: 0 };
const wizSim = { inicio: 0, lido: 0 };
const WIZ_SIM_MS = 4000;
const estadoWtSim = () => {
  const t = wtSim.inicio ? Date.now() - wtSim.inicio : 0;
  const n = WT_SIM.length;
  const rodando = wtSim.inicio > 0 && t < WT_SIM_MS;
  const procurando = rodando && t < WT_SIM_PASSO;
  const classificadas = wtSim.inicio ? Math.max(0, Math.min(n, Math.floor((t - WT_SIM_PASSO) / WT_SIM_PASSO))) : 0;
  const medido = wizSim.lido > 0;
  return {
    rodando,
    geracao: wtSim.geracao,
    fase: !rodando ? "parado" : procurando ? "procurando" : "classificando",
    total: procurando || !wtSim.inicio ? 0 : n,
    classificadas,
    atual: rodando && !procurando ? WT_SIM[Math.min(classificadas, n - 1)].nome : null,
    itens: WT_SIM.slice(0, classificadas).map((w) => ({
      caminho: w.tipo === "clone" ? `C:\\Users\\voce\\dev\\${w.nome}` : `C:\\dev\\wt\\${w.nome}`,
      nome: w.nome,
      repo: `C:\\Users\\voce\\dev\\${w.repo}`,
      repo_nome: w.repo,
      tipo: w.tipo,
      removivel: w.removivel,
      motivo: w.motivo,
      ultimo_commit: Math.floor(agoraTs / 1000) - w.dias * DIA,
      bytes: medido ? w.gib * GIB : null,
    })),
    concluido_em: wtSim.inicio && !rodando ? new Date(wtSim.inicio + WT_SIM_MS).toISOString() : null,
    medido_em: medido ? new Date(wizSim.lido).toISOString() : null,
  };
};
const estadoWizSim = () => {
  const rodando = wizSim.inicio > 0 && Date.now() - wizSim.inicio < WIZ_SIM_MS;
  if (wizSim.inicio && !rodando && !wizSim.lido) wizSim.lido = wizSim.inicio + WIZ_SIM_MS;
  return {
    rodando,
    segundos: rodando ? Math.floor((Date.now() - wizSim.inicio) / 1000) : 0,
    erro: null,
    medido_em: wizSim.lido ? new Date(wizSim.lido).toISOString() : null,
    top: wizSim.lido ? [["C:\\Users\\voce\\AppData", 120 * GIB], ["C:\\Program Files\\JetBrains", 40 * GIB], ["C:\\dev\\app-login", 3.2 * GIB]] : [],
  };
};

const respostas: Record<string, (a: Record<string, unknown>) => unknown> = {
  varredura_status: () => {
    const t = (Date.now() - inicioEtapa) / 2500;
    return { etapa: etapaSim, feitos: Math.min(20, Math.floor(t * 20)), total: etapaSim === 2 ? 20 : 0, arquivos: Math.floor(t * 9000) + etapaSim * 12000, bytes: (t * 8 + etapaSim * 20) * GIB };
  },
  agora: () => ({
    resumo: "tudo ok",
    atual: {
      ts: new Date().toISOString(),
      commit_bytes: 45.6 * GIB,
      commit_limit_bytes: 52.9 * GIB,
      phys_total_bytes: 32 * GIB,
      phys_avail_bytes: 4 * GIB,
      pagefile_bytes: 20 * GIB,
      page_reads_per_sec: 3,
      c_free_bytes: 151 * GIB,
      c_total_bytes: 953 * GIB,
      nonpaged_pool_bytes: 900 * MIB,
    },
    serie_memoria: serie,
    serie_disco: Array.from({ length: 30 }, (_, i) => [agoraTs - (30 - i) * 86400e3 / 4, (160 - i / 3) * GIB]),
    grupos: [
      grupo("Minecraft", 5.6, 3, "App"),
      grupo("Chrome", 5.4, 23, "App"),
      grupo("Gradle/Kotlin daemons", 5.5, 4, "GradleDaemon", true),
      grupo("Claude", 3.0, 8, "Claude", true),
      grupo("Slack", 2.9, 6, "App"),
      grupo("Sistema", 4.2, 120, "System"),
      grupo("Docker", 1.8, 5, "App"),
      grupo("git", 0.2, 9, "Git", true),
      grupo("Discord", 0.9, 6, "App"),
    ],
    teto_encolheu_24h: true,
    presos: 9,
    presos_bytes: 342 * MIB,
  }),
  mortos: () => mortos,
  presos: () => [{ pid: 4412, rotulo: "git", private_bytes: 38 * MIB, idade: "2 dias" }],
  matar: () => ["[simulação] Gradle/Kotlin daemons: nada foi fechado"],
  fechar_app: (a) => ({ mensagem: `[simulação] ${String(a.label)}: nada foi fechado`, sobreviventes: 1 }),
  wt_iniciar: () => {
    if (!wtSim.inicio || Date.now() - wtSim.inicio > WT_SIM_MS) {
      wtSim.inicio = Date.now();
      wtSim.geracao++;
    }
    return wtSim.geracao;
  },
  wt_estado: () => estadoWtSim(),
  wt_remover: () => ["[simulação] nada removido"],
  pool_tags: () => [],
  espaco_caches: () => (marcarEtapa(1), espera(2500, [
    { rotulo: "Gradle", caminho: "C:\\Users\\x\\.gradle\\caches", bytes: 12 * GIB, automatico: true, modo: "Tudo", skip: [] },
    { rotulo: "Lixeira", caminho: "", bytes: 2 * GIB, automatico: false, modo: "Lixeira", skip: [] },
  ])),
  wiz_situacao: () => ({ situacao: "pronto", motivo: null }),
  quarentena_estado: () => ({ itens: 2, bytes: 3.4 * GIB }),
  quarentena_esvaziar: () => "[simulação] nada foi apagado",
  wiz_estado: () => estadoWizSim(),
  wiz_iniciar: () => {
    wizSim.inicio = Date.now();
    wizSim.lido = 0;
    return null;
  },
  wiz_abrir: () => null,
  wiz_site: () => null,
  raizes_dups: () => ["D:\\"],
  pastas_projetos_padrao: () => ["C:\\Users\\voce\\dev", "C:\\dev"],
  limpar_cache: () => espera(3000, { arquivos: 10, bytes: GIB, falhas: 0 }),
  docker_prune: () => espera(4000, "[simulação] nada apagado"),
  dups_iniciar: () => ((inicioDups = Date.now()), null),
  dups_status: () => {
    const t = (Date.now() - inicioDups) / 1000;
    if (!inicioDups || t > 9) return { rodando: false, arquivos_lidos: 0, fase: 0, feitos: 0, total: 0, grupos: [] };
    const fase = t < 3 ? 1 : t < 4 ? 2 : 3;
    return { rodando: true, arquivos_lidos: Math.floor(Math.min(t, 3) * 15000), fase, feitos: fase === 3 ? Math.floor((t - 4) * 30) : 5, total: fase === 3 ? 160 : 10, grupos: [] };
  },
  dups_cancelar: () => null,
  dups_apagar: () => "ok",
  historico: () => [
    { ts: new Date(agoraTs - 3600e3).toISOString(), acao: "fechou daemon parado", alvo: "java.exe (Gradle)", liberado_bytes: 2.4 * GIB, automatico: true },
    { ts: new Date(agoraTs - 7200e3).toISOString(), acao: "limpou cache", alvo: "C:\\Users\\x\\.gradle\\caches\\build-cache-1", liberado_bytes: 3.7 * GIB, automatico: true },
    { ts: new Date(agoraTs - 9000e3).toISOString(), acao: "fechou app", alvo: "Chrome", liberado_bytes: 0, automatico: false },
  ],
  regras: () => ({
    commit_trigger_pct: 90, disk_trigger_gb: 20, notify_cooldown_min: 30, commit_shrink_gb: 4,
    auto_gradle: true, auto_kotlin: true, auto_git: true, auto_claude: false, auto_caches: true,
    git_min_age_min: 60, claude_min_age_days: 3, idle_cpu_secs: 0.05, daemon_idle_min: 5, claude_idle_min: 30,
    temp_days: 2, gradle_tmp_days: 3, agent_logs_days: 30, full_caches: ["%LOCALAPPDATA%\\npm-cache"], never_touch: [], pastas_projetos: [], ignorar_projetos: [], permitir_remover_clones: false, copias_inatividade_dias: 7, freio_compilacao: true, nucleos_livres: 4,
  }),
  salvar_regras: () => null,
  tarefa: () => espera(5000, { ok: true, mensagem: "[simulação] nada feito", precisa_reiniciar: false }),
  aba_pendente: () => null,
  abrir_painel: () => null,
  fechar_cartao: () => null,
  atualizacao_estado: () => ({ atual: "0.1.0", disponivel: "0.2.0", instalando: false }),
  atualizacao_procurar: () => "0.2.0",
  atualizacao_instalar: () => {
    throw "[simulação] nada foi instalado";
  },
};

export function instalarSimulacao(): void {
  let id = 0;
  (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "dev" }, currentWebview: { label: "dev" } },
    transformCallback: () => ++id,
    unregisterCallback: () => {},
    convertFileSrc: (p: string) => p,
    invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
      if (cmd.startsWith("plugin:path|")) return "C:\\Users\\x\\Pasta";
      if (cmd.startsWith("plugin:")) return ++id;
      const r = respostas[cmd];
      if (!r) throw `simulação: comando desconhecido ${cmd}`;
      return r(args);
    },
  };
}
