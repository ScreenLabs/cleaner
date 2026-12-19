import { describe, expect, it } from "vitest";
import type { Grupo, Morto } from "./api";
import { COR_RESTO, compor, paradosDe } from "./composicao";

const grupo = (label: string, bytes: number, tipo = "App", agente = false): Grupo => ({
  label,
  agente,
  kind: { tipo, nome: label },
  count: 1,
  private_bytes: bytes,
  pids: [1],
});

const morto = (rotulo: string, bytes: number): Morto => ({
  pid: 1,
  created: "2026-12-18T10:00:00Z",
  name: "java.exe",
  kind: { tipo: "GradleDaemon" },
  reason: "parado há 12 min",
  private_bytes: bytes,
  rotulo,
  agente: true,
});

describe("compor", () => {
  it("resto é o uso total menos a soma das fatias", () => {
    const c = compor([grupo("a", 30), grupo("b", 20)], [], 100);
    expect(c.fatias.map((f) => f.bytes)).toEqual([30, 20]);
    expect(c.resto).toBe(50);
    expect(c.total).toBe(100);
  });
  it("resto nunca fica negativo", () => {
    const c = compor([grupo("a", 80), grupo("b", 60)], [], 100);
    expect(c.resto).toBe(0);
    expect(c.total).toBe(140);
  });
  it("pega só os 5 maiores, ordena e ignora o sistema", () => {
    const gs = [1, 7, 3, 9, 5, 2, 8].map((b, i) => grupo(`g${i}`, b));
    gs.push(grupo("Sistema", 99, "System"));
    const c = compor(gs, [], 1000);
    expect(c.fatias.map((f) => f.bytes)).toEqual([9, 8, 7, 5, 3]);
    expect(c.fatias.every((f) => f.cor !== COR_RESTO)).toBe(true);
    expect(c.resto).toBe(1000 - 32);
  });
  it("conta parados e marca agentes", () => {
    const c = compor([grupo("Gradle/Kotlin daemons", 50, "GradleDaemon", true)], [morto("Gradle/Kotlin daemons", 10), morto("git", 1)], 60);
    expect(c.fatias[0]).toMatchObject({ agente: true, parados: 1 });
  });
});

describe("paradosDe", () => {
  it("soma só os parados do grupo", () => {
    const p = paradosDe("git", [morto("git", 5), morto("git", 7), morto("Claude", 100)]);
    expect(p.quantidade).toBe(2);
    expect(p.bytes).toBe(12);
  });
});
