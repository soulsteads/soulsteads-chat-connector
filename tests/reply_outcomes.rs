use soulsteads_chat_connector::{Error, Receipt, ReplyOutcome};

#[test]
fn classification_borrows_the_receipt_without_exposing_its_id() {
    let result = Ok(Receipt {
        message_id: "fixture-message".into(),
    });
    let outcome = ReplyOutcome::classify(&result);
    assert_eq!(outcome, ReplyOutcome::Accepted);
    assert_eq!(format!("{outcome:?}"), "Accepted");
    assert_eq!(
        result.map(|receipt| receipt.message_id),
        Ok("fixture-message".into())
    );
}

#[test]
fn ambiguous_results_are_not_reported_as_definite_rejections() {
    for error in [
        Error::Transport,
        Error::Payload,
        Error::Rejected(302),
        Error::Rejected(408),
        Error::Rejected(500),
        Error::Rejected(503),
        Error::GatewayClosed(None),
        Error::GatewayTimeout,
        Error::GatewayBackpressure,
        Error::TurnClosed,
    ] {
        assert_eq!(ReplyOutcome::classify(&Err(error)), ReplyOutcome::Unknown);
    }
}

#[test]
fn throttle_hints_and_explicit_refusals_remain_distinct() {
    for retry_after_seconds in [None, Some(0), Some(2)] {
        assert_eq!(
            ReplyOutcome::classify(&Err(Error::RateLimited {
                retry_after_seconds
            })),
            ReplyOutcome::RateLimited {
                retry_after_seconds
            }
        );
    }
    assert_eq!(
        ReplyOutcome::classify(&Err(Error::Rejected(429))),
        ReplyOutcome::RateLimited {
            retry_after_seconds: None
        }
    );
    for error in [Error::Rejected(403), Error::ProviderRejected] {
        assert_eq!(ReplyOutcome::classify(&Err(error)), ReplyOutcome::Rejected);
    }
    for error in [
        Error::WrongDestination,
        Error::Configuration,
        Error::TextLimit,
        Error::Unsupported,
    ] {
        assert_eq!(ReplyOutcome::classify(&Err(error)), ReplyOutcome::NotSent);
    }
}
