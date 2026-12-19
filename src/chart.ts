const NS = "http://www.w3.org/2000/svg";

export interface SparkOpts {
  w: number;
  h: number;
  cor: string;
  teto?: [number, number][];
}

function linha(pontos: string, cor: string, tracejada: boolean): SVGElement {
  const l = document.createElementNS(NS, "polyline");
  l.setAttribute("fill", "none");
  l.setAttribute("stroke", cor);
  l.setAttribute("stroke-width", "1.5");
  l.setAttribute("stroke-linejoin", "round");
  l.setAttribute("vector-effect", "non-scaling-stroke");
  if (tracejada) l.setAttribute("stroke-dasharray", "4 3");
  l.setAttribute("points", pontos);
  return l;
}

export function sparkline(points: [number, number][], opts: SparkOpts): SVGElement {
  const { w, h, cor, teto } = opts;
  const todos = teto ? [...points, ...teto] : points;
  const xs = todos.map((p) => p[0]);
  const ys = todos.map((p) => p[1]);
  const x0 = Math.min(...xs);
  const x1 = Math.max(...xs);
  const y0 = Math.min(...ys);
  const y1 = Math.max(...ys);
  const margem = 2;
  const sx = (x: number) => (x1 === x0 ? w / 2 : margem + ((x - x0) / (x1 - x0)) * (w - 2 * margem));
  const sy = (y: number) => (y1 === y0 ? h / 2 : h - margem - ((y - y0) / (y1 - y0)) * (h - 2 * margem));
  const montar = (serie: [number, number][]) =>
    serie.map(([x, y]) => `${sx(x).toFixed(1)},${sy(y).toFixed(1)}`).join(" ");
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", `0 0 ${w} ${h}`);
  svg.setAttribute("preserveAspectRatio", "none");
  svg.setAttribute("width", "100%");
  svg.setAttribute("height", String(h));
  if (teto) svg.appendChild(linha(montar(teto), "#8b8c92", true));
  svg.appendChild(linha(montar(points), cor, false));
  return svg;
}
