//! Outbound Telegram reply text prepared without selecting a destination or sending.
use crate::format::{Syntax, grapheme_boundary, reply_markup};
use unicode_segmentation::UnicodeSegmentation;

/// One Bot API reply chunk with a plain fallback for optional Telegram HTML.
#[derive(Debug, Eq, PartialEq)]
pub struct BotReplyChunk {
    pub text: String,
    pub html: Option<String>,
}

/// Prepare ordered reply chunks within Telegram's visible and raw markup budgets.
pub fn prepare_host_reply(text: &str) -> Vec<BotReplyChunk> {
    reply_markup::render(text, Syntax::TelegramHtml)
        .and_then(|html| split_rendered_html(&html))
        .unwrap_or_else(|| {
            split_lines(text, TELEGRAM_VISIBLE_LIMIT)
                .into_iter()
                .map(|text| BotReplyChunk { text, html: None })
                .collect()
        })
}

pub(super) const TELEGRAM_VISIBLE_LIMIT: usize = 4096;
// The Bot API checks the UTF-8 length of `text` before it parses HTML.
const TELEGRAM_RAW_TEXT_LIMIT: usize = 32_768;

struct ReplyTag<'a> {
    name: &'a str,
    opening: &'a str,
    parent: Option<usize>,
    open_bytes: usize,
    close_bytes: usize,
}

#[derive(Clone, Copy)]
struct ReplyScalar {
    start: usize,
    end: usize,
    tag: Option<usize>,
}

struct RenderedReply<'a> {
    html: &'a str,
    text: String,
    scalars: Vec<ReplyScalar>,
    tags: Vec<ReplyTag<'a>>,
}

impl<'a> RenderedReply<'a> {
    // Parse only the escaped HTML emitted by rich_text::render. Index each decoded
    // scalar back to its full encoding and the active formatting at that point.
    fn parse(html: &'a str) -> Option<Self> {
        let mut reply = Self {
            html,
            text: String::new(),
            scalars: Vec::new(),
            tags: Vec::new(),
        };
        let mut pos = 0;
        let mut active: Option<usize> = None;
        while pos < html.len() {
            let input = &html[pos..];
            if input.starts_with('<') {
                let end = input.find('>')? + 1;
                let opening = &input[..end];
                let syntax = &opening[1..end - 1];
                if let Some(name) = syntax.strip_prefix('/') {
                    let tag = &reply.tags[active?];
                    if tag.name != name {
                        return None;
                    }
                    active = tag.parent;
                } else {
                    let name = syntax.split_ascii_whitespace().next()?;
                    if !matches!(
                        name,
                        "a" | "b" | "blockquote" | "code" | "i" | "pre" | "s" | "u"
                    ) {
                        return None;
                    }
                    let parent = active.map(|index| &reply.tags[index]);
                    let tag = ReplyTag {
                        name,
                        opening,
                        parent: active,
                        open_bytes: opening.len() + parent.map_or(0, |tag| tag.open_bytes),
                        close_bytes: name.len() + 3 + parent.map_or(0, |tag| tag.close_bytes),
                    };
                    active = Some(reply.tags.len());
                    reply.tags.push(tag);
                }
                pos += end;
                continue;
            }
            let (character, bytes) = if input.starts_with('&') {
                let entity = &input[..input.find(';')? + 1];
                let decoded = match entity {
                    "&amp;" => '&',
                    "&lt;" => '<',
                    "&gt;" => '>',
                    "&quot;" => '"',
                    _ => return None,
                };
                (decoded, entity.len())
            } else {
                let character = input.chars().next()?;
                (character, character.len_utf8())
            };
            reply.text.push(character);
            reply.scalars.push(ReplyScalar {
                start: pos,
                end: pos + bytes,
                tag: active,
            });
            pos += bytes;
        }
        (active.is_none() && !reply.text.is_empty()).then_some(reply)
    }

    fn html_bytes(&self, first: ReplyScalar, last: ReplyScalar) -> usize {
        first.tag.map_or(0, |index| self.tags[index].open_bytes) + last.end - first.start
            + last.tag.map_or(0, |index| self.tags[index].close_bytes)
    }

