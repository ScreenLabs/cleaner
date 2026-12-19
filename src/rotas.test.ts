import { describe, expect, it } from "vitest";
import { ehCartao, normalizarAba } from "./rotas";

describe("normalizarAba", () => {
  it("mapeia os nomes antigos", () => {
    expect(normalizarAba("mortos")).toBe("parados");
    expect(normalizarAba("espaco")).toBe("disco");
    expect(normalizarAba("regras")).toBe("ajustes");
    expect(normalizarAba("agora")).toBe("agora");
    expect(normalizarAba("historico")).toBe("historico");
  });
  it("aceita os novos e recusa o resto", () => {
    expect(normalizarAba("parados")).toBe("parados");
    expect(normalizarAba("xyz")).toBeNull();
    expect(normalizarAba(null)).toBeNull();
  });
});

describe("ehCartao", () => {
  it("lê o parâmetro v", () => {
    expect(ehCartao("?v=cartao")).toBe(true);
    expect(ehCartao("")).toBe(false);
    expect(ehCartao("?v=outro")).toBe(false);
  });
});
