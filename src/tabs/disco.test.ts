import { describe, expect, it } from "vitest";
import type { DupGrupo } from "../api";
import { bulkAllowed, tituloGrupo } from "./disco";

const grupo = (...caminhos: string[]): DupGrupo => ({
  bytes: 1,
  manter: 0,
  arquivos: caminhos.map((caminho) => ({ caminho, modificado: "2026-01-01T00:00:00Z" })),
});

describe("bulkAllowed", () => {
  it("true quando todos têm extensão de lote", () => {
    expect(bulkAllowed(grupo("C:\\m\\a.JAR", "C:\\n\\b.mca", "D:\\c.class"))).toBe(true);
  });
  it("false se algum arquivo é pessoal ou sem extensão", () => {
    expect(bulkAllowed(grupo("C:\\m\\a.jar", "C:\\fotos\\b.png"))).toBe(false);
    expect(bulkAllowed(grupo("C:\\m\\a.jar", "C:\\m\\semext"))).toBe(false);
  });
  it("false para extensões fora de .jar/.mca/.class", () => {
    for (const ext of ["bin", "dll", "pak", "cache"]) {
      expect(bulkAllowed(grupo(`C:\\m\\a.${ext}`, `C:\\n\\b.${ext}`))).toBe(false);
    }
  });
  it("false para grupo vazio", () => {
    expect(bulkAllowed(grupo())).toBe(false);
  });
});

describe("grupos por nome", () => {
  const nome = (...caminhos: string[]): DupGrupo => ({ ...grupo(...caminhos), tipo: "nome" });
  it("bulkAllowed é false mesmo com extensão de lote", () => {
    expect(bulkAllowed(nome("C:/m/a.jar", "C:/m/a (1).jar"))).toBe(false);
  });
  it("título com conteúdo diferente", () => {
    const g = nome("C:/d/a.pdf", "C:/d/a (1).pdf");
    expect(tituloGrupo(g, [g], 0)).toBe("Baixado de novo · 2 arquivos · conteúdo diferente · libera 0 MB");
  });
  it("título com parte igual quando há grupo de conteúdo com dois deles", () => {
    const g = nome("C:/d/a.pdf", "C:/d/a (1).pdf", "C:/d/a (2).pdf");
    const c = grupo("C:/d/a.pdf", "C:/d/a (1).pdf");
    expect(tituloGrupo(g, [c, g], 0)).toContain("parte igual");
  });
});
