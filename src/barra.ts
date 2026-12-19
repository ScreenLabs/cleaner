import { el } from "./dom";
import { decorrido } from "./progresso";

const TIQUE_MS = 1000;

export interface Barra {
  el: HTMLElement;
  definir(pct: number | null, titulo: string, detalhe?: string): void;
}

export function barraProgresso(): Barra {
  const preenchimento = el("i");
  const trilho = el("div", "trilho", preenchimento);
  trilho.setAttribute("role", "progressbar");
  trilho.setAttribute("aria-valuemin", "0");
  trilho.setAttribute("aria-valuemax", "100");
  const titulo = el("span", "progresso-titulo");
  const detalhe = el("small", "progresso-detalhe");
  const raiz = el("div", "progresso", el("div", "progresso-topo", titulo, detalhe), trilho);
  return {
    el: raiz,
    definir(pct, t, d = "") {
      titulo.textContent = t;
      detalhe.textContent = d;
      trilho.classList.toggle("indeterminado", pct === null);
      preenchimento.style.width = pct === null ? "" : `${pct.toFixed(1)}%`;
      if (pct === null) trilho.removeAttribute("aria-valuenow");
      else trilho.setAttribute("aria-valuenow", String(Math.round(pct)));
      trilho.setAttribute("aria-label", t);
    },
  };
}

export function rodando(alvo: HTMLElement, titulo = "Rodando…"): () => void {
  const barra = barraProgresso();
  const inicio = Date.now();
  const tique = () => barra.definir(null, titulo, decorrido(Date.now() - inicio));
  tique();
  alvo.replaceChildren(barra.el);
  const timer = window.setInterval(tique, TIQUE_MS);
  return () => {
    window.clearInterval(timer);
    if (barra.el.parentElement === alvo) alvo.replaceChildren();
  };
}
