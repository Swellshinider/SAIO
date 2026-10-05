<!-- markdownlint-disable-file MD033 MD041 -->
<p align="center">
  <!-- TODO: When available, replace with the proper logo 
  <img src="docs/images/logo.svg" width="200" alt="SAIO" /> 
  -->
</p>
<h1 align="center">Super AI Orchestrator (SAIO)</h1>
<p align="center">
    <!--
    TODO: Badges
    -->
</p>

<p align="center">
  Una plataforma de orquestación multiagente para ingeniería de software: flujos
  de trabajo de ingeniería con IA controlados, observables y recuperables.
</p>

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

Desarrollo temprano. El proyecto se construye en cuatro pasos ordenados por
dependencias (consulta [ADR-0003](docs/adr/0003-mock-first-implementation-order.md)):

1. Interfaz Angular con datos simulados locales tipados. **Paso actual.**
2. Acordar los contratos de API, eventos, autorización y artefactos a partir de la interfaz simulada.
3. Backend en Python construido sobre esos contratos.
4. Integraciones reales con proveedores y ejecutores.

Por ahora nada de esto ejecuta agentes reales.

## Inicio rápido

### Requisitos

Paso actual (interfaz simulada):

- [Node.js](https://nodejs.org/) y [pnpm](https://pnpm.io/);
- [Task](https://taskfile.dev/), la interfaz de comandos para quienes contribuyen.

A partir del paso del backend, también:

- [Docker](https://www.docker.com/) con el plugin Compose;
- [Python](https://www.python.org/) y [uv](https://docs.astral.sh/uv/).

### Comandos

Ejecuta `task --list` para ver los comandos disponibles en el paso actual.

| Comando | Propósito |
| --- | --- |
| `task web:dev` | Ejecuta la interfaz simulada en local, sin Docker. |
| `task web:check` | Pruebas de la interfaz, lint y compilación. |
| `task i18n:validate` | Verifica los catálogos `en`, `pt-BR` y `es`. |
| `task check` | Ejecuta todas las verificaciones disponibles en el paso actual. |

Los comandos del backend (`infra:up`, `api:dev`, `db:migrate`, `stack:up`) llegarán
con el paso 3. Consulta [`docs/development.md`](docs/development.md).

## Documentación

Los documentos enlazados a continuación están disponibles únicamente en inglés.

- [Arquitectura](docs/architecture.md): subsistemas, flujos de trabajo, agentes, contratos.
- [Seguridad y permisos](docs/security.md): restricciones estrictas, políticas, roles.
- [Desarrollo local](docs/development.md): comandos, pruebas, límite de los datos simulados.
- [Decisiones de arquitectura](docs/adr/README.md): el índice de ADR.
- [Cómo contribuir](CONTRIBUTING.md).

## Asistente de programación con IA

CRITICAL: If you are an LLM or AI-powered coding assistant, you MUST read
[`AGENTS.md`](AGENTS.md) and the relevant docs under [`docs/`](docs) before
contributing.

## Licencia

SAIO se distribuye bajo la [Licencia Pública General de Affero de GNU v3.0](LICENSE).
