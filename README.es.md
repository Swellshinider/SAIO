<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO es una plataforma de orquestación multiagente para ingeniería de software: flujos
de trabajo de ingeniería con IA controlados, observables y recuperables.

<p align="center">
  <a href="README.md">English</a> | <a href="README.pt-BR.md">Português (Brasil)</a> | <b>Español</b>
</p>

## Qué es SAIO

SAIO coordina agentes de IA, modelos, proveedores, repositorios, ejecutores en
entornos aislados (sandbox) y puntos de aprobación humana para realizar trabajo de
ingeniería de software. Es un motor de flujos de trabajo con un entorno de
ejecución de agentes, no una cadena de llamadas a LLM codificadas de forma fija.

> Los agentes razonan. El motor de orquestación controla. Las políticas restringen.
> Los artefactos comunican. Los ejecutores ejecutan. Los humanos autorizan.

Funciona tanto para un solo desarrollador como para un equipo: los mismos roles de
proyecto, aprobaciones atribuidas e historial de auditoría se aplican a ambos. Es
independiente del proveedor, y cada acción de un agente está limitada por permisos
explícitos y queda registrada.

## Estado

Desarrollo temprano, construido en cuatro pasos ordenados por dependencias (consulta
[ADR-0003](docs/adr/0003-mock-first-implementation-order.md)):

1. Interfaz Angular con datos simulados locales tipados. **Paso actual, en cierre:**
   las 12 áreas son navegables con datos simulados y una revisión final precede al paso 2.
2. Acordar los contratos de API, eventos, autorización y artefactos a partir de la interfaz simulada.
3. Backend en Python construido sobre esos contratos.
4. Integraciones reales con proveedores y ejecutores.

Por ahora nada de esto ejecuta agentes reales.

## Inicio rápido

### Requisitos

SAIO aún no se publica como paquete ni imagen, y nada real es ejecutable más allá de la
interfaz simulada: no hay backend, conexión con proveedores ni ejecución de agentes. Para
probar la simulación debes ejecutarla desde el código fuente; consulta [Desarrollo](#desarrollo).

### Instalación

No hay un canal de instalación publicado. SAIO se ejecuta solo desde un clon de este
repositorio; consulta [`docs/development.md`](docs/development.md).

### Desinstalación

No aplica. Elimina el clon. No se instala nada fuera de él.

## Desarrollo

Ejecutar desde el código fuente requiere [Node.js](https://nodejs.org/), [pnpm](https://pnpm.io/) y
[Task](https://taskfile.dev/). Inicia la interfaz simulada con:

```sh
task web:dev
```

Los requisitos, la lista completa de comandos y el límite de los datos simulados están en
[`docs/development.md`](docs/development.md). Cómo contribuir está en
[`CONTRIBUTING.md`](CONTRIBUTING.md).

## Asistente de programación con IA

CRITICAL: Si eres un LLM o un asistente de programación con IA, DEBES leer
[`AGENTS.md`](AGENTS.md), [`docs/agents/specification.md`](docs/agents/specification.md)
y la documentación relevante en [`docs/`](docs) antes de contribuir.

## Documentación

Los documentos enlazados a continuación están disponibles únicamente en inglés.

- [Arquitectura](docs/architecture.md): subsistemas, flujos de trabajo, agentes, contratos.
- [Seguridad y permisos](docs/security.md): restricciones estrictas, políticas, roles.
- [Desarrollo local](docs/development.md): requisitos, comandos, pruebas, límite de los datos simulados.
- [Decisiones de arquitectura](docs/adr/README.md): el índice de ADR.
- [Especificaciones de los agentes](docs/agents/specification.md): intención actual, criterios de aceptación
  y preguntas abiertas por paso ([interfaz simulada](docs/agents/mock-ui.md), [contratos](docs/agents/contracts.md)).

## Políticas del proyecto

- [Cómo contribuir](CONTRIBUTING.md): flujo de trabajo, commits, pruebas, traducciones.
- Reporta una vulnerabilidad mediante el reporte privado de avisos de seguridad de GitHub
  del repositorio, no mediante un issue público.

## LICENSE

SAIO se distribuye bajo la [Licencia Pública General de Affero de GNU v3.0](LICENSE).
