//! Opt-in formatting for text replies. Incoming text is not trusted markup.
//!
//! Based on the safe CommonMark subset in Soulsteads Agent Messaging
//! (src/connectors/rich_text.rs), extended for the Chat connector dialects.
use crate::Provider;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::{borrow::Cow, fmt::Write};

/// The wire syntax used by the destination's connector.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Syntax {
    Plain,
    TelegramHtml,
    SlackMrkdwn,
    DiscordMarkdown,
    MattermostMarkdown,
    MatrixHtml,
    WhatsAppText,
}

/// Content rendered by `render`. Send it only through the same provider.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FormattedText {
    provider: Provider,
    syntax: Syntax,
    plain: String,
    body: String,
}

impl FormattedText {
    pub fn provider(&self) -> Provider {
        self.provider
    }

    pub fn syntax(&self) -> Syntax {
        self.syntax
    }

    /// Plain fallback (also Matrix's mandatory plain `body`).
    pub fn plain(&self) -> &str {
        &self.plain
    }

    /// Rendered native text (Matrix's `formatted_body`).
    pub fn body(&self) -> &str {
        &self.body
    }
}

/// Render a conservative CommonMark subset for this provider.
///
/// Raw HTML and platform tokens stay literal. Only explicit HTTP(S) links
/// become markup. In unsupported cases, keep the text rather than send
/// malformed markup. This does not split long messages or send anything.
pub fn render(provider: Provider, input: &str) -> FormattedText {
    let syntax = syntax_for(provider);
    let input = sanitize(input);
    let plain = Renderer::new(Syntax::Plain).run(&input);
    let body = if syntax == Syntax::Plain {
        plain.clone()
    } else {
        Renderer::new(syntax).run(&input)
    };
    FormattedText {
        provider,
        syntax,
        plain,
        body,
    }
}

fn syntax_for(provider: Provider) -> Syntax {
    #[allow(unreachable_patterns)]
    match provider {
        Provider::Telegram => Syntax::TelegramHtml,
        Provider::Slack => Syntax::SlackMrkdwn,
        Provider::Discord => Syntax::DiscordMarkdown,
        Provider::Mattermost | Provider::Teams => Syntax::MattermostMarkdown,
        Provider::Matrix | Provider::Web => Syntax::MatrixHtml,
        Provider::WhatsApp => Syntax::WhatsAppText,
        _ => Syntax::Plain,
    }
}

// Preserve tab/newline and legitimate zero-width joiners used by Unicode
// emoji. Drop controls that can hide content or override its visual order.
fn sanitize(text: &str) -> Cow<'_, str> {
    fn allowed(c: char) -> bool {
        matches!(c, '\n' | '\t')
            || !(c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}'
                    | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
    }
    if text.contains('\r') {
        let normalized = text.replace("\r\n", "\n").replace('\r', " ");
        return Cow::Owned(normalized.chars().filter(|c| allowed(*c)).collect());
    }
    if text.chars().all(allowed) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.chars().filter(|c| allowed(*c)).collect())
    }
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn suppress_mentions(text: &str) -> String {
    text.replace('@', "@\u{200b}")
}

// Preserve embedded @ in commands such as git@host or an email address.
// Mattermost additionally suppresses notifications at transport level.
fn mattermost_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut preceding = None;
    for c in text.chars() {
        out.push(c);
        if c == '@' && !preceding.is_some_and(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            out.push('\u{200b}');
        }
        preceding = Some(c);
    }
    out
}

fn safe_url(text: &str) -> Option<url::Url> {
    let url = url::Url::parse(text).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str() == Some("matrix.to")
    {
        return None;
    }
    Some(url)
}

fn url_attribute(url: &str) -> String {
    escape_html(url).replace('"', "%22")
}

fn neutralize_shortcode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        if c == ':' {
            let tail = &text[i + 1..];
            let length = tail
                .bytes()
                .take(64)
                .take_while(|c| c.is_ascii_alphanumeric() || b"_+-".contains(c))
                .count();
            if length > 0 && tail.as_bytes().get(length) == Some(&b':') {
                out.push('：');
                continue;
            }
        }
        out.push(c);
    }
    out
}

