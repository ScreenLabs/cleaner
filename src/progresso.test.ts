import { describe, expect, it } from "vitest";
import type { DupsStatus, WtEstado, WtLinha } from "./api";
import { ANALISE_COPIAS } from "./recursos";
import { ETAPAS_VARREDURA, assinaturaWt, atualizadoHa, commitHa, contagem, decorrido, gruposCopias, lerDups, lerVarredura, lerVarreduraWt, lerWt, medidoHa, pctDe, pctEtapas } from "./progresso";

const GIB = 2 ** 30;

describe("percentuais", () => {
  it("pctDe sem total é indeterminado", () => {
    expect(pctDe(3, 0)).toBeNull();
    expect(pctDe(1, 4)).toBe(25);
    expect(pctDe(9, 4)).toBe(100);
  });
  it("pctEtapas divide a barra entre as etapas", () => {
    expect(pctEtapas(1, 3, 0, 10)).toBe(0);
    expect(pctEtapas(2, 3, 5, 10)).toBeCloseTo(50);
    expect(pctEtapas(3, 3, 10, 10)).toBe(100);
    expect(pctEtapas(2, 3, 5, 0)).toBeNull();
    expect(pctEtapas(0, 3, 5, 10)).toBeNull();
  });
});

describe("textos", () => {
  it("contagem agrupa milhar", () => {
    expect(contagem(38214, "arquivo", "arquivos")).toBe("38.214 arquivos");
    expect(contagem(1, "arquivo", "arquivos")).toBe("1 arquivo");
  });
  it("decorrido", () => {
    expect(decorrido(12_400)).toBe("há 12 s");
    expect(decorrido(80_000)).toBe("há 1 min 20 s");
    expect(decorrido(120_000)).toBe("há 2 min");
    expect(decorrido(3_900_000)).toBe("há 1 h 5 min");
  });
  it("lerVarredura nomeia a etapa e ignora leitura de outra etapa", () => {
    const s = { etapa: 1, feitos: 3, total: 6, arquivos: 38214, bytes: 61 * GIB };
    expect(lerVarredura(1, s)).toEqual({
      titulo: `Medindo caches… 1 de ${ETAPAS_VARREDURA.length}`,
      detalhe: "38.214 arquivos olhados · 61,0 GB medidos",
      pct: expect.closeTo(50 / ETAPAS_VARREDURA.length, 1),
    });
    expect(lerVarredura(2, s).pct).toBeNull();
    expect(lerVarredura(1, null).titulo).toBe(`Medindo caches… 1 de ${ETAPAS_VARREDURA.length}`);
    expect(ETAPAS_VARREDURA.length).toBe(ANALISE_COPIAS ? 3 : 2);
  });
  it("lerDups por fase", () => {
    const base: DupsStatus = { rodando: true, arquivos_lidos: 1200, fase: 1, feitos: 0, total: 0, grupos: [] };
    expect(lerDups(base)).toEqual({ titulo: "Listando arquivos…", detalhe: "1.200 arquivos lidos", pct: null });
    const hash = lerDups({ ...base, fase: 3, feitos: 40, total: 160 });
    expect(hash.titulo).toBe("Comparando o conteúdo… 40 de 160");
    expect(hash.pct).toBe(25);
  });
});

const wt = (parcial: Partial<WtEstado>): WtEstado => ({
  rodando: true,
  geracao: 1,
  fase: "classificando",
  total: 48,
  classificadas: 12,
  atual: "projeto-x",
  itens: [],
  concluido_em: null,
  medido_em: null,
  ...parcial,
});

const linha = (parcial: Partial<WtLinha>): WtLinha => ({
  caminho: "C:\\wt\\a",
  nome: "a",
  repo: "C:\\dev\\proj",
  repo_nome: "proj",
  tipo: "worktree",
  removivel: true,
  motivo: "m",
  ultimo_commit: null,
  bytes: null,
  ...parcial,
});

