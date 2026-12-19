import { api, type Regras } from "./api";
import { LIMITES_PADRAO, type Limites } from "./status";

let atuais: Limites = LIMITES_PADRAO;

export function limites(): Limites {
  return atuais;
}

export function guardarLimites(r: Regras): void {
  atuais = { commit_trigger_pct: r.commit_trigger_pct, disk_trigger_gb: r.disk_trigger_gb };
}

export async function lerLimites(): Promise<Limites> {
  try {
    guardarLimites(await api.regras());
  } catch (e) {
    console.error(e);
  }
  return atuais;
}