// Slack/WhatsApp don't consistently honor CommonMark's backslash escapes
// for literal delimiters. Keep ordinary identifiers intact, but break up
// standalone delimiter tokens instead of letting them become native markup.
fn unsupported_delimiters(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut previous = None;
    let mut characters = text.chars().peekable();
    while let Some(c) = characters.next() {
        let intraword_underscore = c == '_'
            && previous.is_some_and(char::is_alphanumeric)
            && characters.peek().is_some_and(|c| c.is_alphanumeric());
        out.push(match c {
            '`' => '′',
            '*' => '＊',
            '_' if !intraword_underscore => '＿',
            '~' => '～',
            _ => c,
        });
        previous = Some(c);
    }
    out
}

fn literal(text: &str, syntax: Syntax) -> String {
    match syntax {
        Syntax::Plain => text.into(),
        Syntax::TelegramHtml | Syntax::MatrixHtml => escape_html(&suppress_mentions(text)),
        Syntax::SlackMrkdwn => escape_html(&unsupported_delimiters(&neutralize_shortcode(text))),
        Syntax::DiscordMarkdown | Syntax::MattermostMarkdown => {
            let mut out = String::new();
            let text = neutralize_shortcode(&suppress_mentions(text));
            for c in text.chars() {
                if matches!(
                    c,
                    '\\' | '`' | '*' | '_' | '~' | '|' | '[' | ']' | '<' | '>' | '#' | '!'
                ) {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        }
        Syntax::WhatsAppText => unsupported_delimiters(&suppress_mentions(text)),
    }
}

#[derive(Clone, Copy)]
enum Style {
    Bold,
    Italic,
    Strike,
}

fn style_tokens(syntax: Syntax, style: Style) -> (&'static str, &'static str) {
    match (syntax, style) {
        (Syntax::Plain, _) => ("", ""),
        (Syntax::TelegramHtml | Syntax::MatrixHtml, Style::Bold) => ("<b>", "</b>"),
        (Syntax::TelegramHtml | Syntax::MatrixHtml, Style::Italic) => ("<i>", "</i>"),
        (Syntax::TelegramHtml | Syntax::MatrixHtml, Style::Strike) => ("<s>", "</s>"),
        (Syntax::SlackMrkdwn | Syntax::WhatsAppText, Style::Bold) => ("*", "*"),
        (Syntax::SlackMrkdwn | Syntax::WhatsAppText, Style::Italic) => ("_", "_"),
        (Syntax::SlackMrkdwn | Syntax::WhatsAppText, Style::Strike) => ("~", "~"),
        (_, Style::Bold) => ("**", "**"),
        (_, Style::Italic) => ("*", "*"),
        (_, Style::Strike) => ("~~", "~~"),
    }
}

struct Renderer {
    syntax: Syntax,
    out: String,
    styles: usize,
    link: Option<(String, usize)>,
    image_depth: usize,
    table_cell: usize,
    lists: Vec<Option<u64>>,
    block: Option<(String, String)>,
}

impl Renderer {
    fn new(syntax: Syntax) -> Self {
        Self {
            syntax,
            out: String::new(),
            styles: 0,
            link: None,
            image_depth: 0,
            table_cell: 0,
            lists: Vec::new(),
            block: None,
        }
    }

    fn run(mut self, source: &str) -> String {
        let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
        for event in Parser::new_ext(source, options) {
            match event {
                Event::Start(Tag::Image { .. }) => self.image_depth += 1,
                Event::End(TagEnd::Image) => self.image_depth -= 1,
                Event::Start(Tag::CodeBlock(kind)) => {
                    let language = match kind {
                        CodeBlockKind::Fenced(info) => info
                            .split_ascii_whitespace()
                            .next()
                            .filter(|value| {
                                value.len() <= 32
                                    && value.bytes().all(|c| {
                                        c.is_ascii_alphanumeric() || c == b'-' || c == b'_'
                                    })
                            })
                            .unwrap_or_default()
                            .to_owned(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    self.block = Some((language, String::new()));
                }
                Event::End(TagEnd::CodeBlock) => self.end_block(),
                Event::Start(Tag::Strong | Tag::Heading { .. } | Tag::TableHead) => {
                    if matches!(event, Event::Start(Tag::TableHead)) {
                        self.table_cell = 0;
                    }
                    self.start_style(Style::Bold);
                }
                Event::End(TagEnd::Strong) => self.end_style(Style::Bold),
                Event::End(TagEnd::Heading(_) | TagEnd::TableHead) => {
                    self.end_style(Style::Bold);
                    self.breaks(if matches!(event, Event::End(TagEnd::Heading(_))) {
                        2
                    } else {
                        1
                    });
                }
                Event::Start(Tag::Emphasis) => self.start_style(Style::Italic),
                Event::End(TagEnd::Emphasis) => self.end_style(Style::Italic),
                Event::Start(Tag::Strikethrough) => self.start_style(Style::Strike),
                Event::End(TagEnd::Strikethrough) => self.end_style(Style::Strike),
                Event::Start(Tag::Link { dest_url, .. }) if self.image_depth == 0 => {
                    if let Some(url) = safe_url(&dest_url) {
                        let raw = url.to_string();
                        let escaped = url_attribute(&raw);
                        match self.syntax {
                            Syntax::TelegramHtml | Syntax::MatrixHtml => {
                                let _ = write!(self.out, "<a href=\"{escaped}\">");
                            }
                            Syntax::SlackMrkdwn => {
                                let escaped = escaped.replace('|', "%7C");
                                let _ = write!(self.out, "<{escaped}|");
                            }
                            Syntax::DiscordMarkdown | Syntax::MattermostMarkdown => {
                                self.out.push('[')
                            }
                            _ => {}
                        }
                        self.link = Some((raw, self.out.len()));
                    }
                }
                Event::End(TagEnd::Link) if self.image_depth == 0 => self.end_link(),
                Event::Start(Tag::List(first)) => self.lists.push(first),
                Event::End(TagEnd::List(_)) => {
                    self.lists.pop();
                    self.breaks(2);
                }
                Event::Start(Tag::Item) => {
                    self.breaks(1);
                    if let Some(Some(number)) = self.lists.last_mut() {
                        let _ = write!(self.out, "{number}. ");
                        *number = number.saturating_add(1);
                    } else {
                        self.out.push_str("• ");
                    }
                }
                Event::Start(Tag::TableRow) => {
                    self.table_cell = 0;
                    self.out.push_str("• ");
                }
                Event::Start(Tag::TableCell) => {
                    if self.table_cell > 0 {
                        self.out.push_str(" · ");
                    }
                    self.table_cell += 1;
                }
                Event::End(TagEnd::TableRow | TagEnd::Item) => self.breaks(1),
                Event::End(TagEnd::Paragraph | TagEnd::Table | TagEnd::BlockQuote(_)) => {
                    self.breaks(2)
                }
                Event::SoftBreak | Event::HardBreak => self.out.push('\n'),
                Event::Rule => {
                    self.breaks(1);
                    self.out.push_str("───");
                    self.breaks(2);
                }
                Event::Code(code) => self.inline_code(&code),
                Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                    if let Some((_, code)) = &mut self.block {
                        code.push_str(&text);
                    } else if self.syntax == Syntax::SlackMrkdwn && self.link.is_some() {
                        self.out
                            .push_str(&literal(&text, self.syntax).replace('|', "｜"));
                    } else {
                        self.out.push_str(&literal(&text, self.syntax));
                    }
                }
                _ => {}
            }
        }
        let result = self.out.trim();
        self.finish(result)
    }

    fn finish(&self, mut text: &str) -> String {
        if self.syntax != Syntax::MatrixHtml {
            return text.into();
        }
        let mut out = String::new();
        while let Some((before, remainder)) = text.split_once("<pre>") {
            let Some((block, after)) = remainder.split_once("</pre>") else {
                break;
            };
            out.push_str(&before.replace('\n', "<br>"));
            out.push_str("<pre>");
            out.push_str(block);
            out.push_str("</pre>");
            text = after;
        }
        out.push_str(&text.replace('\n', "<br>"));
        out
    }

    fn breaks(&mut self, count: usize) {
        if !self.out.is_empty() {
            let have = self.out.bytes().rev().take_while(|b| *b == b'\n').count();
            for _ in have..count {
                self.out.push('\n');
            }
        }
    }

    fn start_style(&mut self, style: Style) {
        self.styles += 1;
        self.out.push_str(style_tokens(self.syntax, style).0);
    }

    fn end_style(&mut self, style: Style) {
        self.styles -= 1;
        self.out.push_str(style_tokens(self.syntax, style).1);
    }

    fn end_link(&mut self) {
        let Some((raw, label_start)) = self.link.take() else {
            return;
        };
        match self.syntax {
            Syntax::TelegramHtml | Syntax::MatrixHtml => self.out.push_str("</a>"),
            Syntax::SlackMrkdwn => self.out.push('>'),
            Syntax::DiscordMarkdown | Syntax::MattermostMarkdown => {
                let escaped = raw
                    .replace('(', "%28")
                    .replace(')', "%29")
                    .replace('<', "%3C")
                    .replace('>', "%3E")
                    .replace('\"', "%22")
                    .replace('@', "%40");
                let _ = write!(self.out, "]({escaped})");
            }
            Syntax::Plain | Syntax::WhatsAppText if self.out[label_start..] != raw => {
                let _ = write!(self.out, " ({raw})");
            }
            _ => {}
        }
    }

    fn inline_code(&mut self, text: &str) {
        match self.syntax {
            // Telegram cannot nest code spans inside another entity.
            Syntax::TelegramHtml if self.styles > 0 || self.link.is_some() => {
                self.out.push_str(&literal(text, self.syntax));
            }
            Syntax::TelegramHtml | Syntax::MatrixHtml => {
                let _ = write!(self.out, "<code>{}</code>", escape_html(text));
            }
            Syntax::Plain => self.out.push_str(text),
            Syntax::SlackMrkdwn if !text.contains('`') && self.link.is_none() => {
                let _ = write!(self.out, "`{}`", escape_html(text));
            }
            Syntax::DiscordMarkdown | Syntax::MattermostMarkdown | Syntax::WhatsAppText
                if !text.contains('`') && self.link.is_none() =>
            {
                let text = if self.syntax == Syntax::MattermostMarkdown {
                    Cow::Owned(mattermost_code(text))
                } else {
                    Cow::Borrowed(text)
                };
                let _ = write!(self.out, "`{text}`");
            }
            _ => self.out.push_str(&literal(text, self.syntax)),
        }
    }

    fn end_block(&mut self) {
        let Some((language, code)) = self.block.take() else {
            return;
        };
        self.breaks(1);
        match self.syntax {
            Syntax::TelegramHtml if !language.is_empty() => {
                let _ = write!(
                    self.out,
                    "<pre><code class=\"language-{language}\">{}</code></pre>",
                    escape_html(&code)
                );
            }
            Syntax::TelegramHtml | Syntax::MatrixHtml => {
                let _ = write!(self.out, "<pre><code>{}</code></pre>", escape_html(&code));
            }
            Syntax::Plain => self.out.push_str(&code),
            Syntax::SlackMrkdwn => {
                let _ = write!(
                    self.out,
                    "```\n{}\n```",
                    escape_html(code.trim_end_matches('\n')).replace("```", "``\u{200b}`")
                );
            }
            Syntax::DiscordMarkdown | Syntax::MattermostMarkdown | Syntax::WhatsAppText => {
                let language = if self.syntax == Syntax::WhatsAppText {
                    ""
                } else {
                    &language
                };
                let code = code.trim_end_matches('\n');
                let code = if self.syntax == Syntax::MattermostMarkdown {
                    Cow::Owned(mattermost_code(code))
                } else {
                    Cow::Borrowed(code)
                };
                let code = code.replace("```", "``\u{200b}`");
                let _ = write!(self.out, "```{language}\n{code}\n```");
            }
        }
        self.breaks(2);
    }
}

/// The normalized action behind a tool call. Icons match Agent Messaging.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ToolKind {
    Terminal,
    Skill,
    Read,
    Write,
    Edit,
    Delete,
    Move,
    Search,
    Web,
    Plan,
    Other,
}

impl ToolKind {
    pub fn from_name(name: &str) -> Self {
        let name = name.rsplit("__").next().unwrap_or(name);
        match name.to_ascii_lowercase().as_str() {
            "bash" | "terminal" | "console" | "shell" | "shell_command" | "exec"
            | "exec_command" | "execute_command" | "run_command" => Self::Terminal,
            "skill" | "skill_view" | "skill_activate" => Self::Skill,
            "read" | "read_file" | "readfile" | "skill_read" => Self::Read,
            "write" | "write_file" | "writefile" | "create_file" => Self::Write,
            "edit" | "edit_file" | "editfile" | "patch" | "apply_patch" | "multiedit" => Self::Edit,
            "delete" | "delete_file" | "remove_file" => Self::Delete,
            "move" | "move_file" | "rename_file" => Self::Move,
            "search" | "grep" | "glob" | "search_files" => Self::Search,
            "websearch" | "web_search" | "webfetch" | "web_fetch" | "fetch" => Self::Web,
            "think" | "plan" => Self::Plan,
            _ => Self::Other,
        }
    }

    pub fn emoji(self) -> &'static str {
        self.label().0
    }

    fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Terminal => ("💻", "Terminal"),
            Self::Skill => ("📚", "Skill"),
            Self::Read => ("📖", "Read"),
            Self::Write => ("📝", "Write"),
            Self::Edit => ("🔧", "Edit"),
            Self::Delete => ("🗑️", "Delete"),
            Self::Move => ("📁", "Move"),
            Self::Search => ("🔎", "File search"),
            Self::Web => ("🌐", "Web"),
            Self::Plan => ("📝", "Plan"),
            Self::Other => ("⚙️", "Tool"),
        }
    }
}

