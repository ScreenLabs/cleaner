import { listen } from "@tauri-apps/api/event";
import { api, erroTexto } from "./api";
import { el, type Aba, type Contexto } from "./dom";
import { gb, plural } from "./format";
import { feitoHoje } from "./hoje";
import { icone } from "./icones";
import { normalizarAba, type IdAba } from "./rotas";
import { montar as montarAgora } from "./tabs/agora";
import { montar as montarAjustes } from "./tabs/ajustes";
import { montar as montarDisco } from "./tabs/disco";
import { montar as montarHistorico } from "./tabs/historico";
import { montar as montarParados } from "./tabs/parados";

const RESUMO_MS = 20000;
const LIMITE_HISTORICO = 500;

type Montador = (painel: HTMLElement, ctx: Contexto) => Aba;

const ABAS: { id: IdAba; titulo: string; icone: string; montar: Montador }[] = [
  { id: "agora", titulo: "Agora", icone: "agora", montar: montarAgora },
  { id: "parados", titulo: "Parados", icone: "parados", montar: montarParados },
  { id: "disco", titulo: "Disco", icone: "disco", montar: (p) => montarDisco(p) },
  { id: "historico", titulo: "Histórico", icone: "historico", montar: (p) => montarHistorico(p) },
  { id: "ajustes", titulo: "Ajustes", icone: "ajustes", montar: (p) => montarAjustes(p) },
];

const paineis = new Map<IdAba, HTMLElement>();
const botoes = new Map<IdAba, HTMLElement>();
const instancias = new Map<IdAba, Aba>();
const selo = el("span", "selo");
const feito = el("div", "feito");
const aviso = el("div", "aviso");
const principal = el("main", "principal");
let atual: IdAba | null = null;

const ctx: Contexto = {
  ir: (id) => {
    const aba = normalizarAba(id);
    if (aba) ir(aba);
  },
  definirParados: (n) => {
    selo.textContent = n > 0 ? String(n) : "";
    selo.hidden = n <= 0;
  },
};

function ir(id: IdAba): void {
  if (id === atual) return;
  if (atual) instancias.get(atual)?.esconder();
  atual = id;
  for (const [k, p] of paineis) p.hidden = k !== id;
  for (const [k, b] of botoes) {
    b.classList.toggle("on", k === id);
    if (k === id) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  }
  let aba = instancias.get(id);
  if (!aba) {
    aba = ABAS.find((a) => a.id === id)!.montar(paineis.get(id)!, ctx);
    instancias.set(id, aba);
  }
  principal.scrollTop = 0;
  aba.mostrar();
}

function desenharFeito(acoes: number, bytes: number): void {
  if (acoes === 0) {
    feito.replaceChildren();
    feito.hidden = true;
    return;
  }
  feito.hidden = false;
  const partes: (Node | string)[] = ["Hoje o Cleaner agiu sozinho ", el("b", "", plural(acoes, "vez", "vezes"))];
  if (bytes > 0) partes.push(" e liberou ", el("b", "", gb(bytes)));
  partes.push(".");
  feito.replaceChildren(...partes);
}

async function atualizarResumo(): Promise<void> {
  const [mortos, historico] = await Promise.allSettled([api.mortos(), api.historico(LIMITE_HISTORICO)]);
  if (mortos.status === "fulfilled") ctx.definirParados(mortos.value.length);
  if (historico.status === "fulfilled") {
    const f = feitoHoje(historico.value, new Date(), true);
    desenharFeito(f.acoes, f.bytes);
  }
}

function acompanharResumo(): void {
  let timer: number | undefined;
  const sincronizar = () => {
    if (timer !== undefined) window.clearInterval(timer);
    timer = undefined;
    if (document.visibilityState !== "visible") return;
    void atualizarResumo();
    timer = window.setInterval(() => void atualizarResumo(), RESUMO_MS);
  };
  document.addEventListener("visibilitychange", sincronizar);
  sincronizar();
}

function montarShell(): void {
  document.body.classList.add("modo-painel");
  const app = document.getElementById("app")!;
  const nav = el("nav", "menu");
  for (const a of ABAS) {
    const b = el("button", "item", icone(a.icone), el("span", "", a.titulo), a.id === "parados" && selo);
    b.addEventListener("click", () => ir(a.id));
    botoes.set(a.id, b);
    nav.append(b);
    const p = el("section", "pagina");
    p.hidden = true;
    paineis.set(a.id, p);
  }
  selo.hidden = true;
  feito.hidden = true;
  const marca = el("div", "marca", "Cleaner");
  const lateral = el("aside", "lateral", marca, nav, feito);
  principal.append(aviso, ...paineis.values());
  app.append(lateral, principal);
}

export async function montarPainel(): Promise<void> {
  montarShell();
  acompanharResumo();
  try {
    await listen<string>("abrir-aba", (e) => ctx.ir(e.payload));
  } catch (e) {
    console.error(e);
  }
  let inicial: IdAba = "agora";
  try {
    inicial = normalizarAba(await api.abaPendente()) ?? "agora";
  } catch (e) {
    console.error(e);
    aviso.textContent = erroTexto(e);
  }
  ir(inicial);
}
