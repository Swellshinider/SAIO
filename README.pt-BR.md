<p align="center">
  <img src="assets/icons/saio.svg" alt="Logo do SAIO" width="160" height="160">
</p>

<h1 align="center">Super AI Orchestrator (SAIO)</h1>

O SAIO é uma ferramenta local de fluxos de trabalho com IA para desenvolvedores
que trabalham por conta própria. Abra pastas de projeto em uma janela nativa, converse
com um agente, gerencie suas tarefas e configure agentes, fluxos de trabalho e limites.
Execute um fluxo de trabalho em uma tarefa, ou conduza uma conversa por um fluxo, com o
cliente do Claude Code ou do Codex que você já usa. Cada agente de uma execução trabalha
em seu próprio worktree do Git, e uma execução termina em uma branch local.

<p align="center">
  <a href="README.md">English</a> | <b>Português (Brasil)</b> | <a href="README.es.md">Español</a>
</p>

## Início rápido

### Requisitos

[Rust](https://rustup.rs/) estável (compatível com `rust-version` em `Cargo.toml`) e uma plataforma
com suporte gráfico de GPU (DirectX no Windows, Metal no macOS, Vulkan no Linux).
Para executar fluxos de trabalho, você também precisa do `git` no seu PATH, do
cliente `claude` ou `codex` autenticado e do `gh` para abrir pull requests.

### Instalação

Baixe um pacote pré-compilado em [GitHub Releases](https://github.com/Swellshinider/SAIO/releases):

- **Windows (x64)**: execute `saio-<version>-x86_64-setup.exe` (permite escolher **Instalar somente para mim** sem privilégios de administrador ou **Instalar para todos os usuários** no sistema inteiro, com opção de adicionar `saio` ao `PATH`), ou extraia o pacote portátil `saio-<version>-x86_64-pc-windows-msvc.zip`.
- **macOS (Apple Silicon)**: abra `SAIO-<version>-aarch64.dmg` e arraste **SAIO** para Aplicativos, ou extraia o binário de CLI portátil de `saio-<version>-aarch64-apple-darwin.tar.gz`.
- **Linux (x64)**: instale `saio_<version>_amd64.deb` (`sudo apt install ./saio_<version>_amd64.deb`), ou extraia `saio-<version>-x86_64-unknown-linux-gnu.tar.gz`.

Cada versão inclui `SHA256SUMS.txt` e atestados de proveniência de build SLSA do GitHub (`gh attestation verify <file> -R Swellshinider/SAIO`). Os binários de lançamento não são assinados, portanto o Windows SmartScreen ou o macOS Gatekeeper podem pedir confirmação na primeira execução.

O SAIO está em **Alpha**: as versões seguem o SemVer, com pré-lançamentos `alpha`, `beta` e `rc` antes de cada versão estável. O atualizador do app permanece no canal que você instalou: um build estável só oferece versões estáveis, e um build de pré-lançamento também oferece pré-lançamentos mais novos do mesmo estágio ou de um estágio mais estável. Consulte [docs/releasing.md](docs/releasing.md).

Ou compile a partir do código-fonte e coloque o `saio` no seu PATH:

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo install --path .
```

Consulte o [guia de desenvolvimento local](docs/development.md) para executá-lo sem instalar.

### Desinstalação

- **Instalador do Windows**: desinstale o **SAIO** em Aplicativos Instalados / Adicionar ou Remover Programas do Windows.
- **`.dmg` do macOS**: mova `SAIO.app` para o Lixo.
- **`.deb` do Linux**: execute `sudo apt remove saio`.
- **Instalação via Cargo**: execute `cargo uninstall saio`.

Os dados de um projeto ficam na pasta `.saio/` dele — exclua essa pasta para removê-los. O SAIO também mantém pequenos arquivos por usuário com seus projetos recentes, idioma, tema, preferências de atualização e layout da barra lateral, a lista de projetos abertos e a seleção, atualizações preparadas e o banco de dados do app `saio.db` com seus provedores habilitados, habilidades globais de agentes e instruções reutilizáveis, no diretório de configuração da plataforma (ou em `SAIO_CONFIG_DIR`).

## Uso

Execute `saio` para restaurar a última lista de projetos e a seleção, ou `saio <path>` para abrir
apenas a pasta indicada. Use **Adicionar projeto** na barra lateral para escolher pastas pelo
seletor nativo e abri-las na mesma janela, ou pressione `Ctrl+K` (`Cmd+K` no macOS) para abrir a
Paleta de Comandos para navegação rápida, troca de projetos e ações. Para um projeto novo, a
configuração inicial pode copiar opções selecionadas de um projeto que você abriu antes.

A barra lateral prioriza o chat, com um cabeçalho compacto trazendo os botões **Filtrar** e
**Buscar** (`Ctrl+Shift+F` / `Cmd+Shift+F`), links no topo para **Nova conversa**, **Adicionar
projeto**, **Caixa de entrada**, **Habilidades** e **Instruções**, uma lista plana de **Projetos** (com um menu `⋯` em cada linha de projeto para abrir o
quadro de Tarefas, o stream de Execuções, as Configurações do projeto, Nova conversa ou Fechar
projeto) e uma seção recolhível **Recentes** logo abaixo, filtrável pelo projeto selecionado ou por
todos os projetos abertos, com filtros de status/arquivadas e busca ao vivo nas mensagens. Pressione
`Ctrl+K` (`Cmd+K` no macOS) para buscar comandos, projetos, habilidades e instruções globais, conversas (incluindo conversas
arquivadas e trechos de mensagens), tarefas e execuções em todos os espaços de trabalho abertos. Um
compositor unificado **Nova conversa** conversa com um perfil de agente — opcionalmente
pré-preenchido e editável a partir de uma tarefa existente, com anexos `@file` de contexto de
arquivos do projeto, substituições de **Habilidades** por conversa com totais de tokens ao vivo, envio com `Ctrl+Enter` (`Cmd+Enter` no macOS) e mensagens de continuação na
fila enquanto um turno está em execução — ou inicia uma execução de fluxo a partir de um prompt, do
compositor da conversa ou de uma tarefa, incorporando um cartão de execução ao vivo sincronizado
com Execuções para status, aprovações e perguntas de agentes. O turno seguinte a uma execução
enxerga um resumo limitado e redigido dos resultados dela. Conversas abertas oferecem **Buscar na
conversa** (`Ctrl+F` / `Cmd+F`), cópia da transcrição em Markdown com dados sensíveis ocultados e
restauração de conversas arquivadas. **Habilidades** gerencia instruções reutilizáveis em todo o app
compartilhadas entre todos os projetos (`Global`, `Por função` ou `Atribuída` por perfil de agente,
além de substituições por conversa), com um painel visual de impacto de tokens (barra empilhada,
simulador de impacto por função/agente, orçamento flexível configurável de tokens e medição em tempo
real no editor), modelos iniciais opcionais e importação/exportação portátil de `SKILL.md`.
**Instruções** gerencia uma biblioteca separada de orientações personalizadas para todo o app,
com ativação global, por função e por agente, substituições por conversa, prévia Markdown e
estimativas de tokens ao vivo. Os perfis podem manter seu próprio texto personalizado, que tem
precedência sobre Instruções; Instruções têm precedência sobre Habilidades. As permissões e
aprovações do runtime limitam todas as orientações. As execuções mantêm uma cópia fixa, e as
conversas recarregam orientações alteradas antes do próximo turno.
A **Caixa de entrada** reúne aprovações pendentes, perguntas
de agentes e conversas e execuções recentes e arquivadas pesquisáveis em todos os espaços de
trabalho abertos, com filtro por projeto e restauração direta na lista. Em Execuções, você pode
acompanhar o stream do agente, etapas, logs, custo e aprovações, responder a perguntas, cancelar,
retomar, tentar de novo ou ignorar. **Pedir ajustes** envia seus comentários ao planejador e
aguarda a aprovação do plano revisado, em Execuções e conversas guiadas.

Uma conversa também pode seguir um fluxo guiado, como o padrão "Guiado: planejar, aprovar,
construir, revisar", ou qualquer cadeia linear personalizada de etapas de agente e de aprovação com
instruções de etapa editáveis no editor de Fluxos de trabalho. O mesmo agente do chat executa cada
etapa como um turno e a mostra como um cartão de etapa (com o progresso das etapas no Inspetor),
você aprova nos pontos de controle e pode pausar ou cancelar e voltar a uma conversa normal. Nenhuma
tarefa, execução ou branch extra é criada. As respostas dos agentes em Conversas e Execuções são
renderizadas em Markdown formatado e seguro (títulos, listas, tabelas, código em linha e blocos de
código copiáveis, sem HTML, imagens ou links clicáveis).

**Configurações** no rodapé da barra lateral abre as Configurações do app, que são globais:
Aparência (tema e idioma), Atualizações (verificar o GitHub Releases ao iniciar, mostrar Notas da
versão no app após uma atualização, verificação manual e downloads verificados) e Provedores.
Habilite um provedor uma vez e ele funciona em todos os projetos. Quando uma versão mais nova do
SAIO está disponível, um botão compacto **Atualizar** aparece na barra de título com um cartão ao
passar o cursor exibindo os detalhes da versão e uma visualização de **Notas da versão**
renderizada com Markdown seguro. Os downloads são verificados com `SHA256SUMS.txt` antes de serem
aplicados.

As execuções e conversas continuam quando você troca de projeto. Se outra janela estiver usando um
projeto, ele aparece bloqueado e você pode tentar novamente ou removê-lo da lista. Fechar um
projeto ou uma janela com uma execução ou turno de conversa ativo pede confirmação. Os dados de
cada projeto ficam em `<project>/.saio/`, que o Git ignora.

Em uma conversa, a aba **Alterações** do Inspetor mostra os arquivos alterados e seus diffs.
Conversas Worktree oferecem commit, merge na branch base registrada, descarte com confirmação e
push e abertura de pull request como duas ações aprovadas separadamente; conversas Local apenas
mostram as alterações.

Uma execução inicia o cliente que você escolheu, com as permissões do perfil do agente, e nada é
enviado por push nem aberto como pull request sem a sua aprovação. O próprio SAIO não faz chamadas
a provedores, e testar um provedor apenas verifica se o cliente dele está instalado. O
[executor de workflows](docs/agents/runner.md) e o [modelo de segurança](docs/security.md) trazem
os detalhes, e o [guia de desenvolvimento](docs/development.md#try-a-run-by-hand) mostra como
experimentar uma execução.
[Shell multiprojeto](docs/architecture.md#process-model) · [Interface desktop em GPUI](docs/architecture.md#stack-and-ui)

## Desenvolvimento

Consulte o [guia de desenvolvimento](docs/development.md) para ver requisitos,
comandos e testes, e o [guia de contribuição](CONTRIBUTING.md) para conhecer o
fluxo de trabalho do repositório.

## Assistente de programação com IA

Leia as [instruções para agentes](AGENTS.md), a [especificação](docs/agents/specification.md)
e a documentação relevante para a alteração antes de editar o projeto.

## Documentação

Os documentos listados abaixo estão em inglês.

- [Arquitetura](docs/architecture.md)
- [Segurança e permissões](docs/security.md)
- [Desenvolvimento local](docs/development.md)
- [Como escrever a documentação](docs/documentation.md)
- [Especificações para agentes](docs/agents/specification.md)
- [Executor de workflows](docs/agents/runner.md)

## Políticas do projeto

- [Como contribuir](CONTRIBUTING.md)
- Relate vulnerabilidades pelo canal privado de avisos de segurança do repositório no GitHub.

## LICENSE

O SAIO é licenciado sob a [GNU Affero General Public License v3.0](LICENSE).
