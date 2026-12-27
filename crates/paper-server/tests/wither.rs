//! The wither's fight: its boss bar, the skulls of its heads, what it shrugs off, the blocks
//! it breaks out of and the star it leaves.

mod common;

use common::*;
use paper_data::{blocks, items};
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play;
use paper_server::config::{Difficulty, GameMode};
use paper_server::server::mobs::SpawnReason;
use paper_server::server::player::Location;
use paper_server::server::survival::Damage;
use paper_server::world::entity::{EntityKind, Vec3};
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

fn join(server: &RunningServer) -> Client {
    let mut client = Client::join(server.port(), "Alice");
    client.expect::<play::PlayerPosition>();
    client.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
    client.drain(Duration::from_millis(300));
    client.clear_backlog();
    server.handle.run(|s| s.worlds[0].entities.values_mut().for_each(|e| e.removed = true)).unwrap();
    client
}

fn wait_reading(client: &mut Client, what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        client.drain(Duration::from_millis(50));
        client.clear_backlog();
    }
}

fn spawn(server: &RunningServer, name: &'static str, at: Vec3) -> i32 {
    server.handle.run(move |s| s.spawn_mob(0, name, at, SpawnReason::Command).unwrap()).unwrap()
}

fn move_player(server: &RunningServer, id: i32, x: f64, z: f64) {
    server.handle.run(move |s| s.teleport(id, Location { x, y: -60.0, z, yaw: 0.0, pitch: 0.0 })).unwrap();
}

fn hurt(server: &RunningServer, id: i32, kind: &'static str, attacker: Option<i32>, direct: Option<i32>, amount: f32) -> bool {
    server
        .handle
        .run(move |s| {
            s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().living.invulnerable_time = 0;
            s.hurt_entity(0, id, Damage { kind, attacker, direct, position: None }, amount)
        })
        .unwrap()
}

fn health(server: &RunningServer, id: i32) -> Option<f32> {
    server.handle.run(move |s| s.worlds[0].entities.get(&id).and_then(|e| e.mob()).map(|m| m.living.health)).unwrap()
}

fn set_health(server: &RunningServer, id: i32, health: f32) {
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().living.health = health).unwrap();
}

fn set(server: &RunningServer, pos: BlockPos, block: &'static str) {
    server.handle.run(move |s| s.set_block_and_update(0, pos, blocks::default_state(block).unwrap())).unwrap();
}

fn block(server: &RunningServer, pos: BlockPos) -> &'static str {
    server.handle.run(move |s| blocks::block_of_state(s.worlds[0].block_at(pos.x, pos.y, pos.z).unwrap()).name).unwrap()
}

#[test]
fn a_wither_shows_its_bar_and_shoots_skulls_that_wither() {
    let server = server();
    let mut alice = join(&server);
    let player = alice.entity_id;
    move_player(&server, player, 0.5, 14.5);
    server.handle.run(move |s| s.players.get_mut(&player).unwrap().health = 20.0).unwrap();
    let id = spawn(&server, "minecraft:wither", Vec3::new(0.5, -57.0, 0.5));
    let bar = alice.find(TIMEOUT, |b: &play::BossEvent| matches!(b.action, play::BossEventAction::Add { color: 5, flags: 1, .. })).expect("the boss bar").uuid;
    // It takes to her and tells the client whom its middle head faces (`DATA_TARGET_A`).
    wait_reading(&mut alice, "a target", || server.handle.run(move |s| s.worlds[0].entities[&id].mob().unwrap().brain.target).unwrap() == Some(player));
    // A skull reaches her: 8 damage (at normal), and withering.
    wait_reading(&mut alice, "withering", || {
        server.handle.run(move |s| s.effect_level(0, player, "minecraft:wither")).unwrap() == Some(1)
    });
    assert!(server.handle.run(move |s| s.players[&player].health).unwrap() < 20.0);
    // It never takes an effect itself.
    let added = server
        .handle
        .run(move |s| s.add_effect(0, id, paper_server::server::effects::ActiveEffect::new("minecraft:slowness", 100, 0).unwrap(), "COMMAND"))
        .unwrap();
    assert!(!added);
    // Once gone, so is its bar.
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&id).unwrap().removed = true).unwrap();
    alice.find(TIMEOUT, |b: &play::BossEvent| b.uuid == bar && b.action == play::BossEventAction::Remove).expect("the bar taken away");
    server.stop();
}

