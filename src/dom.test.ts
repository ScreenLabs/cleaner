import { afterEach, describe, expect, it, vi } from "vitest";
import { avisoFlutuante } from "./dom";

const microtarefas = () => new Promise<void>((r) => queueMicrotask(r));

describe("avisoFlutuante", () => {
  afterEach(() => vi.useRealTimers());

  it("some sozinho depois do tempo", async () => {
    vi.useFakeTimers();
    const aviso = avisoFlutuante(1000);
    aviso.textContent = "Leitura rápida do disco ativada.";
    await microtarefas();
    vi.advanceTimersByTime(999);
    expect(aviso.textContent).toBe("Leitura rápida do disco ativada.");
    vi.advanceTimersByTime(1);
    expect(aviso.textContent).toBe("");
  });

  it("um texto novo recomeça a contagem", async () => {
    vi.useFakeTimers();
    const aviso = avisoFlutuante(1000);
    aviso.textContent = "primeiro";
    await microtarefas();
    vi.advanceTimersByTime(800);
    aviso.textContent = "segundo";
    await microtarefas();
    vi.advanceTimersByTime(800);
    expect(aviso.textContent).toBe("segundo");
    vi.advanceTimersByTime(200);
    expect(aviso.textContent).toBe("");
  });

  it("some ao clicar", () => {
    const aviso = avisoFlutuante();
    aviso.textContent = "x";
    aviso.click();
    expect(aviso.textContent).toBe("");
  });
});
