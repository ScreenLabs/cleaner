import { describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("./api", () => ({ api: { wtEstado: invoke, wtIniciar: invoke, wtRemover: invoke } }));

describe("análise de cópias desligada", () => {
  it("não chama o backend de cópias", async () => {
    const { ANALISE_COPIAS } = await import("./recursos");
    const { assinarWt, atualizarWt, removerWt } = await import("./wt");
    if (ANALISE_COPIAS) return;
    const ouvinte = vi.fn();
    assinarWt(ouvinte)();
    await expect(atualizarWt()).rejects.toThrow("indisponível nesta versão");
    expect(await removerWt(["C:\\p"])).toEqual(["indisponível nesta versão"]);
    expect(ouvinte).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  });
});
