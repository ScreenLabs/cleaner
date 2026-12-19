const GIB = 2 ** 30;
const MIB = 2 ** 20;

function virgula(n: number, casas: number): string {
  return n.toFixed(casas).replace(".", ",");
}

export function gibs(bytes: number): string {
  return virgula(bytes / GIB, 1);
}

export function gb(bytes: number): string {
  const mb = Math.round(bytes / MIB);
  if (mb < 1024) return `${mb} MB`;
  return `${gibs(bytes)} GB`;
}

export function idade(ms: number): string {
  const min = Math.floor(ms / 60e3);
  if (min < 60) return `${Math.max(min, 1)} min`;
  const h = Math.floor(ms / 3600e3);
  if (h < 24) return `${h} h`;
  const d = Math.floor(ms / 864e5);
  return d === 1 ? "1 dia" : `${d} dias`;
}

const inteiro = new Intl.NumberFormat("pt-BR", { maximumFractionDigits: 0 });

export function gbInteiro(bytes: number): string {
  return `${inteiro.format(Math.round(bytes / GIB))} GB`;
}

export function plural(n: number, um: string, varios: string): string {
  return `${n} ${n === 1 ? um : varios}`;
}
