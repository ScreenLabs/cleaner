import type { Historico } from "./api";

export interface FeitoHoje {
  acoes: number;
  bytes: number;
}

function mesmoDia(a: Date, b: Date): boolean {
  return a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
}

export function feitoHoje(itens: Historico[], agora: Date, soAutomatico: boolean): FeitoHoje {
  let acoes = 0;
  let bytes = 0;
  for (const h of itens) {
    if (soAutomatico && !h.automatico) continue;
    const d = new Date(h.ts);
    if (Number.isNaN(d.getTime()) || !mesmoDia(d, agora)) continue;
    acoes++;
    bytes += Math.max(0, h.liberado_bytes);
  }
  return { acoes, bytes };
}
