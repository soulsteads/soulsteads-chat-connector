//! Interactive Mattermost attachment buttons and static lists.
use super::{Mattermost, REPLY_LIMIT, id, valid_id};
use crate::{
    ChatContext, Destination, Error, Message, Provider,
    access::{AccessPolicy, Interaction},
    check_text, http,
};
use reqwest::Url;
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

const MAX_CALLBACK: usize = 16 * 1024;
const NONCE_KEY: &str = "soulsteads_nonce";
const BUTTON_KEY: &str = "soulsteads_choice";

/// An operator-configured callback for one Mattermost team. Never construct
/// this from agent, message, or callback input.
pub struct MattermostChoiceRoute {
    team_id: String,
    callback: Url,
}

impl MattermostChoiceRoute {
    /// Requires an absolute HTTPS endpoint without credentials, a query, or
    /// a fragment. Mattermost makes the callback request; this library does
    /// not contact this URL or attach the bot token to it.
    pub fn new(team_id: &str, https_callback: &str) -> Result<Self, Error> {
        let callback = Url::parse(https_callback).map_err(|_| Error::Configuration)?;
        if !valid_id(team_id)
            || https_callback.len() > 2048
            || callback.scheme() != "https"
            || !callback.has_host()
            || !callback.username().is_empty()
            || callback.password().is_some()
            || callback.query().is_some()
            || callback.fragment().is_some()
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            team_id: team_id.into(),
            callback,
        })
    }
}

/// A stable ASCII-alphanumeric ID and human-readable label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MattermostChoice<'a> {
    pub id: &'a str,
    pub label: &'a str,
}

/// A finite set of host-defined choices. Dynamic user/channel lists are not
/// supported because they are not an exact set known to the host.
#[derive(Clone, Copy, Debug)]
pub enum MattermostChoiceMenu<'a> {
    Buttons(&'a [MattermostChoice<'a>]),
    StaticList {
        label: &'a str,
        choices: &'a [MattermostChoice<'a>],
    },
}

/// One delivered prompt. Retain server-side, with expiry and single-use
/// enforcement; do not log or expose it to browsers. Callback admission is
/// side-effect free and is not permission to run a tool or approve an action.
pub struct MattermostPendingChoice {
    team_id: String,
    channel_id: String,
    sender_id: String,
    post_id: String,
    thread_id: Option<String>,
    nonce: String,
    static_list: bool,
    choices: Vec<String>,
}

/// An admitted selection from the original prompt's actor and context.
#[derive(Debug, PartialEq, Eq)]
pub struct MattermostChoiceSelection<'a> {
    pub choice_id: &'a str,
    pub post_id: &'a str,
    pub channel_id: &'a str,
    pub sender_id: &'a str,
    pub thread_id: Option<&'a str>,
}

impl MattermostPendingChoice {
    /// Provider-issued ID of the delivered prompt, for indexing pending state.
    pub fn post_id(&self) -> &str {
        &self.post_id
    }