/// Structured statuses, never rendered from arbitrary tool output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ToolStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
    Incomplete,
}

/// Render an activity notice without exposing arguments, output, paths or
/// untrusted names. Agents and tool execution live in the caller.
pub fn tool_activity(kind: ToolKind, status: ToolStatus) -> String {
    let (icon, label) = kind.label();
    let status = match status {
        ToolStatus::Pending => "pending",
        ToolStatus::Running => "running",
        ToolStatus::Completed => "completed",
        ToolStatus::Failed => "failed",
        ToolStatus::Cancelled => "canceled",
        ToolStatus::Incomplete => "incomplete",
    };
    format!("{icon} {label} — {status}")
}

/// Optional, caller-approved preview fields. Defaults to a label-only notice.
/// Output is never inferred from a command, and may contain sensitive data.
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolPreview<'a> {
    pub summary: Option<&'a str>,
    pub command: Option<&'a str>,
    pub output: Option<&'a str>,
}

/// Format a tool status with a literal command and separately approved output.
/// Console input is not parsed as Markdown. Do not include secrets in a
/// preview. Provider size limits still apply.
pub fn tool_notice(
    provider: Provider,
    kind: ToolKind,
    status: ToolStatus,
    preview: ToolPreview<'_>,
) -> FormattedText {
    tool_notice_count(provider, kind, status, preview, 1)
}

