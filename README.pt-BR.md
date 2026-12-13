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
  conectada.
- [GitHub CLI](https://cli.github.com/) (`gh`), apenas para abrir pull requests e fazer merge deles.

| | Windows x64 | macOS 13+ (Apple Silicon) | Linux x64 |
| --- | --- | --- | --- |
| Chat e conversas guiadas | Sim | Não | Não |
| Execuções de fluxos de trabalho | Sim | Sim | Sim |

O chat e as conversas guiadas são verificados no Windows com o Claude Code `2.1.x` e o Codex `0.172.x`.

### Instalação

Baixe o SAIO em [GitHub Releases](https://github.com/Swellshinider/SAIO/releases):

| Plataforma | Arquivo | Depois |
| --- | --- | --- |
| Windows | `saio-<version>-x86_64-setup.exe` | Execute o arquivo |
| macOS | `SAIO-<version>-aarch64.dmg` | Arraste o **SAIO** para Aplicativos |
| Linux | `saio_<version>_amd64.deb` | `sudo apt install ./saio_<version>_amd64.deb` |

Os binários não são assinados, então o Windows ou o macOS podem pedir confirmação na primeira
execução. O [guia de instalação](docs/installation.md) explica os pacotes portáteis, a
verificação do download, as atualizações e a compilação a partir do código-fonte.

### Desinstalação

Remova o SAIO como você remove qualquer app do seu sistema. Os dados dos seus projetos continuam
no disco; veja [como desinstalar](docs/installation.md#uninstall).

## Primeiros passos

1. Abra o SAIO, clique em **Adicionar projeto** e escolha a pasta do seu projeto.
2. Dê um **Nome** ao projeto e clique em **Criar**. O SAIO guarda os dados dele em uma pasta
   `.saio/`, que o Git ignora.
3. Abra **Configurações → Provedores** e ative o Claude Code, o Codex ou o Antigravity.
4. Clique em **Nova conversa**, escolha um agente, descreva o que você quer e pressione
   **Enviar**. No macOS e no Linux, escolha **Fluxo** e pressione **Executar**.

Os agentes padrão usam o Claude Code. Se você usa outro cliente, troque-os como explica o
guia do usuário para o [Codex](docs/user-guide.md#use-codex-instead-of-claude-code) ou o
[Antigravity](docs/user-guide.md#use-antigravity-instead-of-claude-code).

## O que você pode fazer

- **Conversar com um agente** em uma cópia separada do seu projeto, conferir cada arquivo
  alterado e então fazer commit, merge ou abrir um pull request.
- **Seguir um fluxo de trabalho guiado:** planejar, aprovar, construir, revisar.
- **Definir até onde os agentes vão:** a permissão de push é definida por agente, e cada etapa
  do fluxo de trabalho define se faz push, abre e faz merge do pull request com ou sem a sua
  aprovação.
- **Entregar uma tarefa a uma equipe de agentes** e acompanhar a execução: etapas, logs, custo
  e perguntas.
- **Trabalhar em vários projetos** em uma só janela, cada um com as próprias tarefas.
- **Reaproveitar habilidades e instruções** entre projetos, com estimativas de tokens.
- **Ver o que está esperando por você** na Caixa de entrada.
- **Deixar do seu jeito:** defina os seus próprios agentes, permissões, fluxos de trabalho e
  limites.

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
