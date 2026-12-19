import { describe, expect, it } from "vitest";
import { gb, gbInteiro, idade, plural } from "./format";

describe("format", () => {
  it("gb usa vírgula e uma casa", () => {
    expect(gb(5.4 * 2 ** 30)).toBe("5,4 GB");
    expect(gb(54 * 2 ** 30)).toBe("54,0 GB");
  });
  it("gb abaixo de 1 GB mostra MB", () => {
    expect(gb(850 * 2 ** 20)).toBe("850 MB");
  });
  it("idade", () => {
    expect(idade(12 * 60e3)).toBe("12 min");
    expect(idade(3 * 3600e3)).toBe("3 h");
    expect(idade(4 * 864e5)).toBe("4 dias");
    expect(idade(864e5)).toBe("1 dia");
  });
});

describe("limites", () => {
  it("gb arredonda para GB quando passa de 1023 MB", () => {
    expect(gb(1023.6 * 2 ** 20)).toBe("1,0 GB");
    expect(gb(1023 * 2 ** 20)).toBe("1023 MB");
    expect(gb(2 ** 30)).toBe("1,0 GB");
  });
  it("idade nos limites", () => {
    expect(idade(10e3)).toBe("1 min");
    expect(idade(59 * 60e3)).toBe("59 min");
    expect(idade(60 * 60e3)).toBe("1 h");
    expect(idade(23 * 3600e3)).toBe("23 h");
    expect(idade(24 * 3600e3)).toBe("1 dia");
  });
  it("gbInteiro arredonda e agrupa milhar", () => {
    expect(gbInteiro(151.4 * 2 ** 30)).toBe("151 GB");
    expect(gbInteiro(1863 * 2 ** 30)).toBe("1.863 GB");
  });
  it("plural", () => {
    expect(plural(1, "parado", "parados")).toBe("1 parado");
    expect(plural(3, "parado", "parados")).toBe("3 parados");
  });
});
