import { listen } from "@tauri-apps/api/event";
import { api, erroTexto, type EstadoAtualizacao, type Regras } from "../api";
import { cabecalho, el, secao, trocar, type Aba } from "../dom";
import { guardarLimites } from "../limites";
import { ANALISE_COPIAS } from "../recursos";

type Chave = keyof Regras;
type Tipo = "decimal" | "inteiro" | "bool";

interface Campo {
  chave: Chave;
  rotulo: string;
  ajuda: string;
  tipo: Tipo;
  unidade?: string;
}

interface Secao {
  titulo: string;
  ajuda: string;
  campos: Campo[];
}

const SECOES: Secao[] = [
  {
    titulo: "Avisos",
    ajuda: "Quando o Cleaner deve chamar sua atenção.",
    campos: [
      {
        chave: "commit_trigger_pct",
        rotulo: "Avisar quando a memória passar de",
        ajuda: "Chegando nesse ponto, o Cleaner avisa e tenta liberar memória sozinho.",
        tipo: "decimal",
        unidade: "%",
      },
      {
        chave: "disk_trigger_gb",
        rotulo: "Avisar quando o disco C: tiver menos de",
        ajuda: "Com pouco espaço livre o Windows fica lento e pode não conseguir atualizar.",
        tipo: "decimal",
        unidade: "GB",
      },
      {
        chave: "notify_cooldown_min",
        rotulo: "Esperar entre dois avisos iguais",
        ajuda: "Evita que o mesmo aviso apareça toda hora.",
        tipo: "inteiro",
        unidade: "min",
      },
      {
        chave: "commit_shrink_gb",
        rotulo: "Avisar se o limite de memória cair mais de",
        ajuda: "O Windows às vezes diminui a memória extra que usa do disco. Se cair muito em 24 h, você fica sabendo.",
        tipo: "decimal",
        unidade: "GB",
      },
    ],
  },
  {
    titulo: "O que o Cleaner pode fazer sozinho",
    ajuda: "Limpezas seguras que acontecem sem você clicar em nada.",
    campos: [
      {
        chave: "auto_gradle",
        rotulo: "Fechar daemons do Gradle parados",
        ajuda: "Programas de compilação que ficam abertos sem trabalhar depois que o build termina.",
        tipo: "bool",
      },
      {
        chave: "auto_kotlin",
        rotulo: "Fechar daemons do Kotlin parados",
        ajuda: "O mesmo caso do Gradle, para o compilador do Kotlin.",
        tipo: "bool",
      },
      {
        chave: "auto_git",
        rotulo: "Fechar processos do Git travados",
        ajuda: "Comandos do Git que ficaram presos e não vão terminar sozinhos.",
        tipo: "bool",
      },
      {
        chave: "auto_claude",
        rotulo: "Fechar sessões antigas do Claude",
        ajuda: "Sessões do Claude abertas há dias e sem uso.",
        tipo: "bool",
      },
      {
        chave: "auto_caches",
        rotulo: "Limpar caches conhecidos",
        ajuda: "Apaga arquivos temporários seguros quando o disco fica cheio.",
        tipo: "bool",
      },
      {
        chave: "freio_compilacao",
        rotulo: "Segurar compilações pesadas",
        ajuda: "Gradle, Kotlin e Rust rodam com prioridade menor e sem usar todos os núcleos. Assim a tela e o mouse não travam durante um build.",
        tipo: "bool",
      },
      {
        chave: "nucleos_livres",
        rotulo: "Núcleos sempre livres para o Windows",
        ajuda: "Quantos núcleos do processador as compilações deixam de usar. Mais núcleos livres deixam o PC mais leve e o build mais lento.",
        tipo: "inteiro",
        unidade: "núcleos",
      },
    ],
  },
  {
    titulo: "Quando um programa conta como parado",
    ajuda: "Quanto tempo esperar antes de considerar que um programa não está fazendo nada.",
    campos: [
      {
        chave: "git_min_age_min",
        rotulo: "Git conta como travado depois de",
        ajuda: "Um comando do Git rodando há mais tempo que isso é considerado travado.",
        tipo: "inteiro",
        unidade: "min",
      },
      {
        chave: "claude_min_age_days",
        rotulo: "Sessão do Claude conta como antiga depois de",
        ajuda: "Sessões abertas há mais tempo que isso podem ser fechadas.",
        tipo: "inteiro",
        unidade: "dias",
      },
      {
        chave: "idle_cpu_secs",
        rotulo: "Uso de processador que ainda conta como parado",
        ajuda: "Um programa que gastou menos que isso de processador entre duas olhadas está sem fazer nada.",
        tipo: "decimal",
        unidade: "s",
      },
      {
        chave: "daemon_idle_min",
        rotulo: "Daemon conta como parado depois de",
        ajuda: "Tempo sem trabalhar até um daemon do Gradle ou do Kotlin poder ser fechado.",
        tipo: "inteiro",
        unidade: "min",
      },
      {
        chave: "claude_idle_min",
        rotulo: "Sessão do Claude conta como parada depois de",
        ajuda: "Tempo sem trabalhar até uma sessão do Claude poder ser fechada.",
        tipo: "inteiro",
        unidade: "min",
      },
    ],
  },
  {
    titulo: "Por quanto tempo guardar arquivos",
    ajuda: "Arquivos mais velhos que isso são apagados na limpeza.",
    campos: [
      {
        chave: "temp_days",
        rotulo: "Apagar temporários do Windows mais velhos que",
        ajuda: "Arquivos da pasta Temp, que os programas deixam para trás.",
        tipo: "inteiro",
        unidade: "dias",
      },
      {
        chave: "gradle_tmp_days",
        rotulo: "Apagar temporários do Gradle mais velhos que",
        ajuda: "Sobras de builds antigos.",
        tipo: "inteiro",
        unidade: "dias",
      },
      {
        chave: "agent_logs_days",
        rotulo: "Apagar registros dos agentes mais velhos que",
        ajuda: "Logs que os agentes deixam no disco.",
        tipo: "inteiro",
        unidade: "dias",
      },
    ],
  },
];

