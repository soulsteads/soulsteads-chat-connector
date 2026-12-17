use super::*;

const REASONING: CommandSpec<'static> = CommandSpec {
    name: "reasoning",
    description: "Choose a reasoning effort",
};

#[test]
fn validates_shared_portable_metadata() {
    let entries = [REASONING];
    let catalog = CommandCatalog::new(&entries).unwrap();
    assert_eq!(catalog.entries(), &[REASONING]);
    assert_eq!(catalog.get("reasoning"), Some(REASONING));
    assert_eq!(catalog.get("/reasoning"), None);
    assert!(matches!(
        CommandCatalog::new(&[REASONING; 101]),
        Err(CommandCatalogError::TooManyCommands)
    ));
    assert!(matches!(
        CommandCatalog::new(&[REASONING; 2]),
        Err(CommandCatalogError::DuplicateName { index: 1 })
    ));
    for name in [
        "",
        "Reasoning",
        "/reasoning",
        "reason+ing",
        "français",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        assert!(matches!(
            CommandCatalog::new(&[CommandSpec { name, ..REASONING }]),
            Err(CommandCatalogError::InvalidName { index: 0 })
        ));
    }
    for description in ["  ", "line\nbreak", &"💬".repeat(51)] {
        assert!(matches!(
            CommandCatalog::new(&[CommandSpec {
                description,
                ..REASONING
            }]),
            Err(CommandCatalogError::InvalidDescription { index: 0 })
        ));
    }
}

#[test]
fn only_leading_registered_commands_match() {
    let entries = [REASONING];
    let catalog = CommandCatalog::new(&entries).unwrap();
    let invocation = ParsedCommand::Matched(CommandInvocation {
        command: REASONING,
        arguments: "high café --session",
    });
    assert_eq!(
        catalog.parse("/reasoning   high café --session\t", None),
        invocation
    );
    assert_eq!(
        catalog.parse(
            "/reasoning@Configured_Bot\thigh café --session",
            Some("configured_bot")
        ),
        invocation
    );
    assert_eq!(
        catalog.parse("/reasoning@OtherBot high", Some("configured_bot")),
        ParsedCommand::OtherTarget
    );
    assert_eq!(
        catalog.parse("/reasoning@OtherBot high", None),
        ParsedCommand::OtherTarget
    );
    assert_eq!(catalog.parse("/missing high", None), ParsedCommand::Unknown);
    for text in [
        "/",
        "//reasoning",
        " /reasoning",
        "use /reasoning",
        "\x60/reasoning\x60",
        "> /reasoning",
        "\x60\x60\x60text\n/reasoning\n\x60\x60\x60",
    ] {
        assert_eq!(catalog.parse(text, None), ParsedCommand::NotCommand);
    }
    for text in [
        "/Reasoning",
        "/reasoning@a@b",
        "/reasoning\nhigh",
        "/reasoning\r\nhigh",
        "/reasoning\0",
        "/reasoning/other",
    ] {
        assert_eq!(catalog.parse(text, None), ParsedCommand::Malformed);
    }
}