    fn tag_stack(&self, head: Option<usize>) -> impl Iterator<Item = &ReplyTag<'_>> {
        std::iter::successors(head, |&index| self.tags[index].parent).map(|index| &self.tags[index])
    }

    fn html_chunk(&self, first: ReplyScalar, last: ReplyScalar) -> String {
        let mut html = String::with_capacity(self.html_bytes(first, last));
        let openings: Vec<_> = self.tag_stack(first.tag).map(|tag| tag.opening).collect();
        for opening in openings.into_iter().rev() {
            html.push_str(opening);
        }
        html.push_str(&self.html[first.start..last.end]);
        for tag in self.tag_stack(last.tag) {
            html.push_str("</");
            html.push_str(tag.name);
            html.push('>');
        }
        html
    }
}

#[derive(Default)]
struct ReplyChunk {
    scalars: std::ops::Range<usize>,
    decoded: std::ops::Range<usize>,
    units: usize,
    formatted: bool,
}

impl ReplyChunk {
    fn fits(&self, reply: &RenderedReply<'_>, start: usize, end: usize, units: usize) -> bool {
        units <= TELEGRAM_VISIBLE_LIMIT
            && (!self.formatted
                || reply.html_bytes(reply.scalars[start], reply.scalars[end - 1])
                    <= TELEGRAM_RAW_TEXT_LIMIT)
    }

    fn include_blank(&mut self, reply: &RenderedReply<'_>, blank: &Self) -> bool {
        // A discarded blank can leave a gap; an HTML slice must not span it.
        if self.scalars.end != blank.scalars.start && blank.scalars.end != self.scalars.start {
            return false;
        }
        let start = self.scalars.start.min(blank.scalars.start);
        let end = self.scalars.end.max(blank.scalars.end);
        let units = self.units + blank.units;
        if !self.fits(reply, start, end, units) {
            return false;
        }
        self.scalars = start..end;
        self.decoded =
            self.decoded.start.min(blank.decoded.start)..self.decoded.end.max(blank.decoded.end);
        self.units = units;
        true
    }
}

fn split_rendered_html(html: &str) -> Option<Vec<BotReplyChunk>> {
    let reply = RenderedReply::parse(html)?;
    let chunks =
        pack_rendered_reply(&reply, true).or_else(|| pack_rendered_reply(&reply, false))?;
    Some(
        chunks
            .into_iter()
            .map(|chunk| {
                let rich = chunk.formatted.then(|| {
                    reply.html_chunk(
                        reply.scalars[chunk.scalars.start],
                        reply.scalars[chunk.scalars.end - 1],
                    )
                });
                BotReplyChunk {
                    text: reply.text[chunk.decoded].to_owned(),
                    html: rich,
                }
            })
            .collect(),
    )
}