const CAMPOS_PROJETOS: Campo[] = [
  {
    chave: "permitir_remover_clones",
    rotulo: "Permitir remover clones completos",
    ajuda: "Desligado, só saem worktrees ligados a um repositório que continua no PC. Ligue para poder tirar também clones inteiros.",
    tipo: "bool",
  },
  {
    chave: "copias_inatividade_dias",
    rotulo: "Só remover cópias paradas há mais de",
    ajuda: "Conta o último commit e a última mudança nos arquivos da pasta.",
    tipo: "inteiro",
    unidade: "dias",
  },
];

type ChaveLista = "full_caches" | "never_touch" | "pastas_projetos" | "ignorar_projetos";

const LISTAS: { chave: ChaveLista; rotulo: string; dica: string; grupo: "excecoes" | "projetos" }[] = [
  {
    chave: "full_caches",
    rotulo: "Pastas pra esvaziar por inteiro",
    dica: "Uma pasta por linha. Pode usar %VARIAVEL%, como %LOCALAPPDATA%\\npm-cache.",
    grupo: "excecoes",
  },
  {
    chave: "never_touch",
    rotulo: "Nunca mexer em",
    dica: "Um nome de programa ou pasta por linha. O Cleaner nunca fecha nem apaga nada daqui.",
    grupo: "excecoes",
  },
  {
    chave: "pastas_projetos",
    rotulo: "Pastas de projetos",
    dica: "Onde procurar clones e worktrees, uma pasta por linha. Com o WizTree ativo, o disco do sistema inteiro já é olhado.",
    grupo: "projetos",
  },
  {
    chave: "ignorar_projetos",
    rotulo: "Ignorar",
    dica: "Pastas que nunca aparecem em Cópias de projetos, uma por linha.",
    grupo: "projetos",
  },
];

export type Formulario = Record<string, string | boolean>;

const CAMPOS = [...SECOES.flatMap((s) => s.campos), ...CAMPOS_PROJETOS];

export function toForm(r: Regras): Formulario {
  const f: Formulario = {};
  for (const c of CAMPOS) {
    const v = r[c.chave];
    f[c.chave] = c.tipo === "bool" ? v === true : String(v).replace(".", ",");
  }
  for (const l of LISTAS) f[l.chave] = r[l.chave].join("\n");
  return f;
}

function numero(texto: string, inteiro: boolean): number | null {
  const t = texto.trim().replace(",", ".");
  if (!/^-?\d+(\.\d+)?$/.test(t)) return null;
  const n = Number(t);
  if (!Number.isFinite(n)) return null;
  if (inteiro && !Number.isInteger(n)) return null;
  return n;
}

export function fromForm(f: Formulario): { regras: Regras } | { erro: string } {
  const out: Record<string, number | boolean | string[]> = {};
  for (const c of CAMPOS) {
    const v = f[c.chave];
    if (c.tipo === "bool") {
      out[c.chave] = v === true;
      continue;
    }
    const n = typeof v === "string" ? numero(v, c.tipo === "inteiro") : null;
    if (n === null) {
      const esperado = c.tipo === "inteiro" ? "um número inteiro" : "um número";
      return { erro: `${c.rotulo}: informe ${esperado}.` };
    }
    out[c.chave] = n;
  }
  for (const l of LISTAS) {
    out[l.chave] = String(f[l.chave])
      .split("\n")
      .map((x) => x.trim())
      .filter((x) => x.length > 0);
  }
  return { regras: out as unknown as Regras };
}

export function textoAtualizacao(e: EstadoAtualizacao): string {
  if (e.instalando) return `Instalando a versão ${e.disponivel ?? ""}…`;
  if (e.disponivel) return `Versão ${e.disponivel} disponível`;
  return "Procura atualizações sozinho a cada 6 horas.";
}

