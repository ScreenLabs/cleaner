const CONFIRMA_MS = 4000;

export function confirmavel(
  botao: HTMLButtonElement,
  rotulo: string,
  textoConfirma: () => string,
  acao: () => void,
  aoArmar?: (armado: boolean) => void,
): void {
  let timer: number | undefined;
  const reset = () => {
    window.clearTimeout(timer);
    const estava = timer !== undefined;
    timer = undefined;
    botao.textContent = rotulo;
    botao.classList.remove("armado");
    if (estava) aoArmar?.(false);
  };
  botao.addEventListener("click", () => {
    if (timer === undefined) {
      botao.textContent = textoConfirma();
      botao.classList.add("armado");
      timer = window.setTimeout(reset, CONFIRMA_MS);
      aoArmar?.(true);
      return;
    }
    reset();
    acao();
  });
}
