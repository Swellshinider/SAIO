<h1 align="center">Super AI Orchestrator (SAIO)</h1>

O SAIO é uma ferramenta local de fluxos de trabalho com IA para desenvolvedores
que trabalham por conta própria. O protótipo em Angular permite abrir espaços de
trabalho, consultar tarefas e execuções e configurar cada projeto separadamente.

<p align="center">
  <a href="README.md">English</a> | <b>Português (Brasil)</b> | <a href="README.es.md">Español</a>
</p>

## Início rápido

### Requisitos

Um navegador para usar o protótipo depois de iniciá-lo a partir do código-fonte.

### Instalação

O protótipo está disponível a partir do código-fonte. Consulte o
[guia de desenvolvimento local](docs/development.md#run-from-source).

### Desinstalação

Encerre o servidor de desenvolvimento para fechar o protótipo. As alterações nos
projetos ficam na memória e são descartadas ao recarregar a página.

## Uso

Abra Projetos e escolha um espaço de trabalho. Use Tarefas e Execuções para
explorar os exemplos ou abra Configurações para editar o projeto. Ao criar um
projeto, você pode copiar as configurações que escolher de outro projeto e
editar a cópia de forma independente.

Todos os dados dos projetos e as execuções são simulados. O runtime local planejado
permitirá rodar uma instância do SAIO por projeto na mesma máquina.
[Decisão de arquitetura](docs/adr/0007-local-solo-projects.md)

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

## Políticas do projeto

- [Como contribuir](CONTRIBUTING.md)
- Relate vulnerabilidades pelo canal privado de avisos de segurança do repositório no GitHub.

## LICENSE

O SAIO é licenciado sob a [GNU Affero General Public License v3.0](LICENSE).
