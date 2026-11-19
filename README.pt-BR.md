<h1 align="center">Super AI Orchestrator (SAIO)</h1>

O SAIO é uma plataforma de orquestração multiagente para engenharia de software: fluxos
de trabalho de engenharia com IA controlados, observáveis e recuperáveis.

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

Em desenvolvimento inicial, construído em quatro etapas ordenadas por dependência (veja o
[ADR-0003](docs/adr/0003-mock-first-implementation-order.md)):

1. UI em Angular com dados locais simulados (mock) tipados. **Etapa atual, em fechamento:**
   as 12 áreas são navegáveis com dados simulados e uma revisão final vem antes da etapa 2.
2. Definir os contratos de API, eventos, autorização e artefatos a partir da UI simulada.
3. Backend em Python construído sobre esses contratos.
4. Integrações reais com provedores e runners.

Nada aqui executa agentes reais ainda.

## Início rápido

### Requisitos

O SAIO ainda não é publicado como pacote nem imagem, e nada real é executável além da UI
simulada: não há backend, conexão com provedores nem execução de agentes. Para testar a
simulação, é preciso executá-la a partir do código-fonte; veja [Desenvolvimento](#desenvolvimento).

### Instalação

Não há canal de instalação publicado. O SAIO roda apenas a partir de um clone deste
repositório; veja [`docs/development.md`](docs/development.md).

### Desinstalação

Não se aplica. Exclua o clone. Nada fora dele é instalado.

## Desenvolvimento

Executar a partir do código-fonte exige [Node.js](https://nodejs.org/), [pnpm](https://pnpm.io/) e
[Task](https://taskfile.dev/). Inicie a UI simulada com:

```sh
task web:dev
```

Os requisitos, a lista completa de comandos e a fronteira dos dados simulados estão em
[`docs/development.md`](docs/development.md). Como contribuir está em
[`CONTRIBUTING.md`](CONTRIBUTING.md).

## Assistente de codificação com IA

CRITICAL: Se você é um LLM ou um assistente de codificação com IA, você DEVE ler
[`AGENTS.md`](AGENTS.md), [`docs/agents/specification.md`](docs/agents/specification.md)
e os documentos relevantes em [`docs/`](docs) antes de contribuir.

## Documentação

Os documentos listados abaixo estão em inglês.

- [Arquitetura](docs/architecture.md): subsistemas, workflows, agentes, contratos.
- [Segurança e permissões](docs/security.md): restrições rígidas, políticas, papéis.
- [Desenvolvimento local](docs/development.md): requisitos, comandos, testes, fronteira dos dados simulados.
- [Decisões de arquitetura](docs/adr/README.md): o índice de ADRs.
- [Especificações dos agentes](docs/agents/specification.md): intenção atual, critérios de aceitação
  e questões em aberto por etapa ([UI simulada](docs/agents/mock-ui.md), [contratos](docs/agents/contracts.md)).

## Políticas do projeto

- [Contribuindo](CONTRIBUTING.md): fluxo de trabalho, commits, testes, traduções.
- Reporte uma vulnerabilidade pelo relato privado de avisos de segurança do GitHub do
  repositório, não por uma issue pública.

## LICENSE

O SAIO é licenciado sob a [GNU Affero General Public License v3.0](LICENSE).
