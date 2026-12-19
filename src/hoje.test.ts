import { describe, expect, it } from "vitest";
import type { Historico } from "./api";
import { feitoHoje } from "./hoje";

const h = (ts: Date, bytes: number, automatico: boolean): Historico => ({
  ts: ts.toISOString(),
  acao: "fechou",
  alvo: "x",
  liberado_bytes: bytes,
  automatico,
});

describe("feitoHoje", () => {
  const agora = new Date(2026, 11, 18, 22, 0, 0);
  const cedo = new Date(2026, 11, 18, 0, 5, 0);
  const ontem = new Date(2026, 11, 17, 23, 59, 0);
  const itens = [h(cedo, 100, true), h(agora, 50, true), h(agora, 999, false), h(ontem, 7, true)];

  it("só automáticos de hoje", () => {
    expect(feitoHoje(itens, agora, true)).toEqual({ acoes: 2, bytes: 150 });
  });
  it("todos de hoje", () => {
    expect(feitoHoje(itens, agora, false)).toEqual({ acoes: 3, bytes: 1149 });
  });
  it("ignora datas inválidas", () => {
    expect(feitoHoje([{ ...itens[0], ts: "lixo" }], agora, true)).toEqual({ acoes: 0, bytes: 0 });
  });
});
