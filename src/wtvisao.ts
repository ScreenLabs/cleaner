import type { WtEstado, WtLinha } from "./api";
import { barraProgresso } from "./barra";
import { el } from "./dom";
import { gb, plural } from "./format";
import { atualizadoHa, commitHa, lerWt, medidoHa, type GrupoCopias } from "./progresso";

const RELOGIO_MS = 30000;

export function tamanhoWt(bytes: number | null): HTMLElement {
  return bytes === null ? el("span", "tamanho sem", "—") : el("span", "tamanho", gb(bytes));
}

export function textoCopia(l: WtLinha, agora: number): HTMLElement {
  const tipo = l.tipo === "worktree" ? "worktree" : "clone";
  return el(
    "span",
    "",
    el("div", "nome", l.nome, el("span", "tag", tipo)),
    el("small", "", `${l.motivo} · ${commitHa(l.ultimo_commit, agora)}`),
    el("small", "caminho", l.caminho),
  );
}

export function cabecalhoGrupo(g: GrupoCopias): HTMLElement {
  const extra = g.removiveis > 0 ? ` · ${plural(g.removiveis, "pode sair", "podem sair")}${g.bytes > 0 ? ` (${gb(g.bytes)})` : ""}` : "";
  return el("div", "lbl", `${g.nome} · ${plural(g.itens.length, "cópia", "cópias")}${extra}`);
}

export function vazioWt(e: WtEstado | null): string {
  if (e?.rodando) return e.fase === "procurando" ? "Procurando cópias de projetos…" : "Conferindo as primeiras cópias…";
  return e?.concluido_em ? "Nenhuma cópia de projeto encontrada." : "Ainda não conferido.";
}

export interface VisaoWt {
  slot: HTMLElement;
  quando: HTMLElement;
  mostrar(e: WtEstado): void;
  ligar(): void;
  desligar(): void;
}

export function visaoWt(): VisaoWt {
  const slot = el("div", "slot-progresso");
  const quando = el("small", "quando");
  const barra = barraProgresso();
  let ultimo: WtEstado | null = null;
  let relogio: number | undefined;
  const textoQuando = () => {
    if (ultimo?.rodando) {
      quando.textContent = "conferindo…";
      return;
    }
    const agora = Date.now();
    quando.textContent = `${atualizadoHa(ultimo?.concluido_em ?? null, agora)} · ${medidoHa(ultimo?.medido_em ?? null, agora)}`;
  };
  return {
    slot,
    quando,
    mostrar(e) {
      ultimo = e;
      textoQuando();
      const l = lerWt(e);
      if (!l) {
        slot.replaceChildren();
        return;
      }
      barra.definir(l.pct, l.titulo, l.detalhe);
      if (barra.el.parentElement !== slot) slot.replaceChildren(barra.el);
    },
    ligar() {
      if (relogio === undefined) relogio = window.setInterval(textoQuando, RELOGIO_MS);
    },
    desligar() {
      if (relogio !== undefined) window.clearInterval(relogio);
      relogio = undefined;
    },
  };
}
