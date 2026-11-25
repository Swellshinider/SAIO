<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO es una herramienta local de flujos de trabajo con IA para desarrolladores
que trabajan por su cuenta. El prototipo en Angular permite abrir espacios de
trabajo, consultar tareas y ejecuciones y configurar cada proyecto por separado.

<p align="center">
  <a href="README.md">English</a> | <a href="README.pt-BR.md">Português (Brasil)</a> | <b>Español</b>
</p>

## Inicio rápido

### Requisitos

Un navegador para usar el prototipo después de iniciarlo desde el código fuente.

### Instalación

El prototipo está disponible desde el código fuente. Consulta la
[guía de desarrollo local](docs/development.md#run-from-source).

### Desinstalación

Detén el servidor de desarrollo para cerrar el prototipo. Los cambios en los
proyectos se guardan en memoria y se descartan al recargar la página.

## Uso

Abre Proyectos y elige un espacio de trabajo. Usa Tareas y Ejecuciones para
explorar los ejemplos o abre Configuración para editar el proyecto. Al crear un
proyecto, puedes elegir qué ajustes copiar de otro proyecto y editar la copia
de forma independiente.

Todos los datos de los proyectos y las ejecuciones son simulados. El entorno de
ejecución local previsto permitirá iniciar una instancia de SAIO por proyecto en
la misma máquina. [Decisión de arquitectura](docs/adr/0007-local-solo-projects.md)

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

## Políticas del proyecto

- [Cómo contribuir](CONTRIBUTING.md)
- Reporta las vulnerabilidades mediante el canal privado de avisos de seguridad del repositorio en GitHub.

## LICENSE

SAIO se distribuye bajo la [Licencia Pública General de Affero de GNU v3.0](LICENSE).
