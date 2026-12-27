use super::*;

#[test]
fn commonmark_maps_to_each_wire_dialect() {
    let input = "**Ready** & _yes_ ~~old~~ `name` [docs](https://example.org/docs)";
    for (provider, expected) in [
        (
            Provider::Telegram,
            "<b>Ready</b> &amp; <i>yes</i> <s>old</s> <code>name</code> <a href=\"https://example.org/docs\">docs</a>",
        ),
        (
            Provider::Slack,
            "*Ready* &amp; _yes_ ~old~ `name` <https://example.org/docs|docs>",
        ),
        (
            Provider::Discord,
            "**Ready** & *yes* ~~old~~ `name` [docs](https://example.org/docs)",
        ),
        (
            Provider::Mattermost,
            "**Ready** & *yes* ~~old~~ `name` [docs](https://example.org/docs)",
        ),
        (
            Provider::Matrix,
            "<b>Ready</b> &amp; <i>yes</i> <s>old</s> <code>name</code> <a href=\"https://example.org/docs\">docs</a>",
        ),
        (
            Provider::WhatsApp,
            "*Ready* & _yes_ ~old~ `name` docs (https://example.org/docs)",
        ),
    ] {
        let result = render(provider, input);
        assert_eq!(result.body(), expected);
        assert_eq!(
            result.plain(),
            "Ready & yes old name docs (https://example.org/docs)"
        );
        assert_eq!(result.provider(), provider);
    }
}

#[test]
fn hostile_text_cannot_become_raw_html_links_or_native_mentions() {
    let input = "hello <iframe> <@123> <!channel> @everyone [bad](javascript:alert) [user](tg://user?id=1) [pill](https://matrix.to/#/@alice:example.org)";
    for provider in [
        Provider::Telegram,
        Provider::Matrix,
        Provider::Slack,
        Provider::Discord,
        Provider::Mattermost,
        Provider::WhatsApp,
    ] {
        let result = render(provider, input);
        let content = result.body();
        assert!(
            !content.contains("javascript:")
                && !content.contains("tg://")
                && !content.contains("https://matrix.to")
        );
        if matches!(
            provider,
            Provider::Telegram | Provider::Matrix | Provider::Slack
        ) {
            assert!(
                !content.contains("<iframe>")
                    && !content.contains("<@123>")
                    && !content.contains("<!channel>")
            );
        }
        if matches!(
            provider,
            Provider::Discord | Provider::Mattermost | Provider::Telegram | Provider::Matrix
        ) {
            assert!(!content.contains("@everyone"));
        }
        assert!(content.contains("bad") && content.contains("pill"));
    }
}

#[test]
fn identifiers_code_and_links_do_not_get_reparsed() {
    let telegram = render(
        Provider::Telegram,
        "# Run `cargo test`\n\nMESSAGING_WORKSPACE_OK\n\n_(https://example.com)_\n\n```rust\nlet s = \"<b>\";\n```",
    );
    assert!(telegram.body().contains("<b>Run cargo test</b>"));
    assert!(telegram.body().contains("MESSAGING_WORKSPACE_OK"));
    assert!(telegram.body().contains("<i>(https://example.com)</i>"));
    assert!(
        telegram
            .body()
            .contains("<pre><code class=\"language-rust\">let s = \"&lt;b&gt;\";\n</code></pre>")
    );
    let matrix = render(Provider::Matrix, "top\n\n```\nline one\nline two\n```");
    assert!(matrix.body().contains("line one\nline two"));
    let slack = render(Provider::Slack, "~~~~\n```\n<!channel>\n~~~~");
    assert!(slack.body().contains("``\u{200b}`"));
    assert!(slack.body().contains("&lt;!channel&gt;"));
}

#[test]
fn tool_status_is_safe_and_uses_messaging_icons() {
    assert_eq!(
        ToolKind::from_name("mcp__filesystem__apply_patch").emoji(),
        "🔧"
    );
    assert_eq!(ToolKind::from_name("exec_command").emoji(), "💻");
    assert_eq!(
        tool_activity(ToolKind::from_name("grep"), ToolStatus::Failed),
        "🔎 File search — failed"
    );
    assert_eq!(
        tool_activity(
            ToolKind::from_name("<!channel> key=secret"),
            ToolStatus::Running
        ),
        "⚙️ Tool — running"
    );
}

#[test]
fn console_is_literal_and_output_is_opt_in() {
    let console = "printf '**literal** <@123> &_TEST_ **yes**'";
    let note = tool_notice(
        Provider::Telegram,
        ToolKind::Terminal,
        ToolStatus::Running,
        ToolPreview {
            command: Some(console),
            ..ToolPreview::default()
        },
    );
    assert!(note.body().starts_with("💻 Terminal — running"));
    assert!(
        note.body().contains(
            "<pre><code>printf '**literal** &lt;@123&gt; &amp;_TEST_ **yes**'</code></pre>"
        )
    );
    assert!(note.plain().contains(console));
    assert!(!note.body().contains("Output"));
    let note = tool_notice(
        Provider::Slack,
        ToolKind::Terminal,
        ToolStatus::Completed,
        ToolPreview {
            output: Some("line one\nline two"),
            ..ToolPreview::default()
        },
    );
    assert!(note.body().contains("Output\n```\nline one\nline two\n```"));
}

#[test]
fn console_preserves_typical_shell_commands_across_dialects() {
    let command = "git clone git@github.com:owner/repo.git && make A_B_C; printf '\x00done'";
    for provider in [Provider::Discord, Provider::Mattermost, Provider::WhatsApp] {
        let note = tool_notice(
            provider,
            ToolKind::Terminal,
            ToolStatus::Running,
            ToolPreview {
                command: Some(command),
                ..ToolPreview::default()
            },
        );
        assert!(
            note.body()
                .contains("git@github.com:owner/repo.git && make A_B_C; printf 'done'"),
            "{}",
            note.body()
        );
        assert!(!note.body().contains('\x00'));
    }
}

#[test]
fn identifiers_stay_copyable_and_control_tokens_are_neutralized() {
    let input = "MESSAGING_WORKSPACE_OK :custom_icon: <a:animated:123> \u{202e}hello";
    let slack = render(Provider::Slack, input);
    assert!(slack.body().contains("MESSAGING_WORKSPACE_OK"));
    assert!(!slack.body().contains(":custom_icon:"));
    let discord = render(Provider::Discord, input);
    assert!(!discord.body().contains("<a:animated:123>"));
    assert!(!discord.body().contains('\u{202e}'));
}
