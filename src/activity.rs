//! Wire presentation for host-approved, already-redacted activity rows.

/// One visible activity row. The host decides which commands and notices are shown.
#[derive(Clone, Copy)]
pub enum Row<'a> {
    Terminal {
        status: &'a str,
        command: Option<&'a str>,
    },
    Notice {
        text: &'a str,
        emphasized: bool,
    },
}

/// Mattermost and Discord share Markdown code fences, not message envelopes.
pub fn markdown<'a>(rows: impl IntoIterator<Item = Row<'a>>) -> Option<String> {
    let mut body = String::new();
    let mut previous_had_fence = false;
    for row in rows {
        if !body.is_empty() {
            // Plain Markdown rows need an explicit hard line break. A
            // closing fence already ends its block; do not add a blank row.
            if !previous_had_fence {
                body.push_str("  ");
            }
            body.push('\n');
        }
        match row {
            Row::Terminal { status, command } => {
                body.push_str(&format!("💻 **terminal** · {status}"));
                if let Some(command) = command {
                    // Never let a line break or a fence delimiter escape code.
                    let command = command.replace(['\r', '\n'], " ").replace("```", "ˋˋˋ");
                    body.push_str(&format!("\n```sh\n{command}\n```"));
                }
                previous_had_fence = command.is_some();
            }
            Row::Notice { text, emphasized } => {
                let text = escape_notice(text);
                if emphasized {
                    body.push_str(&format!("**{text}**"));
                } else {
                    body.push_str(&text);
                }
                previous_had_fence = false;
            }
        }
    }
    (!body.is_empty()).then_some(body)
}

fn escape_notice(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '\n' | '\r' | '\t' => out.push(' '),
            '@' => out.push('＠'), // Do not notify a named user or @channel from tool data.
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            ch if ch.is_ascii_punctuation() => {
                out.push('\\');
                out.push(ch);
            }
            ch if !ch.is_control() => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Render compact linked-device WhatsApp text.
pub fn whatsapp<'a>(rows: impl IntoIterator<Item = Row<'a>>) -> Option<String> {
    let lines = rows
        .into_iter()
        .map(|row| match row {
            Row::Terminal { status, command } => {
                let mut text = format!("💻 terminal · {status}");
                if let Some(command) = command {
                    // Escape only a triplet that would close WhatsApp's code
                    // span, and separate edge backticks from the wrapper.
                    let command = command.replace(['\r', '\n'], " ").replace("```", "``ˋ");
                    let open_gap = if command.starts_with('`') { "\n" } else { "" };
                    let close_gap = if command.ends_with('`') { "\n" } else { "" };
                    text.push_str(&format!("\n```{open_gap}{command}{close_gap}```"));
                }
                text
            }
            Row::Notice { text, .. } => text.replace(['\r', '\n', '\t'], " "),
        })
        .collect::<Vec<_>>();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Render the plain fallback and formatted body for a Matrix notice.
pub fn matrix_notice<'a>(rows: impl IntoIterator<Item = Row<'a>>) -> Option<(String, String)> {
    let mut plain = Vec::new();
    let mut html = String::new();
    let mut previous_preview = None;
    for row in rows {
        let (heading, command, emphasized) = match row {
            Row::Terminal { status, command } => {
                (format!("💻 terminal · {status}"), command, false)
            }
            Row::Notice { text, emphasized } => (text.to_owned(), None, emphasized),
        };
        let mut rich = escape_html(&heading).replace('\n', "<br>");
        if emphasized {
            rich = format!("<strong>{rich}</strong>");
        }
        // Matrix clients allow <pre>, but may strip CSS on inline <code>.
        // Share one preformatted block across adjacent previews: preserve ASCII
        // spaces for rendering and copying without a block margin between calls.
        let has_preview = command.is_some();
        match (previous_preview, has_preview) {
            (Some(true), true) => html.push('\n'),
            (Some(true), false) => html.push_str("</pre>"),
            (Some(false), false) => html.push_str("<br>"),
            (_, true) => html.push_str("<pre>"),
            (None, false) => {}
        }
        html.push_str(&rich);
        let mut fallback = heading;
        if let Some(command) = command {
            html.push_str(&format!("\n<code>{}</code>", escape_html(command)));
            fallback.push('\n');
            fallback.push_str(command);
        }
        plain.push(fallback);
        previous_preview = Some(has_preview);
    }
    if previous_preview == Some(true) {
        html.push_str("</pre>");
    }
    if plain.is_empty() {
        return None;
    }
    Some((plain.join("\n"), html))
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: [Row<'_>; 3] = [
        Row::Terminal {
            status: "completed",
            command: Some("printf 'a  b <tag>&'"),
        },
        Row::Terminal {
            status: "failed",
            command: Some("false"),
        },
        Row::Notice {
            text: "Read [sample](https://example.invalid) <script> @all",
            emphasized: true,
        },
    ];

    #[test]
    fn matrix_activity_uses_literal_html_and_a_copyable_fallback() {
        let (text, html) = matrix_notice(ROWS).unwrap();
        assert_eq!(
            text,
            "💻 terminal · completed\nprintf 'a  b <tag>&'\n💻 terminal · failed\nfalse\nRead [sample](https://example.invalid) <script> @all"
        );
        assert_eq!(
            html,
            "<pre>💻 terminal · completed\n<code>printf 'a  b &lt;tag&gt;&amp;'</code>\n💻 terminal · failed\n<code>false</code></pre><strong>Read [sample](https://example.invalid) &lt;script&gt; @all</strong>"
        );
        assert_eq!(matrix_notice([]), None);
    }

    #[test]
    fn markdown_and_whatsapp_activity_keep_commands_in_literal_code() {
        let rows = [
            Row::Terminal {
                status: "running",
                command: Some("`edge\n``` @channel `"),
            },
            ROWS[2],
        ];
        assert_eq!(
            markdown(rows).unwrap(),
            "💻 **terminal** · running\n```sh\n`edge ˋˋˋ @channel `\n```\n**Read \\[sample\\]\\(https\\:\\/\\/example\\.invalid\\) &lt;script&gt; ＠all**"
        );
        assert_eq!(
            whatsapp(rows).unwrap(),
            "💻 terminal · running\n```\n`edge ``ˋ @channel `\n```\nRead [sample](https://example.invalid) <script> @all"
        );
    }
}