    /// Admit one bounded JSON body for this pending prompt, with the host's
    /// current exact command policy. The host owns HTTPS, body limits, expiry,
    /// atomic single-use handling, user-visible acknowledgment, and any
    /// action-specific authorization. Never trust a root from the callback.
    pub fn admit(
        &self,
        content_type: &str,
        body: &[u8],
        policy: &AccessPolicy<'_>,
    ) -> Result<MattermostChoiceSelection<'_>, Error> {
        let mime = content_type.split(';').next().unwrap_or_default().trim();
        if !mime.eq_ignore_ascii_case("application/json")
            || body.is_empty()
            || body.len() > MAX_CALLBACK
        {
            return Err(Error::Payload);
        }
        let value: Value = serde_json::from_slice(body).map_err(|_| Error::Payload)?;
        let context = value["context"].as_object().ok_or(Error::Authentication)?;
        let nonce = context
            .get(NONCE_KEY)
            .and_then(Value::as_str)
            .ok_or(Error::Authentication)?;
        if !bool::from(self.nonce.as_bytes().ct_eq(nonce.as_bytes())) {
            return Err(Error::Authentication);
        }
        let chat_context = self
            .thread_id
            .as_deref()
            .map_or(ChatContext::Main, ChatContext::Thread);
        if id(&value["team_id"]) != Some(&self.team_id)
            || id(&value["channel_id"]) != Some(&self.channel_id)
            || id(&value["user_id"]) != Some(&self.sender_id)
            || id(&value["post_id"]) != Some(&self.post_id)
            || !policy.matches(
                Provider::Mattermost,
                &self.channel_id,
                chat_context,
                &self.sender_id,
                Interaction::Command,
            )
        {
            return Err(Error::WrongDestination);
        }
        let selected = if self.static_list && !context.contains_key(BUTTON_KEY) {
            context.get("selected_option")
        } else if !self.static_list && !context.contains_key("selected_option") {
            context.get(BUTTON_KEY)
        } else {
            None
        }
        .and_then(Value::as_str)
        .ok_or(Error::Payload)?;
        let choice_id = self
            .choices
            .iter()
            .find(|choice| choice.as_str() == selected)
            .ok_or(Error::Payload)?;
        Ok(MattermostChoiceSelection {
            choice_id,
            post_id: &self.post_id,
            channel_id: &self.channel_id,
            sender_id: &self.sender_id,
            thread_id: self.thread_id.as_deref(),
        })
    }
}

impl Mattermost {
    /// Post a prompt in the exact admitted channel/thread. `nonce` must be
    /// 32 fresh, unpredictable bytes from the host's cryptographic RNG, used
    /// only for this prompt. The returned pending receipt is not retryable on
    /// uncertain delivery and does not itself consume callbacks.
    pub async fn post_choices(
        &self,
        to: &Message,
        text: &str,
        route: &MattermostChoiceRoute,
        menu: MattermostChoiceMenu<'_>,
        nonce: [u8; 32],
        policy: &AccessPolicy<'_>,
    ) -> Result<MattermostPendingChoice, Error> {
        let channel = match to.destination.as_ref() {
            Destination::Mattermost {
                origin,
                bot,
                channel,
                ..
            } if origin == self.api.as_str() && bot == &self.bot_id => channel,
            _ => return Err(Error::WrongDestination),
        };
        let thread = match to.context() {
            ChatContext::Main => None,
            ChatContext::Thread(root) => Some(root),
            ChatContext::Unknown => return Err(Error::WrongDestination),
        };
        if !policy.allows(to, Interaction::Command) {
            return Err(Error::WrongDestination);
        }
        let text = text.replace('@', "@\u{200b}");
        check_text(&text, REPLY_LIMIT)?;
        if nonce.iter().all(|&byte| byte == 0) {
            return Err(Error::Configuration);
        }
        let nonce = encode_nonce(nonce);
        let (actions, choices, static_list) = actions(route, menu, &nonce)?;
        let root = thread.unwrap_or_default();
        let posted = http::body_json(
            self.client
                .post(self.endpoint(&["posts"]))
                .query(&[("silent", "true")])
                .header(reqwest::header::AUTHORIZATION, self.auth.clone())
                .json(&json!({
                    "channel_id":channel,
                    "root_id":root,
                    "message":text,
                    "props":{"attachments":[{"fallback":"Choose an option", "actions":actions}]}
                })),
        )
        .await?;
        if id(&posted["channel_id"]) != Some(channel) || posted["root_id"].as_str() != Some(root) {
            return Err(Error::Payload);
        }
        Ok(MattermostPendingChoice {
            team_id: route.team_id.clone(),
            channel_id: channel.clone(),
            sender_id: to.sender_id().into(),
            post_id: id(&posted["id"]).ok_or(Error::Payload)?.into(),
            thread_id: thread.map(str::to_owned),
            nonce,
            choices,
            static_list,
        })
    }
}

