# Soulsteads Chat Connector

🌐 [English](README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [日本語](README.ja.md) · [Deutsch](README.de.md) · [Bahasa Indonesia](README.id.md) · [Русский](README.ru.md) · [Français](README.fr.md)

Esta es la traducción al español del [README en inglés](README.md), que es la versión de referencia.

<!-- English source: README.md at a10f3b70d9b36fb76d5abb0713f310c49cd614e7 (blob 354d07e4779f0bb8bfc9d7dbbcfca49c7f3c214d). -->

![Chat Connector — Integra el chat en tu aplicación.](assets/masthead.svg)

**[Pruébalo](#try-it) · [Conecta una aplicación](docs/CONNECT-AN-APP.md) · [Todas las guías](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![Licencia: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**Crea una sola integración de chat para varias plataformas.**

Soulsteads Chat Connector es un SDK de Rust para conectar tu propia aplicación a Slack, Telegram, Discord y otras plataformas de chat compatibles. Reutiliza la lógica de gestión de mensajes mientras la biblioteca los recibe, adapta las respuestas y las devuelve a la conversación original. Tu aplicación controla el acceso, el comportamiento y el alojamiento. No es un bot independiente ni un entorno de ejecución de agentes.

[Usa el SDK](#use-it-in-your-app) · [Prueba un ejemplo](#try-it)

[![Banco de pruebas del navegador de escritorio que muestra un paso de herramienta completado, una respuesta con formato y las comprobaciones superadas por el proveedor](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

*En la imagen: el [banco de pruebas local del proveedor web](docs/TEST-HARNESS.md), que utiliza un agente de prueba determinista; no es una aplicación de chat independiente.*

<a name="what-you-can-build"></a>
## Qué puedes crear

- **Un asistente de ayuda para dos públicos.** Permite que tu equipo haga preguntas en Slack y tu comunidad en Discord. Usa la misma lógica de preguntas y respuestas para ambos; las respuestas permanecen en el hilo o mensaje original.
- **Un flujo de chat que maneja archivos.** Permite que alguien envíe una captura de pantalla acompañada de una pregunta y devuelve un informe en la misma conversación. Usa la interfaz común de adjuntos donde esté disponible, en lugar de añadir lógica de envío de archivos para cada aplicación de chat.
- **Progreso que las personas pueden seguir.** Mientras trabaja un agente, muestra un indicador de escritura o una breve actualización de su actividad cuando la plataforma lo permita. Escribe la respuesta una sola vez en Markdown y deja que el conector adapte el formato.
- **Chat dentro de tu propia aplicación.** Usa el proveedor web con la misma lógica de respuesta que las integraciones de chat. Mantienes el control sobre el inicio de sesión, la interfaz del navegador y el historial guardado.

Añade proveedores cuando los necesites sin cambiar cómo decide tu aplicación qué hacer con cada mensaje. Cada proveedor requiere su propia configuración.

<a name="try-it"></a>
## Pruébalo

Explora los indicadores de escritura, las actualizaciones de herramientas y las respuestas con formato en el banco de pruebas local del proveedor web que se muestra arriba.

[Ejecuta el ejemplo de Telegram](docs/RUST-QUICKSTART.md#try-it) para que un bot dedicado responda a un ping privado de un único usuario autorizado.

**Compatibilidad con Linux:** Ubuntu x86-64 y ARM64 superaron las pruebas básicas de los paquetes nativos v0.2.1. El instalador de la suite v0.2.0 se probó en Arch x86-64; los ejecutables Linux v0.2.1 también mostraron su versión en Arch. Se espera que Omarchy funcione con los mismos requisitos (glibc 2.34+, Bash, curl, tar, coreutils y certificados CA), pero no se probó por separado. El comando de la suite instala únicamente las herramientas locales de prueba para desarrolladores en su versión estable fijada; no inicia servicios ni publica un crate.

```bash
curl -fsSL https://raw.githubusercontent.com/soulsteads/soulsteads/main/install.sh | bash -s -- chat-connector
```

<a name="provider-setup"></a>
## Configuración de proveedores

| Aplicación de chat | Recepción | Respuesta | Configuración |
| --- | --- | --- | --- |
| Telegram | Sondeo de Bot API | Mensaje original y tema del foro | [Telegram](docs/TELEGRAM.md) |
| Slack | Webhook firmado de Events API | Hilo original o nuevo hilo iniciado desde el mensaje original | [Slack](docs/SLACK.md) |
| Discord | Bot Gateway | Mensaje original en su canal o hilo | [Discord](docs/DISCORD.md) |
| Mattermost | WebSocket del bot | Canal e hilo originales | [Mattermost](docs/MATTERMOST.md) |
| Matrix | Sincronización incremental en salas sin cifrar a las que se ha unido el cliente | Evento e hilo originales | [Matrix](docs/MATRIX.md) |
| WhatsApp | Webhook firmado de Business Cloud API | Respuesta citada al contacto individual original | [WhatsApp Business](docs/WHATSAPP.md) |
| Chat web | API de proveedor opcional dentro del proceso | Sala o hilo original gestionado por la aplicación | [Chat web](docs/WEB.md) |

<a name="use-it-in-your-app"></a>
## Úsalo en tu aplicación

Consulta la [guía de releases del SDK y recursos de prueba para desarrolladores](docs/RELEASES.md) para obtener los paquetes nativos y el archivo independiente con el código fuente para Cargo.

[Añade el crate y habilita los proveedores que necesites](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [Conecta un proveedor](docs/CONNECT-AN-APP.md) · [Todas las guías](docs/README.md)

Cuando tu aplicación ya pueda enviar una respuesta, añade [intercambio de archivos](docs/ATTACHMENTS.md),
[progreso de agentes](docs/TURNS.md), o [comandos de chat](docs/COMMANDS.md) según lo que necesites.

Cada proveedor necesita su propia configuración de cuenta. Si quieres conectar un agente de programación existente a un chat en lugar de desarrollar una aplicación, considera [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging).

*Parte de la [infraestructura de Soulsteads para equipos de agentes](https://github.com/soulsteads/soulsteads); no requiere ningún otro producto.*

[Apache-2.0](LICENSE).

<!-- Soulsteads project concept and direction: Scott Glover (scottgl@gmail.com). -->
