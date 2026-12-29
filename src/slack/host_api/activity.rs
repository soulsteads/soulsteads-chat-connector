//! Slack notification fallback and Block Kit for host-selected activity.
use super::{
    SlackRenderedMessage, SlackRichTextBlock, SlackRichTextSection, SlackRichTextSpan,
    escape_slack_text,
};
use crate::activity::Row;
use SlackRichTextSpan::{Bold, Code, Plain};

/// Fields the host chose to display for one tool call.
#[derive(Clone, Copy, Default)]
pub struct SlackToolRow<'a> {
    pub label: Option<&'a str>,
    pub tool: Option<&'a str>,
    pub status: Option<&'a str>,
    pub icon: Option<&'a str>,
    pub details: Option<&'a str>,
}

/// The title and visibility policy for a supplied activity page.
#[derive(Clone, Copy)]
pub enum SlackToolPage {
    Status {
        completed: u64,
    },
    Trace {
        page: Option<u64>,
        pages: Option<u64>,
    },
}

/// Activity to render. The host decides which text and rows are safe to display.
pub enum SlackActivity<'a> {
    Group(&'a [Row<'a>]),
    Page {
        kind: SlackToolPage,
        entries: Option<&'a [SlackToolRow<'a>]>,
        active: Option<SlackToolRow<'a>>,
    },
    Call(SlackToolRow<'a>),
    Output {
        tool: Option<&'a str>,
        output: Option<&'a str>,
    },
    Fallback,
}

/// Owned Slack text and literal blocks. Routing and delivery remain separate.
pub struct SlackActivityMessage {
    text: String,
    blocks: Option<Vec<SlackRichTextBlock>>,
}

impl SlackActivityMessage {
    pub fn message(&self) -> SlackRenderedMessage<'_> {
        SlackRenderedMessage::rich_text(&self.text, self.blocks.as_deref())
    }
}

/// Bound an editable activity message to one Slack post.
pub fn activity_text(text: &str) -> String {
    const LIMIT: usize = 3900;
    let end = text
        .char_indices()
        .scan(0, |count, (index, c)| {
            *count += c.len_utf16();
            Some((index, *count))
        })
        .find_map(|(index, count)| (count >= LIMIT).then_some(index));
    end.map_or_else(|| text.to_owned(), |end| format!("{}…", &text[..end]))
}

/// Render the selected activity with a plain-text Slack accessibility fallback.
pub fn render_activity(
    activity: SlackActivity<'_>,
    fallback: SlackToolRow<'_>,
) -> SlackActivityMessage {
    let label = fallback.label.or(fallback.tool).unwrap_or("Tool activity");
    let fallback = fallback
        .status
        .map_or_else(|| label.to_owned(), |status| format!("{label} — {status}"));
    let (text, blocks) = match activity {
        SlackActivity::Group(rows) => grouped(rows, label),
        SlackActivity::Page {
            kind,
            entries,
            active,
        } => page(kind, entries, active),
        SlackActivity::Call(row) => {
            let mut spans = Vec::new();
            entry(&mut spans, row);
            (fallback, Some(vec![SlackRichTextBlock::row(spans)]))
        }
        SlackActivity::Output { tool, output } => {
            let blocks = output.map(|text| {
                vec![SlackRichTextBlock(vec![
                    SlackRichTextSection::Inline(vec![Plain(bound(
                        &format!("{} — output", tool.unwrap_or("Tool")),
                        160,
                    ))]),
                    SlackRichTextSection::Preformatted(activity_text(text)),
                ])]
            });
            (fallback, blocks)
        }
        SlackActivity::Fallback => (fallback, None),
    };
    SlackActivityMessage {
        text: escape_slack_text(&activity_text(&text)),
        blocks,
    }
}

fn bound(value: &str, limit: usize) -> String {
    value.char_indices().nth(limit).map_or_else(
        || value.to_owned(),
        |(end, _)| format!("{}…", &value[..end]),
    )
}

fn entry(spans: &mut Vec<SlackRichTextSpan>, row: SlackToolRow<'_>) {
    let label = row.label.or(row.tool).unwrap_or("Tool");
    let status = row.status.unwrap_or("pending");
    let icon = row.icon.map_or(String::new(), |icon| format!("{icon} "));
    spans.push(Bold(bound(&format!("{icon}{label} — {status}"), 160)));
    if let Some(details) = row.details {
        let details = bound(
            &details.split_whitespace().collect::<Vec<_>>().join(" "),
            240,
        );
        spans.push(Plain("\n".into()));
        spans.push(Code(details));
    }
}

