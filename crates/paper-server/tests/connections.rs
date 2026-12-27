//! What keeps clients from holding on to the server or getting around its rules: connections
//! end in time, joins are checked again, and movement has its limits.

mod common;

use common::*;
use paper_protocol::packets::handshake::{Intent, Intention};
use paper_protocol::packets::{play, status};
use paper_protocol::text::Component;
use paper_protocol::types::GameProfile;
use paper_server::access::Refusal;
use paper_server::net::{Outbound, PlayerConn};
use paper_server::server::{JoinRequest, MainTask};
use rand::RngCore;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

/// Queues more for a player than the sockets between them hold.
fn flood(server: &paper_server::RunningServer, id: i32) {
    server
        .handle
        .run(move |s| {
            // (Which does not compress.)
            let mut noise = vec![0u8; 1_000_000];
            rand::thread_rng().fill_bytes(&mut noise);
            let packet = play::CustomPayload { channel: "test:flood".into(), data: paper_protocol::codec::RemainingBytes(noise) };
            for _ in 0..40 {
                s.send(id, &packet);
            }
        })
        .unwrap();
}

/// How long the server takes to let go of a connection whose client reads nothing (writing
/// to a socket the other side has dropped fails).
fn time_to_reset(client: &mut Client, limit: Duration) -> Duration {
    let started = Instant::now();
    while started.elapsed() < limit {
        if !client.try_send(&play::ClientTickEnd {}) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    started.elapsed()
}

#[test]
fn a_client_that_does_not_read_is_dropped_when_kicked() {
    let server = start_server(|_| {});
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    let id = alice.entity_id;
    flood(&server, id);
    server.handle.run(move |s| s.kick(id, &Component::text("Out"), "KICKED")).unwrap();
    let took = time_to_reset(&mut alice, Duration::from_secs(25));
    assert!(took < Duration::from_secs(20), "the connection is still there after {took:?}");

    // One that reads, if late, gets everything, the reason included.
    let mut bob = Client::join(server.port(), "Bob");
    bob.expect::<play::PlayerPosition>();
    let id = bob.entity_id;
    flood(&server, id);
    server.handle.run(move |s| s.kick(id, &Component::text("Out"), "KICKED")).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let kicked: play::Disconnect = bob.find(TIMEOUT, |_: &play::Disconnect| true).expect("the reason arrives");
    assert_eq!(kicked.reason.to_plain(), "Out");
    server.stop();
}

#[test]
fn a_client_that_stops_reading_times_out() {
    let server = start_server(|c| c.paper.network.read_timeout_seconds = 3);
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    flood(&server, alice.entity_id);
    // It goes on sending, so only its not reading gives it away (well before keep-alives do).
    let took = time_to_reset(&mut alice, Duration::from_secs(14));
    assert!(took < Duration::from_secs(12), "the connection is still there after {took:?}");
    assert_eq!(server.handle.run(|s| s.players.len()), Some(0));
    server.stop();
}

#[test]
fn a_status_is_told_once() {
    let server = start_server(|_| {});
    let mut c = Client::connect(server.port());
    c.send(&Intention { protocol_version: paper_data::PROTOCOL_VERSION, server_address: "localhost".into(), server_port: 25565, intent: Intent::Status });
    c.send(&status::StatusRequest {});
    c.expect::<status::StatusResponse>();
    c.send(&status::StatusRequest {});
    assert!(c.wait_closed(Duration::from_secs(5)), "asking again ends the connection");
    server.stop();
}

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

#[test]
fn movement_that_is_too_quick_goes_back() {
    let server = start_server(|_| {});
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    alice.drain(Duration::from_millis(300));
    let id = alice.entity_id;
    let at = |server: &paper_server::RunningServer| server.handle.run(move |s| s.players[&id].loc).unwrap();
    let start = at(&server);

    alice.move_to(start.x + 9.0, start.y, start.z);
    alice.drain(Duration::from_millis(200));
    assert_eq!(at(&server).x, start.x + 9.0, "nine blocks are fine");
    alice.clear_backlog();

    alice.move_to(start.x + 500.0, start.y, start.z);
    let back: play::PlayerPosition = alice.expect();
    assert_eq!(back.x, start.x + 9.0);
    assert_eq!(at(&server).x, start.x + 9.0);
    // Once the client confirmed (as this one does by itself), it moves on from there.
    alice.move_to(start.x + 10.0, start.y, start.z);
    alice.drain(Duration::from_millis(200));
    assert_eq!(at(&server).x, start.x + 10.0);

    // The game rule turns it off.
    server.handle.run(|s| s.set_game_rule(0, "player_movement_check", paper_data::game_rules::Value::Bool(false))).unwrap();
    alice.move_to(start.x + 300.0, start.y, start.z);
    alice.drain(Duration::from_millis(200));
    assert_eq!(at(&server).x, start.x + 300.0);
    server.stop();
}

#[test]
fn a_command_cannot_forge_log_lines() {
    let server = start_server(|_| {});
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    alice.command("list\n[00:00:00 INFO]: Steve was made an operator");
    let kicked: play::Disconnect = alice.find(TIMEOUT, |_: &play::Disconnect| true).expect("kicked");
    assert_eq!(kicked.reason.0["translate"], "multiplayer.disconnect.illegal_characters");
    server.stop();
}
