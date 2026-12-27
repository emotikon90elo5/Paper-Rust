//! The warden: it comes up out of the ground and digs back down, gets angry at whoever
//! disturbs it, sniffs players out, goes to what it hears and shrieks with a sonic boom.

mod common;

use common::*;
use paper_protocol::packets::play;
use paper_server::config::{Difficulty, GameMode};
use paper_server::server::player::Location;
use paper_server::server::survival::Damage;
use paper_server::server::warden::{Activity, WardenBrain, WARDEN};
use paper_server::world::entity::Vec3;
use paper_server::RunningServer;
use std::time::{Duration, Instant};

fn server() -> RunningServer {
    let server = start_server(|c| {
        c.properties.gamemode = GameMode::Survival;
        c.properties.difficulty = Difficulty::Normal;
    });
    server
        .handle
        .run(|s| {
            use paper_data::game_rules::Value;
            s.set_game_rule(0, "respawn_radius", Value::Int(0));
            s.set_game_rule(0, "spawn_mobs", Value::Bool(false));
            s.set_game_rule(0, "spawn_wandering_traders", Value::Bool(false));
        })
        .unwrap();
    server
}

fn join(server: &RunningServer, name: &str) -> Client {
    let mut client = Client::join(server.port(), name);
    client.expect::<play::PlayerPosition>();
    client.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
    client.drain(Duration::from_millis(300));
    client.clear_backlog();
    // No animals about to disturb the warden.
    server.handle.run(|s| s.worlds[0].entities.values_mut().for_each(|e| e.removed = true)).unwrap();
    client
}

/// Waits for `f`, reading what the server sends so that the player is not timed out.
fn wait_reading(client: &mut Client, what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        client.drain(Duration::from_millis(50));
        client.clear_backlog();
    }
}

fn move_player(server: &RunningServer, id: i32, x: f64, z: f64) {
    server.handle.run(move |s| s.teleport(id, Location { x, y: -60.0, z, yaw: 0.0, pitch: 0.0 })).unwrap();
}

/// What the warden's brain says, or `None` once it is gone.
fn brain<T: Send + 'static>(server: &RunningServer, id: i32, f: impl FnOnce(&WardenBrain) -> T + Send + 'static) -> Option<T> {
    server.handle.run(move |s| s.worlds[0].entities.get(&id).and_then(|e| e.mob()).and_then(|m| m.warden.as_deref()).map(f)).unwrap()
}

fn with_brain(server: &RunningServer, id: i32, f: impl FnOnce(&mut WardenBrain) + Send + 'static) {
    server.handle.run(move |s| f(s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().warden.as_mut().unwrap())).unwrap();
}

fn hurt(server: &RunningServer, id: i32, attacker: i32, amount: f32) -> bool {
    server.handle.run(move |s| s.hurt_entity(0, id, Damage::by("minecraft:player_attack", attacker, Vec3::new(0.5, -60.0, 0.5)), amount)).unwrap()
}

/// The metadata entry that sets a pose (index 6, serializer 20).
fn posed(m: &play::SetEntityData, id: i32, pose: u8) -> bool {
    m.entity_id.0 == id && m.metadata.0.windows(3).any(|w| w == [6, 20, pose])
}

#[test]
fn the_warden_comes_up_and_digs_back_down() {
    let server = server();
    let mut alice = join(&server, "Alice");
    let player = alice.entity_id;
    move_player(&server, player, 0.5, 40.5);
    let at = Vec3::new(8.5, -60.0, 8.5);
    let id = server.handle.run(move |s| s.emerge_warden(0, at)).unwrap().expect("a warden");
    assert_eq!(brain(&server, id, |w| w.activity), Some(Activity::Emerging));
    alice.find(TIMEOUT, |m: &play::SetEntityData| posed(m, id, 13)).expect("the emerging pose");
    assert!(!hurt(&server, id, player, 10.0), "nothing hurts it on the way up");
    let pos = server.handle.run(move |s| s.worlds[0].entities[&id].pos).unwrap();
    assert!(pos.distance_squared(at) < 0.01, "it stays put: {pos:?}");
    wait_reading(&mut alice, "it to be up", Duration::from_secs(30), || brain(&server, id, |w| w.activity) == Some(Activity::Idle));
    assert!(hurt(&server, id, player, 10.0));

    // Left alone long enough, it digs away and is gone.
    let id = server.handle.run(move |s| s.emerge_warden(0, Vec3::new(-8.5, -60.0, 8.5))).unwrap().expect("a warden");
    with_brain(&server, id, |w| {
        w.activity = Activity::Idle;
        w.dig_cooldown = 20;
    });
    wait_reading(&mut alice, "digging", TIMEOUT, || brain(&server, id, |w| w.activity) == Some(Activity::Digging));
    assert!(!hurt(&server, id, player, 10.0), "nor on the way down");
    wait_reading(&mut alice, "it to be gone", Duration::from_secs(30), || brain(&server, id, |_| ()).is_none());
    assert_eq!(server.handle.run(|s| s.worlds[0].entities.values().filter(|e| e.info.name == WARDEN).count()).unwrap(), 1);
    server.stop();
}
