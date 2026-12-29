<p align="center">
  <img src="assets/icons/saio.svg" alt="Logo do SAIO" width="160" height="160">
</p>

<h1 align="center">Super AI Orchestrator (SAIO)</h1>

O SAIO é um app para computador que coloca agentes de programação com IA para trabalhar nos
seus projetos, do seu jeito. Abra a pasta de um projeto, converse com um agente ou entregue uma
tarefa a ele, usando o cliente do Claude Code, do Codex ou do Antigravity que você já usa. O
SAIO está em **Alpha**.

<p align="center">
  <a href="README.md">English</a> | <b>Português (Brasil)</b> | <a href="README.es.md">Español</a>
</p>

## Início rápido

### Requisitos

- [Git](https://git-scm.com/) e uma pasta de projeto que seja um repositório Git com pelo menos
  um commit.
- [Claude Code](https://claude.com/claude-code), [Codex](https://openai.com/codex/) ou
  [Antigravity CLI](https://antigravity.google/) (`agy` `1.5.x`), instalado e com a sua conta
  conectada. Para executar um modelo no seu próprio computador, o Claude Code com um
  `llama-server` do [llama.cpp](https://github.com/ggml-org/llama.cpp) ou um servidor do
  [LM Studio](https://lmstudio.ai/) ([modelos locais](docs/user-guide.md#use-a-local-model-llamacpp-or-lm-studio)).
- [GitHub CLI](https://cli.github.com/) (`gh`), apenas para abrir pull requests e fazer merge deles.

| | Windows x64 | Linux x64 |
| --- | --- | --- |
| Chat | Sim | Não verificado |
| Execuções de fluxos de trabalho | Sim | Sim |

O chat é verificado no Windows com o Claude Code `2.1.x` e o Codex `0.172.x`.

### Instalação

Baixe o SAIO em [GitHub Releases](https://github.com/Swellshinider/SAIO/releases):

| Plataforma | Arquivo | Depois |
| --- | --- | --- |
| Windows | `saio-<version>-x86_64-setup.exe` | Execute o arquivo |
| Linux | `saio_<version>_amd64.deb` | `sudo apt install ./saio_<version>_amd64.deb` |

Os binários não são assinados, então o Windows pode pedir confirmação na primeira execução. O
[guia de instalação](docs/installation.md) explica os pacotes portáteis, a verificação do
download, as atualizações e a compilação a partir do código-fonte.

### Desinstalação

Remova o SAIO como você remove qualquer app do seu sistema. Os dados dos seus projetos continuam
no disco; veja [como desinstalar](docs/installation.md#uninstall).

## Primeiros passos

1. Abra o SAIO, clique em **Adicionar projeto** e escolha a pasta do seu projeto.
2. Dê um **Nome** ao projeto e clique em **Criar**. O SAIO guarda os dados do projeto em uma pasta
   `.saio/`, que o Git ignora.
3. Abra **Configurações → Provedores** e ative os clientes nativos que você usa em **Assinatura**.
4. Revise ou personalize seus agentes, funções, habilidades e instruções globais em **Agentes**, e
   seus fluxos de trabalho globais em **Fluxos**.
5. Clique em **Nova conversa**, escolha um modelo e o esforço de raciocínio dos seus provedores
   ativos, descreva o que você quer e pressione **Enviar**. Para executar um fluxo de trabalho,
   escolha **Fluxo** e pressione **Executar**.

Veja o guia do usuário para detalhes de configuração e política de fluxos de trabalho do
[Codex](docs/user-guide.md#use-codex-instead-of-claude-code) e do
[Antigravity](docs/user-guide.md#use-antigravity-instead-of-claude-code).

## O que você pode fazer

- **Conversar com um agente** em uma cópia separada do seu projeto — use o modo `/plan` para
  inspecionar e aprovar uma abordagem antes de editar, `/config` para configurar o SAIO e criar
  fluxos de trabalho personalizados sem tocar nos arquivos do projeto, ou `/help` para perguntar
  onde ficam recursos e configurações, e então confira cada arquivo alterado e faça commit, merge
  ou abra um pull request.
- **Definir até onde os agentes vão:** a permissão de push é definida por agente, e cada etapa
  do fluxo de trabalho define se faz push, abre um pull request, aguarda as verificações de CI,
  faz merge e sincroniza a branch base local com ou sem a sua aprovação.
- **Entregar uma tarefa ou entrada avulsa a fluxos de trabalho** com ramificação visual
  **Condição (IF)**, etapas de **Laço** que repetem uma vez por item, dados de etapas anteriores
  inseridos pelo nome, catálogo de etapas com busca, edição inline de etapas e desfazer e refazer.
- **Automatizar com ou sem Git:** fluxos de trabalho que não tocam o controle de versão executam em
  snapshots isolados em `.saio/workspaces/`, com políticas de saída de arquivo por nó (`RunOnly`,
  `AutoWrite`, `AwaitDiffReview`) e preservação de conflitos. Combine agentes, arquivos (JSON,
  CSV/TSV, TXT, MD), transformações de dados, comandos, requisições HTTP autorizadas, GitHub (`gh`)
  e webhooks do Discord.
- **Fixar versões e executar vários fluxos por projeto:** fluxos globais armazenam snapshots
  completos de versão que cada projeto ativa de forma independente, com limites de concorrência por
  projeto, fila FIFO persistente e gatilhos locais unificados (agendamento, observação de arquivos,
  eventos de tarefas, eventos do Git e encadeamento de fluxos) — tudo fica pausado ao reabrir o
  projeto até você clicar em **Retomar**.
- **Trabalhar em vários projetos** em uma só janela, cada um com as próprias tarefas.
- **Reaproveitar agentes, funções, fluxos de trabalho, habilidades e instruções** entre projetos,
  com estimativas de tokens e limites e ferramentas por projeto.
- **Ver o que está esperando por você** na Caixa de entrada.
- **Deixar do seu jeito:** defina as suas próprias funções, agentes, permissões, fluxos de trabalho
  e limites.

O [guia do usuário](docs/user-guide.md) explica cada um desses recursos.

## Seus dados

- Os dados do projeto ficam no seu computador, em `<project>/.saio/`.
- O próprio SAIO não faz chamadas a provedores de IA. Os agentes rodam pelo seu cliente e pela
  sua conta.

O [modelo de segurança](docs/security.md) descreve as permissões e os limites de segurança.

## Desenvolvimento

O SAIO é escrito em Rust. Veja o [guia de desenvolvimento](docs/development.md) para requisitos,
comandos e testes, e o [guia de contribuição](CONTRIBUTING.md) para o fluxo de trabalho do
repositório.

## Assistente de programação com IA

Leia as [instruções para agentes](AGENTS.md), a [especificação](docs/agents/specification.md)
e a documentação relevante para a sua alteração antes de editar o projeto.

## Documentação

Os guias estão em inglês.

Para usar o SAIO:

- [Instalação](docs/installation.md)
- [Guia do usuário](docs/user-guide.md)

Para trabalhar no SAIO:

- [Arquitetura](docs/architecture.md)
- [Segurança e permissões](docs/security.md)
- [Desenvolvimento local](docs/development.md)
- [Versionamento e lançamentos](docs/releasing.md)
- [Especificações](docs/agents/specification.md)
- [Como escrever a documentação](docs/documentation.md)

## Políticas do projeto

- [Como contribuir](CONTRIBUTING.md)
- Relate vulnerabilidades pelo canal privado de avisos de segurança do repositório no GitHub.

## LICENSE

O SAIO é licenciado sob a [GNU Affero General Public License v3.0](LICENSE).
