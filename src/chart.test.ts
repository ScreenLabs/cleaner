import { describe, expect, it } from "vitest";
import { sparkline } from "./chart";

const pts: [number, number][] = [
  [0, 1],
  [1, 3],
  [2, 2],
];

describe("sparkline", () => {
  it("devolve svg com uma polyline", () => {
    const svg = sparkline(pts, { w: 100, h: 30, cor: "#fff" });
    expect(svg.tagName.toLowerCase()).toBe("svg");
    expect(svg.querySelectorAll("polyline").length).toBe(1);
  });
  it("com teto desenha duas polylines, a do teto tracejada", () => {
    const svg = sparkline(pts, { w: 100, h: 30, cor: "#fff", teto: [[0, 4], [2, 4]] });
    const linhas = svg.querySelectorAll("polyline");
    expect(linhas.length).toBe(2);
    expect(linhas[0].getAttribute("stroke-dasharray")).toBeTruthy();
  });
  it("aguenta série vazia ou de um ponto", () => {
    expect(sparkline([], { w: 10, h: 10, cor: "#fff" }).querySelectorAll("polyline").length).toBe(1);
    expect(sparkline([[0, 1]], { w: 10, h: 10, cor: "#fff" }).querySelectorAll("polyline").length).toBe(1);
  });
});
