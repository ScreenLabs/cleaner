const TRACOS: Record<string, string> = {
  agora: '<path d="M3 12h4l3 7 4-14 3 7h4"/>',
  parados: '<circle cx="12" cy="12" r="8.5"/><path d="M9.5 9v6M14.5 9v6"/>',
  disco: '<ellipse cx="12" cy="6" rx="7.5" ry="3"/><path d="M4.5 6v12c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3V6"/><path d="M4.5 12c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3"/>',
  historico: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
  ajustes: '<path d="M4 7h10M18 7h2M4 17h4M12 17h8"/><circle cx="16" cy="7" r="2"/><circle cx="10" cy="17" r="2"/>',
  alerta: '<path d="M12 3.5 21 19H3z"/><path d="M12 10v4M12 16.5v.5"/>',
  info: '<circle cx="12" cy="12" r="8.5"/><path d="M12 11v5M12 8v.5"/>',
  seta: '<path d="M7 17 17 7M9 7h8v8"/>',
};

export function icone(nome: keyof typeof TRACOS | string, classe = "ico"): HTMLElement {
  const span = document.createElement("span");
  span.className = classe;
  span.setAttribute("aria-hidden", "true");
  span.innerHTML = `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">${TRACOS[nome] ?? ""}</svg>`;
  return span;
}
