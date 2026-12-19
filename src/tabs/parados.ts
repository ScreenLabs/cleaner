import { api, erroTexto, type Morto, type Preso, type WtEstado, type WtLinha } from "../api";
import { confirmavel } from "../confirma";
import { cabecalho, el, secao, trocar, type Aba, type Contexto } from "../dom";
import { gb, plural } from "../format";
import { assinaturaWt, gruposCopias } from "../progresso";
import { ANALISE_COPIAS } from "../recursos";
import { assinarWt, atualizarWt as iniciarWt } from "../wt";
import { cabecalhoGrupo, tamanhoWt, textoCopia, vazioWt, visaoWt } from "../wtvisao";

const ROTULO_SEL = "Fechar selecionados";
const ROTULO_TUDO = "Fechar todos";

const chave = (m: Morto) => `${m.pid}:${m.created}`;

export function montar(painel: HTMLElement, ctx: Contexto): Aba {
  const total = el("span", "pill neutro");
  const lista = el("div", "lista");
  const matarSel = el("button", "btn", ROTULO_SEL);
  const matarTudo = el("button", "btn g", ROTULO_TUDO);
  const resultado = el("div", "aviso");
  const presosBloco = el("div");
  const atualizarWt = el("button", "btn g", "Atualizar");
  const wt = el("div", "lista");
  const visao = visaoWt();
  const copiasSecao = el(
    "section",
    "card",
    el("div", "card-cab", el("h2", "", "Cópias de projetos"), el("div", "cab-acoes", visao.quando, atualizarWt)),
    el("p", "sub", "Clones e worktrees de projetos achados neste PC. Para remover, use a aba Disco."),
    visao.slot,
    wt,
  );
  copiasSecao.hidden = !ANALISE_COPIAS;
  painel.append(
    cabecalho("Parados", total),
    el("p", "intro", "Programas que pararam de trabalhar e só ocupam memória. Fechar eles é seguro."),
    secao("Sem fazer nada agora", null, lista, el("div", "acoes", matarSel, matarTudo), resultado),
    presosBloco,
    copiasSecao,
  );

  let mortos: Morto[] = [];
  const marcados = new Set<string>();
  let ocupado = false;

  function sincronizarBotoes(): void {
    matarSel.disabled = ocupado || marcados.size === 0;
    matarTudo.disabled = ocupado || mortos.length === 0;
  }

  function desenharMortos(): void {
    ctx.definirParados(mortos.length);
    const soma = mortos.reduce((s, m) => s + m.private_bytes, 0);
    total.textContent = mortos.length ? `${plural(mortos.length, "parado", "parados")} · ${gb(soma)}` : "nenhum parado";
    if (mortos.length === 0) {
      trocar(lista, el("div", "vazio", "Nenhum programa parado agora. Tudo trabalhando."));
      sincronizarBotoes();
      return;
    }
    trocar(
      lista,
      ...mortos.map((m) => {
        const caixa = el("input");
        caixa.type = "checkbox";
        caixa.checked = marcados.has(chave(m));
        caixa.addEventListener("change", () => {
          if (caixa.checked) marcados.add(chave(m));
          else marcados.delete(chave(m));
          sincronizarBotoes();
        });
        const nome = el("div", "nome", m.rotulo, m.agente && el("span", "tag ag", "agentes"));
        const texto = el("span", "", nome, el("small", "", `${m.name} · ${m.reason}`));
        return el("label", "row", el("span", "esq", caixa, texto), el("span", "tamanho", gb(m.private_bytes)));
      }),
    );
    sincronizarBotoes();
  }

  function desenharPresos(presos: Preso[]): void {
    if (presos.length === 0) {
      trocar(presosBloco);
      return;
    }
    const soma = presos.reduce((s, p) => s + p.private_bytes, 0);
    trocar(
      presosBloco,
      secao(
        `Presos no Windows · ${presos.length} · ${gb(soma)}`,
        "Esses travaram no meio do fechamento e o Windows não solta. Não dá pra fechar por aqui: só reiniciando o PC libera.",
        ...presos.map((p) =>
          el(
            "div",
            "row",
            el("span", "", el("div", "nome", p.rotulo), el("small", "", `preso há ${p.idade} · nº ${p.pid}`)),
            el("span", "tamanho", gb(p.private_bytes)),
          ),
        ),
      ),
    );
  }

  async function matar(alvos: Morto[]): Promise<void> {
    if (alvos.length === 0 || ocupado) return;
    ocupado = true;
    sincronizarBotoes();
    try {
      const r = await api.matar(alvos.map((m): [number, string, string] => [m.pid, m.name, m.created]));
      trocar(resultado, ...r.map((t) => el("div", "", t)));
    } catch (e) {
      resultado.textContent = erroTexto(e);
    }
    ocupado = false;
    marcados.clear();
    await carregarMortos();
  }

  async function carregarMortos(): Promise<void> {
    try {
      const [m, presos] = await Promise.all([
        api.mortos(),
        api.presos().catch((e) => {
          trocar(presosBloco, el("div", "aviso", erroTexto(e)));
          return null;
        }),
      ]);
      mortos = m;
      if (presos) desenharPresos(presos);
      const vivos = new Set(mortos.map(chave));
      for (const k of [...marcados]) if (!vivos.has(k)) marcados.delete(k);
      desenharMortos();
    } catch (e) {
      trocar(lista, el("div", "vazio", erroTexto(e)));
    }
  }

  function linhaWt(p: WtLinha, agora: number): HTMLElement {
    return el("div", "row", textoCopia(p, agora), tamanhoWt(p.bytes));
  }

  let assinatura = "";
  let cancelarWt: (() => void) | null = null;
  let pediuInicial = false;

  function desenharWt(e: WtEstado): void {
    visao.mostrar(e);
    atualizarWt.disabled = e.rodando;
    const nova = assinaturaWt(e);
    if (nova === assinatura) return;
    assinatura = nova;
    const agora = Date.now();
    const partes = gruposCopias(e.itens).flatMap((g) => [cabecalhoGrupo(g), ...g.itens.map((l) => linhaWt(l, agora))]);
    trocar(wt, ...(partes.length ? partes : [el("div", "vazio", vazioWt(e))]));
  }

  function ouvirWt(e: WtEstado): void {
    desenharWt(e);
    if (!pediuInicial && !e.rodando && !e.concluido_em && e.itens.length === 0) {
      pediuInicial = true;
      void iniciarWt().catch((err) => trocar(wt, el("div", "vazio", erroTexto(err))));
    }
  }

  const selecionados = () => mortos.filter((m) => marcados.has(chave(m)));
  confirmavel(matarSel, ROTULO_SEL, () => `Confirmar? (${plural(selecionados().length, "programa", "programas")})`, () => void matar(selecionados()));
  confirmavel(matarTudo, ROTULO_TUDO, () => `Confirmar? (${plural(mortos.length, "programa", "programas")})`, () => void matar([...mortos]));
  atualizarWt.addEventListener("click", () => {
    atualizarWt.disabled = true;
    void iniciarWt().catch((err) => trocar(wt, el("div", "vazio", erroTexto(err))));
  });
  sincronizarBotoes();

  return {
    mostrar() {
      void carregarMortos();
      visao.ligar();
      cancelarWt ??= assinarWt(ouvirWt);
    },
    esconder() {
      visao.desligar();
      cancelarWt?.();
      cancelarWt = null;
    },
  };
}
