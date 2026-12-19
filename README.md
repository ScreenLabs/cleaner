# Cleaner

App de bandeja para Windows que acompanha a memória e o disco do PC, fecha o que parou de trabalhar e limpa caches. Pensado para PCs de quem programa, onde daemons esquecidos (Gradle, Kotlin, Node, agentes de IA) e caches de build comem memória e disco sem ninguém perceber.

## O que faz

- Fica na bandeja e acompanha memória e disco em segundo plano, mesmo com a janela fechada.
- Avisa quando a memória ou o disco apertam e mostra o que dá para liberar.
- Fecha programas parados (daemons ociosos, processos órfãos), sempre conferindo PID, nome e hora de criação antes.
- Limpa caches que os programas recriam sozinhos e esvazia a Lixeira. Só lista caches que existem no seu PC.
- Mostra as maiores pastas do disco do sistema, medidas pelo WizTree (opcional, veja abaixo).
- Acha arquivos duplicados nas pastas que você marcar. Você escolhe qual cópia fica; as outras vão para a Lixeira.
- Guarda um histórico de tudo o que fez.
- Tem as páginas Agora, Parados, Disco, Histórico e Ajustes. Clicar no ícone da bandeja abre um cartão pequeno perto do relógio.

## Instalar

Baixe o `Cleaner_<versão>_x64-setup.exe` da última versão em [Releases](https://github.com/ScreenLabs/cleaner/releases) e rode. O instalador pede administrador uma vez, porque o Cleaner fica em `Program Files`: as poucas ações de administrador relançam o próprio exe, e ele não pode ficar numa pasta em que qualquer programa escreve. O app em si nunca roda elevado.

O Cleaner inicia com o Windows. Para desligar, use o Gerenciador de Tarefas, na aba "Aplicativos de inicialização".

### Atualizações

O Cleaner procura uma versão nova 30 segundos depois de abrir e depois a cada 6 horas. Quando acha, avisa com uma notificação e mostra a versão em Ajustes. Ele nunca instala sozinho: a atualização só é instalada quando você clica em "Atualizar". Em Ajustes também dá para procurar na hora. Como o Cleaner fica em `Program Files`, o Windows pede administrador a cada atualização.

## WizTree (opcional)

O Cleaner não varre o disco sozinho. Para mostrar as maiores pastas, ele usa o [WizTree](https://diskanalyzer.com), que mede o disco inteiro em segundos. Instale o WizTree e, na aba Disco, clique em "Ativar leitura rápida". O Windows pede administrador uma única vez para:

- conferir que a pasta do WizTree só pode ser alterada por administradores;
- criar `%ProgramFiles%\Cleaner\wiztree\`, onde fica o resultado, com escrita só para SYSTEM e administradores;
- registrar a tarefa agendada `\Cleaner\WizTree`, que roda o WizTree como SYSTEM com argumentos fixos e que só a sua conta pode disparar.

Depois disso, o Cleaner confere a tarefa e as permissões antes de cada leitura e não pede administrador de novo. Se algo não conferir, a leitura rápida aparece desligada com o motivo. Sem o WizTree, o resto do app funciona normalmente.

## Linha de comando

Com o Cleaner aberto na bandeja, o próprio exe aceita comandos. O pedido vai por um named pipe local, que só a sua conta pode abrir, e roda dentro do app, com as mesmas regras da janela. Cada ação entra no Histórico marcada como pedida pela linha de comando.

```
cleaner.exe --cli status                     # memória, disco, parados e o que foi liberado hoje
cleaner.exe --cli parados                    # programas parados (pid, nome, motivo, memória)
cleaner.exe --cli matar --todos              # fecha todos os parados
cleaner.exe --cli matar <pid> [<pid>...]     # fecha só os pids da lista de parados
cleaner.exe --cli fechar <rótulo> [--forcar] # fecha um app (Chrome, Discord...)
cleaner.exe --cli caches                     # caches conhecidos e tamanhos
cleaner.exe --cli limpar <caminho>           # limpa um cache da lista
cleaner.exe --cli limpar --lixeira           # esvazia a Lixeira
cleaner.exe --cli historico [N]              # últimas N entradas (padrão 20)
```

A resposta é uma linha JSON (`{"ok":true,"dados":...}` ou `{"ok":false,"erro":"..."}`). Código de saída: 0 deu certo, 1 erro, 2 o Cleaner não está rodando ou o comando não está disponível nesta versão.

No PowerShell, o pipe para `Out-String` faz o PowerShell esperar o exe e mostrar a saída:

```
& "$env:ProgramFiles\Cleaner\cleaner.exe" --cli status | Out-String
```

## Privacidade

O Cleaner não manda nada sobre você nem sobre o seu PC para lugar nenhum. A única conexão que ele faz é para procurar atualizações nas Releases deste repositório no GitHub. Tudo o que ele mede e guarda fica no seu PC, em `%LOCALAPPDATA%\Cleaner\`:

- `regras.json`: os seus ajustes;
- `historico.jsonl`: o histórico, mantido por 90 dias;
- `disco.jsonl`: medições do disco, mantidas por 7 dias;
- `cleaner.log`: diagnóstico, até 1 MB.

## Modo simulação

Com `--simulacao` ou `CLEANER_SIMULAR=1`, nada é fechado nem apagado, nem pelo monitor nem pelos botões. As respostas e o histórico levam o prefixo "[simulação]".

## Compilar

Precisa de Node 22, Rust estável e das ferramentas de build do Tauri 2 para Windows.

```
npm install
npm run tauri build
```

O instalador sai em `src-tauri/target/release/bundle/nsis/`. Esse build local não gera os arquivos de atualização. As versões publicadas são feitas pelo workflow `release` com `--config src-tauri/tauri.release.conf.json`, que liga `createUpdaterArtifacts` e assina o pacote com a chave em `TAURI_SIGNING_PRIVATE_KEY`. Para gerar os arquivos de atualização localmente, use a mesma opção com essa variável definida.

Testes:

```
npm test
cargo test --manifest-path src-tauri/Cargo.toml
```

## Licença

MIT. Veja [LICENSE](LICENSE).
