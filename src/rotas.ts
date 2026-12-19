export const ABAS = ["agora", "parados", "disco", "historico", "ajustes"] as const;

export type IdAba = (typeof ABAS)[number];

const ANTIGAS: Record<string, IdAba> = { mortos: "parados", espaco: "disco", regras: "ajustes" };

export function normalizarAba(id: string | null | undefined): IdAba | null {
  if (!id) return null;
  const limpo = id.trim().toLowerCase();
  const nova = ANTIGAS[limpo] ?? limpo;
  return (ABAS as readonly string[]).includes(nova) ? (nova as IdAba) : null;
}

export function ehCartao(busca: string): boolean {
  return new URLSearchParams(busca).get("v") === "cartao";
}