fn encode_nonce(nonce: [u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    nonce
        .into_iter()
        .flat_map(|byte| {
            [
                char::from(HEX[(byte >> 4) as usize]),
                char::from(HEX[(byte & 15) as usize]),
            ]
        })
        .collect()
}

fn label_ok(label: &str) -> bool {
    !label.trim().is_empty() && label.len() <= 80 && !label.chars().any(char::is_control)
}

fn actions(
    route: &MattermostChoiceRoute,
    menu: MattermostChoiceMenu<'_>,
    nonce: &str,
) -> Result<(Vec<Value>, Vec<String>, bool), Error> {
    let (choices, static_list, max) = match menu {
        MattermostChoiceMenu::Buttons(choices) => (choices, false, 5),
        MattermostChoiceMenu::StaticList { label, choices } if label_ok(label) => {
            (choices, true, 25)
        }
        _ => return Err(Error::Configuration),
    };
    if !(1..=max).contains(&choices.len()) {
        return Err(Error::Configuration);
    }
    let mut ids = Vec::with_capacity(choices.len());
    for choice in choices {
        if !(1..=24).contains(&choice.id.len())
            || !choice.id.bytes().all(|b| b.is_ascii_alphanumeric())
            || !label_ok(choice.label)
            || ids.iter().any(|existing| existing == choice.id)
        {
            return Err(Error::Configuration);
        }
        ids.push(choice.id.to_owned());
    }
    let callback = route.callback.as_str();
    let actions = match menu {
        MattermostChoiceMenu::Buttons(choices) => choices
            .iter()
            .map(|choice| json!({
                "id":format!("choice{}",choice.id), "type":"button", "name":choice.label,
                "integration":{"url":callback,"context":{(NONCE_KEY):nonce,(BUTTON_KEY):choice.id}}
            }))
            .collect(),
        MattermostChoiceMenu::StaticList { label, choices } => vec![json!({
            "id":"selectchoice","type":"select","name":label,
            "integration":{"url":callback,"context":{(NONCE_KEY):nonce}},
            "options":choices.iter().map(|c| json!({"text":c.label,"value":c.id})).collect::<Vec<_>>()
        })],
    };
    Ok((actions, ids, static_list))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        access::{AccessRule, ContextScope, SenderScope},
        test_support::server,
    };

    const TEAM: &str = "tttttttttttttttttttttttttt";
    const ACTOR: &str = "uuuuuuuuuuuuuuuuuuuuuuuuuu";
    const CHANNEL: &str = "cccccccccccccccccccccccccc";
    const ROOT: &str = "rrrrrrrrrrrrrrrrrrrrrrrrrr";
    const EVENT: &str = "eeeeeeeeeeeeeeeeeeeeeeeeee";
    const PROMPT: &str = "pppppppppppppppppppppppppp";
    const BOT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const TOKEN: &str = "test.bot.token";
    const URL: &str = "https://integrations.example.com/mattermost/choice";
    const NONCE: [u8; 32] = [0x42; 32];
    const MIME: &str = "application/json; charset=utf-8";
    const CHOICES: &[MattermostChoice<'_>] = &[
        MattermostChoice {
            id: "blue",
            label: "Blue",
        },
        MattermostChoice {
            id: "red",
            label: "Red",
        },
    ];

    fn message(connector: &Mattermost, root: &str) -> Message {
        super::super::posted(
            &json!({
                "event":"posted",
                "data":{"post":json!({
                    "id":EVENT,"type":"","user_id":ACTOR,"channel_id":CHANNEL,
                    "root_id":root,"message":"choose","props":{},"delete_at":0
                }).to_string()}
            }),
            connector.api.as_str(),
            BOT,
        )
        .unwrap()
    }

    fn rule(context: ContextScope<'static>) -> AccessRule<'static> {
        AccessRule {
            provider: Provider::Mattermost,
            conversation: CHANNEL,
            context,
            sender: SenderScope::Exact(ACTOR),
            interaction: Interaction::Command,
        }
    }

    fn response(root: &str) -> (u16, &'static str, String) {
        (
            201,
            "",
            json!({"id":PROMPT,"channel_id":CHANNEL,"root_id":root}).to_string(),
        )
    }

    fn callback(context: Value) -> Value {
        json!({"team_id":TEAM,"channel_id":CHANNEL,"user_id":ACTOR,"post_id":PROMPT,"context":context})
    }

    #[tokio::test]
    async fn posts_native_controls_with_exact_scope_and_admits_real_callback_shape() {
        let (site, calls) = server(vec![response(ROOT), response("")]);
        let mm = Mattermost::new(&format!("{site}/mattermost"), TOKEN, BOT).unwrap();
        let route = MattermostChoiceRoute::new(TEAM, URL).unwrap();
        let rules = [rule(ContextScope::Main), rule(ContextScope::Thread(ROOT))];
        let policy = AccessPolicy::new(&rules);
        let threaded = mm
            .post_choices(
                &message(&mm, ROOT),
                "Select @here",
                &route,
                MattermostChoiceMenu::Buttons(CHOICES),
                NONCE,
                &policy,
            )
            .await
            .unwrap();
        let main = mm
            .post_choices(
                &message(&mm, ""),
                "Select a color",
                &route,
                MattermostChoiceMenu::StaticList {
                    label: "Color",
                    choices: CHOICES,
                },
                NONCE,
                &policy,
            )
            .await
            .unwrap();
        let button_post = calls.recv().unwrap();
        assert!(
            button_post
                .request
                .starts_with("POST /mattermost/api/v4/posts?silent=true ")
        );
        assert!(
            button_post
                .headers
                .iter()
                .any(|h| h.eq_ignore_ascii_case("authorization: bearer test.bot.token"))
        );
        assert_eq!(button_post.body["channel_id"], CHANNEL);
        assert_eq!(button_post.body["root_id"], ROOT);
        assert_eq!(button_post.body["message"], "Select @\u{200b}here");
        let button = &button_post.body["props"]["attachments"][0]["actions"][0];
        assert_eq!(button["name"], "Blue");
        assert_eq!(button["id"], "choiceblue");
        assert_eq!(button["type"], "button");
        assert_eq!(button["integration"]["url"], URL);
        let response = callback(button["integration"]["context"].clone()).to_string();
        assert_eq!(
            threaded.admit(MIME, response.as_bytes(), &policy).unwrap(),
            MattermostChoiceSelection {
                choice_id: "blue",
                post_id: PROMPT,
                channel_id: CHANNEL,
                sender_id: ACTOR,
                thread_id: Some(ROOT),
            }
        );

        let select_post = calls.recv().unwrap();
        assert_eq!(select_post.body["root_id"], "");
        let select = &select_post.body["props"]["attachments"][0]["actions"][0];
        assert_eq!(select["type"], "select");
        assert_eq!(select["options"][1], json!({"text":"Red","value":"red"}));
        assert!(select.get("data_source").is_none());
        let mut selection_context = select["integration"]["context"].clone();
        selection_context["selected_option"] = json!("red");
        let response = callback(selection_context).to_string();
        let selected = main.admit(MIME, response.as_bytes(), &policy).unwrap();
        assert_eq!(selected.choice_id, "red");
        assert_eq!(selected.thread_id, None);
    }

    #[tokio::test]
    async fn refuses_mismatches_revocation_and_invalid_choice_payloads() {
        let (site, calls) = server(vec![response(ROOT)]);
        let mm = Mattermost::new(&site, TOKEN, BOT).unwrap();
        let route = MattermostChoiceRoute::new(TEAM, URL).unwrap();
        let rules = [rule(ContextScope::Thread(ROOT))];
        let policy = AccessPolicy::new(&rules);
        let to = message(&mm, ROOT);
        assert!(matches!(
            mm.post_choices(
                &to,
                "Choose",
                &route,
                MattermostChoiceMenu::Buttons(CHOICES),
                NONCE,
                &AccessPolicy::default()
            )
            .await,
            Err(Error::WrongDestination)
        ));
        let pending = mm
            .post_choices(
                &to,
                "Choose",
                &route,
                MattermostChoiceMenu::Buttons(CHOICES),
                NONCE,
                &policy,
            )
            .await
            .unwrap();
        let _ = calls.recv().unwrap();
        let base = callback(json!({(NONCE_KEY):encode_nonce(NONCE),(BUTTON_KEY):"blue"}));
        for key in ["team_id", "channel_id", "user_id", "post_id"] {
            let mut value = base.clone();
            value[key] = json!("zzzzzzzzzzzzzzzzzzzzzzzzzz");
            assert!(matches!(
                pending.admit(MIME, value.to_string().as_bytes(), &policy),
                Err(Error::WrongDestination)
            ));
        }
        let revoked = AccessPolicy::default();
        assert!(matches!(
            pending.admit(MIME, base.to_string().as_bytes(), &revoked),
            Err(Error::WrongDestination)
        ));
        let wrong_context = [rule(ContextScope::Main)];
        assert!(matches!(
            pending.admit(
                MIME,
                base.to_string().as_bytes(),
                &AccessPolicy::new(&wrong_context)
            ),
            Err(Error::WrongDestination)
        ));
        let forged_context =
            callback(json!({(NONCE_KEY):encode_nonce([255;32]),(BUTTON_KEY):"blue"}));
        assert!(matches!(
            pending.admit(MIME, forged_context.to_string().as_bytes(), &policy),
            Err(Error::Authentication)
        ));
        for context in [
            json!({(NONCE_KEY):encode_nonce(NONCE),(BUTTON_KEY):"unregistered"}),
            json!({(NONCE_KEY):encode_nonce(NONCE),"selected_option":"blue"}),
        ] {
            assert!(matches!(
                pending.admit(MIME, callback(context).to_string().as_bytes(), &policy),
                Err(Error::Payload)
            ));
        }
        assert!(matches!(
            pending.admit("text/plain", base.to_string().as_bytes(), &policy),
            Err(Error::Payload)
        ));
        assert!(matches!(
            pending.admit(MIME, &vec![b' '; MAX_CALLBACK + 1], &policy),
            Err(Error::Payload)
        ));
        let mut root_supplied = base;
        root_supplied["root_id"] = json!("untrusted");
        assert_eq!(
            pending
                .admit(MIME, root_supplied.to_string().as_bytes(), &policy)
                .unwrap()
                .thread_id,
            Some(ROOT)
        );
    }

    #[test]
    fn rejects_untrusted_url_shapes_and_invalid_registration() {
        let mut callback = Url::parse(URL).unwrap();
        let route = MattermostChoiceRoute::new(TEAM, callback.as_str()).unwrap();
        callback.set_username("fixture-user").unwrap();
        callback.set_password(Some("fixture-password")).unwrap();
        assert!(matches!(
            MattermostChoiceRoute::new(TEAM, callback.as_str()),
            Err(Error::Configuration)
        ));
        for url in [
            "http://callback.example.com",
            "https://callback.example.com/?token=secret",
            "https://callback.example.com/#fragment",
            "/relative",
        ] {
            assert!(MattermostChoiceRoute::new(TEAM, url).is_err(), "{url}");
        }
        let duplicate = [CHOICES[0], CHOICES[0]];
        let bad = [MattermostChoice {
            id: "contains-hyphen",
            label: "Invalid",
        }];
        for choices in [&duplicate[..], &bad[..], &[]] {
            assert!(actions(&route, MattermostChoiceMenu::Buttons(choices), "unused").is_err());
        }
    }

    #[tokio::test]
    async fn rejects_provider_delivery_into_a_different_thread() {
        let (site, calls) = server(vec![response("")]);
        let mm = Mattermost::new(&site, TOKEN, BOT).unwrap();
        let route = MattermostChoiceRoute::new(TEAM, URL).unwrap();
        let rules = [rule(ContextScope::Thread(ROOT))];
        assert!(matches!(
            mm.post_choices(
                &message(&mm, ROOT),
                "Choose",
                &route,
                MattermostChoiceMenu::Buttons(CHOICES),
                NONCE,
                &AccessPolicy::new(&rules),
            )
            .await,
            Err(Error::Payload)
        ));
        let _ = calls.recv().unwrap();
    }
}
