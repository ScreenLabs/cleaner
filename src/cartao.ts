import { api, erroTexto, type Agora, type Grupo, type Morto } from "./api";
import { consumidores } from "./composicao";
import { confirmavel } from "./confirma";
import { el, trocar } from "./dom";
import { gb, gbInteiro, gibs, plural } from "./format";
import { feitoHoje } from "./hoje";
import { lerLimites, limites } from "./limites";
import { COR_NIVEL, fraseCartao, nivelDisco, nivelMemoria, pctDisco, pctMemoria, statusGeral } from "./status";

const INTERVALO_MS = 5000;
const HISTORICO_A_CADA = 12;
const LIMITE_HISTORICO = 500;

function barra(titulo: string, valor: string, pct: number, cor: string): HTMLElement {
  const i = el("i");
  i.style.width = `${Math.min(100, Math.max(0, pct))}%`;
  i.style.background = cor;
  return el("div", "c-medida", el("div", "c-medida-topo", el("span", "", titulo), el("b", "", valor)), el("div", "c-trilho", i));
}

function acao(titulo: string, detalhe: string, botao: HTMLElement): HTMLElement {
  return el("div", "c-acao", el("div", "", el("div", "nome", titulo), el("small", "", detalhe)), botao);
}

export async function montarCartao(): Promise<void> {
  document.body.classList.add("modo-cartao");
  const app = document.getElementById("app")!;
  const ponto = el("i", "ponto");
  const titulo = el("b", "", "Cleaner");
  const msg = el("p", "c-msg", "Lendo o estado do PC…");
  const medidas = el("div", "c-medidas");
  const acoes = el("div", "c-acoes");
  const aviso = el("div", "aviso");
  const abrir = el("button", "link", "Abrir painel completo");
  const hoje = el("span", "c-hoje");
  hoje.hidden = true;
  app.append(
    el(
      "div",
      "cartao",
      el("header", "c-topo", ponto, titulo),
      msg,
      medidas,
      acoes,
      aviso,
      el("footer", "c-rodape", abrir, hoje),
    ),
  );

  const forcar = new Map<string, boolean>();
  let armados = 0;
  let ultimo: [Agora, Morto[]] | null = null;
  let emVoo = false;
  let ciclos = 0;
  let timer: number | undefined;

  const aoArmar = (armado: boolean) => {
    armados = Math.max(0, armados + (armado ? 1 : -1));
    if (armados === 0 && ultimo) desenhar(...ultimo);
  };

  abrir.addEventListener("click", () => {
    void api.abrirPainel(null).catch((e) => (aviso.textContent = erroTexto(e)));
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") void api.fecharCartao().catch((err) => (aviso.textContent = erroTexto(err)));
  });

  async function fechar(g: Grupo, botao: HTMLButtonElement): Promise<void> {
    botao.disabled = true;
    try {
      const r = await api.fecharApp(g.label, forcar.get(g.label) === true);
      aviso.textContent = r.mensagem;
      if (r.sobreviventes > 0) forcar.set(g.label, true);
      else forcar.delete(g.label);
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    await atualizar(true);
  }

  async function liberar(alvos: Morto[]): Promise<void> {
    try {
      const r = await api.matar(alvos.map((m): [number, string, string] => [m.pid, m.name, m.created]));
      trocar(aviso, ...r.slice(0, 2).map((t) => el("div", "", t)));
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    await atualizar(true);
  }

  function desenharAcoes(a: Agora, mortos: Morto[]): void {
    const itens: HTMLElement[] = [];
    if (mortos.length > 0) {
      const bytes = mortos.reduce((s, m) => s + m.private_bytes, 0);
      const rotulo = `Liberar ${gb(bytes)}`;
      const b = el("button", "btn", rotulo);
      confirmavel(b, rotulo, () => "Confirmar?", () => {
        b.disabled = true;
        void liberar([...mortos]);
      }, aoArmar);
      const agentes = mortos.some((m) => m.agente);
      itens.push(
        acao(
          plural(mortos.length, "programa parado", "programas parados"),
          `${agentes ? "agentes · " : ""}só ocupando memória`,
          b,
        ),
      );
    }
    const maior = consumidores(a.grupos).find((g) => g.kind.tipo === "App");
    if (maior) {
      const forcando = forcar.get(maior.label) === true;
      const rotulo = `${forcando ? "Forçar" : "Fechar"} · ${gb(maior.private_bytes)}`;
      const b = el("button", forcando ? "btn red" : "btn g", rotulo);
      confirmavel(b, rotulo, () => (forcando ? "Forçar agora?" : "Confirmar?"), () => void fechar(maior, b), aoArmar);
      itens.push(acao(maior.label, `o maior agora · ${plural(maior.count, "processo", "processos")}`, b));
    }
    if (a.presos > 0) {
      const b = el("button", "btn g", "Ver");
      b.addEventListener("click", () => void api.abrirPainel("parados").catch((e) => (aviso.textContent = erroTexto(e))));
      itens.push(acao(`${plural(a.presos, "processo preso", "processos presos")} (${gb(a.presos_bytes)})`, "só reiniciando o PC libera", b));
    }
    if (itens.length === 0) itens.push(el("div", "c-calmo", "Nada pra fazer agora."));
    trocar(acoes, ...itens.slice(0, 3));
  }

  function desenhar(a: Agora, mortos: Morto[]): void {
    ultimo = [a, mortos];
    if (armados > 0) return;
    const l = limites();
    const m = a.atual;
    const st = statusGeral(m, l);
    ponto.style.background = COR_NIVEL[st.nivel];
    titulo.textContent = st.texto;
    msg.textContent = fraseCartao(m, l);
    if (m) {
      const pm = pctMemoria(m);
      trocar(
        medidas,
        barra("Memória", `${gibs(m.commit_bytes)} de ${gibs(m.commit_limit_bytes)} GB`, pm, COR_NIVEL[nivelMemoria(pm, l)]),
        barra("Disco C:", `${gbInteiro(m.c_free_bytes)} livres`, pctDisco(m), COR_NIVEL[nivelDisco(m.c_free_bytes, l)]),
      );
    }
    desenharAcoes(a, mortos);
  }

  async function atualizarHoje(): Promise<void> {
    try {
      const f = feitoHoje(await api.historico(LIMITE_HISTORICO), new Date(), false);
      hoje.hidden = f.bytes <= 0;
      hoje.textContent = `Hoje: −${gb(f.bytes)}`;
      hoje.title = `${plural(f.acoes, "ação", "ações")} hoje`;
    } catch (e) {
      console.error(e);
    }
  }

  async function atualizar(comHistorico = false): Promise<void> {
    if (emVoo) return;
    emVoo = true;
    try {
      if (comHistorico || ciclos % HISTORICO_A_CADA === 0) void atualizarHoje();
      ciclos++;
      const [a, mortos] = await Promise.all([api.agora(), api.mortos()]);
      desenhar(a, mortos);
    } catch (e) {
      aviso.textContent = erroTexto(e);
    } finally {
      emVoo = false;
    }
  }

  function sincronizar(): void {
    if (timer !== undefined) window.clearInterval(timer);
    timer = undefined;
    if (document.visibilityState !== "visible") return;
    void atualizar();
    timer = window.setInterval(() => void atualizar(), INTERVALO_MS);
  }

  document.addEventListener("visibilitychange", sincronizar);
  await lerLimites();
  sincronizar();
}
