import { describe, expect, it } from "vitest";
import type { Metricas } from "./api";
import { LIMITES_PADRAO, fraseDisco, fraseMemoria, nivelDisco, nivelMemoria, statusGeral } from "./status";

const GIB = 2 ** 30;

const metricas = (pct: number, livreGb: number): Metricas => ({
  ts: "2026-12-18T12:00:00Z",
  commit_bytes: pct * GIB,
  commit_limit_bytes: 100 * GIB,
  phys_total_bytes: 64 * GIB,
  phys_avail_bytes: 8 * GIB,
  pagefile_bytes: 0,
  page_reads_per_sec: 0,
  c_free_bytes: livreGb * GIB,
  c_total_bytes: 953 * GIB,
  nonpaged_pool_bytes: 0,
});

describe("statusGeral", () => {
  it("tudo certo com folga", () => {
    expect(statusGeral(metricas(50, 300), LIMITES_PADRAO)).toEqual({ nivel: "ok", texto: "Tudo certo" });
  });
  it("memória apertada a 10 pontos do gatilho", () => {
    expect(statusGeral(metricas(80, 300), LIMITES_PADRAO).texto).toBe("Memória apertada");
    expect(statusGeral(metricas(79.9, 300), LIMITES_PADRAO).texto).toBe("Tudo certo");
  });
  it("memória no limite no gatilho, mesmo com disco cheio", () => {
    expect(statusGeral(metricas(90, 5), LIMITES_PADRAO)).toEqual({ nivel: "perigo", texto: "Memória no limite" });
  });
  it("disco quase cheio vence memória apertada", () => {
    expect(statusGeral(metricas(85, 19), LIMITES_PADRAO).texto).toBe("Disco quase cheio");
  });
  it("respeita limites salvos", () => {
    const l = { commit_trigger_pct: 70, disk_trigger_gb: 100 };
    expect(statusGeral(metricas(70, 300), l).texto).toBe("Memória no limite");
    expect(statusGeral(metricas(10, 99), l).texto).toBe("Disco quase cheio");
  });
  it("sem métricas", () => {
    expect(statusGeral(null, LIMITES_PADRAO).nivel).toBe("sem");
  });
});

describe("níveis e frases", () => {
  it("nivelMemoria", () => {
    expect(nivelMemoria(95, LIMITES_PADRAO)).toBe("perigo");
    expect(nivelMemoria(85, LIMITES_PADRAO)).toBe("atencao");
    expect(nivelMemoria(20, LIMITES_PADRAO)).toBe("ok");
  });
  it("nivelDisco usa o dobro do gatilho como atenção", () => {
    expect(nivelDisco(10 * GIB, LIMITES_PADRAO)).toBe("perigo");
    expect(nivelDisco(39 * GIB, LIMITES_PADRAO)).toBe("atencao");
    expect(nivelDisco(40 * GIB, LIMITES_PADRAO)).toBe("ok");
  });
  it("frases citam o limite configurado", () => {
    expect(fraseMemoria(85, LIMITES_PADRAO)).toContain("90%");
    expect(fraseDisco(5 * GIB, LIMITES_PADRAO)).toContain("20 GB");
    expect(fraseDisco(500 * GIB, LIMITES_PADRAO)).toBe("Sobra bastante espaço.");
  });
});