pub(crate) fn tool_notice_count(
    provider: Provider,
    kind: ToolKind,
    status: ToolStatus,
    preview: ToolPreview<'_>,
    count: usize,
) -> FormattedText {
    let syntax = syntax_for(provider);
    let mut notice = tool_activity(kind, status);
    if count > 1 {
        let _ = write!(notice, " ({count}x)");
    }
    let render_notice = |syntax| {
        let mut renderer = Renderer::new(syntax);
        renderer.out.push_str(&notice);
        if let Some(summary) = preview.summary {
            renderer.breaks(1);
            renderer.out.push_str(&literal(&sanitize(summary), syntax));
        }
        for (label, text) in [("Command", preview.command), ("Output", preview.output)] {
            if let Some(text) = text {
                renderer.breaks(2);
                renderer.out.push_str(label);
                renderer.block = Some((String::new(), sanitize(text).into_owned()));
                renderer.end_block();
            }
        }
        renderer.finish(renderer.out.trim_end())
    };
    let plain = render_notice(Syntax::Plain);
    let body = if syntax == Syntax::Plain {
        plain.clone()
    } else {
        render_notice(syntax)
    };
    FormattedText {
        provider,
        syntax,
        plain,
        body,
    }
}

pub(crate) fn join_notices(provider: Provider, notices: &[FormattedText]) -> FormattedText {
    let syntax = syntax_for(provider);
    let separator = if syntax == Syntax::MatrixHtml {
        "<br><br>"
    } else {
        "\n\n"
    };
    FormattedText {
        provider,
        syntax,
        plain: notices
            .iter()
            .map(FormattedText::plain)
            .collect::<Vec<_>>()
            .join("\n\n"),
        body: notices
            .iter()
            .map(FormattedText::body)
            .collect::<Vec<_>>()
            .join(separator),
    }
}

pub(crate) fn preview_has_hidden_controls(text: &str) -> bool {
    text.chars().any(char::is_control) || sanitize(text).len() != text.len()
}

#[cfg(test)]
mod tests {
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
            telegram.body().contains(
                "<pre><code class=\"language-rust\">let s = \"&lt;b&gt;\";\n</code></pre>"
            )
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
        assert!(note.body().contains(
            "<pre><code>printf '**literal** &lt;@123&gt; &amp;_TEST_ **yes**'</code></pre>"
        ));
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
}
