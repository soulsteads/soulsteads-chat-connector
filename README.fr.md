# Soulsteads Chat Connector

🌐 [English](README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [日本語](README.ja.md) · [Deutsch](README.de.md) · [Bahasa Indonesia](README.id.md) · [Русский](README.ru.md) · [Français](README.fr.md)

Ce document est la traduction française du [README anglais](README.md), qui fait référence.

<!-- English source: README.md at a10f3b70d9b36fb76d5abb0713f310c49cd614e7 (blob 354d07e4779f0bb8bfc9d7dbbcfca49c7f3c214d). -->

![Chat Connector — Intégrez le chat à votre application.](assets/masthead.svg)

**[Essayez-le](#try-it) · [Connecter une application](docs/CONNECT-AN-APP.md) · [Tous les guides](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![Licence : Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**Créez une seule intégration de chat pour plusieurs plateformes.**

Soulsteads Chat Connector est un SDK Rust qui relie votre propre application à Slack, Telegram, Discord et aux autres plateformes de chat prises en charge. Réutilisez votre logique de traitement des messages, tandis que la bibliothèque reçoit les messages, adapte les réponses et les renvoie à la conversation d’origine. Votre application contrôle l’accès, le comportement et l’hébergement. Ce n’est ni un bot autonome ni un environnement d’exécution d’agents.

[Utilisez le SDK](#use-it-in-your-app) · [Essayez un exemple](#try-it)

[![Banc de test dans un navigateur de bureau montrant une étape d’outil terminée, une réponse mise en forme et les vérifications réussies par le fournisseur](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

*L’image montre le [banc de test local du fournisseur web](docs/TEST-HARNESS.md) avec un agent de test déterministe, et non une application de chat autonome.*

<a name="what-you-can-build"></a>
## Ce que vous pouvez créer

- **Un assistant d’aide pour deux publics.** Permettez à votre équipe de poser des questions dans Slack et à votre communauté d’en poser dans Discord. Utilisez la même logique de questions-réponses pour les deux ; les réponses restent dans le fil ou le message d’origine.
- **Un workflow de chat capable de gérer les fichiers.** Laissez une personne envoyer une capture d’écran accompagnée d’une question, puis renvoyez un rapport dans la même conversation. Utilisez l’interface commune de pièces jointes lorsqu’elle est prise en charge, plutôt que d’ajouter un mécanisme de téléversement à chaque application de chat.
- **Un avancement que les utilisateurs peuvent suivre.** Pendant le travail d’un agent, affichez un indicateur de saisie ou une courte mise à jour indiquant ce qu’il fait, lorsque la plateforme le permet. Rédigez la réponse une seule fois en Markdown et laissez le connecteur adapter la mise en forme.
- **Le chat dans votre propre application.** Utilisez le fournisseur web avec la même logique de réponse que vos intégrations de chat. Vous gardez le contrôle de l’authentification, de l’interface du navigateur et de l’historique sauvegardé.

Ajoutez des fournisseurs selon vos besoins sans changer la manière dont votre application décide de traiter un message. Chaque fournisseur nécessite toujours sa propre configuration.

<a name="try-it"></a>
## Essayez-le

Explorez les indicateurs de saisie, les mises à jour des outils et les réponses mises en forme dans le banc de test local du fournisseur web présenté ci-dessus.

[Exécutez l’exemple Telegram](docs/RUST-QUICKSTART.md#try-it) pour qu’un bot dédié réponde à un ping privé envoyé par un seul utilisateur autorisé.

**Compatibilité Linux :** les tests de bon fonctionnement des paquets natifs v0.2.1 ont réussi sous Ubuntu x86-64 et ARM64. L’installateur de la suite v0.2.0 a été testé sous Arch x86-64 ; les exécutables Linux v0.2.1 y ont également affiché leur version. Omarchy devrait fonctionner avec les mêmes prérequis (glibc 2.34+, Bash, curl, tar, coreutils et certificats CA), mais n’a pas été testé séparément. La commande de la suite installe uniquement les outils de test locaux pour développeurs dans la version stable épinglée ; elle ne démarre aucun service et ne publie aucun crate.

```bash
curl -fsSL https://raw.githubusercontent.com/soulsteads/soulsteads/main/install.sh | bash -s -- chat-connector
```

<a name="provider-setup"></a>
## Configuration des fournisseurs

| Application de chat | Réception | Réponse | Configuration |
| --- | --- | --- | --- |
| Telegram | Interrogation périodique de la Bot API | Message et sujet de forum d’origine | [Telegram](docs/TELEGRAM.md) |
| Slack | Webhook signé de l’Events API | Fil d’origine ou nouveau fil à partir du message d’origine | [Slack](docs/SLACK.md) |
| Discord | Bot Gateway | Message d’origine dans son canal ou son fil | [Discord](docs/DISCORD.md) |
| Mattermost | WebSocket du bot | Canal et fil d’origine | [Mattermost](docs/MATTERMOST.md) |
| Matrix | Synchronisation incrémentale dans les salons rejoints et non chiffrés | Événement et fil d’origine | [Matrix](docs/MATRIX.md) |
| WhatsApp | Webhook signé de la Business Cloud API | Réponse citant le message du contact individuel d’origine | [WhatsApp Business](docs/WHATSAPP.md) |
| Chat web | API de fournisseur intraprocessus optionnelle | Salon ou fil d’origine géré par l’application | [Chat web](docs/WEB.md) |

<a name="use-it-in-your-app"></a>
## Utilisation dans votre application

Consultez le [guide de release du SDK et des composants de test pour développeurs](docs/RELEASES.md) pour les paquets natifs et l’archive autonome du code source Cargo.

[Ajoutez le crate et activez les fournisseurs nécessaires](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [Connecter un fournisseur](docs/CONNECT-AN-APP.md) · [Tous les guides](docs/README.md)

Une fois que votre application sait envoyer une réponse, ajoutez [le partage de fichiers](docs/ATTACHMENTS.md),
[le suivi de l’avancement des agents](docs/TURNS.md) ou [les commandes de chat](docs/COMMANDS.md) selon vos besoins.

Chaque fournisseur nécessite sa propre configuration de compte. Si vous souhaitez relier un agent de programmation existant au chat plutôt que développer une application, envisagez [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging).

*Fait partie de [l’infrastructure Soulsteads pour les équipes d’agents](https://github.com/soulsteads/soulsteads) ; aucun autre produit n’est requis.*

[Apache-2.0](LICENSE).

<!-- Soulsteads project concept and direction: Scott Glover (scottgl@gmail.com). -->
