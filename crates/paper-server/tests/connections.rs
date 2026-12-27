//! What keeps clients from holding on to the server or getting around its rules: connections
//! end in time, joins are checked again, and movement has its limits.

mod common;

use common::*;
use paper_protocol::text::Component;
use paper_protocol::types::GameProfile;
use paper_server::access::Refusal;
use paper_server::net::{Outbound, PlayerConn};
use paper_server::server::{JoinRequest, MainTask};
use tokio::sync::mpsc::UnboundedReceiver;

/// Has a player enter the world who passed the login, and answers whether they did and what
/// they were told if not.
fn enter(server: &paper_server::RunningServer, entity_id: i32, name: &str, let_in: Option<Refusal>) -> (bool, UnboundedReceiver<Outbound>) {
    let (conn, rx) = PlayerConn::detached();
    let profile = GameProfile { uuid: paper_server::net::auth::offline_uuid(name), name: name.into(), properties: vec![] };
    let request = JoinRequest { entity_id, profile, settings: Default::default(), brand: None, virtual_host: String::new(), conn, let_in };
    assert!(server.handle.shared.to_main.send(MainTask::Join(Box::new(request))).is_ok());
    (server.handle.run(move |s| s.players.contains_key(&entity_id)).unwrap(), rx)
}

#[test]
fn joins_are_checked_again() {
    let server = start_server(|c| c.properties.max_players = 1);
    let (joined, _alice) = enter(&server, 1001, "Alice", None);
    assert!(joined);
    // The server filled up since Bob's login; plugins may have let him in regardless.
    let (joined, mut told) = enter(&server, 1002, "Bob", None);
    assert!(!joined);
    assert!(matches!(told.try_recv(), Ok(Outbound::Close(Some(_)))), "told why, and nothing else");
    let (joined, _bob) = enter(&server, 1003, "Bob", Some(Refusal::Full));
    assert!(joined);
    // A player replacing themselves takes no further place.
    server.handle.run(|s| s.kick(1003, &Component::text("Out"), "KICKED")).unwrap();
    let (joined, _alice) = enter(&server, 1004, "Alice", None);
    assert!(joined);
    assert_eq!(server.handle.run(|s| s.players.len()), Some(1));
    // Banned since the login.
    server.handle.run(|s| s.kick(1004, &Component::text("Out"), "KICKED")).unwrap();
    server.handle.console_command("ban Carol");
    let (joined, _) = enter(&server, 1005, "Carol", Some(Refusal::Full));
    assert!(!joined);
    server.stop();
}
