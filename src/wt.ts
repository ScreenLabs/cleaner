import { api, type WtEstado } from "./api";
import { ANALISE_COPIAS } from "./recursos";

const POLL_MS = 500;

type Ouvinte = (e: WtEstado) => void;

const ouvintes = new Set<Ouvinte>();
let ultimo: WtEstado | null = null;
let timer: number | undefined;
let lendo = false;

function sincronizar(): void {
  const deve = ouvintes.size > 0 && document.visibilityState === "visible" && ultimo?.rodando === true;
  if (deve && timer === undefined) timer = window.setInterval(() => void ler(), POLL_MS);
  if (!deve && timer !== undefined) {
    window.clearInterval(timer);
    timer = undefined;
  }
}

async function ler(): Promise<void> {
  if (lendo) return;
  lendo = true;
  try {
    ultimo = await api.wtEstado();
    for (const f of [...ouvintes]) f(ultimo);
  } catch (e) {
    console.error(e);
  } finally {
    lendo = false;
  }
  sincronizar();
}

document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible" && ouvintes.size > 0) void ler();
  else sincronizar();
});

export function assinarWt(f: Ouvinte): () => void {
  if (!ANALISE_COPIAS) return () => {};
  ouvintes.add(f);
  if (ultimo) f(ultimo);
  void ler();
  return () => {
    ouvintes.delete(f);
    sincronizar();
  };
}

export async function atualizarWt(): Promise<number> {
  if (!ANALISE_COPIAS) throw new Error("indisponível nesta versão");
  const geracao = await api.wtIniciar();
  await ler();
  return geracao;
}

export function esperarWt(geracao: number, pronto: (e: WtEstado) => boolean): Promise<WtEstado> {
  return new Promise((resolver) => {
    let feito = false;
    let cancelar: (() => void) | null = null;
    const ouvir = (e: WtEstado) => {
      if (feito || e.geracao < geracao || !pronto(e)) return;
      feito = true;
      queueMicrotask(() => cancelar?.());
      resolver(e);
    };
    cancelar = assinarWt(ouvir);
    if (feito) cancelar();
  });
}

export async function removerWt(caminhos: string[]): Promise<string[]> {
  if (!ANALISE_COPIAS) return ["indisponível nesta versão"];
  try {
    return await api.wtRemover(caminhos);
  } finally {
    void ler();
  }
}
