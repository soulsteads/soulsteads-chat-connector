# Soulsteads Chat Connector

🌐 [English](README.md) · [简体中文](README.zh-CN.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · [日本語](README.ja.md) · [Deutsch](README.de.md) · [Bahasa Indonesia](README.id.md) · [Русский](README.ru.md) · [Français](README.fr.md)

この文書は [英語版 README](README.md) の日本語訳です。英語版が正本です。

<!-- English source: README.md at a10f3b70d9b36fb76d5abb0713f310c49cd614e7 (blob 354d07e4779f0bb8bfc9d7dbbcfca49c7f3c214d). -->

![Chat Connector — アプリにチャット機能を組み込む。](assets/masthead.svg)

**[試してみる](#try-it) · [アプリを接続する](docs/CONNECT-AN-APP.md) · [すべてのガイド](docs/README.md)**

[![Rust CI](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/soulsteads/soulsteads-chat-connector/actions/workflows/ci.yml)
[![ライセンス：Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?logo=rust)](Cargo.toml)

**複数のプラットフォームに対応するチャット連携を一つの実装で。**

Soulsteads Chat Connector は、独自のアプリを Slack、Telegram、Discord などの対応チャットプラットフォームに接続する Rust SDK です。メッセージ処理ロジックを再利用でき、ライブラリがメッセージを受信し、返信の形式を調整して元の会話に届けます。アクセス、動作、ホスティングはアプリ側で管理します。独立したボットやエージェントランタイムではありません。

[SDK を使う](#use-it-in-your-app) · [サンプルを試す](#try-it)

[![完了したツールステップ、書式設定された返信、プロバイダーが通過したチェックを表示するデスクトップブラウザーのテストベンチ](assets/web-provider-test-bench.webp)](assets/web-provider-test-bench.webp)

*上図は決定論的なテストエージェントを使用した[ローカル Web プロバイダーのテストベンチ](docs/TEST-HARNESS.md)であり、独立したチャットアプリではありません。*

<a name="what-you-can-build"></a>
## 作れるもの

- **二つの利用者層に対応するヘルプアシスタント。** チームは Slack から、コミュニティは Discord から質問できます。両方で同じ質問応答ロジックを使い、返信は元のスレッドやメッセージに留まります。
- **ファイルを扱うチャットワークフロー。** 質問と一緒にスクリーンショットを送ってもらい、同じ会話でレポートを返します。チャットアプリごとのアップロード処理を追加する代わりに、対応するプラットフォームで共通の添付ファイルインターフェースを利用します。
- **利用者が追跡できる進捗。** エージェントの作業中に、プラットフォームが対応していれば、入力中のインジケーターや作業内容の短い更新を表示します。返信は一度 Markdown で書けば、コネクターが書式を調整します。
- **独自アプリ内のチャット。** チャット連携と同じ返信ロジックで Web プロバイダーを使用します。ログイン、ブラウザーインターフェース、保存履歴はアプリ側で管理できます。

アプリがメッセージをどう処理するかを変更せず、必要に応じてプロバイダーを追加できます。各プロバイダーには固有のセットアップが必要です。

<a name="try-it"></a>
## 試してみる

上図のローカル Web プロバイダーのテストベンチで、入力中表示、ツールの更新、書式設定された返信を試せます。

[Telegram のサンプルを実行する](docs/RUST-QUICKSTART.md#try-it)と、専用ボットが許可された一人のユーザーからのプライベート ping に応答します。

**Linux の互換性:** Ubuntu x86-64 と ARM64 で v0.2.1 のネイティブパッケージの動作確認に合格しています。Arch x86-64 では v0.2.0 のスイートインストーラーを確認し、v0.2.1 の Linux 実行ファイルもバージョンを表示できました。Omarchy も同じ前提条件（glibc 2.34 以上、Bash、curl、tar、coreutils、CA 証明書）を満たせば動作する見込みですが、個別の検証は行っていません。スイートのコマンドは固定された安定版の ローカル開発者向けテストツール のみをインストールし、サービスの起動や crate の公開は行いません。

```bash
curl -fsSL https://raw.githubusercontent.com/soulsteads/soulsteads/main/install.sh | bash -s -- chat-connector
```

<a name="provider-setup"></a>
## プロバイダーのセットアップ

| チャットアプリ | 受信 | 返信 | セットアップ |
| --- | --- | --- | --- |
| Telegram | Bot API のポーリング | 元のメッセージとフォーラムトピック | [Telegram](docs/TELEGRAM.md) |
| Slack | 署名済み Events API Webhook | 元のスレッド、または元のメッセージ上に新しいスレッド | [Slack](docs/SLACK.md) |
| Discord | Bot Gateway | チャネルまたはスレッド内の元のメッセージ | [Discord](docs/DISCORD.md) |
| Mattermost | ボットの WebSocket | 元のチャネルとスレッド | [Mattermost](docs/MATTERMOST.md) |
| Matrix | 参加済みの暗号化されていないルームで増分同期 | 元のイベントとスレッド | [Matrix](docs/MATRIX.md) |
| WhatsApp | 署名済み Business Cloud API Webhook | 元の1対1の連絡先に引用返信 | [WhatsApp Business](docs/WHATSAPP.md) |
| Web チャット | 任意のプロセス内プロバイダー API | アプリ自身が所有する元のルームまたはスレッド | [Web チャット](docs/WEB.md) |

<a name="use-it-in-your-app"></a>
## アプリで使う

[SDK と開発用フィクスチャのリリースガイド](docs/RELEASES.md)を参照して、ネイティブパッケージと独立した Cargo ソースアーカイブを入手してください。

[クレートを追加して必要なプロバイダーを有効にする](docs/RUST-QUICKSTART.md#use-it-in-your-app) · [プロバイダーを接続する](docs/CONNECT-AN-APP.md) · [すべてのガイド](docs/README.md)

アプリで返信を送信できるようになったら、必要に応じて[ファイル共有](docs/ATTACHMENTS.md)、
[エージェントの進捗表示](docs/TURNS.md)や[チャットコマンド](docs/COMMANDS.md)を追加してください。

各プロバイダーには個別のアカウント設定が必要です。アプリを開発するのではなく、既存のコーディングエージェントをチャットに接続する場合は、[Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging)を検討してください。

*[Soulsteads のエージェントチーム向け基盤](https://github.com/soulsteads/soulsteads)の一部です。他の製品は必要ありません。*

[Apache-2.0](LICENSE)。

<!-- Soulsteads project concept and direction: Scott Glover (scottgl@gmail.com). -->
