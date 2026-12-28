//! Slack Block Kit encoding for literal, host-composed rich text.
use serde_json::{Value, json};

/// One rich-text block. Its sections are rendered in order.
pub struct SlackRichTextBlock(pub Vec<SlackRichTextSection>);

/// A literal inline row or a preformatted section within a rich-text block.
pub enum SlackRichTextSection {
    Inline(Vec<SlackRichTextSpan>),
    Preformatted(String),
}

/// Literal inline text with optional styling. These spans are not Slack markup.
pub enum SlackRichTextSpan {
    Plain(String),
    Bold(String),
    Code(String),
}

impl SlackRichTextBlock {
    /// A block with a single inline section.
    pub fn row(spans: Vec<SlackRichTextSpan>) -> Self {
        Self(vec![SlackRichTextSection::Inline(spans)])
    }

    pub(super) fn encode(&self) -> Value {
        let elements: Vec<_> = self.0.iter().map(SlackRichTextSection::encode).collect();
        json!({"type":"rich_text","elements":elements})
    }
}

impl SlackRichTextSection {
    fn encode(&self) -> Value {
        match self {
            Self::Inline(spans) => {
                let elements: Vec<_> = spans.iter().map(SlackRichTextSpan::encode).collect();
                json!({"type":"rich_text_section","elements":elements})
            }
            Self::Preformatted(text) => json!({
                "type":"rich_text_preformatted","elements":[{"type":"text","text":text}]
            }),
        }
    }
}

impl SlackRichTextSpan {
    fn encode(&self) -> Value {
        match self {
            Self::Plain(text) => json!({"type":"text","text":text}),
            Self::Bold(text) => json!({"type":"text","text":text,"style":{"bold":true}}),
            Self::Code(text) => json!({"type":"text","text":text,"style":{"code":true}}),
        }
    }
}
