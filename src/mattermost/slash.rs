//! Verification for an operator-registered Mattermost custom slash command.
use crate::{
    ChatContext, Error, Provider,
    access::{AccessPolicy, Interaction},
    commands::{CommandCatalog, CommandSpec},
};
use std::collections::BTreeMap;
use subtle::ConstantTimeEq;
use url::form_urlencoded;

const MAX_FORM_BYTES: usize = 16 * 1024;

/// Binding for one manually registered Mattermost custom slash command.
/// Create one binding per command and keep its token off logs and out of URLs.
pub struct MattermostSlashCommand<'a> {
    team: &'a str,
    token: &'a str,
    command: CommandSpec<'a>,
}

/// A native invocation that passed both token authentication and the host's
/// exact Mattermost actor/channel/thread command policy.
#[derive(Debug, PartialEq, Eq)]
pub struct MattermostSlashInvocation<'a> {
    pub command: CommandSpec<'a>,
    pub sender_id: String,
    pub channel_id: String,
    pub thread_id: Option<String>,
    pub arguments: String,
}

impl<'a> MattermostSlashCommand<'a> {
    /// Bind the registered trigger (without the slash) to a catalog entry,
    /// and to the Mattermost team and integration token issued by the server.
    pub fn new(
        catalog: &CommandCatalog<'a>,
        trigger: &str,
        team_id: &'a str,
        integration_token: &'a str,
    ) -> Result<Self, Error> {
        if !super::valid_id(team_id)
            || !(16..=128).contains(&integration_token.len())
            || !integration_token.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(Error::Configuration);
        }
        Ok(Self {
            team: team_id,
            token: integration_token,
            command: catalog.get(trigger).ok_or(Error::Configuration)?,
        })
    }

    /// Verify an HTTPS POST from the configured Mattermost integration.
    /// The host owns the route and must cap body reads. This function never
    /// follows a response URL, posts in a channel, or executes the command.
    /// A missing root_id is rejected rather than treated as main chat.
    pub fn admit(
        &self,
        authorization: &str,
        content_type: &str,
        body: &[u8],
        policy: &AccessPolicy<'_>,
    ) -> Result<MattermostSlashInvocation<'a>, Error> {
        if !authorization
            .split_once(' ')
            .is_some_and(|(scheme, token)| {
                scheme.eq_ignore_ascii_case("token")
                    && bool::from(self.token.as_bytes().ct_eq(token.as_bytes()))
            })
        {
            return Err(Error::Authentication);
        }
        let mime = content_type.split(';').next().unwrap_or_default().trim();
        if !mime.eq_ignore_ascii_case("application/x-www-form-urlencoded")
            || body.is_empty()
            || body.len() > MAX_FORM_BYTES
        {
            return Err(Error::Payload);
        }
        let mut fields = BTreeMap::new();
        for (key, value) in form_urlencoded::parse(body) {
            if matches!(
                key.as_ref(),
                "token" | "team_id" | "channel_id" | "user_id" | "root_id" | "command" | "text"
            ) && fields
                .insert(key.into_owned(), value.into_owned())
                .is_some()
            {
                return Err(Error::Payload);
            }
        }
        let mut take = |key: &str| fields.remove(key).ok_or(Error::Payload);
        if !bool::from(self.token.as_bytes().ct_eq(take("token")?.as_bytes())) {
            return Err(Error::Authentication);
        }
        if take("team_id")? != self.team
            || take("command")?.strip_prefix('/') != Some(self.command.name)
        {
            return Err(Error::WrongDestination);
        }
        let sender_id = take("user_id")?;
        let channel_id = take("channel_id")?;
        let root = take("root_id")?;
        let arguments = take("text")?;
        if !super::valid_id(&sender_id)
            || !super::valid_id(&channel_id)
            || (!root.is_empty() && !super::valid_id(&root))
            || arguments.len() > 4096
            || arguments.chars().any(|c| c.is_control() && c != '\t')
        {
            return Err(Error::Payload);
        }
        let thread_id = (!root.is_empty()).then_some(root);
        let context = thread_id
            .as_deref()
            .map_or(ChatContext::Main, ChatContext::Thread);
        if !policy.matches(
            Provider::Mattermost,
            &channel_id,
            context,
            &sender_id,
            Interaction::Command,
        ) {
            return Err(Error::WrongDestination);
        }
        Ok(MattermostSlashInvocation {
            command: self.command,
            sender_id,
            channel_id,
            thread_id,
            arguments,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{AccessRule, ContextScope, SenderScope};

    const TEAM: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    const ACTOR: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    const CHANNEL: &str = "cccccccccccccccccccccccccc";
    const THREAD: &str = "dddddddddddddddddddddddddd";
    const TOKEN: &str = "examplecommandtoken0000001";
    const MIME: &str = "application/x-www-form-urlencoded; charset=UTF-8";

    fn form(root: &str) -> String {
        format!(
            "token={TOKEN}&team_id={TEAM}&channel_id={CHANNEL}&user_id={ACTOR}&root_id={root}&command=%2Freasoning&text=high+effort"
        )
    }

    #[test]
    fn authenticates_and_admits_only_the_configured_team_trigger_actor_and_thread() {
        let entries = [CommandSpec {
            name: "reasoning",
            description: "Set effort",
        }];
        let catalog = CommandCatalog::new(&entries).unwrap();
        let hook = MattermostSlashCommand::new(&catalog, "reasoning", TEAM, TOKEN).unwrap();
        let rule = AccessRule {
            provider: Provider::Mattermost,
            conversation: CHANNEL,
            context: ContextScope::Thread(THREAD),
            sender: SenderScope::Exact(ACTOR),
            interaction: Interaction::Command,
        };
        let threads = [rule];
        let channels = [AccessRule {
            context: ContextScope::Main,
            ..rule
        }];
        let policy = AccessPolicy::new(&threads);
        let main = AccessPolicy::new(&channels);
        let auth = format!("Token {TOKEN}");
        let body = form(THREAD);
        let admit = |raw: &str| hook.admit(&auth, MIME, raw.as_bytes(), &policy);
        let call = admit(&body).unwrap();
        assert_eq!(call.command.name, "reasoning");
        assert_eq!(call.arguments, "high effort");
        assert_eq!(call.thread_id.as_deref(), Some(THREAD));
        assert_eq!(call.sender_id, ACTOR);
        assert_eq!(call.channel_id, CHANNEL);
        assert_eq!(admit(&form("")), Err(Error::WrongDestination));
        assert_eq!(
            hook.admit(&auth, MIME, form("").as_bytes(), &main)
                .unwrap()
                .thread_id,
            None
        );
        assert_eq!(
            hook.admit(&auth, MIME, body.as_bytes(), &main),
            Err(Error::WrongDestination)
        );
        assert_eq!(
            admit(&body.replace(THREAD, TEAM)),
            Err(Error::WrongDestination)
        );
        assert_eq!(
            admit(&body.replace(ACTOR, TEAM)),
            Err(Error::WrongDestination)
        );
        assert_eq!(
            admit(&body.replace(CHANNEL, TEAM)),
            Err(Error::WrongDestination)
        );
        assert_eq!(
            admit(&body.replace(TEAM, ACTOR)),
            Err(Error::WrongDestination)
        );
        assert_eq!(
            admit(&body.replace("reasoning", "status")),
            Err(Error::WrongDestination)
        );
        assert_eq!(
            admit(&body.replace(&format!("&root_id={THREAD}"), "")),
            Err(Error::Payload)
        );
        assert_eq!(
            admit(&format!("{body}&user_id={ACTOR}")),
            Err(Error::Payload)
        );
        assert_eq!(
            admit(&body.replace(TOKEN, "nottherightintegrationtoken")),
            Err(Error::Authentication)
        );
        assert_eq!(
            hook.admit("Token wrong", MIME, body.as_bytes(), &policy),
            Err(Error::Authentication)
        );
        assert_eq!(
            hook.admit(&auth, "application/json", body.as_bytes(), &policy),
            Err(Error::Payload)
        );
        assert_eq!(
            hook.admit(&auth, MIME, &vec![b'x'; MAX_FORM_BYTES + 1], &policy),
            Err(Error::Payload)
        );
    }
}
