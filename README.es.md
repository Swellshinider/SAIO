<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO es una herramienta local de flujos de trabajo con IA para desarrolladores
que trabajan por su cuenta. Abre la carpeta de un proyecto en una ventana nativa,
conserva sus tareas y configura sus agentes, flujos de trabajo, proveedores y
límites, y ejecuta un flujo de trabajo sobre una tarea con el cliente de Claude Code o de Codex
que ya usas. Cada agente trabaja en su propio worktree de Git, y una ejecución termina en una
rama local.

<p align="center">
  <a href="README.md">English</a> | <a href="README.pt-BR.md">Português (Brasil)</a> | <b>Español</b>
</p>

## Inicio rápido

### Requisitos

[Rust](https://rustup.rs/) estable y una plataforma con un controlador gráfico compatible con wgpu.
Para ejecutar flujos de trabajo también necesitas `git` en tu PATH, el
cliente `claude` o `codex` con la sesión iniciada y `gh` para abrir pull requests.

### Instalación

Compila desde el código fuente y coloca `saio` en tu PATH:

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo install --path .
```

Consulta la [guía de desarrollo local](docs/development.md) para ejecutarlo sin instalarlo.

### Desinstalación

Ejecuta `cargo uninstall saio`. Los datos de un proyecto están en su carpeta `.saio/`. Elimina
esa carpeta para borrarlos. SAIO también guarda un pequeño archivo por usuario con tus proyectos
recientes, el idioma y el diseño de la barra lateral.

## Uso

Ejecuta `saio` dentro de la carpeta de un proyecto, o `saio <path>` para abrir otra. La primera vez,
SAIO pregunta si debe crear el proyecto y puede copiar ajustes elegidos de un proyecto que abriste
antes. Después puedes gestionar las tareas en un tablero y, en Configuración, los agentes, flujos de
trabajo, proveedores y límites. La pestaña Ejecuciones inicia un flujo de trabajo sobre una tarea,
muestra sus pasos, registros, costo y aprobaciones, y te permite aprobar, rechazar, responder a una
pregunta de un agente o dejar que decida, cancelar, reanudar, reintentar u omitir. Cada carpeta
se abre en su propia ventana, así que puede haber varios proyectos abiertos a la vez. Los datos
del proyecto se guardan en `<project>/.saio/`, que Git ignora.

Una ejecución inicia el cliente que elegiste, con los permisos del perfil del agente, y nada se
envía con push ni se abre como pull request sin tu aprobación. SAIO en sí no hace llamadas a
proveedores, y probar un proveedor solo comprueba que su cliente esté instalado. El
[ejecutor de workflows](docs/agents/runner.md) y el [modelo de seguridad](docs/security.md) dan los
detalles, y la [guía de desarrollo](docs/development.md#try-a-run-by-hand) muestra cómo probar una
ejecución.
[Decisión de arquitectura](docs/adr/0008-native-rust-desktop-app.md)

## Desarrollo

Consulta la [guía de desarrollo](docs/development.md) para ver los requisitos,
los comandos y las pruebas, y la [guía de contribución](CONTRIBUTING.md) para
conocer el flujo de trabajo del repositorio.

## Asistente de programación con IA

Lee las [instrucciones para agentes](AGENTS.md), la [especificación](docs/agents/specification.md)
y la documentación pertinente para el cambio antes de editar el proyecto.

## Documentación

Los documentos enlazados a continuación están disponibles en inglés.

- [Arquitectura](docs/architecture.md)
- [Seguridad y permisos](docs/security.md)
- [Desarrollo local](docs/development.md)
- [Decisiones de arquitectura](docs/adr/README.md)
- [Especificaciones para agentes](docs/agents/specification.md)
- [Ejecutor de workflows](docs/agents/runner.md)

## Políticas del proyecto

- [Cómo contribuir](CONTRIBUTING.md)
- Reporta las vulnerabilidades mediante el canal privado de avisos de seguridad del repositorio en GitHub.

## LICENSE

SAIO se distribuye bajo la [Licencia Pública General de Affero de GNU v3.0](LICENSE).
