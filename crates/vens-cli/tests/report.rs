use std::net::Ipv4Addr;

use vens_cli::report::failure;
use vens_core::{
    command::{ReplyHeaderError, ScsiStatus},
    control::GreetingError,
};
use vens_net::{
    channel::ChannelError,
    network::Connection,
    operation::{OpenFailure, QueryFailure},
};

#[test]
fn a_command_failure_identifies_the_failing_exchange() {
    for (error, cause) in [
        (
            ChannelError::Greeting(GreetingError::UnexpectedTrailer),
            "the scanner sent an unsupported greeting",
        ),
        (
            ChannelError::Greeting(GreetingError::Refused { status: 17 }),
            "the scanner refused the connection with status 17",
        ),
        (
            ChannelError::Header(ReplyHeaderError::Refused { status: 7 }),
            "the scanner refused the command with frame status 7",
        ),
        (
            ChannelError::Header(ReplyHeaderError::LengthBelowHeader { declared: 1 }),
            "a reply header is malformed",
        ),
        (
            ChannelError::ReplyTooLarge {
                declared: 1025,
                capacity: 1024,
            },
            "a reply of 1025 bytes exceeds the buffer of 1024 bytes",
        ),
        (ChannelError::Port("timed out"), "timed out"),
    ] {
        let problem = QueryFailure::Open(OpenFailure::Command(error));
        assert_eq!(
            failure(&problem),
            format!("the command connection failed: {cause}")
        );
    }
}

#[test]
fn a_connection_error_identifies_the_unreachable_channel() {
    for (connection, name) in [
        (Connection::Control, "control"),
        (Connection::Command, "command"),
    ] {
        let error = QueryFailure::Open(OpenFailure::Connect {
            connection,
            error: "connection refused",
        });
        assert_eq!(
            failure(&error),
            format!("the {name} connection to the scanner failed: connection refused")
        );
    }
}

#[test]
fn only_a_failed_broadcast_route_suggests_using_an_address() {
    let address = Ipv4Addr::new(192, 0, 2, 11);
    for target in [Ipv4Addr::BROADCAST, address] {
        let error = QueryFailure::Open(OpenFailure::Route {
            target,
            error: "network unreachable",
        });
        let message = failure(&error);
        assert!(message.contains("network unreachable"));
        assert_eq!(message.contains("--address"), target == Ipv4Addr::BROADCAST);
        assert_eq!(message.contains("192.0.2.11"), target == address);
    }
}

#[test]
fn a_refused_status_request_preserves_the_scanner_response() {
    for (status, response) in [
        (ScsiStatus::Busy, "busy"),
        (ScsiStatus::CheckCondition, "check condition"),
        (ScsiStatus::Unrecognized(37), "status 37"),
    ] {
        let error = QueryFailure::<&str>::StatusRefused(status);
        assert_eq!(
            failure(&error),
            format!("the scanner refused the status request ({response})")
        );
    }
}

#[test]
fn a_release_refusal_after_an_empty_feed_keeps_the_loading_advice() {
    use vens_core::job::Summary;
    use vens_net::{
        control::ControlError,
        session::{JobFailure, SessionError},
    };

    let error = QueryFailure::<&str>::Session(SessionError::Job(JobFailure::Release {
        summary: Summary { sheets: 0 },
        failure: ControlError::Release(-1),
    }));
    let message = failure(&error);
    assert!(message.contains("the scanner fed no sheet"), "{message}");
    assert!(message.contains("top chute"), "{message}");
    assert!(
        message.contains("refused the release with result -1"),
        "{message}"
    );
}
