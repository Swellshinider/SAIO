<p align="center">
  <img src="assets/icons/saio.svg" alt="Logotipo de SAIO" width="160" height="160">
</p>

<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO es una aplicación de escritorio que pone a agentes de programación con IA a trabajar en tus
proyectos, a tu manera. Abre la carpeta de un proyecto, conversa con un agente o encárgale una
tarea y después revisa lo que cambió. SAIO usa el cliente de Claude Code, de Codex o de Antigravity
que ya tienes, es gratuito y de código abierto. SAIO está en **Beta**.

<p align="center">
  <a href="README.md">English</a> | <a href="README.pt-BR.md">Português (Brasil)</a> | <b>Español</b>
</p>

<p align="center">
  <img src="docs/images/workflow.png" alt="Un flujo de trabajo abierto en el editor de SAIO" width="900">
</p>

## Descarga

Abre la [página de lanzamientos](https://github.com/Swellshinider/SAIO/releases), elige la versión
de la parte superior y descarga el archivo para tu sistema desde **Assets**:

| Sistema | Archivo | Después |
| --- | --- | --- |
| Windows (x64) | `saio-<version>-x86_64-setup.exe` | Ejecútalo y sigue el instalador |
| Ubuntu 24.04, Debian 13 o posterior (x64) | `saio_<version>_amd64.deb` | `sudo apt install ./saio_<version>_amd64.deb` |

**¿Windows muestra el mensaje "Windows protegió su PC"?** El instalador no tiene firma digital. Si
lo descargaste desde la página anterior, haz clic en **Más información** y luego en **Ejecutar de
todas formas**. Antes puedes [verificar la descarga](docs/installation.md#verify-a-download).

SAIO te avisa cuando hay una versión más reciente disponible. La
[guía de instalación](docs/installation.md) explica las versiones portátiles, las actualizaciones y
[cómo desinstalar](docs/installation.md#uninstall).

## Lo que necesitas

- [Git](https://git-scm.com/) 2.40 o posterior y una carpeta de proyecto que sea un repositorio Git
  con al menos un commit.
- Un cliente de IA, instalado y con la sesión iniciada:
  [Claude Code](https://claude.com/claude-code), [Codex](https://openai.com/codex/) o
  [Antigravity CLI](https://antigravity.google/) (`agy` `1.5.x`). Para ejecutar un modelo en tu
  propio equipo, usa Claude Code con un
  [servidor de llama.cpp o de LM Studio](docs/user-guide.md#use-a-local-model-llamacpp-or-lm-studio).
- [GitHub CLI](https://cli.github.com/) (`gh`), solo para abrir pull requests y hacer merge de ellos.

| | Windows | Linux |
| --- | --- | --- |
| Chat | Sí | Sin verificar |
| Ejecuciones de flujos de trabajo | Sí | Sí |

El chat está verificado en Windows con Claude Code `2.1.x` y Codex `0.172.x`.

## Primeros pasos

1. Abre SAIO, haz clic en **Añadir proyecto** y elige la carpeta de tu proyecto.
2. Ponle un **Nombre** al proyecto y haz clic en **Crear**.
3. Abre **Configuración → Proveedores** y activa el cliente de IA que usas en **Suscripción**.
4. Haz clic en **Nueva conversación**, elige un modelo, describe lo que quieres y pulsa **Enviar**.
   El agente edita tus archivos directamente; elige **Worktree** para darle una copia aparte.
5. Revisa los archivos que cambió el agente y haz el commit. En una conversación en **Worktree**
   también puedes hacer merge o abrir un pull request.

Codex y Antigravity necesitan algunos ajustes adicionales para ejecutar flujos de trabajo. Consulta
en la guía de usuario las secciones de [Codex](docs/user-guide.md#use-codex-instead-of-claude-code)
y [Antigravity](docs/user-guide.md#use-antigravity-instead-of-claude-code).

## Lo que puedes hacer

- **Conversar con un agente** en la carpeta de tu proyecto o en una copia aparte. Escribe `/plan`
  para aprobar un enfoque antes de que se edite nada.
- **Crear flujos de trabajo** en un editor visual: encadena agentes, comandos, archivos, condiciones
  y bucles, y ejecútalos en una tarea.
- **Automatizar** flujos de trabajo según un horario, cuando cambian archivos o cuando ocurre un
  evento de tareas o de Git.
- **Mantener el control:** elige qué puede hacer cada agente y aprueba los pushes, pull requests y
  merges antes de que ocurran, o deja que sigan por su cuenta.
- **Trabajar en varios proyectos** en una sola ventana y ver en la **Bandeja de entrada** lo que
  está esperando por ti.
- **Hacerlo tuyo** con tus propios agentes, roles, habilidades, instrucciones y límites de gasto.

La [guía de usuario](docs/user-guide.md) explica cada una de estas funciones (en inglés).

## Tus datos

- Los datos del proyecto se quedan en tu equipo, en una carpeta `.saio/` dentro de cada proyecto, que
  Git ignora.
- SAIO en sí no hace llamadas a proveedores de IA. Los agentes se ejecutan con tu propio cliente y
  tu cuenta, según los términos y precios de ese proveedor.

El [modelo de seguridad](docs/security.md) describe los permisos y los límites de seguridad.

## Ayuda

- En una conversación, escribe `/help` para preguntar dónde está una función o un ajuste, o
  `/config` para que SAIO se configure por ti.
- ¿Encontraste un error o tienes una idea?
  [Abre un issue](https://github.com/Swellshinider/SAIO/issues).
- ¿Encontraste una vulnerabilidad?
  [Repórtala en privado](https://github.com/Swellshinider/SAIO/security/advisories/new), no en un
  issue.

## Para desarrolladores

SAIO es una aplicación de escritorio nativa escrita en Rust con GPUI. Para ejecutarla desde el
código fuente necesitas [Rust](https://rustup.rs/) stable y, en Linux, las bibliotecas indicadas en
la [guía de desarrollo](docs/development.md#requirements):

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo run
```

Lee la [guía de contribución](CONTRIBUTING.md) antes de abrir un pull request. Los asistentes de
programación con IA siguen las [instrucciones para agentes](AGENTS.md).

- [Desarrollo local](docs/development.md)
- [Arquitectura](docs/architecture.md)
- [Especificaciones](docs/agents/specification.md)
- [Seguridad y permisos](docs/security.md)
- [Versionado y lanzamientos](docs/releasing.md)
- [Cómo escribir la documentación](docs/documentation.md)

## Licencia

SAIO se distribuye bajo la [Licencia Pública General de Affero de GNU v3.0](LICENSE).