#[test]
fn a_wither_shrugs_off_the_undead_and_arrows_at_half_health_and_leaves_a_star() {
    let server = server();
    let mut alice = join(&server);
    let player = alice.entity_id;
    server.handle.run(move |s| s.players.get_mut(&player).unwrap().game_mode = GameMode::Creative).unwrap();
    move_player(&server, player, 0.5, 30.5);
    let id = spawn(&server, "minecraft:wither", Vec3::new(0.5, -57.0, 0.5));
    let zombie = spawn(&server, "minecraft:zombie", Vec3::new(40.5, -60.0, 0.5));
    let arrow = spawn(&server, "minecraft:arrow", Vec3::new(20.5, -40.0, 0.5));
    assert!(!hurt(&server, id, "minecraft:mob_attack", Some(zombie), Some(zombie), 5.0), "an undead attacker");
    assert!(!hurt(&server, id, "minecraft:drown", None, None, 5.0), "drowning");
    assert!(hurt(&server, id, "minecraft:arrow", None, Some(arrow), 5.0), "arrows hurt it at full health");
    set_health(&server, id, 140.0);
    assert!(!hurt(&server, id, "minecraft:arrow", None, Some(arrow), 5.0), "and not from half down");
    assert!(hurt(&server, id, "minecraft:player_attack", Some(player), Some(player), 5.0));
    // Death leaves the star, which lies longer than other items.
    set_health(&server, id, 1.0);
    assert!(hurt(&server, id, "minecraft:player_attack", Some(player), Some(player), 50.0));
    let star = items::id("minecraft:nether_star").unwrap() as i32;
    let ages: Vec<i32> = server
        .handle
        .run(move |s| s.worlds[0].entities.values().filter(|e| matches!(&e.kind, EntityKind::Item { stack, .. } if stack.0.as_ref().is_some_and(|i| i.item == star))).map(|e| e.age).collect())
        .unwrap();
    assert_eq!(ages.len(), 1, "one star");
    assert!(ages[0] < -5000);
    wait_reading(&mut alice, "the body to go", || health(&server, id).is_none());
    server.stop();
}

#[test]
fn a_hurt_wither_breaks_the_blocks_around_it_if_mobs_may() {
    let server = server();
    let mut alice = join(&server);
    let player = alice.entity_id;
    server.handle.run(move |s| s.players.get_mut(&player).unwrap().game_mode = GameMode::Creative).unwrap();
    move_player(&server, player, 0.5, 30.5);
    server.handle.run(|s| s.set_game_rule(0, "mob_griefing", paper_data::game_rules::Value::Bool(false))).unwrap();
    let id = spawn(&server, "minecraft:wither", Vec3::new(0.5, -55.0, 0.5));
    let stone = BlockPos::new(1, -54, 0);
    let bedrock = BlockPos::new(-1, -54, 0);
    let hover = move |server: &RunningServer| {
        server
            .handle
            .run(move |s| {
                let e = s.worlds[0].entities.get_mut(&id).unwrap();
                (e.pos, e.vel) = (Vec3::new(0.5, -55.0, 0.5), Vec3::new(0.0, 0.0, 0.0));
                s.worlds[0].reindex_entity(id);
            })
            .unwrap()
    };
    set(&server, stone, "minecraft:stone");
    set(&server, bedrock, "minecraft:bedrock");
    assert!(hurt(&server, id, "minecraft:player_attack", Some(player), Some(player), 2.0));
    for _ in 0..40 {
        hover(&server);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(block(&server, stone), "minecraft:stone", "without mob griefing");
    server.handle.run(|s| s.set_game_rule(0, "mob_griefing", paper_data::game_rules::Value::Bool(true))).unwrap();
    assert!(hurt(&server, id, "minecraft:player_attack", Some(player), Some(player), 2.0));
    wait_reading(&mut alice, "it to break out", || {
        hover(&server);
        block(&server, stone) == "minecraft:air"
    });
    assert_eq!(block(&server, bedrock), "minecraft:bedrock");
    server.stop();
}

/// A skull's blast on obsidian: a blue one takes it, a black one does not.
#[test]
fn only_blue_skulls_break_hard_blocks() {
    let server = server();
    let mut alice = join(&server);
    for (dangerous, x, left) in [(false, 6, "minecraft:obsidian"), (true, 12, "minecraft:air")] {
        let wall = BlockPos::new(x, -59, 6);
        set(&server, wall, "minecraft:obsidian");
        server
            .handle
            .run(move |s| {
                let skull = s.spawn_thrown(0, "minecraft:wither_skull", Vec3::new(x as f64 + 0.5, -58.5, 9.5), Vec3::new(0.0, 0.0, -1.0), 0.4, 0.0, 0.0, paper_protocol::types::Slot::EMPTY, None).unwrap();
                s.worlds[0].entities.get_mut(&skull).unwrap().flags.dangerous = dangerous;
            })
            .unwrap();
        wait_reading(&mut alice, "the skull to burst", || server.handle.run(|s| s.worlds[0].entities.values().all(|e| e.info.name != "minecraft:wither_skull")).unwrap());
        // One blast of power 1 does not always reach through; a blue one has no trouble with
        // the face it hits.
        assert_eq!(block(&server, wall), left);
    }
    server.stop();
}
