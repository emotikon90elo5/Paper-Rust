//! Mobs and doors: villagers open wooden and copper doors and shut them behind them, iron
//! doors stay shut, other mobs stay out, and zombies break wooden doors on hard.

mod common;

use common::*;
use paper_data::blocks;
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play;
use paper_server::config::{Difficulty, GameMode};
use paper_server::server::mobs::SpawnReason;
use paper_server::server::Server;
use paper_server::world::entity::Vec3;
use std::time::{Duration, Instant};

/// The door of the house, in the middle of its north wall.
const DOOR: BlockPos = BlockPos::new(7, -60, 4);

fn server(day_time: i64, difficulty: Difficulty) -> (paper_server::RunningServer, Client) {
    let server = start_server(|c| {
        c.properties.gamemode = GameMode::Creative;
        c.properties.difficulty = difficulty;
    });
    server
        .handle
        .run(move |s| {
            use paper_data::game_rules::Value;
            s.set_game_rule(0, "respawn_radius", Value::Int(0));
            s.set_game_rule(0, "spawn_mobs", Value::Bool(false));
            s.set_game_rule(0, "spawn_wandering_traders", Value::Bool(false));
            s.worlds[0].day_time = day_time;
        })
        .unwrap();
    let mut client = Client::join(server.port(), "Alice");
    client.expect::<play::PlayerPosition>();
    client.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
    client.drain(Duration::from_millis(300));
    client.clear_backlog();
    (server, client)
}

fn run<T: Send + 'static>(server: &paper_server::RunningServer, f: impl FnOnce(&mut Server) -> T + Send + 'static) -> T {
    server.handle.run(f).unwrap()
}

fn state(name: &str, props: &[(&str, &str)]) -> u32 {
    props.iter().fold(blocks::default_state(name).unwrap(), |s, (k, v)| blocks::with_property(s, k, v).unwrap())
}

/// Walls three high around x 4..=10, z 4..=10, with a door of `door` at [`DOOR`].
fn house(server: &paper_server::RunningServer, door: &'static str) {
    use paper_server::world::block_updates::flags;
    run(server, move |s| {
        let wall = state("minecraft:cobblestone", &[]);
        for x in 4..=10 {
            for z in 4..=10 {
                if x == 4 || x == 10 || z == 4 || z == 10 {
                    for y in -60..=-58 {
                        s.set_block_and_update(0, BlockPos::new(x, y, z), wall);
                    }
                }
            }
        }
        for (y, half) in [(-60, "lower"), (-59, "upper")] {
            let block = state(door, &[("facing", "south"), ("half", half)]);
            s.set_block_with_flags(0, BlockPos::new(DOOR.x, y, DOOR.z), block, flags::CLIENTS | flags::KNOWN_SHAPE);
        }
    });
}

fn door(server: &paper_server::RunningServer) -> u32 {
    run(server, |s| s.worlds[0].block_at(DOOR.x, DOOR.y, DOOR.z).unwrap())
}

fn is_open(server: &paper_server::RunningServer) -> bool {
    blocks::property(door(server), "open") == Some("true")
}

fn spawn(server: &paper_server::RunningServer, name: &'static str, x: f64, z: f64) -> i32 {
    run(server, move |s| s.spawn_mob(0, name, Vec3::new(x, -60.0, z), SpawnReason::Command).unwrap())
}

fn position(server: &paper_server::RunningServer, id: i32) -> Vec3 {
    run(server, move |s| s.worlds[0].entities[&id].pos)
}

fn walk(server: &paper_server::RunningServer, id: i32, x: f64, z: f64) {
    run(server, move |s| s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().brain.walk_target = Some(Vec3::new(x, -60.0, z)));
}

fn wait_until(what: &str, client: &mut Client, timeout: Duration, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        client.drain(Duration::from_millis(10));
    }
}

/// A villager outside a closed house at night, its bed inside. Returns it and the bed's head.
fn villager_and_bed(server: &paper_server::RunningServer, door: &'static str) -> (i32, BlockPos) {
    house(server, door);
    run(server, |s| {
        s.set_block_and_update(0, BlockPos::new(7, -60, 8), state("minecraft:red_bed", &[("facing", "south"), ("part", "foot")]));
        s.set_block_and_update(0, BlockPos::new(7, -60, 9), state("minecraft:red_bed", &[("facing", "south"), ("part", "head")]));
    });
    (spawn(server, "minecraft:villager", 7.5, 1.5), BlockPos::new(7, -60, 9))
}

