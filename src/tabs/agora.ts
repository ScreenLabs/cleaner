import { api, erroTexto, type Agora, type Grupo, type Morto } from "../api";
import { anel } from "../anel";
import { sparkline } from "../chart";
import { COR_RESTO, compor, consumidores, paradosDe } from "../composicao";
import { confirmavel } from "../confirma";
import { cabecalho, el, secao, trocar, type Aba, type Contexto } from "../dom";
import { gb, gbInteiro, gibs, plural } from "../format";
import { icone } from "../icones";
import { lerLimites, limites } from "../limites";
import {
  COR_NIVEL,
  fraseDisco,
  fraseMemoria,
  nivelDisco,
  nivelMemoria,
  pctDisco,
  pctMemoria,
  statusGeral,
} from "../status";

const INTERVALO_MS = 5000;
const MAX_LINHAS = 12;

export function pilula(nivel: string, texto: string): HTMLElement {
  return el("span", `pill ${nivel}`, el("i", "ponto"), texto);
}

function medidor(titulo: string, pct: number, cor: string, frase: string, valor: string, rodape: HTMLElement): HTMLElement {
  return el(
    "div",
    "card medidor",
    el("div", "medidor-topo", anel(pct, cor), el("div", "medidor-texto", el("h3", "", titulo), el("p", "", frase), el("div", "valor", valor))),
    rodape,
  );
}

function grafico(svg: SVGElement, legenda: string): HTMLElement {
  return el("div", "mini-grafico", svg, el("small", "", legenda));
}

