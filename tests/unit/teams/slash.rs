use super::*;
use crate::commands::CommandSpec;

#[test]
fn manifest_contains_only_explicit_scopes_and_provider_limits() {
    let entries = [CommandSpec {
        name: "reasoning",
        description: "Choose an effort",
    }];
    let catalog = CommandCatalog::new(&entries).unwrap();
    let commands = TeamsSlashCommands::new(
        catalog,
        &[TeamsSlashScope::Team, TeamsSlashScope::GroupChat],
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(commands.manifest()).unwrap(),
        json!({
            "supportsTargetedMessages": true,
            "commandLists": [{
                "scopes":["team","groupChat"],
                "triggers":["slash"],
                "commands":[{"title":"reasoning","description":"Choose an effort"}]
            }]
        })
    );
    assert!(matches!(
        TeamsSlashCommands::new(catalog, &[]),
        Err(Error::Configuration)
    ));
    assert!(matches!(
        TeamsSlashCommands::new(catalog, &[TeamsSlashScope::Team, TeamsSlashScope::Team]),
        Err(Error::Configuration)
    ));
    assert!(matches!(
        TeamsSlashCommands::new(CommandCatalog::new(&[]).unwrap(), &[TeamsSlashScope::Team]),
        Err(Error::Configuration)
    ));

    let names: Vec<_> = (0..13).map(|i| format!("command{i}")).collect();
    let entries: Vec<_> = names
        .iter()
        .map(|name| CommandSpec {
            name,
            description: "A description",
        })
        .collect();
    assert!(matches!(
        TeamsSlashCommands::new(
            CommandCatalog::new(&entries).unwrap(),
            &[TeamsSlashScope::Team]
        ),
        Err(Error::Configuration)
    ));
    assert!(
        TeamsSlashCommands::new(
            CommandCatalog::new(&entries[..12]).unwrap(),
            &[TeamsSlashScope::Team]
        )
        .is_ok()
    );
}