fn pack_rendered_reply(
    reply: &RenderedReply<'_>,
    prefer_code_lines: bool,
) -> Option<Vec<ReplyChunk>> {
    let mut chunks = Vec::new();
    let mut chunk = ReplyChunk::default();
    let mut append = |text: &str, width: usize| {
        let end = chunk.scalars.end;
        let next_end = end + text.chars().count();
        let fits_html = reply.html_bytes(reply.scalars[end], reply.scalars[next_end - 1])
            <= TELEGRAM_RAW_TEXT_LIMIT;
        if chunk.units != 0
            && (chunk.formatted != fits_html
                || !chunk.fits(reply, chunk.scalars.start, next_end, chunk.units + width))
        {
            let decoded_end = chunk.decoded.end;
            chunks.push(std::mem::take(&mut chunk));
            chunk.scalars = end..end;
            chunk.decoded = decoded_end..decoded_end;
        }
        // A span with more markup than can fit even by itself travels as plain
        // decoded text. Continue with HTML after leaving the over-budget span.
        chunk.formatted = fits_html;
        chunk.scalars.end = next_end;
        chunk.decoded.end += text.len();
        chunk.units += width;
    };
    let mut scalar_start = 0;
    for line in reply.text.split_inclusive('\n') {
        let scalar_end = scalar_start + line.chars().count();
        let first = reply.scalars[scalar_start];
        let last = reply.scalars[scalar_end - 1];
        let width = line.encode_utf16().count();
        // Pack whole rendered code lines when they fit an empty message.
        // Keep the original grapheme/HTML budgeting for oversized lines and prose.
        if prefer_code_lines
            && first.tag == last.tag
            && width <= TELEGRAM_VISIBLE_LIMIT
            && reply.tag_stack(first.tag).any(|tag| tag.name == "pre")
            && reply.html_bytes(first, last) <= TELEGRAM_RAW_TEXT_LIMIT
        {
            append(line, width);
        } else {
            for cluster in line.graphemes(true) {
                let width = cluster.encode_utf16().count();
                if width > TELEGRAM_VISIBLE_LIMIT {
                    // Only split inside a grapheme when it cannot fit even as plain text.
                    for character in cluster.chars() {
                        let mut bytes = [0; 4];
                        append(character.encode_utf8(&mut bytes), character.len_utf16());
                    }
                } else {
                    append(cluster, width);
                }
            }
        }
        scalar_start = scalar_end;
    }
    chunks.push(chunk);

    // Telegram rejects whitespace-only messages. Preserve separators on either
    // side when they fit, without changing a nonblank chunk's formatting mode.
    let mut nonblank: Vec<ReplyChunk> = Vec::new();
    let mut chunks = chunks.into_iter().peekable();
    while let Some(chunk) = chunks.next() {
        if !reply.text[chunk.decoded.clone()].trim().is_empty() {
            nonblank.push(chunk);
            continue;
        }
        if nonblank
            .last_mut()
            .is_some_and(|last| last.include_blank(reply, &chunk))
            || chunks.peek_mut().is_some_and(|next| {
                !reply.text[next.decoded.clone()].trim().is_empty()
                    && next.include_blank(reply, &chunk)
            })
        {
            continue;
        }
        // Whole-line packing can strand code whitespace between full messages.
        // Retry the original grapheme packing before dropping that whitespace.
        if prefer_code_lines
            && reply.scalars[chunk.scalars]
                .iter()
                .any(|scalar| reply.tag_stack(scalar.tag).any(|tag| tag.name == "pre"))
        {
            return None;
        }
    }
    Some(nonblank)
}

fn split_lines(text: &str, limit: usize) -> Vec<String> {
    let mut output = Vec::new();
    let mut remaining = text;
    while remaining.encode_utf16().count() > limit {
        let boundary = grapheme_boundary(remaining, limit);
        let split_at = remaining
            .char_indices()
            .take_while(|(offset, _)| *offset < boundary)
            .filter(|(_, character)| *character == '\n')
            .map(|(offset, _)| offset)
            .last()
            .filter(|offset| *offset > 0)
            .map_or(boundary, |offset| offset + 1);
        output.push(remaining[..split_at].to_owned());
        remaining = &remaining[split_at..];
    }
    if !remaining.is_empty() {
        output.push(remaining.to_owned());
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_reply_keeps_markup_and_plain_fallback_aligned_across_graphemes() {
        let text = "👩🏾‍💻".repeat(750);
        let chunks = prepare_host_reply(&format!("**{text}**"));
        assert!(chunks.len() > 1);
        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.text.as_str())
                .collect::<String>(),
            text
        );
        for chunk in chunks {
            assert!(chunk.text.encode_utf16().count() <= TELEGRAM_VISIBLE_LIMIT);
            assert!(chunk.text.graphemes(true).all(|cluster| cluster == "👩🏾‍💻"));
            assert_eq!(chunk.html.unwrap(), format!("<b>{}</b>", chunk.text));
        }
    }

    #[test]
    fn oversized_html_wrapper_falls_back_only_for_its_own_text() {
        let source = format!(
            "[Reference](https://example.org/{}) then **continue**",
            "x".repeat(TELEGRAM_RAW_TEXT_LIMIT)
        );
        let chunks = prepare_host_reply(&source);
        assert_eq!(
            chunks[0],
            BotReplyChunk {
                text: "Reference".into(),
                html: None
            }
        );
        assert_eq!(
            chunks[1],
            BotReplyChunk {
                text: " then continue".into(),
                html: Some(" then <b>continue</b>".into()),
            }
        );
    }
}
