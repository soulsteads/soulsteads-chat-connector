//! Provider-neutral bounded numbered-choice text for Matrix and WhatsApp.
//! This module renders and parses only; callers authorize the sender and bind
//! the returned choice to their own exact live prompt, session and expiry.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChoicePlatform {
    Matrix,
    WhatsApp,
}

pub const APPROVAL_KEYS: [&str; 2] = ["✅", "❌"];
const KEYS: [&str; 9] = ["1️⃣", "2️⃣", "3️⃣", "4️⃣", "5️⃣", "6️⃣", "7️⃣", "8️⃣", "9️⃣"];

pub fn reaction_number(key: &str) -> Option<usize> {
    KEYS.iter()
        .position(|candidate| *candidate == key)
        .map(|index| index + 1)
}

pub fn reaction_key(index: usize) -> Option<&'static str> {
    KEYS.get(index.checked_sub(1)?).copied()
}

/// A reaction is only a decision candidate. The host must still authorize the
/// sender and match it to the exact pending approval and prompt receipt.
pub fn approval_reaction(key: &str) -> Option<bool> {
    match key {
        "✅" => Some(true),
        "❌" => Some(false),
        _ => None,
    }
}

/// Render an already reviewed preview; this does not send, truncate or authorize it.
pub fn approval_notice(platform: ChoicePlatform, preview: &str, native: bool) -> String {
    let suffix = match (platform, native) {
        (ChoicePlatform::Matrix, true) => {
            "React ✅ to approve once or ❌ to deny. Reactions are visible as unencrypted Matrix metadata."
        }
        (ChoicePlatform::WhatsApp, true) => {
            "Reply to this exact message with APPROVE ONCE or DENY, or react ✅ to approve once or ❌ to deny."
        }
        (ChoicePlatform::WhatsApp, false) => {
            "Reply to this exact message with APPROVE ONCE or DENY."
        }
        (ChoicePlatform::Matrix, false) => "Use the approval and denial lines in the notice.",
    };
    format!("{preview}\n\n{suffix}")
}

/// Parse a WhatsApp approval reply only after the host verifies its quote.
pub fn whatsapp_approval_reply(text: &str) -> Option<bool> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("approve once") {
        Some(true)
    } else if text.eq_ignore_ascii_case("deny") {
        Some(false)
    } else {
        None
    }
}

/// Do not include secrets in labels. Option names are sent in the ordinary
/// chat message; reaction keys themselves contain only generic numbers.
pub fn render(
    platform: ChoicePlatform,
    title: &str,
    code: &str,
    labels: &[&str],
) -> Option<String> {
    if !valid_code(code)
        || title.len() > 8_000
        || labels.is_empty()
        || labels.len() > 24
        || labels.iter().any(|label| {
            label.is_empty() || label.len() > 512 || label.chars().any(char::is_control)
        })
    {
        return None;
    }
    let instructions = match platform {
        ChoicePlatform::Matrix => {
            format!("React with 1–9, or send !pick {code} followed by any number:")
        }
        ChoicePlatform::WhatsApp => format!(
            "React with 1–9, reply to this message with a number, or send !pick {code} followed by any number:"
        ),
    };
    let mut result = format!("{title}\n\n{instructions}");
    for (index, label) in labels.iter().enumerate() {
        result.push_str(&format!("\n{}. {label}", index + 1));
    }
    Some(result)
}
fn valid_code(code: &str) -> bool {
    code.len() == 8 && code.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Parse explicit typed fallback. The host still verifies the code and number.
pub fn parse_reply(text: &str) -> Option<(&str, usize)> {
    let mut words = text.split_whitespace();
    if words.next()? != "!pick" {
        return None;
    }
    let code = words.next().filter(|code| valid_code(code))?;
    let number = words
        .next()?
        .parse::<usize>()
        .ok()
        .filter(|number| (1..=24).contains(number))?;
    if words.next().is_some() {
        return None;
    }
    Some((code, number))
}
/// Parse a single number in a native quoted reply. The host must verify the
/// quote itself against its prompt before using this value.
pub fn parse_quoted_number(text: &str) -> Option<usize> {
    let mut words = text.split_whitespace();
    let number = words
        .next()?
        .parse::<usize>()
        .ok()
        .filter(|number| (1..=24).contains(number))?;
    words.next().is_none().then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_choice_protocol_only_accepts_exact_controls() {
        assert_eq!(reaction_number("2️⃣"), Some(2));
        assert_eq!(reaction_number("✅"), None);
        assert_eq!(approval_reaction("✅"), Some(true));
        assert_eq!(approval_reaction("❌"), Some(false));
        assert_eq!(whatsapp_approval_reply(" approve once "), Some(true));
        assert_eq!(whatsapp_approval_reply("deny this"), None);
        assert_eq!(reaction_key(9), Some("9️⃣"));
        assert_eq!(reaction_key(10), None);
        assert_eq!(parse_reply("!pick 1234abcd 2"), Some(("1234abcd", 2)));
        for bad in [
            "!pick 1234abcd 0",
            "!pick 1234abcd 25",
            "!pick 1234abcd 1 extra",
            "!pick invalid 1",
            "!pick 1234abcd -1",
        ] {
            assert_eq!(parse_reply(bad), None);
        }
        assert_eq!(parse_quoted_number(" 2 "), Some(2));
        assert_eq!(parse_quoted_number("2 extra"), None);
        let wa = render(
            ChoicePlatform::WhatsApp,
            "Choose",
            "1234abcd",
            &["First", "Second"],
        )
        .unwrap();
        let matrix = render(
            ChoicePlatform::Matrix,
            "Choose",
            "1234abcd",
            &["First", "Second"],
        )
        .unwrap();
        assert!(wa.contains("reply to this message"));
        assert!(!matrix.contains("reply to this message"));
        assert!(render(ChoicePlatform::Matrix, "Choose", "bad", &["First"]).is_none());
        assert!(
            render(
                ChoicePlatform::Matrix,
                "Choose",
                "1234abcd",
                &["line\nbreak"]
            )
            .is_none()
        );
    }
}
