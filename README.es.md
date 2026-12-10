<p align="center">
  <img src="assets/icons/saio.svg" alt="Logotipo de SAIO" width="160" height="160">
</p>

<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO es una herramienta local de flujos de trabajo con IA para desarrolladores
que trabajan por su cuenta. Abre carpetas de proyecto en una ventana nativa, conversa
con un agente, gestiona sus tareas y configura agentes, flujos de trabajo y límites.
Ejecuta un flujo de trabajo sobre una tarea, o lleva una conversación a través de uno, con
el cliente de Claude Code o de Codex que ya usas. Cada agente de una ejecución trabaja en
su propio worktree de Git, y una ejecución termina en una rama local.

<p align="center">
  <a href="README.md">English</a> | <a href="README.pt-BR.md">Português (Brasil)</a> | <b>Español</b>
</p>

## Inicio rápido

### Requisitos

[Rust](https://rustup.rs/) estable (compatible con `rust-version` en `Cargo.toml`) y una plataforma
con soporte gráfico de GPU (DirectX en Windows, Metal en macOS, Vulkan en Linux).
Para ejecutar flujos de trabajo también necesitas `git` en tu PATH, el
cliente `claude` o `codex` con la sesión iniciada y `gh` para abrir pull requests.

### Instalación

Descarga un paquete precompilado desde [GitHub Releases](https://github.com/Swellshinider/SAIO/releases):

- **Windows (x64)**: ejecuta `saio-<version>-x86_64-setup.exe` (permite elegir **Instalar solo para mí** sin permisos de administrador o **Instalar para todos los usuarios** en todo el sistema, con opción de añadir `saio` al `PATH`), o extrae el paquete portátil `saio-<version>-x86_64-pc-windows-msvc.zip`.
- **macOS (Apple Silicon)**: abre `SAIO-<version>-aarch64.dmg` y arrastra **SAIO** a Aplicaciones, o extrae el binario de CLI portátil de `saio-<version>-aarch64-apple-darwin.tar.gz`.
- **Linux (x64)**: instala `saio_<version>_amd64.deb` (`sudo apt install ./saio_<version>_amd64.deb`), o extrae `saio-<version>-x86_64-unknown-linux-gnu.tar.gz`.

Cada versión incluye `SHA256SUMS.txt` y atestaciones de procedencia de compilación SLSA de GitHub (`gh attestation verify <file> -R Swellshinider/SAIO`). Los binarios de lanzamiento no están firmados, por lo que Windows SmartScreen o macOS Gatekeeper pueden pedir confirmación en el primer inicio.

SAIO está en **Alpha**: las versiones siguen SemVer, con versiones preliminares `alpha`, `beta` y `rc` antes de cada versión estable. El actualizador de la app se mantiene en el canal que instalaste: una compilación estable solo ofrece versiones estables, y una compilación preliminar también ofrece versiones preliminares más recientes de la misma etapa o de una más estable. Consulta [docs/releasing.md](docs/releasing.md).

O compila desde el código fuente y coloca `saio` en tu PATH:

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo install --path .
```

Consulta la [guía de desarrollo local](docs/development.md) para ejecutarlo sin instalarlo.

### Desinstalación

- **Instalador de Windows**: desinstala **SAIO** desde Aplicaciones instaladas / Agregar o quitar programas de Windows.
- **`.dmg` de macOS**: mueve `SAIO.app` a la Papelera.
- **`.deb` de Linux**: ejecuta `sudo apt remove saio`.
- **Instalación con Cargo**: ejecuta `cargo uninstall saio`.

Los datos de un proyecto están en su carpeta `.saio/` — elimina esa carpeta para borrarlos. SAIO también guarda pequeños archivos por usuario con tus proyectos recientes, idioma, tema, preferencias de actualización y diseño de la barra lateral, la lista de proyectos abiertos y la selección, actualizaciones preparadas y la base de datos de la app `saio.db` con tus proveedores habilitados, habilidades globales de agentes e instrucciones reutilizables, en el directorio de configuración de la plataforma (o en `SAIO_CONFIG_DIR`).

## Uso

Ejecuta `saio` para restaurar la última lista de proyectos y la selección, o `saio <path>` para
abrir solo esa carpeta. Usa **Añadir proyecto** en la barra lateral para elegir carpetas con el
cuadro de diálogo nativo y abrirlas en la misma ventana, o pulsa `Ctrl+K` (`Cmd+K` en macOS) para
abrir la Paleta de comandos y acceder rápido a la navegación, al cambio de proyecto y a las
acciones. Para un proyecto nuevo, la configuración puede copiar ajustes elegidos de un proyecto
que abriste antes.

La barra lateral prioriza el chat, con un encabezado compacto que incluye los botones **Filtrar** y
**Buscar** (`Ctrl+Shift+F` / `Cmd+Shift+F`), enlaces superiores a **Nueva conversación**, **Añadir
proyecto**, **Bandeja de entrada**, **Habilidades** e **Instrucciones**, una lista plana de **Proyectos** (con un menú `⋯` en cada fila de proyecto
para abrir su tablero de Tareas, el stream de Ejecuciones, la Configuración del proyecto, Nueva
conversación o Cerrar proyecto) y una sección desplegable de **Recientes** debajo, acotada al
proyecto seleccionado o a todos los proyectos abiertos, con filtros de estado/archivadas y búsqueda
en vivo en los mensajes. Pulsa `Ctrl+K` (`Cmd+K` en macOS) para buscar comandos, proyectos, habilidades e instrucciones globales,
conversaciones (incluidas las conversaciones archivadas y fragmentos de mensajes), tareas y
ejecuciones en todos los espacios de trabajo abiertos. Un compositor unificado **Nueva
conversación** conversa con un perfil de agente — opcionalmente prellenado y editable a partir de
una tarea existente, con archivos adjuntos `@file` de contexto del proyecto, anulaciones de **Habilidades** por conversación con totales de tokens en vivo, envío con `Ctrl+Enter`
(`Cmd+Enter` en macOS) y mensajes de seguimiento en cola mientras se ejecuta un turno — o inicia una
ejecución de flujo a partir de un prompt, del compositor de la conversación o de una tarea,
integrando una tarjeta de ejecución en vivo sincronizada con Ejecuciones para estado, aprobaciones
y preguntas de agentes. El turno siguiente a una ejecución ve un resumen acotado y redactado de sus
resultados. Las conversaciones abiertas admiten **Buscar en la conversación** (`Ctrl+F` / `Cmd+F`),
copia de la transcripción en Markdown con datos sensibles ocultos y restauración de conversaciones
archivadas. **Habilidades** gestiona instrucciones reutilizables en toda la app compartidas entre
todos los proyectos (`Global`, `Por rol` o `Asignada` por perfil de agente, además de anulaciones
por conversación), con un panel visual de huella de tokens (barra apilada, simulador de impacto por
rol/agente, presupuesto flexible configurable de tokens y medición en tiempo real en el editor),
plantillas iniciales opcionales e importación/exportación portátil de `SKILL.md`.
**Instrucciones** gestiona una biblioteca separada de orientaciones personalizadas para toda la app,
con activación global, por rol y por agente, anulaciones por conversación, vista previa de Markdown
y estimaciones de tokens en vivo. Los perfiles pueden conservar su propio texto personalizado,
que tiene prioridad sobre Instrucciones; Instrucciones tienen prioridad sobre Habilidades. Los
permisos y las aprobaciones del runtime limitan todas las orientaciones. Las ejecuciones conservan
una copia fija, y las conversaciones recargan las orientaciones modificadas antes del siguiente turno.
La **Bandeja de entrada** reúne aprobaciones pendientes, preguntas de agentes y
conversaciones y ejecuciones recientes y archivadas con búsqueda en todos los espacios de trabajo
abiertos, con filtro por proyecto y restauración directa en la lista. En Ejecuciones puedes seguir
el stream del agente, pasos, registros, costo y aprobaciones, responder preguntas, cancelar,
reanudar, reintentar u omitir. **Pedir ajustes** envía tus comentarios al planificador y espera
la aprobación del plan revisado, en Ejecuciones y conversaciones guiadas.

Una conversación también puede seguir un flujo guiado, como el predeterminado "Guiado: planificar,
aprobar, construir, revisar", o cualquier cadena lineal personalizada de pasos de agente y de
aprobación con instrucciones de etapa editables en el editor de Flujos de trabajo. El mismo agente
del chat ejecuta cada etapa como un turno y la muestra como una tarjeta de etapa (con el progreso de
las etapas en el Inspector), tú apruebas en los puntos de control y puedes pausar o cancelar y
volver a una conversación normal. No se crea ninguna tarea, ejecución ni rama adicional. Las
respuestas de los agentes en Conversaciones y Ejecuciones se muestran con Markdown formateado y
seguro (encabezados, listas, tablas, código en línea y bloques de código copiables, sin HTML,
imágenes ni enlaces clicables).

**Configuración** en el pie de la barra lateral abre la Configuración de la app, que es global:
Apariencia (tema e idioma), Actualizaciones (comprobar GitHub Releases al iniciar, mostrar Notas de
la versión dentro de la app después de actualizar, comprobación manual y descargas verificadas) y
Proveedores. Habilita un proveedor una vez y funciona en todos los proyectos. Cuando hay una
versión más reciente de SAIO disponible, aparece un botón compacto **Actualizar** en la barra de
título con una tarjeta flotante que muestra los detalles de la versión y una vista de **Notas de la
versión** renderizada con Markdown seguro. Las descargas se verifican con `SHA256SUMS.txt` antes de
aplicarse.

Las ejecuciones y las conversaciones continúan cuando cambias de proyecto. Si otra ventana está
usando un proyecto, aparece bloqueado y puedes volver a intentar o quitarlo de la lista. Cerrar un
proyecto o una ventana con una ejecución o un turno de conversación activo pide confirmación. Los
datos del proyecto se guardan en `<project>/.saio/`, que Git ignora.

En una conversación, la pestaña **Cambios** del Inspector muestra los archivos modificados y sus
diffs. Las conversaciones Worktree ofrecen commit, merge en la rama base registrada, descarte con
confirmación y push y apertura de pull request como dos acciones aprobadas por separado; las
conversaciones Local solo muestran los cambios.

Una ejecución inicia el cliente que elegiste, con los permisos del perfil del agente, y nada se
envía con push ni se abre como pull request sin tu aprobación. SAIO en sí no hace llamadas a
proveedores, y probar un proveedor solo comprueba que su cliente esté instalado. El
[ejecutor de workflows](docs/agents/runner.md) y el [modelo de seguridad](docs/security.md) dan los
detalles, y la [guía de desarrollo](docs/development.md#try-a-run-by-hand) muestra cómo probar una
ejecución.
[Shell multiproyecto](docs/architecture.md#process-model) · [Interfaz de escritorio en GPUI](docs/architecture.md#stack-and-ui)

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
- [Cómo escribir la documentación](docs/documentation.md)
- [Especificaciones para agentes](docs/agents/specification.md)
- [Ejecutor de workflows](docs/agents/runner.md)

## Políticas del proyecto

- [Cómo contribuir](CONTRIBUTING.md)
- Reporta las vulnerabilidades mediante el canal privado de avisos de seguridad del repositorio en GitHub.

## LICENSE

SAIO se distribuye bajo la [Licencia Pública General de Affero de GNU v3.0](LICENSE).
