# Soulsteads Chat Connector

🌐 [English](README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [日本語](README.ja.md) · [Deutsch](README.de.md) · [Bahasa Indonesia](README.id.md) · [Русский](README.ru.md) · [Français](README.fr.md)

Esta é a tradução em português (Brasil) do [README em inglês](README.md), que é a versão de referência.

<!-- English source: README.md at a10f3b70d9b36fb76d5abb0713f310c49cd614e7 (blob 354d07e4779f0bb8bfc9d7dbbcfca49c7f3c214d). -->

![Chat Connector — Integre o chat ao seu aplicativo.](assets/masthead.svg)

**[Experimente](#try-it) · [Conecte um aplicativo](docs/CONNECT-AN-APP.md) · [Todos os guias](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![Licença: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**Crie uma única integração de chat para várias plataformas.**

Soulsteads Chat Connector é um SDK Rust para conectar seu próprio aplicativo ao Slack, Telegram, Discord e outras plataformas de chat compatíveis. Reutilize sua lógica de tratamento de mensagens enquanto a biblioteca as recebe, adapta as respostas e as encaminha de volta à conversa original. Seu aplicativo controla o acesso, o comportamento e a hospedagem. Não é um bot independente nem um ambiente de execução de agentes.

[Use o SDK](#use-it-in-your-app) · [Experimente um exemplo](#try-it)

[![Bancada de testes no navegador desktop mostrando uma etapa de ferramenta concluída, uma resposta formatada e as verificações aprovadas pelo provedor](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

*Na imagem: a [bancada de testes local do provedor web](docs/TEST-HARNESS.md) com um agente de teste determinístico, não um aplicativo de chat independente.*

<a name="what-you-can-build"></a>
## O que você pode criar

- **Um assistente de suporte para dois públicos.** Permita que sua equipe faça perguntas no Slack e sua comunidade no Discord. Use a mesma lógica de perguntas e respostas para ambos; as respostas permanecem na thread ou mensagem original.
- **Um fluxo de chat que lida com arquivos.** Permita que alguém envie uma captura de tela junto com uma pergunta e retorne um relatório na mesma conversa. Use a interface compartilhada de anexos onde houver suporte, em vez de escrever lógica de upload para cada aplicativo de chat.
- **Progresso que as pessoas podem acompanhar.** Enquanto um agente trabalha, mostre um indicador de digitação ou uma breve atualização de suas atividades, quando a plataforma oferecer suporte. Escreva a resposta uma única vez em Markdown e deixe o conector adaptar a formatação.
- **Chat dentro do seu próprio aplicativo.** Use o provedor web com a mesma lógica de respostas das suas integrações de chat. Você mantém o controle da autenticação, da interface do navegador e do histórico salvo.

Adicione provedores conforme a necessidade sem mudar a forma como seu aplicativo decide o que fazer com uma mensagem. Cada provedor ainda precisa de configuração própria.

<a name="try-it"></a>
## Experimente

Explore os indicadores de digitação, as atualizações de ferramentas e as respostas formatadas na bancada de testes local do provedor web mostrada acima.

[Execute o exemplo do Telegram](docs/RUST-QUICKSTART.md#try-it) para que um bot dedicado responda a um ping privado de um único usuário autorizado.

**Compatibilidade com Linux:** as verificações básicas dos pacotes nativos v0.2.1 passaram no Ubuntu x86-64 e ARM64. O instalador da suíte v0.2.0 foi testado no Arch x86-64; os executáveis Linux v0.2.1 também exibiram suas versões no Arch. Espera-se que o Omarchy funcione com os mesmos requisitos (glibc 2.34+, Bash, curl, tar, coreutils e certificados CA), mas ele não foi testado separadamente. O comando da suíte instala apenas as ferramentas locais de teste para desenvolvedores na versão estável fixada; não inicia serviços nem publica um crate.

```bash
curl -fsSL https://raw.githubusercontent.com/soulsteads/soulsteads/main/install.sh | bash -s -- chat-connector
```

<a name="provider-setup"></a>
## Configuração dos provedores

| Aplicativo de chat | Recebimento | Resposta | Configuração |
| --- | --- | --- | --- |
| Telegram | Polling da Bot API | Mensagem original e tópico do fórum | [Telegram](docs/TELEGRAM.md) |
| Slack | Webhook assinado da Events API | Thread original ou uma nova thread na mensagem original | [Slack](docs/SLACK.md) |
| Discord | Bot Gateway | Mensagem original em seu canal ou thread | [Discord](docs/DISCORD.md) |
| Mattermost | WebSocket do bot | Canal e thread originais | [Mattermost](docs/MATTERMOST.md) |
| Matrix | Sincronização incremental em salas ingressadas e não criptografadas | Evento e thread originais | [Matrix](docs/MATRIX.md) |
| WhatsApp | Webhook assinado da Business Cloud API | Resposta com citação ao contato individual original | [WhatsApp Business](docs/WHATSAPP.md) |
| Chat web | API opcional do provedor no próprio processo | Sala ou thread original controlada pelo aplicativo | [Chat web](docs/WEB.md) |

<a name="use-it-in-your-app"></a>
## Use em seu aplicativo

Consulte o [guia de releases do SDK e dos recursos de teste para desenvolvedores](docs/RELEASES.md) para obter os pacotes nativos e o arquivo independente com o código-fonte para Cargo.

[Adicione o crate e habilite os provedores necessários](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [Conecte um provedor](docs/CONNECT-AN-APP.md) · [Todos os guias](docs/README.md)

Quando seu aplicativo já conseguir enviar uma resposta, adicione [compartilhamento de arquivos](docs/ATTACHMENTS.md),
[progresso dos agentes](docs/TURNS.md), ou [comandos de chat](docs/COMMANDS.md) conforme a necessidade.

Cada provedor precisa de sua própria configuração de conta. Se você quer conectar um agente de programação existente ao chat em vez de desenvolver um aplicativo, considere o [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging).

*Parte da [infraestrutura Soulsteads para equipes de agentes](https://github.com/soulsteads/soulsteads); não requer outro produto.*

[Apache-2.0](LICENSE).

<!-- Soulsteads project concept and direction: Scott Glover (scottgl@gmail.com). -->
