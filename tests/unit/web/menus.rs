use super::*;
use crate::access::{AccessRule, ContextScope, SenderScope};

const TTL: Duration = Duration::from_secs(30);
const OPTIONS: [WebMenuChoice<'_>; 2] = [
    WebMenuChoice {
        id: "high",
        label: "High <b>effort</b>",
    },
    WebMenuChoice {
        id: "low",
        label: "Low effort",
    },
];

fn rule(context: ContextScope<'static>, interaction: Interaction) -> AccessRule<'static> {
    AccessRule {
        provider: Provider::Web,
        conversation: "room",
        context,
        sender: SenderScope::Exact("owner"),
        interaction,
    }
}

#[tokio::test]
async fn buttons_and_dropdown_are_bound_to_actor_instance_scope_and_row() {
    let (main, mut main_inbox) = WebChat::new("room").unwrap();
    let (thread, mut inbox) = WebChat::for_thread("room", "topic").unwrap();
    let (other, mut other_inbox) = WebChat::for_thread("room", "topic").unwrap();
    let rules = [rule(ContextScope::Thread("topic"), Interaction::Command)];
    let policy = AccessPolicy::new(&rules);
    let main_rules = [rule(ContextScope::Main, Interaction::Command)];
    let main_policy = AccessPolicy::new(&main_rules);
    let deny = AccessPolicy::new(&[]);
    let text_rules = [rule(ContextScope::Thread("topic"), Interaction::Text)];
    let text_only = AccessPolicy::new(&text_rules);
    let approval_rules = [rule(ContextScope::Thread("topic"), Interaction::Approval)];
    let approval_only = AccessPolicy::new(&approval_rules);

    let main_origin = main.submit("owner", "Show choices").unwrap();
    let main_input = main_inbox.recv().await.unwrap();
    let mut main_menu = main
        .post_choice_menu(
            &main_input,
            "Pick a mode",
            WebMenuStyle::Buttons,
            &OPTIONS,
            TTL,
            &main_policy,
        )
        .unwrap();
    let main_id = main_menu.prompt_id();
    assert_eq!(
        main.snapshot_after(0)
            .unwrap()
            .messages
            .last()
            .unwrap()
            .in_reply_to
            .as_deref(),
        Some(main_origin.as_str())
    );
    assert_eq!(
        main.admit_choice_click(&mut main_menu, "owner", main_id, "low", &main_policy),
        Ok("low".into())
    );

    let origin = thread.submit("owner", "Show choices").unwrap();
    let input = inbox.recv().await.unwrap();
    other.submit("owner", "Matching numbers").unwrap();
    let other_input = other_inbox.recv().await.unwrap();
    let other_menu = other
        .post_choice_menu(
            &other_input,
            "Different menu",
            WebMenuStyle::Dropdown,
            &OPTIONS,
            TTL,
            &policy,
        )
        .unwrap();

    for denied in [&deny, &main_policy, &text_only, &approval_only] {
        assert!(matches!(
            thread.post_choice_menu(
                &input,
                "Not admitted",
                WebMenuStyle::Dropdown,
                &OPTIONS,
                TTL,
                denied
            ),
            Err(Error::Authentication)
        ));
    }
    assert_eq!(thread.snapshot_after(0).unwrap().messages.len(), 1);
    assert!(matches!(
        other.post_choice_menu(
            &input,
            "Wrong source",
            WebMenuStyle::Dropdown,
            &OPTIONS,
            TTL,
            &policy
        ),
        Err(Error::WrongDestination)
    ));
    let mut pending = thread
        .post_choice_menu(
            &input,
            "Pick a mode",
            WebMenuStyle::Dropdown,
            &OPTIONS,
            TTL,
            &policy,
        )
        .unwrap();
    let id = pending.prompt_id();
    assert_eq!(other_menu.prompt_id(), id);
    assert_eq!(main_id, id);
    assert_eq!(pending.style(), WebMenuStyle::Dropdown);
    assert_eq!(pending.choices().collect::<Vec<_>>(), OPTIONS);
    assert_eq!(
        serde_json::to_value(pending.choices().collect::<Vec<_>>()).unwrap()[0]["label"],
        "High <b>effort</b>"
    );
    let snapshot = thread.snapshot_after(0).unwrap();
    let row = snapshot.messages.last().unwrap();
    assert_eq!(row.id, id);
    assert_eq!(row.role, Role::Assistant);
    assert_eq!(row.in_reply_to.as_deref(), Some(origin.as_str()));
    assert_eq!(row.formatted_html, None);

    for wrong in [&main, &other] {
        assert_eq!(
            wrong.admit_choice_click(&mut pending, "owner", id, "high", &policy),
            Err(Error::WrongDestination)
        );
    }
    assert_eq!(
        thread.admit_choice_click(&mut pending, "guest", id, "high", &policy),
        Err(Error::Authentication)
    );
    assert_eq!(
        thread.admit_choice_click(&mut pending, "owner", id + 1, "high", &policy),
        Err(Error::Authentication)
    );
    for denied in [&deny, &main_policy, &text_only, &approval_only] {
        assert_eq!(
            thread.admit_choice_click(&mut pending, "owner", id, "high", denied),
            Err(Error::Authentication)
        );
    }
    assert_eq!(
        thread.admit_choice_click(&mut pending, "owner", id, "unknown", &policy),
        Err(Error::Payload)
    );
    assert_eq!(
        thread
            .clone()
            .admit_choice_click(&mut pending, "owner", id, "high", &policy),
        Ok("high".into())
    );
    assert_eq!(
        thread.admit_choice_click(&mut pending, "owner", id, "low", &policy),
        Err(Error::TurnClosed)
    );
    assert!(inbox.try_recv().is_err()); // UI choice did not enqueue text or an agent turn.
}

#[tokio::test]
async fn expired_or_evicted_row_cannot_be_selected() {
    let (room, mut inbox) = WebChat::new("room").unwrap();
    room.submit("owner", "Show choices").unwrap();
    let input = inbox.recv().await.unwrap();
    let rules = [rule(ContextScope::Main, Interaction::Command)];
    let policy = AccessPolicy::new(&rules);
    let mut expired = room
        .post_choice_menu(
            &input,
            "Expiring",
            WebMenuStyle::Buttons,
            &OPTIONS,
            TTL,
            &policy,
        )
        .unwrap();
    let id = expired.prompt_id();
    expired.expires_at = Instant::now();
    assert_eq!(
        room.admit_choice_click(&mut expired, "owner", id, "high", &policy),
        Err(Error::TurnClosed)
    );

    let mut evicted = room
        .post_choice_menu(
            &input,
            "Evicted",
            WebMenuStyle::Buttons,
            &OPTIONS,
            TTL,
            &policy,
        )
        .unwrap();
    let id = evicted.prompt_id();
    for _ in 0..super::super::RETAINED {
        room.deliver(&input, "New assistant message", None, false, None)
            .unwrap();
    }
    assert!(
        !room
            .snapshot_after(0)
            .unwrap()
            .messages
            .iter()
            .any(|row| row.id == id)
    );
    assert_eq!(
        room.admit_choice_click(&mut evicted, "owner", id, "high", &policy),
        Err(Error::WrongDestination)
    );
}

#[tokio::test]
async fn invalid_menu_config_does_not_post_a_row() {
    let (room, mut inbox) = WebChat::new("room").unwrap();
    room.submit("owner", "Show choices").unwrap();
    let input = inbox.recv().await.unwrap();
    let rules = [rule(ContextScope::Main, Interaction::Command)];
    let policy = AccessPolicy::new(&rules);
    for options in [
        vec![],
        vec![OPTIONS[0], OPTIONS[0]],
        vec![WebMenuChoice {
            id: "/bad",
            label: "Bad ID",
        }],
        vec![WebMenuChoice {
            id: "blank",
            label: "  ",
        }],
        vec![WebMenuChoice {
            id: "ctrl",
            label: "Not a\nlabel",
        }],
    ] {
        assert!(matches!(
            room.post_choice_menu(
                &input,
                "Never posted",
                WebMenuStyle::Dropdown,
                &options,
                TTL,
                &policy
            ),
            Err(Error::Configuration)
        ));
    }
    let long_label = "😀".repeat(41);
    assert!(matches!(
        room.post_choice_menu(
            &input,
            "Never posted",
            WebMenuStyle::Buttons,
            &[WebMenuChoice {
                id: "long",
                label: &long_label
            }],
            TTL,
            &policy
        ),
        Err(Error::Configuration)
    ));
    for ttl in [Duration::ZERO, Duration::from_secs(15 * 60 + 1)] {
        assert!(matches!(
            room.post_choice_menu(
                &input,
                "Never posted",
                WebMenuStyle::Buttons,
                &OPTIONS,
                ttl,
                &policy
            ),
            Err(Error::Configuration)
        ));
    }
    let many = (0..26).map(|n| format!("choice{n}")).collect::<Vec<_>>();
    let many = many
        .iter()
        .map(|id| WebMenuChoice {
            id,
            label: "Option",
        })
        .collect::<Vec<_>>();
    for (style, options) in [
        (WebMenuStyle::Buttons, &many[..6]),
        (WebMenuStyle::Dropdown, &many[..]),
    ] {
        assert!(matches!(
            room.post_choice_menu(&input, "Never posted", style, options, TTL, &policy),
            Err(Error::Configuration)
        ));
    }
    assert_eq!(room.snapshot_after(0).unwrap().messages.len(), 1);
}
