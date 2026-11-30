<h1 align="center">Super AI Orchestrator (SAIO)</h1>

O SAIO é uma ferramenta local de fluxos de trabalho com IA para desenvolvedores
que trabalham por conta própria. Abra vários projetos em uma janela nativa, gerencie
suas tarefas e configure agentes, fluxos de trabalho, provedores e limites. Execute
um fluxo de trabalho em uma tarefa com o cliente do Claude Code ou do Codex que você
já usa. Cada agente trabalha em seu próprio worktree do Git, e uma execução termina
em uma branch local.

<p align="center">
  <a href="README.md">English</a> | <b>Português (Brasil)</b> | <a href="README.es.md">Español</a>
</p>

## Início rápido

### Requisitos

[Rust](https://rustup.rs/) estável e uma plataforma com driver gráfico compatível com o wgpu.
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
pasta para removê-los. O SAIO também mantém um pequeno arquivo por usuário com seus projetos
recentes, a lista de projetos abertos e a seleção, o idioma e o layout da barra lateral.

## Uso

Execute `saio` para restaurar a última lista de projetos e a seleção. Se a lista estiver vazia,
use **Adicionar projeto**. Execute `saio <path>` para abrir apenas a pasta indicada. Ao abrir uma
pasta nova, o SAIO pergunta se deve criar o projeto e pode copiar configurações escolhidas de
um projeto que você abriu antes.

Use a barra lateral para alternar entre os projetos da janela enquanto as execuções continuam.
Se outra janela estiver usando um projeto, você pode tentar abri-lo novamente ou removê-lo da
lista. O SAIO pede confirmação antes de fechar um projeto ou uma janela com execução ativa.
Os dados de cada projeto ficam em `<project>/.saio/`, que o Git ignora.

Você gerencia as tarefas em um quadro e, em Configurações, os agentes, fluxos de trabalho,
provedores e limites. A aba Execuções inicia um fluxo de trabalho em uma tarefa,
mostra suas etapas, logs, custo e aprovações, e permite aprovar, rejeitar, responder a uma pergunta
de um agente ou deixar que ele decida, cancelar, retomar, tentar de novo ou ignorar.

Uma execução inicia o cliente que você escolheu, com as permissões do perfil do agente, e nada é
enviado por push nem aberto como pull request sem a sua aprovação. O próprio SAIO não faz chamadas
a provedores, e testar um provedor apenas verifica se o cliente dele está instalado. O
[executor de workflows](docs/agents/runner.md) e o [modelo de segurança](docs/security.md) trazem
os detalhes, e o [guia de desenvolvimento](docs/development.md#try-a-run-by-hand) mostra como
experimentar uma execução.
[Decisão de arquitetura](docs/adr/0014-multi-project-harness.md)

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
