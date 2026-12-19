import { desktopDir, documentDir, downloadDir, pictureDir } from "@tauri-apps/api/path";
import { api, erroTexto, type CacheInfo, type DupGrupo, type DupsStatus, type QuarentenaEstado, type SituacaoWiz, type TarefaResultado, type VarreduraStatus, type WizEstado, type WtEstado, type WtLinha } from "../api";
import { confirmavel } from "../confirma";
import { avisoFlutuante, cabecalho, el, secao, trocar, type Aba } from "../dom";
import { barraProgresso, rodando } from "../barra";
import { gb } from "../format";
import { ETAPAS_VARREDURA, assinaturaWt, gruposCopias, lerDups, lerVarredura, lerVarreduraWt, medidoHa } from "../progresso";
import { ANALISE_COPIAS } from "../recursos";
import { assinarWt, atualizarWt, esperarWt, removerWt } from "../wt";
import { cabecalhoGrupo, tamanhoWt, textoCopia, vazioWt, visaoWt } from "../wtvisao";

const BULK_EXTS = ["jar", "mca", "class"];
const POLL_MS = 500;
const VARREDURA_MS = 400;
const GIB = 2 ** 30;
const MIN_LIVRE_PAGEFILE = 20 * GIB;
const RAIZ_WIZ = "";
const WIZ_MS = 1000;
const MAX_GRUPOS = 100;
const ESCUDO = "\u{1F6E1} ";

function extensao(caminho: string): string {
  const nome = caminho.split(/[\\/]/).pop() ?? "";
  const i = nome.lastIndexOf(".");
  return i > 0 ? nome.slice(i + 1).toLowerCase() : "";
}

function algumIgual(g: DupGrupo, todos: DupGrupo[]): boolean {
  const nomes = new Set(g.arquivos.map((f) => f.caminho));
  return todos.some((o) => o.tipo !== "nome" && o.arquivos.filter((f) => nomes.has(f.caminho)).length > 1);
}

export function tituloGrupo(g: DupGrupo, todos: DupGrupo[], liberado: number): string {
  if (g.tipo === "nome") {
    const parte = algumIgual(g, todos) ? "parte igual" : "conteúdo diferente";
    return `Baixado de novo · ${g.arquivos.length} arquivos · ${parte} · libera ${gb(liberado)}`;
  }
  return `${g.arquivos.length} cópias de ${gb(g.bytes)} · libera ${gb(liberado)}`;
}

function liberaBytes(g: DupGrupo, lista: string[]): number {
  if (g.tipo === "nome") return g.arquivos.filter((f) => lista.includes(f.caminho)).reduce((t, f) => t + (f.bytes ?? 0), 0);
  return g.bytes * lista.length;
}

export function bulkAllowed(g: DupGrupo): boolean {
  return g.tipo !== "nome" && g.arquivos.length > 0 && g.arquivos.every((f) => BULK_EXTS.includes(extensao(f.caminho)));
}

function aparar(p: string): string {
  return p.replace(/[\\/]+$/, "");
}

async function raizesPadrao(): Promise<string[]> {
  const lidas = await Promise.allSettled([desktopDir(), documentDir(), downloadDir(), pictureDir()]);
  const pastas = lidas.flatMap((r) => (r.status === "fulfilled" ? [aparar(r.value)] : []));
  const discos = await api.raizesDups().catch(() => [] as string[]);
  return [...pastas, ...discos];
}

