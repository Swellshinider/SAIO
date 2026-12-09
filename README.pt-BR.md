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

Compile a partir do código-fonte e coloque o `saio` no seu PATH:

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo install --path .
```

Consulte o [guia de desenvolvimento local](docs/development.md) para executá-lo sem instalar.

### Desinstalação

Execute `cargo uninstall saio`. Os dados de um projeto ficam na pasta `.saio/` dele. Exclua essa
pasta para removê-los. O SAIO também mantém pequenos arquivos por usuário com seus projetos
recentes, o idioma, o tema e o layout da barra lateral, a lista de projetos abertos e a seleção,
além do banco de dados do app `saio.db` com seus provedores habilitados, no diretório de
configuração da plataforma (ou em `SAIO_CONFIG_DIR`).

## Uso

Execute `saio` para restaurar a última lista de projetos e a seleção, ou `saio <path>` para abrir
apenas a pasta indicada. Use **Adicionar projeto** na barra lateral para escolher pastas pelo
seletor nativo e abri-las na mesma janela, ou pressione `Ctrl+K` (`Cmd+K` no macOS) para abrir a
Paleta de Comandos para navegação rápida, troca de projetos e ações. Para um projeto novo, a
configuração inicial pode copiar opções selecionadas de um projeto que você abriu antes.

A barra lateral prioriza o chat, com um cabeçalho compacto trazendo os botões **Filtrar** e
**Buscar** (`Ctrl+Shift+F` / `Cmd+Shift+F`), links no topo para **Nova conversa** e **Caixa de
entrada**, uma lista plana de **Projetos** (com um menu `⋯` em cada linha de projeto para abrir o
quadro de Tarefas, o stream de Execuções, as Configurações do projeto, Nova conversa ou Fechar
projeto) e uma seção recolhível **Recentes** logo abaixo, filtrável pelo projeto selecionado ou por
todos os projetos abertos, com filtros de status/arquivadas e busca ao vivo nas mensagens. Pressione
`Ctrl+K` (`Cmd+K` no macOS) para buscar comandos, projetos, conversas (incluindo conversas
arquivadas e trechos de mensagens), tarefas e execuções em todos os espaços de trabalho abertos. Um
compositor unificado **Nova conversa** conversa com um perfil de agente — opcionalmente
pré-preenchido e editável a partir de uma tarefa existente, com anexos `@file` de contexto de
arquivos do projeto, envio com `Ctrl+Enter` (`Cmd+Enter` no macOS) e mensagens de continuação na
fila enquanto um turno está em execução — ou inicia uma execução de fluxo a partir de um prompt, do
compositor da conversa ou de uma tarefa, incorporando um cartão de execução ao vivo sincronizado
com Execuções para status, aprovações e perguntas de agentes. O turno seguinte a uma execução
enxerga um resumo limitado e redigido dos resultados dela. Conversas abertas oferecem **Buscar na
conversa** (`Ctrl+F` / `Cmd+F`), cópia da transcrição em Markdown com dados sensíveis ocultados e
restauração de conversas arquivadas. A **Caixa de entrada** reúne aprovações pendentes, perguntas
de agentes e conversas e execuções recentes e arquivadas pesquisáveis em todos os espaços de
trabalho abertos, com filtro por projeto e restauração direta na lista. Em Execuções, você pode
acompanhar o stream do agente, etapas, logs, custo e aprovações, responder a perguntas, cancelar,
retomar, tentar de novo ou ignorar.

Uma conversa também pode seguir um fluxo guiado, como o padrão "Guiado: planejar, aprovar,
construir, revisar", ou qualquer cadeia linear personalizada de etapas de agente e de aprovação com
instruções de etapa editáveis no editor de Fluxos de trabalho. O mesmo agente do chat executa cada
etapa como um turno e a mostra como um cartão de etapa (com o progresso das etapas no Inspetor),
você aprova nos pontos de controle e pode pausar ou cancelar e voltar a uma conversa normal. Nenhuma
tarefa, execução ou branch extra é criada. As respostas dos agentes em Conversas e Execuções são
renderizadas em Markdown formatado e seguro (títulos, listas, tabelas, código em linha e blocos de
código copiáveis, sem HTML, imagens ou links clicáveis).

**Configurações** no rodapé da barra lateral abre as Configurações do app, que são globais:
Aparência (tema e idioma) e Provedores. Habilite um provedor uma vez e ele funciona em todos os
projetos.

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
[Decisões de arquitetura](docs/adr/0014-multi-project-harness.md) · [Interface desktop em GPUI](docs/adr/0016-gpui-desktop-ui.md)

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
- [Decisões de arquitetura](docs/adr/README.md)
- [Especificações para agentes](docs/agents/specification.md)
- [Executor de workflows](docs/agents/runner.md)

## Políticas do projeto

- [Como contribuir](CONTRIBUTING.md)
- Relate vulnerabilidades pelo canal privado de avisos de segurança do repositório no GitHub.

## LICENSE

O SAIO é licenciado sob a [GNU Affero General Public License v3.0](LICENSE).
