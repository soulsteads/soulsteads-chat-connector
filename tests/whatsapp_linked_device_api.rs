#![cfg(feature = "whatsapp-linked-device")]

#[test]
fn existing_consumers_can_match_every_preparation_error() {
    use soulsteads_chat_connector::whatsapp_linked_device::Error;

    fn classify(error: Error) -> &'static str {
        match error {
            Error::InvalidState => "state",
            Error::Storage => "storage",
            Error::Preparation => "preparation",
        }
    }

    assert_eq!(classify(Error::InvalidState), "state");
    assert_eq!(classify(Error::Storage), "storage");
    assert_eq!(classify(Error::Preparation), "preparation");
}
