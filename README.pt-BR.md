<p align="center">
  <img src="assets/icons/saio.svg" alt="Logo do SAIO" width="160" height="160">
</p>

<h1 align="center">Super AI Orchestrator (SAIO)</h1>

O SAIO é um app para computador que coloca agentes de programação com IA para trabalhar nos seus
projetos, do seu jeito. Abra a pasta de um projeto, converse com um agente ou entregue uma tarefa
a ele e depois revise o que ele alterou. O SAIO usa o cliente do Claude Code, do Codex ou do
Antigravity que você já tem, é gratuito e tem código aberto. O SAIO está em **Beta**.

<p align="center">
  <a href="README.md">English</a> | <b>Português (Brasil)</b> | <a href="README.es.md">Español</a>
</p>

<p align="center">
  <img src="docs/images/workflow.png" alt="Um fluxo de trabalho aberto no editor do SAIO" width="900">
</p>

## Download

Abra a [página de lançamentos](https://github.com/Swellshinider/SAIO/releases), escolha a versão no
topo e baixe o arquivo do seu sistema em **Assets**:

| Sistema | Arquivo | Depois |
| --- | --- | --- |
| Windows (x64) | `saio-<version>-x86_64-setup.exe` | Execute o arquivo e siga o instalador |
| Ubuntu 24.04, Debian 13 ou superior (x64) | `saio_<version>_amd64.deb` | `sudo apt install ./saio_<version>_amd64.deb` |

**O Windows mostra a mensagem "O Windows protegeu o computador"?** O instalador não tem assinatura
digital. Se você o baixou da página acima, clique em **Mais informações** e depois em **Executar
assim mesmo**. Antes disso, você pode
[verificar o download](docs/installation.md#verify-a-download).

O SAIO avisa quando há uma versão mais recente disponível. O
[guia de instalação](docs/installation.md) explica as versões portáteis, as atualizações e
[como desinstalar](docs/installation.md#uninstall).

## Do que você precisa

- [Git](https://git-scm.com/) 2.40 ou superior e uma pasta de projeto que seja um repositório Git
  com pelo menos um commit.
- Um cliente de IA, instalado e com a sua conta conectada:
  [Claude Code](https://claude.com/claude-code), [Codex](https://openai.com/codex/) ou
  [Antigravity CLI](https://antigravity.google/) (`agy` `1.5.x`). Para executar um modelo no seu
  próprio computador, use o Claude Code com um
  [servidor do llama.cpp ou do LM Studio](docs/user-guide.md#use-a-local-model-llamacpp-or-lm-studio).
- [GitHub CLI](https://cli.github.com/) (`gh`), apenas para abrir pull requests e fazer merge deles.

| | Windows | Linux |
| --- | --- | --- |
| Chat | Sim | Não verificado |
| Execuções de fluxos de trabalho | Sim | Sim |

O chat é verificado no Windows com o Claude Code `2.1.x` e o Codex `0.172.x`.

## Primeiros passos

1. Abra o SAIO, clique em **Adicionar projeto** e escolha a pasta do seu projeto.
2. Dê um **Nome** ao projeto e clique em **Criar**.
3. Abra **Configurações → Provedores** e ative o cliente de IA que você usa em **Assinatura**.
4. Clique em **Nova conversa**, escolha um modelo, descreva o que você quer e pressione **Enviar**.
   O agente edita os seus arquivos diretamente; escolha **Worktree** para dar a ele uma cópia
   separada.
5. Confira os arquivos que o agente alterou e faça o commit. Em uma conversa em **Worktree**, você
   também pode fazer merge ou abrir um pull request.

O Codex e o Antigravity precisam de algumas configurações extras para executar fluxos de trabalho.
Veja no guia do usuário as seções do [Codex](docs/user-guide.md#use-codex-instead-of-claude-code) e
do [Antigravity](docs/user-guide.md#use-antigravity-instead-of-claude-code).

## O que você pode fazer

- **Conversar com um agente** na pasta do seu projeto ou em uma cópia separada dela. Digite `/plan`
  para aprovar uma abordagem antes de qualquer edição.
- **Montar fluxos de trabalho** em um editor visual: encadeie agentes, comandos, arquivos, condições
  e laços, e execute tudo em uma tarefa.
- **Automatizar** fluxos de trabalho em horários agendados, quando arquivos mudam ou quando acontece
  um evento de tarefa ou do Git.
- **Manter o controle:** escolha o que cada agente pode fazer e aprove pushes, pull requests e
  merges antes que aconteçam, ou deixe que sigam por conta própria.
- **Trabalhar em vários projetos** em uma só janela e ver na **Caixa de entrada** o que está
  esperando por você.
- **Deixar do seu jeito** com os seus próprios agentes, funções, habilidades, instruções e limites
  de gastos.

O [guia do usuário](docs/user-guide.md) explica cada um desses recursos (em inglês).

## Seus dados

- Os dados do projeto ficam no seu computador, em uma pasta `.saio/` dentro de cada projeto, que o
  Git ignora.
- O próprio SAIO não faz chamadas a provedores de IA. Os agentes rodam pelo seu cliente e pela sua
  conta, de acordo com os termos e preços do provedor.

O [modelo de segurança](docs/security.md) descreve as permissões e os limites de segurança.

## Ajuda

- Em uma conversa, digite `/help` para perguntar onde fica um recurso ou uma configuração, ou
  `/config` para que o SAIO seja configurado para você.
- Encontrou um bug ou tem uma ideia? [Abra uma issue](https://github.com/Swellshinider/SAIO/issues).
- Encontrou uma vulnerabilidade?
  [Relate em particular](https://github.com/Swellshinider/SAIO/security/advisories/new), não em uma
  issue.

## Para desenvolvedores

O SAIO é um app nativo para computador escrito em Rust com GPUI. Para executá-lo a partir do
código-fonte, você precisa do [Rust](https://rustup.rs/) stable e, no Linux, das bibliotecas
listadas no [guia de desenvolvimento](docs/development.md#requirements):

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo run
```

Leia o [guia de contribuição](CONTRIBUTING.md) antes de abrir um pull request. Assistentes de
programação com IA seguem as [instruções para agentes](AGENTS.md).

- [Desenvolvimento local](docs/development.md)
- [Arquitetura](docs/architecture.md)
- [Especificações](docs/agents/specification.md)
- [Segurança e permissões](docs/security.md)
- [Versionamento e lançamentos](docs/releasing.md)
- [Como escrever a documentação](docs/documentation.md)

## Licença

O SAIO é licenciado sob a [GNU Affero General Public License v3.0](LICENSE).
