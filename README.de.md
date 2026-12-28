# Soulsteads Chat Connector

🌐 [English](README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [日本語](README.ja.md) · [Deutsch](README.de.md) · [Bahasa Indonesia](README.id.md) · [Русский](README.ru.md) · [Français](README.fr.md)

Dies ist die deutsche Übersetzung der [englischen README](README.md), die maßgeblich bleibt.

<!-- English source: README.md at a10f3b70d9b36fb76d5abb0713f310c49cd614e7 (blob 354d07e4779f0bb8bfc9d7dbbcfca49c7f3c214d). -->

![Chat Connector — Integriere Chat in deine Anwendung.](assets/masthead.svg)

**[Ausprobieren](#try-it) · [Anwendung verbinden](docs/CONNECT-AN-APP.md) · [Alle Anleitungen](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![Lizenz: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**Entwickle eine Chat-Integration für mehrere Plattformen.**

Soulsteads Chat Connector ist ein Rust-SDK, um deine eigene Anwendung mit Slack, Telegram, Discord und weiteren unterstützten Chat-Plattformen zu verbinden. Verwende dieselbe Logik zur Nachrichtenverarbeitung, während die Bibliothek Nachrichten empfängt, Antworten anpasst und an die ursprüngliche Unterhaltung zurückleitet. Deine Anwendung steuert Zugriff, Verhalten und Hosting. Es ist kein eigenständiger Bot und keine Agentenlaufzeit.

[SDK verwenden](#use-it-in-your-app) · [Beispiel ausprobieren](#try-it)

[![Desktop-Browser-Teststand mit einem abgeschlossenen Tool-Schritt, einer formatierten Antwort und den bestandenen Provider-Prüfungen](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

*Abgebildet: der [lokale Web-Provider-Teststand](docs/TEST-HARNESS.md) mit einem deterministischen Testagenten, keine eigenständige Chat-Anwendung.*

<a name="what-you-can-build"></a>
## Was du damit bauen kannst

- **Ein Hilfe-Assistent für zwei Zielgruppen.** Lass dein Team Fragen in Slack und deine Community in Discord stellen. Verwende für beide dieselbe Frage-und-Antwort-Logik; die Antworten bleiben im ursprünglichen Thread oder an der ursprünglichen Nachricht.
- **Einen Chat-Workflow für Dateien.** Lass jemanden einen Screenshot mit einer Frage senden und schicke einen Bericht in derselben Unterhaltung zurück. Nutze die gemeinsame Schnittstelle für Anhänge auf unterstützten Plattformen, statt Upload-Logik für jede Chat-App zu schreiben.
- **Fortschritt, den Menschen verfolgen können.** Zeige während der Arbeit eines Agenten eine Tippanzeige oder eine kurze Aktualisierung an, soweit die Plattform dies unterstützt. Schreibe die Antwort einmal in Markdown und lasse den Connector die Formatierung anpassen.
- **Chat in deiner eigenen Anwendung.** Nutze den Web-Provider mit derselben Antwortlogik wie deine Chat-Integrationen. Du behältst die Kontrolle über Anmeldung, Browseroberfläche und gespeicherten Verlauf.

Ergänze Provider bei Bedarf, ohne zu ändern, wie deine Anwendung entscheidet, was mit einer Nachricht geschieht. Jeder Provider muss weiterhin separat eingerichtet werden.

<a name="try-it"></a>
## Ausprobieren

Erkunde Tippanzeigen, Tool-Aktualisierungen und formatierte Antworten auf dem oben gezeigten lokalen Web-Provider-Teststand.

[Führe das Telegram-Beispiel aus](docs/RUST-QUICKSTART.md#try-it), damit ein dedizierter Bot auf einen privaten Ping eines einzigen zugelassenen Nutzers antwortet.

**Linux-Kompatibilität:** Ubuntu x86-64 und ARM64 haben die nativen Pakettests für v0.2.1 bestanden. Auf Arch x86-64 wurde der Suite-Installer für v0.2.0 erfolgreich getestet; auch die Linux-Programme von v0.2.1 gaben unter Arch ihre Version aus. Omarchy sollte mit denselben Voraussetzungen funktionieren (glibc 2.34+, Bash, curl, tar, coreutils und CA-Zertifikate), wurde aber nicht separat getestet. Der Suite-Befehl installiert nur die lokalen Entwickler-Testprogramme in der festgelegten stabilen Version; er startet keine Dienste und veröffentlicht kein Crate.

```bash
curl -fsSL https://raw.githubusercontent.com/soulsteads/soulsteads/main/install.sh | bash -s -- chat-connector
```

<a name="provider-setup"></a>
## Provider-Einrichtung

| Chat-App | Empfang | Antwort | Einrichtung |
| --- | --- | --- | --- |
| Telegram | Bot API-Polling | Ursprüngliche Nachricht und Forumsthema | [Telegram](docs/TELEGRAM.md) |
| Slack | Signierter Events API-Webhook | Ursprünglicher Thread oder ein neuer Thread zur ursprünglichen Nachricht | [Slack](docs/SLACK.md) |
| Discord | Bot Gateway | Ursprüngliche Nachricht in ihrem Kanal oder Thread | [Discord](docs/DISCORD.md) |
| Mattermost | Bot-WebSocket | Ursprünglicher Kanal und Thread | [Mattermost](docs/MATTERMOST.md) |
| Matrix | Inkrementelle Synchronisierung in beigetretenen, unverschlüsselten Räumen | Ursprüngliches Ereignis und Thread | [Matrix](docs/MATRIX.md) |
| WhatsApp | Signierter Business Cloud API-Webhook | Zitatantwort an den ursprünglichen Einzelkontakt | [WhatsApp Business](docs/WHATSAPP.md) |
| Web-Chat | Optionale Provider-API im selben Prozess | Ursprünglicher, anwendungseigener Raum oder Thread | [Web-Chat](docs/WEB.md) |

<a name="use-it-in-your-app"></a>
## In deiner Anwendung nutzen

Der [Release-Leitfaden für SDK und Entwickler-Testkomponenten](docs/RELEASES.md) enthält native Pakete und das eigenständige Cargo-Quellcodearchiv.

[Crate hinzufügen und die benötigten Provider aktivieren](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [Provider verbinden](docs/CONNECT-AN-APP.md) · [Alle Anleitungen](docs/README.md)

Sobald deine Anwendung eine Antwort senden kann, ergänze [Dateifreigabe](docs/ATTACHMENTS.md),
[Agentenfortschritt](docs/TURNS.md) oder [Chat-Befehle](docs/COMMANDS.md) nach Bedarf.

Jeder Provider benötigt eine eigene Kontoeinrichtung. Wenn du einen bestehenden Programmieragenten mit Chat verbinden möchtest, statt eine Anwendung zu entwickeln, ist [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging) eine mögliche Alternative.

*Teil der [Soulsteads-Infrastruktur für Agententeams](https://github.com/soulsteads/soulsteads); weitere Produkte sind nicht erforderlich.*

[Apache-2.0](LICENSE).

<!-- Soulsteads project concept and direction: Scott Glover (scottgl@gmail.com). -->
