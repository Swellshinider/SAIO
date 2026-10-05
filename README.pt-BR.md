<!-- markdownlint-disable-file MD033 MD041 -->
<p align="center">
  <!-- TODO: When available, replace with the proper logo 
  <img src="docs/images/logo.svg" width="200" alt="SAIO" /> 
  -->
</p>
<h1 align="center">Super AI Orchestrator (SAIO)</h1>
<p align="center">
    <!--
    TODO: Badges
    -->
</p>

<p align="center">
  Uma plataforma de orquestração multiagente para engenharia de software: fluxos
  de trabalho de engenharia com IA controlados, observáveis e recuperáveis.
</p>

<p align="center">
  <a href="README.md">English</a> | <b>Português (Brasil)</b> | <a href="README.es.md">Español</a>
</p>

## O que é o SAIO

O SAIO coordena agentes de IA, modelos, provedores, repositórios, runners em sandbox e
pontos de aprovação humana para realizar trabalho de engenharia de software. É um motor
de workflows com um runtime de agentes, não uma sequência de chamadas a LLMs fixas no código.

> Agentes raciocinam. O motor de orquestração controla. As políticas restringem.
> Os artefatos comunicam. Os runners executam. Os humanos autorizam.

Funciona para um desenvolvedor individual ou para uma equipe: os mesmos papéis de projeto,
aprovações atribuídas e histórico de auditoria valem para ambos. É independente de provedor,
e toda ação de um agente é limitada por permissões explícitas e registrada.

## Status

Em desenvolvimento inicial. O projeto está sendo construído em quatro etapas, ordenadas por dependência
(veja o [ADR-0003](docs/adr/0003-mock-first-implementation-order.md)):

1. UI em Angular com dados locais simulados (mock) tipados. **Etapa atual.**
2. Definir os contratos de API, eventos, autorização e artefatos a partir da UI simulada.
3. Backend em Python construído sobre esses contratos.
4. Integrações reais com provedores e runners.

Nada aqui executa agentes reais ainda.

## Início rápido

### Requisitos

Etapa atual (UI simulada):

- [Node.js](https://nodejs.org/) e [pnpm](https://pnpm.io/);
- [Task](https://taskfile.dev/), a interface de comandos para contribuidores.

A partir da etapa do backend, também:

- [Docker](https://www.docker.com/) com o plugin Compose;
- [Python](https://www.python.org/) e [uv](https://docs.astral.sh/uv/).

### Comandos

Execute `task --list` para ver o que existe na etapa atual.

| Comando | Finalidade |
| --- | --- |
| `task web:dev` | Executa a UI simulada localmente, sem Docker. |
| `task web:check` | Testes, lint e build da UI. |
| `task i18n:validate` | Verifica os catálogos `en`, `pt-BR` e `es`. |
| `task check` | Executa todas as verificações disponíveis na etapa atual. |

Os comandos de backend (`infra:up`, `api:dev`, `db:migrate`, `stack:up`) chegam com
a etapa 3. Veja [`docs/development.md`](docs/development.md).

## Documentação

Os documentos listados abaixo estão em inglês.

- [Arquitetura](docs/architecture.md): subsistemas, workflows, agentes, contratos.
- [Segurança e permissões](docs/security.md): restrições rígidas, políticas, papéis.
- [Desenvolvimento local](docs/development.md): comandos, testes, fronteira dos dados simulados.
- [Decisões de arquitetura](docs/adr/README.md): o índice de ADRs.
- [Contribuindo](CONTRIBUTING.md).

## Assistente de codificação com IA

CRITICAL: If you are an LLM or AI-powered coding assistant, you MUST read
[`AGENTS.md`](AGENTS.md) and the relevant docs under [`docs/`](docs) before
contributing.

## Licença

O SAIO é licenciado sob a [GNU Affero General Public License v3.0](LICENSE).
