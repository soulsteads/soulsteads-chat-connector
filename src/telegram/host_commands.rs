//! Command menu wire encoding for a host-owned reconciliation loop.
use super::{BotApiError, BotCommandMenu, BotMessageContext};
use serde_json::{Value, json};

#[derive(Clone, Copy)]
pub enum BotCommandScope {
    Chat(i64),
    AllPrivateChats,
    Default,
}

#[derive(Clone, Copy)]
pub struct BotCommandSource<'a> {
    pub scope: BotCommandScope,
    pub language: Option<&'a str>,
}

impl BotCommandSource<'_> {
    fn encode(self) -> Value {
        let scope = match self.scope {
            BotCommandScope::Chat(chat) => json!({"type":"chat","chat_id":chat}),
            BotCommandScope::AllPrivateChats => json!({"type":"all_private_chats"}),
            BotCommandScope::Default => json!({"type":"default"}),
        };
        let mut body = json!({"scope":scope});
        if let Some(language) = self.language {
            body["language_code"] = json!(language);
        }
        body
    }
}

pub struct BotCommand<'a> {
    pub name: &'a str,
    pub description: &'a str,
}

fn encode_commands(commands: &[BotCommand<'_>]) -> Vec<Value> {
    commands
        .iter()
        .map(|command| json!({"command":command.name,"description":command.description}))
        .collect()
}

/// Provider read-back. A nonempty list with unrecognized fields is still
/// nonempty, and cannot be mistaken for an exact match or an empty scope.
pub struct BotCommandList(Vec<Value>);

impl BotCommandList {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn matches(&self, expected: &[BotCommand<'_>]) -> bool {
        self.0 == encode_commands(expected)
    }
}

// Telegram's menu API takes ISO 639-1, while an update can carry an IETF
// language tag. Use the assigned alpha-2 values from the Library of Congress
// crosswalk (loc.gov/standards/iso639-2/ISO-639-2_utf-8.txt), without mapping
// or truncating a reported tag to another menu scope.
const ISO_639_1: &str = "
aa ab ae af ak am an ar as av ay az ba be bg bi bm bn bo br bs ca ce ch
co cr cs cu cv cy da de dv dz ee el en eo es et eu fa ff fi fj fo fr fy
ga gd gl gn gu gv ha he hi ho hr ht hu hy hz ia id ie ig ii ik io is it
iu ja jv ka kg ki kj kk kl km kn ko kr ks ku kv kw ky la lb lg li ln lo
lt lu lv mg mh mi mk ml mn mr ms mt my na nb nd ne ng nl nn no nr nv ny
oc oj om or os pa pi pl ps pt qu rm rn ro ru rw sa sc sd se sg si sk sl
sm sn so sq sr ss st su sv sw ta te tg th ti tk tl tn to tr ts tt tw ty
ug uk ur uz ve vi vo wa wo xh yi yo za zh zu";

/// Exact localized menu scope for a Telegram private chat.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BotPrivateMenuScope {
    chat_id: i64,
    language: String,
}

impl BotPrivateMenuScope {
    pub fn new(chat_id: i64, language: &str) -> Option<Self> {
        (chat_id > 0
            && ISO_639_1
                .split_ascii_whitespace()
                .any(|code| code == language))
        .then(|| Self {
            chat_id,
            language: language.to_owned(),
        })
    }

    /// Extract the reported wire locale. The host must separately admit this
    /// chat and its sender before publishing any commands.
    pub fn reported_by(message: &BotMessageContext) -> Option<Self> {
        if message.chat_type.as_deref() != Some("private") {
            return None;
        }
        Self::new(
            message.chat_id.as_ref()?.as_i64()?,
            message.sender.language_code.as_deref()?,
        )
    }

    pub fn chat_id(&self) -> i64 {
        self.chat_id
    }

    fn sources(&self) -> [BotCommandSource<'_>; 6] {
        let localized = Some(self.language.as_str());
        let scopes = [
            BotCommandScope::Chat(self.chat_id),
            BotCommandScope::AllPrivateChats,
            BotCommandScope::Default,
        ];
        let [chat, private, default] = scopes.map(|scope| {
            [
                BotCommandSource {
                    scope,
                    language: localized,
                },
                BotCommandSource {
                    scope,
                    language: None,
                },
            ]
        });
        [
            chat[0], chat[1], private[0], private[1], default[0], default[1],
        ]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BotPrivateMenuOutcome {
    Preserved,
    Installed,
}

impl BotCommandMenu<'_> {
    /// Discover the effective menu and install an exact localized private menu
    /// only when all six provider scopes are empty. No write is retried, and
    /// successful installation requires an exact read-back.
    pub async fn install_private_if_absent(
        &self,
        target: &BotPrivateMenuScope,
        commands: &[BotCommand<'_>],
    ) -> Result<BotPrivateMenuOutcome, BotApiError> {
        let sources = target.sources();
        for source in sources {
            if !self.read(source).await?.is_empty() {
                return Ok(BotPrivateMenuOutcome::Preserved);
            }
        }
        self.write(sources[0], commands).await?;
        if !self.read(sources[0]).await?.matches(commands) {
            return Err(BotApiError::Malformed);
        }
        Ok(BotPrivateMenuOutcome::Installed)
    }

    pub async fn read(&self, source: BotCommandSource<'_>) -> Result<BotCommandList, BotApiError> {
        match self.get_commands(&source.encode()).await? {
            Value::Array(items) => Ok(BotCommandList(items)),
            _ => Err(BotApiError::Malformed),
        }
    }

    pub async fn write(
        &self,
        source: BotCommandSource<'_>,
        commands: &[BotCommand<'_>],
    ) -> Result<(), BotApiError> {
        let mut body = source.encode();
        body["commands"] = Value::Array(encode_commands(commands));
        self.set_commands(&body).await
    }
}
