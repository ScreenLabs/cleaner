import { el } from "./dom";

const NS = "http://www.w3.org/2000/svg";
const RAIO = 40;
const TRACO = 10;
const LADO = 2 * (RAIO + TRACO / 2);

function circulo(cor: string): SVGCircleElement {
  const c = document.createElementNS(NS, "circle");
  c.setAttribute("cx", String(LADO / 2));
  c.setAttribute("cy", String(LADO / 2));
  c.setAttribute("r", String(RAIO));
  c.setAttribute("fill", "none");
  c.setAttribute("stroke", cor);
  c.setAttribute("stroke-width", String(TRACO));
  return c;
}

export function anel(pct: number, cor: string, legenda = "em uso"): HTMLElement {
  const p = Math.min(100, Math.max(0, pct));
  const volta = 2 * Math.PI * RAIO;
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", `0 0 ${LADO} ${LADO}`);
  svg.setAttribute("width", String(LADO));
  svg.setAttribute("height", String(LADO));
  const fundo = circulo("#eceef2");
  const frente = circulo(cor);
  frente.setAttribute("stroke-linecap", p > 0 ? "round" : "butt");
  frente.setAttribute("stroke-dasharray", `${((p / 100) * volta).toFixed(2)} ${volta.toFixed(2)}`);
  frente.setAttribute("transform", `rotate(-90 ${LADO / 2} ${LADO / 2})`);
  svg.append(fundo, frente);
  const valor = el("b", "anel-valor", `${Math.round(p)}%`, el("small", "", legenda));
  return el("div", "anel", svg, valor);
}