describe("cópias de projetos", () => {
  it("lerWt conta as cópias conferidas", () => {
    expect(lerWt(wt({}))).toEqual({ titulo: "Conferindo as cópias…", detalhe: "12 de 48 · projeto-x", pct: 25 });
    expect(lerWt(wt({ fase: "procurando", total: 0, classificadas: 0, atual: null }))).toEqual({
      titulo: "Procurando cópias de projetos…",
      detalhe: "",
      pct: null,
    });
    expect(lerWt(wt({ total: 0, classificadas: 0 }))?.pct).toBeNull();
    expect(lerWt(wt({ rodando: false, fase: "parado" }))).toBeNull();
  });
  it("lerVarreduraWt ocupa a última etapa da varredura", () => {
    expect(lerVarreduraWt(wt({ classificadas: 24 }))).toEqual({
      titulo: "Conferindo as cópias de projetos… 3 de 3",
      detalhe: "24 de 48 · projeto-x",
      pct: expect.closeTo(83.33, 1),
    });
    expect(lerVarreduraWt(wt({ fase: "procurando" })).pct).toBeNull();
  });
  it("atualizadoHa, medidoHa e commitHa", () => {
    const agora = Date.parse("2026-12-19T12:00:00Z");
    expect(atualizadoHa(null, agora)).toBe("ainda não conferido");
    expect(atualizadoHa("lixo", agora)).toBe("ainda não conferido");
    expect(atualizadoHa("2026-12-19T11:59:30Z", agora)).toBe("atualizado agora");
    expect(atualizadoHa("2026-12-19T11:48:00Z", agora)).toBe("atualizado há 12 min");
    expect(atualizadoHa("2026-12-19T09:00:00Z", agora)).toBe("atualizado há 3 h");
    expect(atualizadoHa("2026-12-18T11:00:00Z", agora)).toBe("atualizado há 1 dia");
    expect(atualizadoHa("2026-12-16T12:00:00Z", agora)).toBe("atualizado há 3 dias");
    expect(medidoHa(null, agora)).toBe("tamanhos ainda não medidos");
    expect(medidoHa("2026-12-19T11:55:00Z", agora)).toBe("tamanhos medidos há 5 min");
    expect(commitHa(null, agora)).toBe("sem commits");
    expect(commitHa(Date.parse("2026-12-09T12:00:00Z") / 1000, agora)).toBe("último commit há 10 dias");
  });
  it("assinaturaWt muda só quando linhas, tamanhos ou geração mudam", () => {
    const l = linha({});
    const base = assinaturaWt(wt({ itens: [l] }));
    expect(assinaturaWt(wt({ itens: [l], classificadas: 30, atual: "b" }))).toBe(base);
    expect(assinaturaWt(wt({ itens: [{ ...l, bytes: 10 }] }))).not.toBe(base);
    expect(assinaturaWt(wt({ itens: [{ ...l, removivel: false }] }))).not.toBe(base);
    expect(assinaturaWt(wt({ itens: [l], geracao: 2 }))).not.toBe(base);
  });
  it("gruposCopias junta por repositório e põe o que pode sair, velho e grande primeiro", () => {
    const itens = [
      linha({ caminho: "C:\\x\\fixo", repo: "C:\\dev\\outro", repo_nome: "outro", removivel: false, bytes: 900 }),
      linha({ caminho: "C:\\wt\\novo", ultimo_commit: 2000, bytes: 10 }),
      linha({ caminho: "C:\\wt\\velho", ultimo_commit: 1000, bytes: 5 }),
      linha({ caminho: "C:\\dev\\proj", tipo: "clone", removivel: false, ultimo_commit: 500, bytes: 50 }),
      linha({ caminho: "C:\\wt\\grande", ultimo_commit: 1000, bytes: 70 }),
    ];
    const g = gruposCopias(itens);
    expect(g.map((x) => [x.nome, x.itens.length, x.removiveis, x.bytes])).toEqual([
      ["proj", 4, 3, 85],
      ["outro", 1, 0, 0],
    ]);
    expect(g[0].itens.map((l) => l.caminho)).toEqual(["C:\\wt\\grande", "C:\\wt\\velho", "C:\\wt\\novo", "C:\\dev\\proj"]);
  });
});
