import { api, erroTexto, type Historico } from "../api";
import { cabecalho, el, trocar, type Aba } from "../dom";
import { gb, plural } from "../format";
import { feitoHoje } from "../hoje";

const LIMITE = 500;

const formato = new Intl.DateTimeFormat("pt-BR", { dateStyle: "short", timeStyle: "short" });

function horario(ts: string): string {
  const d = new Date(ts);
  return Number.isNaN(d.getTime()) ? "—" : formato.format(d);
}

function linha(h: Historico): HTMLElement {
  const liberado = h.liberado_bytes > 0 ? gb(h.liberado_bytes) : "—";
  return el(
    "tr",
    "",
    el("td", "quando", horario(h.ts)),
    el("td", "", h.acao),
    el("td", "alvo", h.alvo),
    el("td", "dir", liberado),
    el("td", "", el("span", h.automatico ? "tag ag" : "tag", h.automatico ? "sozinho" : "por você")),
  );
}

export function montar(painel: HTMLElement): Aba {
  const resumo = el("span", "pill neutro");
  const corpo = el("tbody");
  const vazio = el("div", "vazio");
  const cabecalhoTabela = el("tr", "", ...["Quando", "O que fez", "Onde", "Liberou", "Quem pediu"].map((t) => el("th", "", t)));
  const tabela = el("table", "tabela", el("thead", "", cabecalhoTabela), corpo);
  painel.append(
    cabecalho("Histórico", resumo),
    el("p", "intro", "Tudo o que o Cleaner fez, sozinho ou quando você pediu."),
    el("section", "card sem-pad", tabela, vazio),
  );

  async function carregar(): Promise<void> {
    try {
      const itens = await api.historico(LIMITE);
      itens.sort((a, b) => (Date.parse(b.ts) || 0) - (Date.parse(a.ts) || 0));
      trocar(corpo, ...itens.map(linha));
      tabela.hidden = itens.length === 0;
      vazio.textContent = itens.length === 0 ? "Nada registrado ainda." : "";
      const hoje = feitoHoje(itens, new Date(), false);
      resumo.hidden = hoje.acoes === 0;
      resumo.textContent = `Hoje: ${plural(hoje.acoes, "ação", "ações")}${hoje.bytes > 0 ? ` · ${gb(hoje.bytes)} liberados` : ""}`;
    } catch (e) {
      tabela.hidden = true;
      vazio.textContent = erroTexto(e);
    }
  }

  return {
    mostrar() {
      void carregar();
    },
    esconder() {},
  };
}
