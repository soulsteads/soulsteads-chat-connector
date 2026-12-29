//! Telegram text entity preparation for host-selected activity details.
use super::{BotTextEntity, reply_text::TELEGRAM_VISIBLE_LIMIT};
use crate::{activity::Row, format::grapheme_boundary};

/// Literal Telegram tool text. Entity spans are UTF-8 offsets until the Bot API
/// encodes them as UTF-16 units.
#[derive(Clone, Eq, PartialEq)]
pub struct BotActivity {
    pub text: String,
    pub entities: Vec<BotTextEntity>,
}

/// A redacted tool heading and the literal detail selected by the host.
pub struct BotToolLine<'a> {
    pub heading: String,
    pub detail: Option<&'a str>,
}

/// The host selects the visible rows, labels, and progress state for the page.
pub enum BotToolPage<'a> {
    Status {
        completed: u64,
        active: Option<BotToolLine<'a>>,
    },
    Trace {
        title: &'a str,
        page: u64,
        pages: u64,
        phase: &'a str,
        entries: &'a [BotToolLine<'a>],
    },
}

impl BotActivity {
    fn empty() -> Self {
        Self {
            text: String::new(),
            entities: Vec::new(),
        }
    }

    /// Format one heading and an optional preformatted literal.
    pub fn literal(heading: String, detail: Option<&str>) -> Self {
        Self::tool_literal(heading, detail, "pre")
    }

    fn tool_literal(heading: String, detail: Option<&str>, kind: &'static str) -> Self {
        let mut rendered = Self::empty();
        rendered.append_entity("bold", &heading);
        if let Some(detail) = detail.filter(|value| !value.is_empty()) {
            rendered.text.push('\n');
            rendered.append_entity(kind, detail);
        }
        rendered
    }

    fn append_entity(&mut self, kind: &'static str, text: &str) {
        let start = self.text.len();
        self.text.push_str(text);
        self.entities.push(BotTextEntity {
            kind,
            start,
            end: self.text.len(),
            url: None,
            language: None,
        });
    }

    fn append_line(&mut self, line: &BotToolLine<'_>) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        self.append_entity("bold", &line.heading);
        if let Some(detail) = line.detail {
            self.text.push('\n');
            self.append_entity("pre", detail);
        }
    }

    /// Format the host's visible tool page in Telegram's literal entities.
    pub fn page(page: BotToolPage<'_>) -> Self {
        let mut rendered = Self::empty();
        match page {
            BotToolPage::Status { completed, active } => {
                let count = format!("Completed: {completed} tools");
                if let Some(active) = active {
                    rendered.append_entity("bold", "Working…");
                    rendered.text.push_str("\nCurrent: ");
                    rendered.append_line(&active);
                    rendered.text.push('\n');
                    rendered.text.push_str(&count);
                } else {
                    rendered.append_entity("bold", &count);
                }
            }
            BotToolPage::Trace {
                title,
                page,
                pages,
                phase,
                entries,
            } => {
                let heading = if pages > 1 {
                    format!("{title} (part {page}/{pages}, {phase})")
                } else {
                    format!("{title} ({phase})")
                };
                rendered.append_entity("bold", &heading);
                for line in entries {
                    rendered.append_line(line);
                }
            }
        }
        rendered
    }

    /// Format compact activity with literal code spans and safe notice text.
    pub fn group<'a>(rows: impl IntoIterator<Item = Row<'a>>) -> Option<Self> {
        let mut rendered = Self::empty();
        for row in rows {
            let next = match row {
                Row::Terminal { status, command } => {
                    Self::tool_literal(format!("💻 terminal · {status}"), command, "code")
                }
                Row::Notice {
                    text,
                    emphasized: true,
                } => Self::literal(text.replace('@', "＠"), None),
                Row::Notice {
                    text,
                    emphasized: false,
                } => Self {
                    text: text.replace('@', "＠"),
                    entities: Vec::new(),
                },
            };
            if !rendered.text.is_empty() {
                rendered.text.push('\n');
            }
            let offset = rendered.text.len();
            rendered.text.push_str(&next.text);
            rendered
                .entities
                .extend(next.entities.into_iter().map(|mut entity| {
                    entity.start += offset;
                    entity.end += offset;
                    entity
                }));
        }
        (!rendered.text.is_empty()).then_some(rendered)
    }

    /// Split a tool page or output into 4096-unit messages, rebasing entities.
    pub fn chunks(&self) -> Vec<Self> {
        let mut chunks = Vec::new();
        let mut start = 0;
        while start < self.text.len() {
            let boundary = grapheme_boundary(&self.text[start..], TELEGRAM_VISIBLE_LIMIT);
            let mut end = start + boundary;
            if end < self.text.len()
                && let Some(newline) = self.text[start..end].rfind('\n')
                && newline > 0
            {
                end = start + newline + 1;
            }
            let text = self.text[start..end].to_owned();
            let entities = self
                .entities
                .iter()
                .filter_map(|entity| {
                    let entity_start = entity.start.max(start);
                    let entity_end = entity.end.min(end);
                    (entity_start < entity_end).then(|| BotTextEntity {
                        kind: entity.kind,
                        start: entity_start - start,
                        end: entity_end - start,
                        url: entity.url.clone(),
                        language: entity.language.clone(),
                    })
                })
                .collect();
            chunks.push(Self { text, entities });
            start = end;
        }
        chunks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telegram_activity_page_and_code_spans_preserve_literal_text() {
        let active = BotToolLine {
            heading: "💻 shell — running".into(),
            detail: Some("echo <code> & @member"),
        };
        let page = BotActivity::page(BotToolPage::Status {
            completed: 2,
            active: Some(active),
        });
        assert_eq!(
            page.text,
            "Working…\nCurrent: \n💻 shell — running\necho <code> & @member\nCompleted: 2 tools"
        );
        let spans = page
            .entities
            .iter()
            .map(|span| (span.kind, &page.text[span.start..span.end]))
            .collect::<Vec<_>>();
        assert_eq!(
            spans,
            [
                ("bold", "Working…"),
                ("bold", "💻 shell — running"),
                ("pre", "echo <code> & @member")
            ]
        );
        let grouped = BotActivity::group([
            Row::Terminal {
                status: "completed",
                command: Some("`literal` @member"),
            },
            Row::Notice {
                text: "Changed <file> @member",
                emphasized: false,
            },
        ])
        .unwrap();
        assert_eq!(
            grouped.text,
            "💻 terminal · completed\n`literal` @member\nChanged <file> ＠member"
        );
        assert_eq!(grouped.entities[1].kind, "code");
        assert_eq!(
            &grouped.text[grouped.entities[1].start..grouped.entities[1].end],
            "`literal` @member"
        );
    }

    #[test]
    fn tool_output_chunks_rebase_preformatted_ranges() {
        let output = "👩🏾‍💻".repeat(750);
        let rendered = BotActivity::literal("Tool output".into(), Some(&output));
        let chunks = rendered.chunks();
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.text.as_str())
                .collect::<String>(),
            rendered.text
        );
        assert_eq!(chunks[0].text, "Tool output\n");
        for chunk in &chunks[1..] {
            assert!(chunk.text.encode_utf16().count() <= 4096);
            assert_eq!(chunk.entities.len(), 1);
            assert_eq!(chunk.entities[0].kind, "pre");
            assert_eq!(chunk.entities[0].start, 0);
            assert_eq!(chunk.entities[0].end, chunk.text.len());
        }
    }
}
