import type { DupsStatus, VarreduraStatus, WtEstado, WtLinha } from "./api";
import { gb } from "./format";
import { ANALISE_COPIAS } from "./recursos";

const numero = new Intl.NumberFormat("pt-BR", { maximumFractionDigits: 0 });

export interface Leitura {
  titulo: string;
  detalhe: string;
  pct: number | null;
}

function limitar(pct: number): number {
  return Math.min(100, Math.max(0, pct));
}

export function pctDe(feitos: number, total: number): number | null {
  if (!(total > 0)) return null;
  return limitar((feitos / total) * 100);
}

export function pctEtapas(etapa: number, etapas: number, feitos: number, total: number): number | null {
  if (!(etapas > 0) || etapa < 1 || !(total > 0)) return null;
  const dentro = Math.min(1, Math.max(0, feitos / total));
  return limitar(((Math.min(etapa, etapas) - 1 + dentro) / etapas) * 100);
}

export function contagem(n: number, um: string, varios: string): string {
  return `${numero.format(n)} ${n === 1 ? um : varios}`;
}

export function decorrido(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `há ${s} s`;
  const min = Math.floor(s / 60);
  if (min < 60) return s % 60 ? `há ${min} min ${s % 60} s` : `há ${min} min`;
  const h = Math.floor(min / 60);
  return min % 60 ? `há ${h} h ${min % 60} min` : `há ${h} h`;
}

const ETAPAS_COM_COPIAS = ["Medindo caches", "Lendo o disco com o WizTree", "Conferindo as cópias de projetos"];

export const ETAPAS_VARREDURA = ANALISE_COPIAS ? ETAPAS_COM_COPIAS : ETAPAS_COM_COPIAS.slice(0, 2);

export function lerVarredura(etapaAtual: number, s: VarreduraStatus | null): Leitura {
  const total = ETAPAS_VARREDURA.length;
  const nome = ETAPAS_VARREDURA[Math.min(Math.max(etapaAtual, 1), total) - 1];
  const titulo = `${nome}… ${Math.min(Math.max(etapaAtual, 1), total)} de ${total}`;
  if (!s || s.etapa !== etapaAtual) return { titulo, detalhe: "Começando…", pct: null };
  const detalhe = `${contagem(s.arquivos, "arquivo olhado", "arquivos olhados")} · ${gb(s.bytes)} medidos`;
  return { titulo, detalhe, pct: pctEtapas(s.etapa, total, s.feitos, s.total) };
}

export function lerDups(s: DupsStatus): Leitura {
  const lidos = contagem(s.arquivos_lidos, "arquivo lido", "arquivos lidos");
  switch (s.fase) {
    case 2:
      return { titulo: "Comparando tamanhos…", detalhe: lidos, pct: pctDe(s.feitos, s.total) };
    case 3:
      return {
        titulo: `Comparando o conteúdo… ${numero.format(Math.min(s.feitos, s.total))} de ${numero.format(s.total)}`,
        detalhe: lidos,
        pct: pctDe(s.feitos, s.total),
      };
    case 1:
      return { titulo: "Listando arquivos…", detalhe: lidos, pct: null };
    default:
      return { titulo: "Começando…", detalhe: lidos, pct: null };
  }
}

function comAtual(base: string, atual: string | null): string {
  return atual ? `${base} · ${atual}` : base;
}

export function lerWt(e: WtEstado): Leitura | null {
  if (!e.rodando) return null;
  if (e.fase === "procurando") return { titulo: "Procurando cópias de projetos…", detalhe: "", pct: null };
  return {
    titulo: "Conferindo as cópias…",
    detalhe: comAtual(`${numero.format(Math.min(e.classificadas, e.total))} de ${numero.format(e.total)}`, e.atual),
    pct: pctDe(e.classificadas, e.total),
  };
}

function ha(ts: string | null, agora: number): string | null {
  if (!ts) return null;
  const t = Date.parse(ts);
  if (Number.isNaN(t)) return null;
  const min = Math.floor(Math.max(0, agora - t) / 60e3);
  if (min < 1) return "agora";
  if (min < 60) return `há ${min} min`;
  const h = Math.floor(min / 60);
  if (h < 24) return `há ${h} h`;
  const d = Math.floor(h / 24);
  return `há ${d} ${d === 1 ? "dia" : "dias"}`;
}

export function atualizadoHa(ts: string | null, agora: number): string {
  const q = ha(ts, agora);
  return q === null ? "ainda não conferido" : `atualizado ${q}`;
}

export function medidoHa(ts: string | null, agora: number): string {
  const q = ha(ts, agora);
  return q === null ? "tamanhos ainda não medidos" : `tamanhos medidos ${q}`;
}

export function commitHa(segundos: number | null, agora: number): string {
  if (segundos === null) return "sem commits";
  const q = ha(new Date(segundos * 1000).toISOString(), agora);
  return `último commit ${q}`;
}

export function assinaturaWt(e: WtEstado): string {
  return `${e.geracao}|${e.itens.map((l) => `${l.caminho}:${l.removivel ? 1 : 0}:${l.bytes ?? "-"}`).join("|")}`;
}

export function lerVarreduraWt(e: WtEstado): Leitura {
  const total = ETAPAS_COM_COPIAS.length;
  const titulo = `${ETAPAS_COM_COPIAS[total - 1]}… ${total} de ${total}`;
  if (!e.rodando || e.fase !== "classificando") return { titulo, detalhe: "Procurando…", pct: null };
  const feitas = Math.min(e.classificadas, e.total);
  return {
    titulo,
    detalhe: comAtual(`${numero.format(feitas)} de ${numero.format(e.total)}`, e.atual),
    pct: pctEtapas(total, total, feitas, e.total),
  };
}

export interface GrupoCopias {
  repo: string;
  nome: string;
  itens: WtLinha[];
  removiveis: number;
  bytes: number;
}

function comparar(a: WtLinha, b: WtLinha): number {
  if (a.removivel !== b.removivel) return a.removivel ? -1 : 1;
  const ca = a.ultimo_commit ?? Number.MAX_SAFE_INTEGER;
  const cb = b.ultimo_commit ?? Number.MAX_SAFE_INTEGER;
  if (ca !== cb) return ca - cb;
  if ((b.bytes ?? 0) !== (a.bytes ?? 0)) return (b.bytes ?? 0) - (a.bytes ?? 0);
  return a.caminho.localeCompare(b.caminho);
}

export function gruposCopias(itens: WtLinha[]): GrupoCopias[] {
  const mapa = new Map<string, GrupoCopias>();
  for (const l of itens) {
    const k = l.repo.toLowerCase();
    let g = mapa.get(k);
    if (!g) {
      g = { repo: l.repo, nome: l.repo_nome, itens: [], removiveis: 0, bytes: 0 };
      mapa.set(k, g);
    }
    g.itens.push(l);
    if (l.removivel) {
      g.removiveis++;
      g.bytes += l.bytes ?? 0;
    }
  }
  const grupos = [...mapa.values()];
  for (const g of grupos) g.itens.sort(comparar);
  return grupos.sort((a, b) => {
    if ((a.removiveis > 0) !== (b.removiveis > 0)) return a.removiveis > 0 ? -1 : 1;
    if (b.bytes !== a.bytes) return b.bytes - a.bytes;
    return a.nome.localeCompare(b.nome);
  });
}
