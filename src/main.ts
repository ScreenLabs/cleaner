import { ehCartao } from "./rotas";

async function preparar(): Promise<void> {
  if (import.meta.env.DEV && !("__TAURI_INTERNALS__" in window)) {
    const { instalarSimulacao } = await import("./dev/simulacao");
    instalarSimulacao();
  }
}

async function iniciar(): Promise<void> {
  await preparar();
  if (ehCartao(location.search)) {
    const { montarCartao } = await import("./cartao");
    await montarCartao();
  } else {
    const { montarPainel } = await import("./painel");
    await montarPainel();
  }
}

void iniciar();
