import { describe, expect, it } from "vitest";
import type { Regras } from "../api";
import { fromForm, textoAtualizacao, toForm } from "./ajustes";

const base: Regras = {
  commit_trigger_pct: 90,
  disk_trigger_gb: 20,
  notify_cooldown_min: 30,
  commit_shrink_gb: 4,
  auto_gradle: true,
  auto_kotlin: false,
  auto_git: true,
  auto_claude: true,
  auto_caches: true,
  git_min_age_min: 60,
  claude_min_age_days: 3,
  idle_cpu_secs: 0.05,
  daemon_idle_min: 5,
  claude_idle_min: 30,
  temp_days: 2,
  gradle_tmp_days: 3,
  agent_logs_days: 30,
  full_caches: ["%LOCALAPPDATA%\\npm-cache", "D:\\x"],
  never_touch: [],
  pastas_projetos: ["%USERPROFILE%\\dev", "D:\\repos"],
  ignorar_projetos: [],
  permitir_remover_clones: false,
  copias_inatividade_dias: 7,
  freio_compilacao: true,
  nucleos_livres: 4,
};

describe("ajustes", () => {
  it("toForm e fromForm fazem ida e volta", () => {
    expect(fromForm(toForm(base))).toEqual({ regras: base });
  });
  it("aceita vírgula decimal e ignora linhas vazias", () => {
    const f = toForm(base);
    f.idle_cpu_secs = "0,1";
    f.never_touch = "a.exe\n\n  b.exe  \n";
    expect(fromForm(f)).toEqual({ regras: { ...base, idle_cpu_secs: 0.1, never_touch: ["a.exe", "b.exe"] } });
  });
  it("lê a chave de clones e os dias de inatividade", () => {
    const f = toForm(base);
    expect(f.permitir_remover_clones).toBe(false);
    expect(f.copias_inatividade_dias).toBe("7");
    f.permitir_remover_clones = true;
    f.copias_inatividade_dias = "14";
    expect(fromForm(f)).toEqual({ regras: { ...base, permitir_remover_clones: true, copias_inatividade_dias: 14 } });
    f.copias_inatividade_dias = "1,5";
    expect(fromForm(f)).toEqual({ erro: "Só remover cópias paradas há mais de: informe um número inteiro." });
  });
  it("recusa número inválido sem enviar NaN", () => {
    const f = toForm(base);
    f.disk_trigger_gb = "abc";
    const r = fromForm(f);
    expect("erro" in r && r.erro).toContain("disco C:");
  });
  it("recusa vazio e decimal em campo inteiro", () => {
    const f = toForm(base);
    f.temp_days = "";
    expect("erro" in fromForm(f)).toBe(true);
    const g = toForm(base);
    g.temp_days = "1,5";
    expect("erro" in fromForm(g)).toBe(true);
  });
});

describe("textoAtualizacao", () => {
  it("mostra a versão nova sem instalar sozinho", () => {
    expect(textoAtualizacao({ atual: "0.1.0", disponivel: null, instalando: false })).toBe("Procura atualizações sozinho a cada 6 horas.");
    expect(textoAtualizacao({ atual: "0.1.0", disponivel: "0.2.0", instalando: false })).toBe("Versão 0.2.0 disponível");
    expect(textoAtualizacao({ atual: "0.1.0", disponivel: "0.2.0", instalando: true })).toBe("Instalando a versão 0.2.0…");
  });
});