export function montar(painel: HTMLElement, ctx: Contexto): Aba {
  const pill = el("span");
  const medidores = el("div", "medidores");
  const avisos = el("div", "avisos");
  const composicao = el("div");
  const lista = el("div", "lista");
  const aviso = el("div", "aviso");
  painel.append(
    cabecalho("Como o PC está agora", pill),
    medidores,
    avisos,
    composicao,
    secao("Quem mais está usando", "Fechar pede pro programa sair. Se ele não sair, o botão vira Forçar.", lista),
    aviso,
  );

  const forcar = new Map<string, boolean>();
  let timer: number | undefined;
  let ativo = false;
  let emVoo = false;
  let pendente = false;
  let armados = 0;
  let ultimo: [Agora, Morto[]] | null = null;

  const aoArmar = (armado: boolean) => {
    armados = Math.max(0, armados + (armado ? 1 : -1));
    if (armados === 0 && ultimo && ativo) desenhar(...ultimo);
  };

  async function fechar(label: string, botao: HTMLButtonElement): Promise<void> {
    botao.disabled = true;
    try {
      const r = await api.fecharApp(label, forcar.get(label) === true);
      aviso.textContent = r.mensagem;
      if (r.sobreviventes > 0) forcar.set(label, true);
      else forcar.delete(label);
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    await atualizar();
  }

  async function liberar(alvos: Morto[]): Promise<void> {
    if (alvos.length === 0) return;
    try {
      const r = await api.matar(alvos.map((m): [number, string, string] => [m.pid, m.name, m.created]));
      trocar(aviso, ...r.map((t) => el("div", "", t)));
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    await atualizar();
  }

  function botaoLiberar(alvos: Morto[], rotulo: string, classe: string): HTMLButtonElement {
    const b = el("button", classe, rotulo);
    confirmavel(b, rotulo, () => `Confirmar? (${plural(alvos.length, "parado", "parados")})`, () => {
      b.disabled = true;
      void liberar(alvos);
    }, aoArmar);
    return b;
  }

  function linha(g: Grupo, mortos: Morto[]): HTMLElement {
    const p = paradosDe(g.label, mortos);
    const detalhes = [plural(g.count, "processo", "processos")];
    if (p.quantidade > 0) detalhes.push(plural(p.quantidade, "parado", "parados"));
    const nome = el(
      "div",
      "nome",
      g.label,
      g.agente && el("span", "tag ag", "agentes"),
    );
    const acoes = el("div", "acoes-linha");
    if (p.quantidade > 0) acoes.append(botaoLiberar(p.alvos, `Liberar ${gb(p.bytes)}`, "btn suave"));
    if (g.kind.tipo === "App") {
      const forcando = forcar.get(g.label) === true;
      const rotulo = forcando ? "Forçar" : "Fechar";
      const b = el("button", forcando ? "btn red" : "btn g", rotulo);
      b.title = forcando ? "O programa não saiu sozinho. Forçar fecha na hora." : `Fechar ${g.label}`;
      confirmavel(b, rotulo, () => (forcando ? "Forçar agora?" : "Confirmar?"), () => void fechar(g.label, b), aoArmar);
      acoes.append(b);
    }
    return el(
      "div",
      "row consumo",
      el("div", "", nome, el("small", "", detalhes.join(" · "))),
      el("div", "tamanho", gb(g.private_bytes)),
      acoes,
    );
  }

  function desenharComposicao(a: Agora, mortos: Morto[]): void {
    const m = a.atual;
    if (!m) {
      trocar(composicao);
      return;
    }
    const c = compor(a.grupos, mortos, m.commit_bytes);
    const pedaco = (bytes: number, cor: string, titulo: string) => {
      const s = el("span");
      s.style.flexGrow = String(bytes);
      s.style.background = cor;
      s.title = `${titulo}: ${gb(bytes)}`;
      return s;
    };
    const pilha = el(
      "div",
      "pilha",
      ...c.fatias.map((f) => pedaco(f.bytes, f.cor, f.label)),
      c.resto > 0 && pedaco(c.resto, COR_RESTO, "Resto do sistema"),
    );
    const item = (cor: string, nome: string, bytes: number, ...extra: (HTMLElement | false)[]) => {
      const bolinha = el("i");
      bolinha.style.background = cor;
      return el("div", "leg", bolinha, el("span", "leg-nome", nome, ...extra), el("em", "", gb(bytes)));
    };
    const legenda = el(
      "div",
      "legenda",
      ...c.fatias.map((f) =>
        item(
          f.cor,
          f.label,
          f.bytes,
          f.agente && el("span", "tag ag", "agentes"),
          f.parados > 0 && el("small", "parados", plural(f.parados, "parado", "parados")),
        ),
      ),
      item(COR_RESTO, "Resto do sistema", c.resto),
    );
    const totalParados = mortos.reduce((s, x) => s + x.private_bytes, 0);
    const acoes =
      mortos.length > 0 &&
      el(
        "div",
        "acoes",
        botaoLiberar([...mortos], `Liberar ${gb(totalParados)} parados`, "btn"),
        (() => {
          const ver = el("button", "btn g", "Ver os parados");
          ver.addEventListener("click", () => ctx.ir("parados"));
          return ver;
        })(),
      );
    trocar(
      composicao,
      secao(
        "Pra onde está indo a memória",
        "Cada cor é um programa. O cinza é o Windows e os programas pequenos.",
        pilha,
        legenda,
        acoes,
      ),
    );
  }

  function desenharAvisos(a: Agora): void {
    const cartoes: HTMLElement[] = [];
    if (a.presos > 0) {
      cartoes.push(
        el(
          "div",
          "info amb",
          icone("alerta"),
          el(
            "div",
            "",
            el("b", "", `${plural(a.presos, "processo preso", "processos presos")} no Windows (${gb(a.presos_bytes)})`),
            el("small", "", "Não dá pra fechar por aqui. Só reiniciando o PC libera essa memória."),
          ),
        ),
      );
    }
    if (a.teto_encolheu_24h) {
      const ver = el("button", "btn g", "Ver como resolver");
      ver.addEventListener("click", () => ctx.ir("disco"));
      cartoes.push(
        el(
          "div",
          "info azul",
          icone("info"),
          el(
            "div",
            "",
            el("b", "", "O Windows diminuiu o limite de memória nas últimas 24 h"),
            el("small", "", "Isso deixa o PC travar mais cedo. Na aba Disco dá pra fixar o tamanho."),
          ),
          ver,
        ),
      );
    }
    trocar(avisos, ...cartoes);
  }

  function desenhar(a: Agora, mortos: Morto[]): void {
    ultimo = [a, mortos];
    if (armados > 0) return;
    ctx.definirParados(mortos.length);
    const l = limites();
    const m = a.atual;
    const st = statusGeral(m, l);
    trocar(pill, pilula(st.nivel, st.texto));

    const pm = pctMemoria(m);
    const corMem = m ? COR_NIVEL[nivelMemoria(pm, l)] : COR_NIVEL.sem;
    const memoria = medidor(
      "Memória",
      pm,
      corMem,
      m ? fraseMemoria(pm, l) : "Esperando a primeira leitura.",
      m ? `${gibs(m.commit_bytes)} de ${gibs(m.commit_limit_bytes)} GB em uso` : "…",
      grafico(
        sparkline(
          a.serie_memoria.map((p) => [p[0], p[1]]),
          { w: 240, h: 34, cor: corMem, teto: a.serie_memoria.map((p) => [p[0], p[2]]) },
        ),
        "Últimas 6 h · a linha tracejada é o limite",
      ),
    );
    const pd = pctDisco(m);
    const corDisco = m ? COR_NIVEL[nivelDisco(m.c_free_bytes, l)] : COR_NIVEL.sem;
    const disco = medidor(
      "Disco C:",
      pd,
      corDisco,
      m ? fraseDisco(m.c_free_bytes, l) : "Esperando a primeira leitura.",
      m ? `${gbInteiro(m.c_free_bytes)} livres de ${gbInteiro(m.c_total_bytes)}` : "…",
      grafico(sparkline(a.serie_disco.map((p) => [p[0], p[1]]), { w: 240, h: 34, cor: corDisco }), "Espaço livre nos últimos 7 dias"),
    );
    trocar(medidores, memoria, disco);
    desenharAvisos(a);
    desenharComposicao(a, mortos);
    const grupos = consumidores(a.grupos).slice(0, MAX_LINHAS);
    trocar(lista, ...(grupos.length ? grupos.map((g) => linha(g, mortos)) : [el("div", "vazio", "Ainda medindo os programas…")]));
  }

  async function atualizar(): Promise<void> {
    if (emVoo) {
      pendente = true;
      return;
    }
    emVoo = true;
    try {
      const [a, mortos] = await Promise.all([api.agora(), api.mortos()]);
      if (ativo) desenhar(a, mortos);
    } catch (e) {
      aviso.textContent = erroTexto(e);
    } finally {
      emVoo = false;
    }
    if (pendente) {
      pendente = false;
      await atualizar();
    }
  }

  function parar(): void {
    if (timer !== undefined) window.clearInterval(timer);
    timer = undefined;
  }

  function sincronizar(): void {
    parar();
    if (!ativo || document.visibilityState !== "visible") return;
    void atualizar();
    timer = window.setInterval(() => void atualizar(), INTERVALO_MS);
  }

  document.addEventListener("visibilitychange", sincronizar);

  return {
    mostrar() {
      ativo = true;
      void lerLimites().then(() => {
        if (ativo && ultimo && armados === 0) desenhar(...ultimo);
      });
      sincronizar();
    },
    esconder() {
      ativo = false;
      parar();
    },
  };
}
