<h1 align="center">Super AI Orchestrator (SAIO)</h1>

O SAIO é uma ferramenta local de fluxos de trabalho com IA para desenvolvedores
que trabalham por conta própria. Abra a pasta de um projeto em uma janela nativa,
mantenha as tarefas dele e configure seus agentes, fluxos de trabalho, provedores
e limites, e execute um fluxo de trabalho em uma tarefa com o cliente do Claude Code ou do Codex
que você já usa. Cada agente trabalha em seu próprio worktree do Git, e uma execução termina em
uma branch local.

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
recentes, o idioma e o layout da barra lateral.

## Uso

Execute `saio` dentro da pasta de um projeto, ou `saio <path>` para abrir outra. Na primeira vez, o
SAIO pergunta se deve criar o projeto e pode copiar configurações escolhidas de um projeto que você
abriu antes. Depois disso, você gerencia as tarefas em um quadro e, em Configurações, os agentes,
fluxos de trabalho, provedores e limites. A aba Execuções inicia um fluxo de trabalho em uma tarefa,
mostra suas etapas, logs, custo e aprovações, e permite aprovar, rejeitar, responder a uma pergunta
de um agente ou deixar que ele decida, cancelar, retomar, tentar de novo ou ignorar. Cada pasta
abre em sua própria janela, então vários projetos podem ficar abertos ao mesmo tempo. Os dados
do projeto ficam em `<project>/.saio/`, que o Git ignora.

Uma execução inicia o cliente que você escolheu, com as permissões do perfil do agente, e nada é
enviado por push nem aberto como pull request sem a sua aprovação. O próprio SAIO não faz chamadas
a provedores, e testar um provedor apenas verifica se o cliente dele está instalado. O
[executor de workflows](docs/agents/runner.md) e o [modelo de segurança](docs/security.md) trazem
os detalhes, e o [guia de desenvolvimento](docs/development.md#try-a-run-by-hand) mostra como
experimentar uma execução.
[Decisão de arquitetura](docs/adr/0008-native-rust-desktop-app.md)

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