export function montar(painel: HTMLElement): Aba {
  const corpo = el("div");
  const salvar = el("button", "btn", "Salvar ajustes");
  const aviso = el("span", "aviso");
  const versao = el("div", "nome", "Cleaner");
  const situacao = el("small");
  const atualizar = el("button", "link", "Atualizar");
  const procurar = el("button", "btn g", "Procurar atualização");
  const atualizacao = secao(
    "Atualização",
    null,
    el("div", "row", el("span", "", versao, situacao), el("span", "dir", procurar)),
  );
  painel.append(
    cabecalho("Ajustes", el("div", "cab-acoes", aviso, salvar)),
    el("p", "intro", "Como o Cleaner decide quando avisar e o que pode fazer sozinho."),
    atualizacao,
    corpo,
  );

  function desenharAtualizacao(e: EstadoAtualizacao): void {
    versao.textContent = `Cleaner ${e.atual}`;
    situacao.textContent = textoAtualizacao(e);
    atualizar.disabled = e.instalando;
    procurar.disabled = e.instalando;
    if (e.disponivel && !e.instalando) situacao.append(" · ", atualizar);
  }

  async function lerAtualizacao(): Promise<void> {
    try {
      desenharAtualizacao(await api.atualizacaoEstado());
    } catch (e) {
      situacao.textContent = erroTexto(e);
    }
  }

  procurar.addEventListener("click", async () => {
    procurar.disabled = true;
    try {
      const nova = await api.atualizacaoProcurar();
      if (!nova) aviso.textContent = "Você já tem a versão mais nova.";
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    procurar.disabled = false;
    await lerAtualizacao();
  });

  atualizar.addEventListener("click", async () => {
    atualizar.disabled = true;
    procurar.disabled = true;
    try {
      await api.atualizacaoInstalar();
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    await lerAtualizacao();
  });

  void listen<EstadoAtualizacao>("atualizacao", (e) => desenharAtualizacao(e.payload)).catch(() => {});

  const entradas = new Map<string, HTMLInputElement | HTMLTextAreaElement>();

  let base: Formulario = {};

  function ler(): Formulario {
    const f: Formulario = { ...base };
    for (const [k, e] of entradas) f[k] = e instanceof HTMLInputElement && e.type === "checkbox" ? e.checked : e.value;
    return f;
  }

  function campo(c: Campo, f: Formulario): HTMLElement {
    const texto = el("span", "", el("div", "nome", c.rotulo), el("small", "", c.ajuda));
    const input = el("input");
    entradas.set(c.chave, input);
    if (c.tipo === "bool") {
      input.type = "checkbox";
      input.className = "chave";
      input.checked = f[c.chave] === true;
      return el("label", "row campo", texto, input);
    }
    input.type = "text";
    input.inputMode = "decimal";
    input.className = "num";
    input.value = String(f[c.chave]);
    return el("label", "row campo", texto, el("span", "dir", input, el("small", "un", c.unidade)));
  }

  function desenhar(r: Regras): void {
    guardarLimites(r);
    entradas.clear();
    const f = toForm(r);
    base = f;
    const blocos: HTMLElement[] = SECOES.map((s) => secao(s.titulo, s.ajuda, ...s.campos.map((c) => campo(c, f))));
    const lista = (grupo: "excecoes" | "projetos") =>
      LISTAS.filter((l) => l.grupo === grupo).map((l) => {
        const area = el("textarea", "linhas");
        area.rows = 5;
        area.spellcheck = false;
        area.value = String(f[l.chave]);
        entradas.set(l.chave, area);
        return el("div", "lista-campo", el("div", "nome", l.rotulo), el("small", "", l.dica), area);
      });
    if (ANALISE_COPIAS) blocos.push(
      secao(
        "Cópias de projetos",
        "Onde o Cleaner procura clones e worktrees e quando eles podem sair. O que sai fica 7 dias na quarentena antes de ser apagado.",
        ...CAMPOS_PROJETOS.map((c) => campo(c, f)),
        ...lista("projetos"),
      ),
    );
    blocos.push(secao("Exceções", "Listas que mudam o que o Cleaner limpa.", ...lista("excecoes")));
    trocar(corpo, ...blocos);
  }

  async function carregar(): Promise<void> {
    try {
      const r = await api.regras();
      if (r.pastas_projetos.length === 0) r.pastas_projetos = await api.pastasProjetosPadrao().catch(() => []);
      desenhar(r);
    } catch (e) {
      trocar(corpo, el("div", "vazio", erroTexto(e)));
    }
  }

  salvar.addEventListener("click", async () => {
    const r = fromForm(ler());
    if ("erro" in r) {
      aviso.textContent = r.erro;
      return;
    }
    salvar.disabled = true;
    try {
      await api.salvarRegras(r.regras);
      desenhar(await api.regras());
      aviso.textContent = "Ajustes salvos. O Cleaner usa os novos valores na próxima checagem.";
    } catch (e) {
      aviso.textContent = erroTexto(e);
    }
    salvar.disabled = false;
  });

  return {
    mostrar() {
      aviso.textContent = "";
      void carregar();
      void lerAtualizacao();
    },
    esconder() {},
  };
}
