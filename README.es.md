<p align="center">
  <img src="assets/icons/saio.svg" alt="Logotipo de SAIO" width="160" height="160">
</p>

<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO es una aplicación de escritorio que pone a agentes de programación con IA a trabajar en tus
proyectos, a tu manera. Abre la carpeta de un proyecto, conversa con un agente o encárgale una
tarea, usando el cliente de Claude Code, de Codex o de Antigravity que ya usas. SAIO está en
**Alpha**.

<p align="center">
  <a href="README.md">English</a> | <a href="README.pt-BR.md">Português (Brasil)</a> | <b>Español</b>
</p>

## Inicio rápido

### Requisitos

- [Git](https://git-scm.com/) y una carpeta de proyecto que sea un repositorio Git con al menos
  un commit.
- [Claude Code](https://claude.com/claude-code), [Codex](https://openai.com/codex/) o
  [Antigravity CLI](https://antigravity.google/) (`agy` `1.5.x`), instalado y con la sesión
  iniciada. Para ejecutar un modelo en tu propio equipo, Claude Code con un
  `llama-server` de [llama.cpp](https://github.com/ggml-org/llama.cpp) o un servidor de
  [LM Studio](https://lmstudio.ai/) ([modelos locales](docs/user-guide.md#use-a-local-model-llamacpp-or-lm-studio)).
- [GitHub CLI](https://cli.github.com/) (`gh`), solo para abrir pull requests y hacer merge de ellos.

| | Windows x64 | Linux x64 |
| --- | --- | --- |
| Chat | Sí | Sin verificar |
| Ejecuciones de flujos de trabajo | Sí | Sí |

El chat está verificado en Windows con Claude Code `2.1.x` y Codex `0.172.x`.

### Instalación

Descarga SAIO desde [GitHub Releases](https://github.com/Swellshinider/SAIO/releases):

| Plataforma | Archivo | Después |
| --- | --- | --- |
| Windows | `saio-<version>-x86_64-setup.exe` | Ejecútalo |
| Linux | `saio_<version>_amd64.deb` | `sudo apt install ./saio_<version>_amd64.deb` |

Los binarios no están firmados, así que Windows puede pedir confirmación en el primer inicio. La
[guía de instalación](docs/installation.md) explica los paquetes portátiles, la verificación de
la descarga, las actualizaciones y la compilación desde el código fuente.

### Desinstalación

Quita SAIO como quitas cualquier aplicación de tu sistema. Los datos de tus proyectos siguen en
el disco; consulta [cómo desinstalar](docs/installation.md#uninstall).

## Primeros pasos

1. Abre SAIO, haz clic en **Añadir proyecto** y elige la carpeta de tu proyecto.
2. Ponle un **Nombre** al proyecto y haz clic en **Crear**. SAIO guarda los datos del proyecto en
   una carpeta `.saio/` que Git ignora.
3. Abre **Configuración → Proveedores** y activa los clientes nativos que usas en **Suscripción**.
4. Revisa o personaliza tus agentes, roles, habilidades e instrucciones globales en **Agentes**, y
   tus flujos de trabajo globales en **Flujos**.
5. Haz clic en **Nueva conversación**, elige un modelo y el esfuerzo de razonamiento de tus
   proveedores activos, describe lo que quieres y pulsa **Enviar**. Para ejecutar un flujo de
   trabajo, elige **Flujo** y pulsa **Ejecutar**.

Consulta la guía de usuario para ver los detalles de configuración y de política de flujos de
trabajo de [Codex](docs/user-guide.md#use-codex-instead-of-claude-code) y
[Antigravity](docs/user-guide.md#use-antigravity-instead-of-claude-code).

## Lo que puedes hacer

- **Conversar con un agente** sobre una copia aparte de tu proyecto — usa el modo `/plan` para
  inspeccionar y aprobar un enfoque antes de editar, `/config` para configurar SAIO y crear flujos
  de trabajo personalizados sin tocar los archivos del proyecto, o `/help` para preguntar dónde
  están las funciones y los ajustes, y luego revisa cada archivo modificado y haz commit, merge o
  abre un pull request.
- **Decidir hasta dónde llegan los agentes:** el permiso de push se define por agente, y cada
  paso del flujo de trabajo define si hace push, abre un pull request, espera las comprobaciones
  de CI, hace merge y sincroniza la rama base local con o sin tu aprobación.
- **Encargar una tarea o una entrada ad hoc a flujos de trabajo** con ramificación visual
  **Condición (IF)**, pasos de **Bucle** que se repiten una vez por elemento, datos de pasos
  anteriores insertados por nombre, catálogo de pasos con búsqueda, edición en línea de pasos y
  deshacer y rehacer.
- **Automatizar con o sin Git:** los flujos de trabajo que no tocan el control de versiones se
  ejecutan en instantáneas aisladas en `.saio/workspaces/`, con políticas de salida de archivos por
  nodo (`RunOnly`, `AutoWrite`, `AwaitDiffReview`) y preservación de conflictos. Combina agentes,
  archivos (JSON, CSV/TSV, TXT, MD), transformaciones de datos, comandos, solicitudes HTTP
  autorizadas, GitHub (`gh`) y webhooks de Discord.
- **Fijar versiones y ejecutar varios flujos por proyecto:** los flujos globales guardan
  instantáneas completas de versión que cada proyecto activa de forma independiente, con límites de
  concurrencia por proyecto, una cola FIFO persistente y disparadores locales unificados
  (programación, vigilancia de archivos, eventos de tareas, eventos de Git y encadenamiento de
  flujos) — todo queda en pausa al reabrir el proyecto hasta que haces clic en **Reanudar**.
- **Trabajar en varios proyectos** en una sola ventana, cada uno con sus propias tareas.
- **Reutilizar agentes, roles, flujos de trabajo, habilidades e instrucciones** entre proyectos,
  con estimaciones de tokens y límites y herramientas por proyecto.
- **Ver lo que está esperando por ti** en la Bandeja de entrada.
- **Hacerlo tuyo:** define tus propios roles, agentes, permisos, flujos de trabajo y límites.

La [guía de usuario](docs/user-guide.md) explica cada una de estas funciones.

## Tus datos

- Los datos del proyecto se quedan en tu equipo, en `<project>/.saio/`.
- SAIO en sí no hace llamadas a proveedores de IA. Los agentes se ejecutan con tu propio cliente
  y tu cuenta.

El [modelo de seguridad](docs/security.md) describe los permisos y los límites de seguridad.

## Desarrollo

SAIO está escrito en Rust. Consulta la [guía de desarrollo](docs/development.md) para ver los
requisitos, los comandos y las pruebas, y la [guía de contribución](CONTRIBUTING.md) para conocer
el flujo de trabajo del repositorio.

## Asistente de programación con IA

Lee las [instrucciones para agentes](AGENTS.md), la [especificación](docs/agents/specification.md)
y la documentación pertinente para tu cambio antes de editar el proyecto.

## Documentación

Las guías están en inglés.

Para usar SAIO:

- [Instalación](docs/installation.md)
- [Guía de usuario](docs/user-guide.md)

Para trabajar en SAIO:

- [Arquitectura](docs/architecture.md)
- [Seguridad y permisos](docs/security.md)
- [Desarrollo local](docs/development.md)
- [Versionado y lanzamientos](docs/releasing.md)
- [Especificaciones](docs/agents/specification.md)
- [Cómo escribir la documentación](docs/documentation.md)

## Políticas del proyecto

- [Cómo contribuir](CONTRIBUTING.md)
- Reporta las vulnerabilidades mediante el canal privado de avisos de seguridad del repositorio en GitHub.

## LICENSE

SAIO se distribuye bajo la [Licencia Pública General de Affero de GNU v3.0](LICENSE).