fn grouped(rows: &[Row<'_>], fallback: &str) -> (String, Option<Vec<SlackRichTextBlock>>) {
    let mut spans = Vec::new();
    let mut summary = Vec::new();
    for row in rows {
        let (label, command, emphasized) = match row {
            Row::Terminal { status, command } => {
                (format!("💻 terminal · {status}"), *command, false)
            }
            Row::Notice { text, emphasized } => ((*text).to_owned(), None, *emphasized),
        };
        if !spans.is_empty() {
            spans.push(Plain("\n".into()));
        }
        let heading = bound(&label, 160);
        spans.push(if emphasized {
            Bold(heading)
        } else {
            Plain(heading)
        });
        if let Some(command) = command {
            spans.push(Plain("\n".into()));
            spans.push(Code(bound(command, 145)));
            summary.push(format!("{label}\n{command}"));
        } else {
            summary.push(label);
        }
    }
    if spans.is_empty() {
        return (fallback.to_owned(), None);
    }
    (
        summary.join("\n"),
        Some(vec![SlackRichTextBlock::row(spans)]),
    )
}

fn page(
    kind: SlackToolPage,
    entries: Option<&[SlackToolRow<'_>]>,
    active: Option<SlackToolRow<'_>>,
) -> (String, Option<Vec<SlackRichTextBlock>>) {
    let title = match kind {
        SlackToolPage::Status { completed } => {
            let plural = if completed == 1 { "" } else { "s" };
            format!("Completed {completed} tool{plural}")
        }
        SlackToolPage::Trace {
            page: Some(page),
            pages: Some(pages),
        } if pages > 1 => format!("Tool trace ({page}/{pages})"),
        SlackToolPage::Trace { .. } => "Tool trace".into(),
    };
    // Keep the title and any current row within Slack's 50 message blocks.
    let visible = if matches!(kind, SlackToolPage::Status { .. }) {
        &[][..]
    } else {
        entries.map_or(&[][..], |entries| &entries[..entries.len().min(48)])
    };
    let current = active.or_else(|| {
        visible
            .iter()
            .rev()
            .find(|row| matches!(row.status, Some("pending" | "running")))
            .or_else(|| visible.last())
            .copied()
    });
    let fallback = current.map_or_else(
        || title.clone(),
        |row| {
            // Use a compact identifier only when no redacted label was supplied.
            let label = row
                .label
                .or_else(|| {
                    row.tool.filter(|tool| {
                        tool.len() <= 80
                            && tool.bytes().next().is_some_and(|c| c.is_ascii_alphabetic())
                            && tool
                                .bytes()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                    })
                })
                .unwrap_or("Tool");
            format!("{title}. {label} — {}", row.status.unwrap_or("pending"))
        },
    );
    let blocks = entries.map(|_| {
        let mut blocks = vec![SlackRichTextBlock::row(vec![Plain(title)])];
        for row in visible {
            let mut spans = Vec::new();
            entry(&mut spans, *row);
            blocks.push(SlackRichTextBlock::row(spans));
        }
        if let Some(active) = active {
            let mut spans = vec![Plain("Current: ".into())];
            entry(&mut spans, active);
            blocks.push(SlackRichTextBlock::row(spans));
        }
        blocks
    });
    (fallback, blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_fallback_omits_private_details_and_block_elements_are_literal() {
        let running = SlackToolRow {
            tool: Some("read /private/file"),
            status: Some("running"),
            details: Some("echo   <@U123>\n& sample"),
            ..Default::default()
        };
        let entries = [SlackToolRow {
            tool: Some("prior"),
            status: Some("completed"),
            ..Default::default()
        }];
        let trace = render_activity(
            SlackActivity::Page {
                kind: SlackToolPage::Trace {
                    page: Some(2),
                    pages: Some(3),
                },
                entries: Some(&entries),
                active: Some(running),
            },
            SlackToolRow::default(),
        );
        let post = trace.message().post_body("C1", "123.000001");
        let edit = trace.message().update_body("C1", "123.000002");
        assert_eq!(post["text"], "Tool trace (2/3). Tool — running");
        assert_eq!(post["mrkdwn"], false);
        assert_eq!(post["blocks"], edit["blocks"]);
        assert_eq!(post["thread_ts"], "123.000001");
        assert_eq!(edit["ts"], "123.000002");
        let code = &post["blocks"][2]["elements"][0]["elements"][3];
        assert_eq!(code["text"], "echo <@U123> & sample");
        assert_eq!(code["style"]["code"], true);
        let status = render_activity(
            SlackActivity::Page {
                kind: SlackToolPage::Status { completed: 1 },
                entries: Some(&entries),
                active: None,
            },
            SlackToolRow::default(),
        )
        .message()
        .post_body("C1", "");
        assert_eq!(status["text"], "Completed 1 tool");
        assert_eq!(status["blocks"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn grouped_activity_escapes_notification_text_and_preserves_literal_spans() {
        let rows = [Row::Terminal {
            status: "running",
            command: Some("<@U123> & command"),
        }];
        let activity = render_activity(SlackActivity::Group(&rows), SlackToolRow::default());
        let post = activity.message().post_body("C1", "");
        assert_eq!(
            post["text"],
            "💻 terminal · running\n&lt;@U123&gt; &amp; command"
        );
        assert_eq!(
            post["blocks"][0]["elements"][0]["elements"][2]["text"],
            "<@U123> & command"
        );
    }
}
