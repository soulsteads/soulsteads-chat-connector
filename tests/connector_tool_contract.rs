//! Provider-only contracts ported from Soulsteads Agent Messaging main
//! 7f214f4345f27290d221a01f608ddff960a19751, tests/shell_activity_parity.rs.
//! These cases run without a model, live credentials or Agent Messaging.
#![cfg(feature = "formatting")]

use soulsteads_chat_connector::{
    Provider,
    format::{Syntax, ToolKind, ToolPreview, ToolStatus, tool_notice},
};

const DIALECTS: [(Provider, Syntax); 5] = [
    (Provider::Telegram, Syntax::TelegramHtml),
    (Provider::Discord, Syntax::DiscordMarkdown),
    (Provider::Slack, Syntax::SlackMrkdwn),
    (Provider::Mattermost, Syntax::MattermostMarkdown),
    (Provider::Matrix, Syntax::MatrixHtml),
];

const COMMAND: &str = "cargo test  --locked && printf 'BUILD_OK **literal** <b>'";
const OUTPUT: &str = "FIXTURE_STDOUT\nFIXTURE_STDERR";

#[test]
fn terminal_status_survives_all_command_and_output_visibility_combinations() {
    // In Chat the caller chooses which preview fields to supply. This covers
    // the whole projection of the two independent visibility choices,
    // especially selected output without the command that selected it.
    for (provider, syntax) in DIALECTS {
        for status in [ToolStatus::Running, ToolStatus::Completed] {
            let header = match status {
                ToolStatus::Running => "💻 Terminal — running",
                ToolStatus::Completed => "💻 Terminal — completed",
                _ => unreachable!(),
            };
            for show_command in [false, true] {
                for show_output in [false, true] {
                    let preview = ToolPreview {
                        command: show_command.then_some(COMMAND),
                        output: show_output.then_some(OUTPUT),
                        ..ToolPreview::default()
                    };
                    let note = tool_notice(
                        provider,
                        ToolKind::from_name("exec_command"),
                        status,
                        preview,
                    );
                    assert_eq!(note.provider(), provider);
                    assert_eq!(note.syntax(), syntax);
                    let context = format!("{provider:?}/{status:?}/{show_command}/{show_output}");
                    let text = note.body();
                    let plain = note.plain();
                    assert!(text.starts_with(header), "{context}: {text}");
                    assert!(plain.starts_with(header), "{context}: {plain}");
                    assert_eq!(
                        text.matches("cargo test  --locked").count(),
                        usize::from(show_command),
                        "{context}: {text}"
                    );
                    assert_eq!(
                        plain.matches(COMMAND).count(),
                        usize::from(show_command),
                        "{context}: {plain}"
                    );
                    for marker in ["FIXTURE_STDOUT", "FIXTURE_STDERR"] {
                        assert_eq!(
                            text.matches(marker).count(),
                            usize::from(show_output),
                            "{context}: {text}"
                        );
                        assert_eq!(
                            plain.matches(marker).count(),
                            usize::from(show_output),
                            "{context}: {plain}"
                        );
                    }
                    if show_command {
                        let expected = match syntax {
                            Syntax::TelegramHtml | Syntax::MatrixHtml => {
                                "<pre><code>cargo test  --locked &amp;&amp; printf 'BUILD_OK **literal** &lt;b&gt;'</code></pre>"
                            }
                            Syntax::SlackMrkdwn => {
                                "```\ncargo test  --locked &amp;&amp; printf 'BUILD_OK **literal** &lt;b&gt;'\n```"
                            }
                            _ => {
                                "```\ncargo test  --locked && printf 'BUILD_OK **literal** <b>'\n```"
                            }
                        };
                        assert!(text.contains(expected), "{context}: {text}");
                    }
                }
            }
        }
    }
}
