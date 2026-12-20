import { invoke } from "@tauri-apps/api/core";

export type Kind = { tipo: string; nome?: string };

export interface Metricas {
  ts: string;
  commit_bytes: number;
  commit_limit_bytes: number;
  phys_total_bytes: number;
  phys_avail_bytes: number;
  pagefile_bytes: number;
  page_reads_per_sec: number;
  c_free_bytes: number;
  c_total_bytes: number;
  nonpaged_pool_bytes: number;
}

export interface Grupo {
  label: string;
  agente: boolean;
  kind: Kind;
  count: number;
  private_bytes: number;
  pids: number[];
}

export interface Agora {
  resumo: string;
  atual: Metricas | null;
  serie_memoria: [number, number, number][];
  serie_disco: [number, number][];
  grupos: Grupo[];
  teto_encolheu_24h: boolean;
  presos: number;
  presos_bytes: number;
}

export interface Preso {
  pid: number;
  rotulo: string;
  private_bytes: number;
  idade: string;
}

export interface Morto {
  pid: number;
  created: string;
  name: string;
  kind: Kind;
  reason: string;
  private_bytes: number;
  rotulo: string;
  agente: boolean;
}

export interface Fechamento {
  mensagem: string;
  sobreviventes: number;
}

export interface WtLinha {
  caminho: string;
  nome: string;
  repo: string;
  repo_nome: string;
  tipo: "clone" | "worktree";
  removivel: boolean;
  motivo: string;
  ultimo_commit: number | null;
  bytes: number | null;
}

export type FaseWt = "parado" | "procurando" | "classificando";

export interface WtEstado {
  rodando: boolean;
  geracao: number;
  fase: FaseWt;
  total: number;
  classificadas: number;
  atual: string | null;
  itens: WtLinha[];
  concluido_em: string | null;
  medido_em: string | null;
}

export type SituacaoWiz = "ausente" | "desativado" | "pronto";

export interface SituacaoWizDto {
  situacao: SituacaoWiz;
  motivo: string | null;
}

export interface QuarentenaEstado {
  itens: number;
  bytes: number;
}

export interface WizEstado {
  rodando: boolean;
  segundos: number;
  erro: string | null;
  medido_em: string | null;
  top: [string, number][];
}

export interface TagPool {
  tag: string;
  nonpaged_bytes: number;
  paged_bytes: number;
}

export type ModoCache = "Tudo" | "Lixeira" | { MaisVelhoQue: { secs: number; nanos: number } };

export interface CacheInfo {
  rotulo: string;
  caminho: string;
  bytes: number;
  automatico: boolean;
  modo: ModoCache;
  skip: string[];
}

export interface CleanResult {
  arquivos: number;
  bytes: number;
  falhas: number;
}

export interface DupArquivo {
  caminho: string;
  modificado: string;
  bytes?: number;
}

export interface DupGrupo {
  tipo?: "conteudo" | "nome";
  bytes: number;
  arquivos: DupArquivo[];
  manter: number;
}

export interface DupsStatus {
  rodando: boolean;
  arquivos_lidos: number;
  fase: number;
  feitos: number;
  total: number;
  grupos: DupGrupo[];
}

export interface VarreduraStatus {
  etapa: number;
  feitos: number;
  total: number;
  arquivos: number;
  bytes: number;
}

export interface TarefaResultado {
  ok: boolean;
  mensagem: string;
  precisa_reiniciar: boolean;
}

export interface Historico {
  ts: string;
  acao: string;
  alvo: string;
  liberado_bytes: number;
  automatico: boolean;
}

export interface Regras {
  commit_trigger_pct: number;
  disk_trigger_gb: number;
  notify_cooldown_min: number;
  commit_shrink_gb: number;
  auto_gradle: boolean;
  auto_kotlin: boolean;
  auto_git: boolean;
  auto_claude: boolean;
  auto_caches: boolean;
  git_min_age_min: number;
  claude_min_age_days: number;
  idle_cpu_secs: number;
  daemon_idle_min: number;
  claude_idle_min: number;
  temp_days: number;
  gradle_tmp_days: number;
  agent_logs_days: number;
  full_caches: string[];
  never_touch: string[];
  pastas_projetos: string[];
  ignorar_projetos: string[];
  permitir_remover_clones: boolean;
  copias_inatividade_dias: number;
  freio_compilacao: boolean;
  nucleos_livres: number;
}

export interface EstadoAtualizacao {
  atual: string;
  disponivel: string | null;
  instalando: boolean;
}

export const api = {
  agora: () => invoke<Agora>("agora"),
  mortos: () => invoke<Morto[]>("mortos"),
  presos: () => invoke<Preso[]>("presos"),
  matar: (alvos: [number, string, string][]) => invoke<string[]>("matar", { alvos }),
  fecharApp: (label: string, forcar: boolean) => invoke<Fechamento>("fechar_app", { label, forcar }),
  wtIniciar: () => invoke<number>("wt_iniciar"),
  wtEstado: () => invoke<WtEstado>("wt_estado"),
  wtRemover: (caminhos: string[]) => invoke<string[]>("wt_remover", { caminhos }),
  quarentenaEstado: () => invoke<QuarentenaEstado>("quarentena_estado"),
  quarentenaEsvaziar: () => invoke<string>("quarentena_esvaziar"),
  poolTags: () => invoke<TagPool[]>("pool_tags"),
  espacoCaches: () => invoke<CacheInfo[]>("espaco_caches"),
  wizSituacao: () => invoke<SituacaoWizDto>("wiz_situacao"),
  wizEstado: () => invoke<WizEstado>("wiz_estado"),
  wizIniciar: () => invoke<null>("wiz_iniciar"),
  wizAbrir: (caminho: string) => invoke<null>("wiz_abrir", { caminho }),
  wizSite: () => invoke<null>("wiz_site"),
  raizesDups: () => invoke<string[]>("raizes_dups"),
  pastasProjetosPadrao: () => invoke<string[]>("pastas_projetos_padrao"),
  varreduraStatus: () => invoke<VarreduraStatus>("varredura_status"),
  limparCache: (caminho: string) => invoke<CleanResult>("limpar_cache", { caminho }),
  dockerPrune: () => invoke<string>("docker_prune"),
  dupsIniciar: (raizes: string[]) => invoke<void>("dups_iniciar", { raizes }),
  dupsStatus: () => invoke<DupsStatus>("dups_status"),
  dupsCancelar: () => invoke<void>("dups_cancelar"),
  dupsApagar: (caminhos: string[]) => invoke<string>("dups_apagar", { caminhos }),
  historico: (limite: number) => invoke<Historico[]>("historico", { limite }),
  regras: () => invoke<Regras>("regras"),
  salvarRegras: (r: Regras) => invoke<void>("salvar_regras", { r }),
  tarefa: (nome: string) => invoke<TarefaResultado>("tarefa", { nome }),
  abaPendente: () => invoke<string | null>("aba_pendente"),
  abrirPainel: (aba: string | null) => invoke<void>("abrir_painel", { aba }),
  fecharCartao: () => invoke<void>("fechar_cartao"),
  atualizacaoEstado: () => invoke<EstadoAtualizacao>("atualizacao_estado"),
  atualizacaoProcurar: () => invoke<string | null>("atualizacao_procurar"),
  atualizacaoInstalar: () => invoke<void>("atualizacao_instalar"),
};

export function erroTexto(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : "erro desconhecido";
}
