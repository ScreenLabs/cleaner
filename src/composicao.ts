import type { Grupo, Morto } from "./api";

export const CORES_FATIAS = ["#2f6fea", "#8b5cf6", "#0ea5a4", "#d98a00", "#db2777"];
export const COR_RESTO = "#d5d9e0";

export interface Parados {
  quantidade: number;
  bytes: number;
  alvos: Morto[];
}

export interface Fatia {
  label: string;
  bytes: number;
  agente: boolean;
  parados: number;
  cor: string;
}

export interface Composicao {
  fatias: Fatia[];
  resto: number;
  total: number;
}

export function paradosDe(label: string, mortos: Morto[]): Parados {
  const alvos = mortos.filter((m) => m.rotulo === label);
  return { quantidade: alvos.length, bytes: alvos.reduce((s, m) => s + m.private_bytes, 0), alvos };
}

export function consumidores(grupos: Grupo[]): Grupo[] {
  return grupos.filter((g) => g.kind.tipo !== "System").sort((a, b) => b.private_bytes - a.private_bytes);
}

export function compor(grupos: Grupo[], mortos: Morto[], emUsoBytes: number, quantas = CORES_FATIAS.length): Composicao {
  const topo = consumidores(grupos).slice(0, quantas);
  const fatias = topo.map((g, i) => ({
    label: g.label,
    bytes: g.private_bytes,
    agente: g.agente,
    parados: paradosDe(g.label, mortos).quantidade,
    cor: CORES_FATIAS[i % CORES_FATIAS.length],
  }));
  const soma = fatias.reduce((s, f) => s + f.bytes, 0);
  const resto = Math.max(0, emUsoBytes - soma);
  return { fatias, resto, total: soma + resto };
}