export function montar(painel: HTMLElement): Aba {
  const aviso = avisoFlutuante();
  const varrer = el("button", "btn", "Varrer");
  const estadoVarrer = el("small", "", "Nada é medido até você clicar em Varrer.");
  const caches = el("div", "lista");
  const topo = el("div", "lista");
  const wtLista = el("div", "lista");
  const wtAcoes = el("div", "acoes");
  const tarefas = el("div", "lista");
  const pagefile = el("details", "pagefile");
  const dupsRaizes = el("div", "lista");
  const dupsAcoes = el("div", "acoes");
  const dupsBarra = barraProgresso();
  const dupsProgresso = el("div", "slot-progresso");
  const varreduraBarra = barraProgresso();
  varreduraBarra.el.classList.add("card");
  varreduraBarra.el.hidden = true;
  const cachesRodando = el("div", "slot-progresso");
  const wtRodando = el("div", "slot-progresso");
  const quarentena = el("div", "quarentena");
  quarentena.hidden = true;
  const visao = visaoWt();
  const tarefasRodando = el("div", "slot-progresso");
  const dupsLista = el("div", "lista");
  const apagarTudo = el("button", "btn g", "Apagar todas as cópias extras");
  apagarTudo.hidden = true;
  wtAcoes.hidden = true;
  trocar(caches, el("div", "vazio", "Clique em Varrer para medir."));
  const wizQuando = el("small", "quando");
  const abrirWiz = el("button", "btn g", "Abrir no WizTree");
  abrirWiz.hidden = true;
  const wizSlot = el("div", "slot-progresso");

  const copiasSecao = el(
    "section",
    "card",
    el("div", "card-cab", el("h2", "", "Cópias de projetos"), visao.quando),
    el(
      "p",
      "sub",
      "Clones e worktrees achados neste PC. Só sai o que está limpo, enviado, parado há dias e sem nada local. O que sai fica 7 dias na quarentena antes de ser apagado.",
    ),
    visao.slot,
    wtLista,
    wtAcoes,
    wtRodando,
    quarentena,
  );
  copiasSecao.hidden = !ANALISE_COPIAS;

  painel.append(
    cabecalho("Disco", el("div", "cab-acoes", estadoVarrer, varrer)),
    el("p", "intro", "Veja o que ocupa espaço no C: e limpe o que não serve mais."),
    varreduraBarra.el,
    secao("Caches", "Arquivos temporários que os programas recriam sozinhos quando precisam. Limpar é seguro.", caches, cachesRodando),
    el(
      "section",
      "card",
      el("div", "card-cab", el("h2", "", "Maiores pastas do C:"), el("div", "cab-acoes", wizQuando, abrirWiz)),
      el("p", "sub", "As pastas que mais ocupam espaço, medidas pelo WizTree. Daqui nada é apagado, é só pra você saber."),
      wizSlot,
      topo,
    ),
    copiasSecao,
    secao("Limpezas pesadas", "Demoram mais. As com escudo pedem permissão de administrador.", tarefas, tarefasRodando, pagefile),
    secao(
      "Arquivos duplicados",
      "Procura arquivos iguais nas pastas marcadas. Você escolhe qual cópia fica; as outras vão pra Lixeira.",
      dupsRaizes,
      dupsAcoes,
      dupsProgresso,
      dupsLista,
      el("div", "acoes", apagarTudo),
    ),
    aviso,
  );

  let ativo = false;
  let varrendo = false;
  let tarefaRodando = false;
  let livreC: number | null = null;
  let fixarBloqueado = true;
  let timer: number | undefined;
  let emVoo = false;
  let geracao = 0;
  let status: DupsStatus | null = null;
  let apagando = false;
  const mantidos = new Set<string>();
  const botoesTarefa: HTMLButtonElement[] = [];
  const raizes = new Map<string, HTMLInputElement>();
  let raizesProntas = false;

  function sincronizarTarefas(): void {
    for (const b of botoesTarefa) b.disabled = tarefaRodando || (b === fixar && fixarBloqueado);
  }

  function textoTarefa(r: TarefaResultado): string {
    return r.precisa_reiniciar ? `${r.mensagem} Reinicie o Windows para concluir.` : r.mensagem;
  }

  function botaoTarefa(rotulo: string, nome: string, confirma: string, admin: boolean): HTMLButtonElement {
    const botao = el("button", "btn g", admin ? ESCUDO + rotulo : rotulo);
    const base = botao.textContent ?? rotulo;
    botoesTarefa.push(botao);
    confirmavel(botao, base, () => `${confirma} Confirmar?`.trim(), () => {
      if (tarefaRodando) return;
      tarefaRodando = true;
      sincronizarTarefas();
      botao.disabled = true;
      botao.textContent = "rodando…";
      aviso.textContent = "";
      const parar = rodando(tarefasRodando, `${rotulo}: rodando…`);
      void api
        .tarefa(nome)
        .then((r) => (aviso.textContent = textoTarefa(r)))
        .catch((e) => (aviso.textContent = erroTexto(e)))
        .finally(() => {
          parar();
          tarefaRodando = false;
          botao.textContent = base;
          sincronizarTarefas();
          void carregarAgora();
        });
    });
    return botao;
  }

  const compactar = botaoTarefa("Compactar discos do Docker/WSL", "compactar-vhdx", "Vai parar o Docker e o WSL.", true);
  const dism = botaoTarefa("Limpeza do Windows", "dism", "Pode levar até 25 min.", true);
  const fixar = botaoTarefa("Fixar 16–48 GB", "pagefile-fixo", "Precisa reiniciar o Windows.", true);
  const automatico = botaoTarefa("Voltar ao automático", "pagefile-auto", "Precisa reiniciar o Windows.", true);

  const docker = el("button", "btn g", "Limpar imagens do Docker");
  botoesTarefa.push(docker);
  confirmavel(docker, "Limpar imagens do Docker", () => "Remove imagens sem uso. Confirmar?", () => {
    if (tarefaRodando) return;
    tarefaRodando = true;
    sincronizarTarefas();
    docker.disabled = true;
    docker.textContent = "rodando…";
    const parar = rodando(tarefasRodando, "Limpando imagens do Docker: rodando…");
    void api
      .dockerPrune()
      .then((t) => (aviso.textContent = t))
      .catch((e) => (aviso.textContent = erroTexto(e)))
      .finally(() => {
        parar();
        tarefaRodando = false;
        docker.textContent = "Limpar imagens do Docker";
        sincronizarTarefas();
      });
  });

  const linhaTarefa = (titulo: string, detalhe: string, botao: HTMLElement) =>
    el("div", "row", el("span", "", el("div", "nome", titulo), el("small", "", detalhe)), botao);

  trocar(
    tarefas,
    linhaTarefa("Compactar discos virtuais", "Encolhe os discos do Docker e do WSL, que crescem e não diminuem sozinhos.", compactar),
    linhaTarefa("Limpeza do Windows", "Remove sobras de atualizações antigas do Windows (DISM).", dism),
    linhaTarefa("Imagens do Docker", "Apaga imagens do Docker que nenhum projeto usa.", docker),
  );

  const motivoPagefile = el("small", "");
  pagefile.append(
    el("summary", "", "Memória extra no disco (pagefile)"),
    el("div", "row", el("span", "", el("div", "nome", "Fixar o tamanho"), motivoPagefile), fixar),
    el("div", "row", el("span", "", el("div", "nome", "Deixar o Windows decidir"), el("small", "", "Desfaz o tamanho fixo.")), automatico),
  );

  function atualizarPagefile(): void {
    const sem = livreC === null;
    const pouco = livreC !== null && livreC < MIN_LIVRE_PAGEFILE;
    fixarBloqueado = sem || pouco;
    motivoPagefile.textContent = sem
      ? "Sem leitura do espaço livre no C:."
      : pouco
        ? `Libere espaço primeiro: ${gb(livreC!)} livres, precisa de pelo menos 20 GB.`
        : "Impede o Windows de diminuir o limite de memória. Precisa reiniciar.";
    sincronizarTarefas();
  }

  async function carregarAgora(): Promise<void> {
    try {
      const a = await api.agora();
      livreC = a.atual ? a.atual.c_free_bytes : null;
      if (a.teto_encolheu_24h) pagefile.open = true;
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    atualizarPagefile();
  }

  function linhaCache(c: CacheInfo): HTMLElement {
    const rotuloBotao = c.modo === "Lixeira" ? "Esvaziar" : "Limpar";
    const botao = el("button", "btn g", rotuloBotao);
    confirmavel(botao, rotuloBotao, () => `Confirmar? (${gb(c.bytes)})`, () => {
      botao.disabled = true;
      botao.textContent = "limpando…";
      const parar = rodando(cachesRodando, `Limpando ${c.rotulo}: rodando…`);
      void api
        .limparCache(c.caminho)
        .then((r) => {
          const falhas = r.falhas > 0 ? `, ${r.falhas} falhas` : "";
          aviso.textContent = `${c.rotulo}: ${gb(r.bytes)} liberados${falhas}.`;
        })
        .catch((e) => (aviso.textContent = erroTexto(e)))
        .finally(() => {
          parar();
          void carregarCaches();
        });
    });
    const detalhe = c.caminho ? el("small", "", c.caminho) : null;
    return el("div", "row", el("span", "", el("div", "nome", c.rotulo), detalhe), el("span", "dir", el("span", "tamanho", gb(c.bytes)), botao));
  }

  async function carregarCaches(): Promise<void> {
    try {
      const lista = await api.espacoCaches();
      trocar(caches, ...(lista.length ? lista.map(linhaCache) : [el("div", "vazio", "Nenhum cache encontrado.")]));
    } catch (e) {
      trocar(caches, el("div", "vazio", erroTexto(e)));
    }
  }

  let situacaoWiz: SituacaoWiz | null = null;
  let motivoWiz: string | null = null;
  let estadoWiz: WizEstado | null = null;
  let pararWiz: (() => void) | null = null;
  let timerWiz: number | undefined;

  function linhaTopo([p, b]: [string, number]): HTMLElement {
    const abrir = el("button", "link", "abrir");
    abrir.addEventListener("click", () => void api.wizAbrir(p).catch((e) => (aviso.textContent = erroTexto(e))));
    return el("div", "row", el("span", "caminho", p), el("span", "dir", el("span", "tamanho", gb(b)), abrir));
  }

  function desenharTopo(): void {
    abrirWiz.hidden = situacaoWiz === "ausente" || situacaoWiz === null;
    wizQuando.textContent = situacaoWiz === "pronto" && !estadoWiz?.rodando ? medidoHa(estadoWiz?.medido_em ?? null, Date.now()) : "";
    if (estadoWiz?.rodando) {
      pararWiz ??= rodando(wizSlot, "Lendo o disco com o WizTree…");
    } else if (pararWiz) {
      pararWiz();
      pararWiz = null;
      trocar(wizSlot);
    }
    if (situacaoWiz === null) {
      trocar(topo, el("div", "vazio", "Procurando o WizTree…"));
      return;
    }
    if (situacaoWiz === "ausente") {
      const baixar = el("button", "btn g", "Baixar o WizTree");
      baixar.addEventListener("click", () => void api.wizSite().catch((e) => (aviso.textContent = erroTexto(e))));
      trocar(topo, el("div", "row", el("span", "", el("div", "nome", "Instale o WizTree pra medir o disco em segundos"), el("small", "", "É grátis pra uso pessoal. Depois de instalar, volte aqui.")), baixar));
      return;
    }
    if (situacaoWiz === "desativado") {
      const ativar = el("button", "btn", ESCUDO + "Ativar");
      ativar.addEventListener("click", () => void ativarWiz(ativar));
      const explica = motivoWiz
        ? `A tarefa do WizTree não confere (${motivoWiz}). Ative de novo para refazer.`
        : "Pede permissão de administrador uma vez. Depois o Cleaner lê o disco em segundos, sem perguntar de novo.";
      trocar(topo, el("div", "row", el("span", "", el("div", "nome", "Ativar leitura rápida"), el("small", "", explica)), ativar));
      return;
    }
    const itens = estadoWiz?.top ?? [];
    const erro = estadoWiz?.erro;
    if (itens.length === 0) {
      trocar(topo, el("div", "vazio", erro ?? (estadoWiz?.rodando ? "Lendo…" : "Clique em Varrer para medir.")));
      return;
    }
    trocar(topo, erro && el("div", "aviso", erro), ...itens.map(linhaTopo));
  }

  async function ativarWiz(botao: HTMLButtonElement): Promise<void> {
    botao.disabled = true;
    try {
      const r = await api.tarefa("ativar-wiztree");
      aviso.textContent = r.mensagem;
      await lerSituacaoWiz();
      desenharTopo();
      if (situacaoWiz === "pronto") {
        await lerDisco();
        if (ANALISE_COPIAS) void atualizarWt().catch((e) => (aviso.textContent = erroTexto(e)));
      }
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    botao.disabled = false;
  }

  async function lerEstadoWiz(): Promise<void> {
    try {
      estadoWiz = await api.wizEstado();
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    desenharTopo();
  }

  async function lerSituacaoWiz(): Promise<void> {
    const s = await api.wizSituacao();
    situacaoWiz = s.situacao;
    motivoWiz = s.motivo;
  }

  async function carregarWiz(): Promise<void> {
    try {
      await lerSituacaoWiz();
    } catch (e) {
      aviso.textContent = erroTexto(e);
      situacaoWiz = "ausente";
      motivoWiz = null;
    }
    await lerEstadoWiz();
    if (estadoWiz?.rodando) vigiarWiz();
  }

  function vigiarWiz(): void {
    if (timerWiz !== undefined) return;
    timerWiz = window.setInterval(() => {
      void lerEstadoWiz().then(() => {
        if (!estadoWiz?.rodando && timerWiz !== undefined) {
          window.clearInterval(timerWiz);
          timerWiz = undefined;
        }
      });
    }, WIZ_MS);
  }

  function esperarWiz(): Promise<void> {
    return new Promise((resolver) => {
      const passo = () => {
        void lerEstadoWiz().then(() => {
          if (estadoWiz?.rodando) window.setTimeout(passo, WIZ_MS);
          else resolver();
        });
      };
      passo();
    });
  }

  async function lerDisco(): Promise<void> {
    if (situacaoWiz !== "pronto") return;
    try {
      await api.wizIniciar();
    } catch (e) {
      aviso.textContent = erroTexto(e);
      return;
    }
    await esperarWiz();
  }

  abrirWiz.addEventListener("click", () => void api.wizAbrir(RAIZ_WIZ).catch((e) => (aviso.textContent = erroTexto(e))));

  const marcadasWt = new Set<string>();
  let estadoWt: WtEstado | null = null;
  let assinaturaAtual = "";
  let armadosWt = 0;
  let removendoWt = false;
  let cancelarWt: (() => void) | null = null;

  const armarWt = (armado: boolean) => {
    armadosWt = Math.max(0, armadosWt + (armado ? 1 : -1));
    if (!armado) desenharWt(true);
  };

  const esvaziarQuarentena = el("button", "link", "esvaziar");
  const textoQuarentena = el("span", "");
  confirmavel(esvaziarQuarentena, "esvaziar", () => "apagar de vez?", () => void esvaziar());
  quarentena.append(textoQuarentena, " · ", esvaziarQuarentena);

  function desenharQuarentena(q: QuarentenaEstado): void {
    quarentena.hidden = q.itens === 0;
    textoQuarentena.textContent = `Na quarentena: ${gb(q.bytes)}`;
  }

  async function lerQuarentena(): Promise<void> {
    try {
      desenharQuarentena(await api.quarentenaEstado());
    } catch (e) {
      console.error(e);
    }
  }

  async function esvaziar(): Promise<void> {
    esvaziarQuarentena.disabled = true;
    try {
      aviso.textContent = await api.quarentenaEsvaziar();
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    esvaziarQuarentena.disabled = false;
    await lerQuarentena();
  }

  async function removerPastas(caminhos: string[]): Promise<void> {
    if (caminhos.length === 0 || removendoWt) return;
    removendoWt = true;
    desenharWt(true);
    const parar = rodando(wtRodando, "Movendo para a quarentena…");
    try {
      const r = await removerWt(caminhos);
      aviso.replaceChildren(...r.map((t) => el("div", "", t)));
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    parar();
    removendoWt = false;
    marcadasWt.clear();
    desenharWt(true);
    await lerQuarentena();
  }

  function linhaWt(p: WtLinha, agora: number): HTMLElement {
    if (!p.removivel) return el("div", "row", textoCopia(p, agora), tamanhoWt(p.bytes));
    const caixa = el("input");
    caixa.type = "checkbox";
    caixa.checked = marcadasWt.has(p.caminho);
    caixa.disabled = removendoWt;
    caixa.addEventListener("change", () => {
      if (caixa.checked) marcadasWt.add(p.caminho);
      else marcadasWt.delete(p.caminho);
      desenharWt(true);
    });
    const botao = el("button", "btn g", "Remover");
    botao.disabled = removendoWt;
    confirmavel(botao, "Remover", () => (p.bytes === null ? "Confirmar?" : `Confirmar? (${gb(p.bytes)})`), () => void removerPastas([p.caminho]), armarWt);
    return el("div", "row", el("span", "esq", caixa, textoCopia(p, agora)), el("span", "dir", tamanhoWt(p.bytes), botao));
  }

  const removerSel = el("button", "btn g", "Remover selecionadas");
  confirmavel(
    removerSel,
    "Remover selecionadas",
    () => `Confirmar? (${marcadasWt.size} pastas)`,
    () => void removerPastas([...marcadasWt]),
    armarWt,
  );
  trocar(wtAcoes, removerSel);

  function desenharWt(forcar = false): void {
    const e = estadoWt;
    const itens = e?.itens ?? [];
    const vivos = new Set(itens.filter((p) => p.removivel).map((p) => p.caminho));
    for (const c of [...marcadasWt]) if (!vivos.has(c)) marcadasWt.delete(c);
    removerSel.disabled = removendoWt || marcadasWt.size === 0;
    wtAcoes.hidden = vivos.size === 0;
    if (armadosWt > 0) return;
    const nova = e ? assinaturaWt(e) : "";
    if (!forcar && nova === assinaturaAtual) return;
    assinaturaAtual = nova;
    const agora = Date.now();
    const partes = gruposCopias(itens).flatMap((g) => [cabecalhoGrupo(g), ...g.itens.map((l) => linhaWt(l, agora))]);
    const vazio = e?.concluido_em || e?.rodando ? vazioWt(e) : "Ainda não conferido. Clique em Varrer.";
    trocar(wtLista, ...(partes.length ? partes : [el("div", "vazio", vazio)]));
  }

  function ouvirWt(e: WtEstado): void {
    estadoWt = e;
    visao.mostrar(e);
    if (varrendo && etapaVarredura === 3) {
      const l = lerVarreduraWt(e);
      varreduraBarra.definir(l.pct, l.titulo, l.detalhe);
    }
    desenharWt();
  }

  async function carregarWtLista(): Promise<void> {
    try {
      const g = await atualizarWt();
      await esperarWt(g, (e) => e.fase !== "classificando");
    } catch (e) {
      wtAcoes.hidden = true;
      trocar(wtLista, el("div", "vazio", erroTexto(e)));
    }
  }

  let etapaVarredura = 0;
  let timerVarredura: number | undefined;
  let lendoVarredura = false;

  function desenharVarredura(s: VarreduraStatus | null): void {
    const l = lerVarredura(etapaVarredura, s);
    varreduraBarra.definir(l.pct, l.titulo, l.detalhe);
  }

  async function tickVarredura(): Promise<void> {
    if (lendoVarredura || !varrendo || etapaVarredura !== 1) return;
    lendoVarredura = true;
    try {
      const s = await api.varreduraStatus();
      if (varrendo) desenharVarredura(s);
    } catch (e) {
      console.error(e);
    } finally {
      lendoVarredura = false;
    }
  }

  function sincronizarVarredura(): void {
    if (timerVarredura !== undefined) window.clearInterval(timerVarredura);
    timerVarredura = undefined;
    if (!varrendo || !ativo || document.visibilityState !== "visible") return;
    void tickVarredura();
    timerVarredura = window.setInterval(() => void tickVarredura(), VARREDURA_MS);
  }

  async function etapa(n: number, passo: () => Promise<void>): Promise<void> {
    etapaVarredura = n;
    if (n === 3 && estadoWt?.rodando) {
      const l = lerVarreduraWt(estadoWt);
      varreduraBarra.definir(l.pct, l.titulo, l.detalhe);
    } else if (n === 2) {
      const pronto = situacaoWiz === "pronto";
      varreduraBarra.definir(null, `${pronto ? "Lendo o disco com o WizTree" : "Sem WizTree, pulando o disco"}… 2 de ${ETAPAS_VARREDURA.length}`, "");
    } else desenharVarredura(null);
    await passo();
  }

  varrer.addEventListener("click", () => {
    if (varrendo) return;
    varrendo = true;
    varrer.disabled = true;
    estadoVarrer.textContent = "Varrendo…";
    trocar(caches, el("div", "vazio", "Esperando a vez…"));
    varreduraBarra.el.hidden = false;
    sincronizarVarredura();
    void (async () => {
      await etapa(1, carregarCaches);
      await etapa(2, lerDisco);
      if (ANALISE_COPIAS) await etapa(3, carregarWtLista);
    })().finally(() => {
      varrendo = false;
      etapaVarredura = 0;
      sincronizarVarredura();
      varreduraBarra.el.hidden = true;
      varrer.disabled = false;
      estadoVarrer.textContent = "Varredura concluída.";
    });
  });

  function adicionarRaiz(caminho: string, marcada: boolean): void {
    if (raizes.has(caminho)) return;
    const caixa = el("input");
    caixa.type = "checkbox";
    caixa.checked = marcada;
    raizes.set(caminho, caixa);
    dupsRaizes.append(el("label", "row", el("span", "esq", caixa, el("span", "", caminho))));
  }

  const novaRaiz = el("input");
  novaRaiz.type = "text";
  novaRaiz.placeholder = "Outra pasta, ex.: D:\\Fotos";
  novaRaiz.className = "texto";
  const addRaiz = el("button", "btn g", "Adicionar");
  addRaiz.addEventListener("click", () => {
    const v = novaRaiz.value.trim();
    if (!v) return;
    adicionarRaiz(v, true);
    novaRaiz.value = "";
  });
  const procurar = el("button", "btn", "Procurar duplicados");
  const cancelar = el("button", "btn red", "Cancelar");
  cancelar.hidden = true;
  trocar(dupsAcoes, novaRaiz, addRaiz, procurar, cancelar);

  function extras(g: DupGrupo): string[] {
    const fixo = g.arquivos.find((f) => mantidos.has(f.caminho));
    const manter = fixo ? fixo.caminho : g.arquivos[g.manter]?.caminho;
    return g.arquivos.filter((f) => f.caminho !== manter).map((f) => f.caminho);
  }

  async function apagar(caminhos: string[]): Promise<void> {
    if (caminhos.length === 0 || apagando) return;
    apagando = true;
    desenharGrupos();
    try {
      aviso.textContent = await api.dupsApagar(caminhos);
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    apagando = false;
    try {
      status = await api.dupsStatus();
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    desenharGrupos();
  }

  function linhaGrupo(g: DupGrupo, indice: number): HTMLElement {
    const lista = extras(g);
    const arquivos = g.arquivos.map((f) => {
      const radio = el("input");
      radio.type = "radio";
      radio.name = `dup-${indice}`;
      radio.checked = !lista.includes(f.caminho);
      radio.disabled = apagando;
      radio.addEventListener("change", () => {
        for (const o of g.arquivos) mantidos.delete(o.caminho);
        mantidos.add(f.caminho);
        desenharGrupos();
      });
      const data = new Date(f.modificado).toLocaleDateString("pt-BR");
      const tamanho = g.tipo === "nome" ? ` · ${gb(f.bytes ?? 0)}` : "";
      return el("label", "row", el("span", "esq", radio, el("span", "", el("div", "", f.caminho), el("small", "", `alterado em ${data}${tamanho}`))));
    });
    const botao = el("button", "btn g", "Mandar extras pra Lixeira");
    botao.disabled = apagando;
    confirmavel(botao, "Mandar extras pra Lixeira", () => `Confirmar? (${lista.length} arquivos)`, () => void apagar(lista));
    const total = el("small", "", tituloGrupo(g, status?.grupos ?? [], liberaBytes(g, lista)));
    return el("div", "grupo", el("div", "row", total, botao), ...arquivos);
  }

  function desenharGrupos(): void {
    const grupos = status?.grupos ?? [];
    if (!status || status.rodando) {
      trocar(dupsLista);
      apagarTudo.hidden = true;
      return;
    }
    if (grupos.length === 0) {
      trocar(dupsLista, el("div", "vazio", "Nenhum duplicado encontrado."));
      apagarTudo.hidden = true;
      return;
    }
    const visiveis = grupos.slice(0, MAX_GRUPOS);
    const resto = grupos.length - visiveis.length;
    trocar(dupsLista, ...visiveis.map(linhaGrupo), resto > 0 && el("div", "vazio", `Mais ${resto} grupos não mostrados.`));
    const elegiveis = grupos.filter(bulkAllowed);
    apagarTudo.hidden = elegiveis.length === 0;
    apagarTudo.disabled = apagando;
  }

  confirmavel(
    apagarTudo,
    "Apagar todas as cópias extras",
    () => `Confirmar? (${(status?.grupos ?? []).filter(bulkAllowed).flatMap(extras).length} arquivos)`,
    () => void apagar((status?.grupos ?? []).filter(bulkAllowed).flatMap(extras)),
  );

  function pararPoll(): void {
    if (timer !== undefined) window.clearInterval(timer);
    timer = undefined;
  }

  function sincronizarDups(): void {
    procurar.disabled = status?.rodando === true;
    cancelar.hidden = status?.rodando !== true;
    if (status?.rodando) {
      const l = lerDups(status);
      dupsBarra.definir(l.pct, l.titulo, l.detalhe);
      if (dupsBarra.el.parentElement !== dupsProgresso) trocar(dupsProgresso, dupsBarra.el);
    } else if (status) {
      trocar(dupsProgresso);
    }
    desenharGrupos();
  }

  async function tick(): Promise<void> {
    if (emVoo) return;
    emVoo = true;
    const minha = geracao;
    try {
      const novo = await api.dupsStatus();
      if (minha !== geracao) return;
      status = novo;
      if (!status.rodando) pararPoll();
    } catch (e) {
      if (minha !== geracao) return;
      aviso.textContent = erroTexto(e);
      pararPoll();
    } finally {
      emVoo = false;
    }
    sincronizarDups();
  }

  function sincronizarPoll(): void {
    pararPoll();
    if (!ativo || document.visibilityState !== "visible") return;
    void tick();
    if (status?.rodando !== false) timer = window.setInterval(() => void tick(), POLL_MS);
  }

  procurar.addEventListener("click", () => {
    const escolhidas = [...raizes].filter(([, c]) => c.checked).map(([p]) => p);
    if (escolhidas.length === 0) {
      aviso.textContent = "Marque pelo menos uma pasta.";
      return;
    }
    aviso.textContent = "";
    mantidos.clear();
    procurar.disabled = true;
    api
      .dupsIniciar(escolhidas)
      .then(() => {
        geracao++;
        emVoo = false;
        status = { rodando: true, arquivos_lidos: 0, fase: 0, feitos: 0, total: 0, grupos: [] };
        sincronizarDups();
        sincronizarPoll();
      })
      .catch((e) => {
        aviso.textContent = erroTexto(e);
        procurar.disabled = false;
      });
  });

  cancelar.addEventListener("click", () => {
    cancelar.disabled = true;
    void api
      .dupsCancelar()
      .catch((e) => (aviso.textContent = erroTexto(e)))
      .finally(() => {
        cancelar.disabled = false;
      });
  });

  async function prepararRaizes(): Promise<void> {
    if (raizesProntas) return;
    raizesProntas = true;
    for (const p of await raizesPadrao()) adicionarRaiz(p, true);
  }

  document.addEventListener("visibilitychange", () => {
    if (ativo) sincronizarPoll();
    sincronizarVarredura();
  });

  return {
    mostrar() {
      ativo = true;
      void prepararRaizes();
      void carregarAgora();
      void carregarWiz();
      if (ANALISE_COPIAS) void lerQuarentena();
      sincronizarPoll();
      sincronizarVarredura();
      visao.ligar();
      cancelarWt ??= assinarWt(ouvirWt);
    },
    esconder() {
      ativo = false;
      pararPoll();
      sincronizarVarredura();
      visao.desligar();
      if (timerWiz !== undefined) window.clearInterval(timerWiz);
      timerWiz = undefined;
      cancelarWt?.();
      cancelarWt = null;
    },
  };
}
