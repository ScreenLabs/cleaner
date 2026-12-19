import type { Metricas } from "./api";
import { gb } from "./format";

const GIB = 2 ** 30;
const FOLGA_MEMORIA_PCT = 10;
const FOLGA_DISCO_FATOR = 2;

export interface Limites {
  commit_trigger_pct: number;
  disk_trigger_gb: number;
}

export const LIMITES_PADRAO: Limites = { commit_trigger_pct: 90, disk_trigger_gb: 20 };

export type Nivel = "ok" | "atencao" | "perigo" | "sem";

export interface Status {
  nivel: Nivel;
  texto: string;
}

export function pctMemoria(m: Metricas | null): number {
  return m && m.commit_limit_bytes > 0 ? (m.commit_bytes / m.commit_limit_bytes) * 100 : 0;
}

export function pctDisco(m: Metricas | null): number {
  return m && m.c_total_bytes > 0 ? (1 - m.c_free_bytes / m.c_total_bytes) * 100 : 0;
}

export function nivelMemoria(pct: number, l: Limites): Nivel {
  if (pct >= l.commit_trigger_pct) return "perigo";
  if (pct >= l.commit_trigger_pct - FOLGA_MEMORIA_PCT) return "atencao";
  return "ok";
}

export function nivelDisco(livreBytes: number, l: Limites): Nivel {
  const livre = livreBytes / GIB;
  if (livre < l.disk_trigger_gb) return "perigo";
  if (livre < l.disk_trigger_gb * FOLGA_DISCO_FATOR) return "atencao";
  return "ok";
}

export function statusGeral(m: Metricas | null, l: Limites): Status {
  if (!m) return { nivel: "sem", texto: "Sem dados ainda" };
  const memoria = nivelMemoria(pctMemoria(m), l);
  if (memoria === "perigo") return { nivel: "perigo", texto: "Memória no limite" };
  if (nivelDisco(m.c_free_bytes, l) === "perigo") return { nivel: "perigo", texto: "Disco quase cheio" };
  if (memoria === "atencao") return { nivel: "atencao", texto: "Memória apertada" };
  return { nivel: "ok", texto: "Tudo certo" };
}

export function fraseMemoria(pct: number, l: Limites): string {
  switch (nivelMemoria(pct, l)) {
    case "perigo":
      return "No limite. O PC pode travar ou fechar programas sozinho. Feche algo agora.";
    case "atencao":
      return `Perto do limite. Acima de ${l.commit_trigger_pct}% o PC começa a travar.`;
    default:
      return "Com folga. Dá pra abrir mais programas sem problema.";
  }
}

export function fraseDisco(livreBytes: number, l: Limites): string {
  switch (nivelDisco(livreBytes, l)) {
    case "perigo":
      return `Quase cheio. Com menos de ${l.disk_trigger_gb} GB livres o Windows fica lento e não atualiza.`;
    case "atencao":
      return "O espaço está ficando curto. Vale fazer uma limpeza na aba Disco.";
    default:
      return "Sobra bastante espaço.";
  }
}

export function fraseCartao(m: Metricas | null, l: Limites): string {
  if (!m) return "Esperando a primeira leitura do Cleaner.";
  const pct = pctMemoria(m);
  const uso = `${Math.round(pct)}% da memória em uso.`;
  if (nivelDisco(m.c_free_bytes, l) === "perigo" && nivelMemoria(pct, l) !== "perigo") {
    return `Só ${gb(m.c_free_bytes)} livres no disco C:. Vale fazer uma limpeza.`;
  }
  if (nivelMemoria(pct, l) === "ok") return `${uso} Tem folga pra abrir mais programas.`;
  return `${uso} Acima de ${l.commit_trigger_pct}% o PC começa a travar.`;
}

export const COR_NIVEL: Record<Nivel, string> = {
  ok: "#1f9d55",
  atencao: "#d98a00",
  perigo: "#e5484d",
  sem: "#9aa1ad",
};
