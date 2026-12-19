export type Filho = Node | string | null | undefined | false;

export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  classe?: string,
  ...filhos: Filho[]
): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (classe) e.className = classe;
  for (const f of filhos) {
    if (f === null || f === undefined || f === false) continue;
    e.append(typeof f === "string" ? document.createTextNode(f) : f);
  }
  return e;
}

export function trocar(pai: HTMLElement, ...filhos: Filho[]): void {
  pai.replaceChildren(...filhos.filter((f): f is Node | string => !!f));
}

export function secao(titulo: string, ajuda: string | null, ...filhos: Filho[]): HTMLElement {
  return el("section", "card", el("h2", "", titulo), ajuda && el("p", "sub", ajuda), ...filhos);
}

export function cabecalho(titulo: string, ...extra: Filho[]): HTMLElement {
  return el("header", "cab-pagina", el("h1", "", titulo), ...extra);
}

export interface Aba {
  mostrar(): void;
  esconder(): void;
}

export interface Contexto {
  ir(aba: string): void;
  definirParados(quantidade: number): void;
}