fn sleeps_behind(door_name: &'static str) {
    let (server, mut alice) = server(13000, Difficulty::Normal);
    let (villager, head) = villager_and_bed(&server, door_name);
    wait_until("the villager in bed", &mut alice, Duration::from_secs(60), || {
        run(&server, move |s| s.worlds[0].entities[&villager].mob().unwrap().merchant.as_ref().unwrap().life.sleeping == Some(head))
    });
    wait_until("the door shut", &mut alice, TIMEOUT, || !is_open(&server));
    server.stop();
}

#[test]
fn a_villager_goes_through_a_wooden_door_to_bed_and_shuts_it() {
    sleeps_behind("minecraft:oak_door");
}

#[test]
fn a_villager_opens_copper_doors_too() {
    sleeps_behind("minecraft:waxed_oxidized_copper_door");
}

#[test]
fn an_iron_door_stays_shut() {
    let (server, mut alice) = server(13000, Difficulty::Normal);
    let (villager, _) = villager_and_bed(&server, "minecraft:iron_door");
    let end = Instant::now() + Duration::from_secs(12);
    wait_until("a while", &mut alice, Duration::from_secs(20), || {
        assert!(!is_open(&server), "the iron door opened");
        Instant::now() >= end
    });
    // (It may well have gone round to the side nearest its bed.)
    let at = position(&server, villager);
    assert!(!((5.0..10.0).contains(&at.x) && (5.0..10.0).contains(&at.z)), "the villager got in: {at:?}");
    server.stop();
}

#[test]
fn a_cow_stays_out() {
    let (server, mut alice) = server(1000, Difficulty::Normal);
    house(&server, "minecraft:oak_door");
    let cow = spawn(&server, "minecraft:cow", 7.5, 1.5);
    let end = Instant::now() + Duration::from_secs(8);
    wait_until("a while", &mut alice, Duration::from_secs(20), || {
        walk(&server, cow, 7.5, 7.5);
        assert!(!is_open(&server), "the cow opened the door");
        assert!(position(&server, cow).z < 4.5, "the cow got in");
        Instant::now() >= end
    });
    server.stop();
}

/// A zombie that can break doors, sent against a shut one for `time` or until it is gone.
/// Returns whether the door is gone.
fn zombie_at_the_door(difficulty: Difficulty, griefing: bool, time: Duration) -> bool {
    let (server, mut alice) = server(18000, difficulty);
    house(&server, "minecraft:oak_door");
    run(&server, move |s| s.set_game_rule(0, "mob_griefing", paper_data::game_rules::Value::Bool(griefing)));
    let zombie = spawn(&server, "minecraft:zombie", 7.5, 2.5);
    run(&server, move |s| s.worlds[0].entities.get_mut(&zombie).unwrap().mob_mut().unwrap().can_break_doors = true);
    let end = Instant::now() + time;
    wait_until("the zombie", &mut alice, time + TIMEOUT, || {
        walk(&server, zombie, 7.5, 7.5);
        blocks::is_air(door(&server)) || Instant::now() >= end
    });
    let gone = blocks::is_air(door(&server));
    if gone {
        assert!(run(&server, |s| blocks::is_air(s.worlds[0].block_at(DOOR.x, DOOR.y + 1, DOOR.z).unwrap())));
        // It cracked, then broke with a crash.
        alice.find(TIMEOUT, |p: &play::BlockDestruction| p.pos.x == DOOR.x && p.pos.z == DOOR.z).expect("cracks");
        alice.find(TIMEOUT, |p: &play::LevelEvent| p.event == 1021).expect("the sound");
    } else {
        assert!(!is_open(&server));
        let at = position(&server, zombie);
        assert!(at.z < 4.5 && at.z > 3.0, "not at the door: {at:?}");
    }
    server.stop();
    gone
}

#[test]
fn a_zombie_breaks_a_door_on_hard() {
    let start = Instant::now();
    assert!(zombie_at_the_door(Difficulty::Hard, true, Duration::from_secs(60)));
    assert!(start.elapsed() >= Duration::from_secs(12), "240 ticks of banging first");
}

#[test]
fn a_zombie_does_not_break_a_door_on_normal() {
    assert!(!zombie_at_the_door(Difficulty::Normal, true, Duration::from_secs(16)));
}

#[test]
fn a_zombie_does_not_break_a_door_without_mob_griefing() {
    assert!(!zombie_at_the_door(Difficulty::Hard, false, Duration::from_secs(16)));
}
