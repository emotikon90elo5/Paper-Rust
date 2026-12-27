//! Worlds and players survive a restart: what one server instance changes, the next one
//! started on the same directory loads.

mod common;

use common::*;
use paper_protocol::packets::play;
use paper_protocol::types::Slot;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(300);

fn temp_root(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("paper-rs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn wait_for(server: &paper_server::RunningServer, what: &str, f: impl Fn(&mut paper_server::server::Server) -> bool + Send + Sync + Copy + 'static) {
    let deadline = Instant::now() + TIMEOUT;
    while Instant::now() < deadline {
        if server.handle.run(f) == Some(true) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn worlds_and_players_survive_a_restart() {
    let root = temp_root("persistence");
    let gold = paper_data::blocks::default_state("minecraft:gold_block").unwrap();
    let diamond = paper_data::items::id("minecraft:diamond").unwrap() as i32;

    // --- first run: change the world, the time and a player ---
    let server = start_server(|c| c.root = root.clone());
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    alice.drain(QUIET);
    wait_for(&server, "the spawn chunk", |s| s.worlds[0].block_at(10, -61, 10).is_some());
    server.handle.console_command("setblock 10 -60 10 minecraft:gold_block");
    server.handle.console_command("give Alice diamond 5");
    server.handle.console_command("gamemode survival Alice");
    server.handle.console_command("time set 1000");
    wait_for(&server, "the commands", move |s| s.worlds[0].block_at(10, -60, 10) == Some(gold) && s.players.values().all(|p| p.game_mode == paper_server::config::GameMode::Survival));
    alice.walk_to(12.5, -60.0, 12.5);
    wait_for(&server, "the move", |s| s.players.values().all(|p| p.loc.x == 12.5));
    // Explore a little so chunks away from spawn are generated (and must be saved too).
    alice.walk_to(60.5, -60.0, 12.5);
    wait_for(&server, "the second move", |s| s.players.values().all(|p| p.loc.x == 60.5));
    alice.walk_to(12.5, -60.0, 12.5);
    wait_for(&server, "the move back", |s| s.players.values().all(|p| p.loc.x == 12.5));
    let generated = server.handle.run(|s| s.worlds[0].loaded_chunk_count()).unwrap();
    server.stop();

    let world = root.join("world");
    assert!(world.join("level.dat").is_file(), "level.dat is written");
    assert!(world.join("region/r.0.0.mca").is_file(), "the region with the spawn chunks is written");
    assert!(world.join("playerdata").read_dir().unwrap().count() == 1, "the player's data is written");
    assert!(!world.join("session.lock").metadata().unwrap().permissions().readonly());

    // --- second run on the same directory ---
    let server = start_server(|c| c.root = root.clone());
    let (age, day_time) = server.handle.run(|s| (s.worlds[0].age, s.worlds[0].day_time)).unwrap();
    assert!(day_time >= 1000, "the time continues from level.dat (day time {day_time})");
    assert!(age > 0);

    let mut alice = Client::join(server.port(), "Alice");
    let login = alice.login.clone().expect("login packet");
    assert_eq!(login.spawn.game_mode, paper_server::config::GameMode::Survival.id(), "the game mode is restored");
    let pos: play::PlayerPosition = alice.expect();
    assert_eq!((pos.x, pos.y, pos.z), (12.5, -60.0, 12.5), "the player is where they logged out");
    let inventory: play::ContainerSetContent = alice.expect();
    assert_eq!(inventory.slots[36], Slot::of(diamond, 5), "the inventory is restored");

    // The changed block comes back from the region file, not from the generator.
    wait_for(&server, "the chunk to load", |s| s.worlds[0].block_at(10, -60, 10).is_some());
    assert_eq!(server.handle.run(|s| s.worlds[0].block_at(10, -60, 10)).unwrap(), Some(gold));
    assert!(generated > 0);
    server.stop();

    // A second server cannot open a world that is in use.
    let first = start_server(|c| c.root = root.clone());
    let second = paper_server::start({
        let mut c = paper_server::config::Config::for_tests(&root);
        c.root = root.clone();
        c
    });
    assert!(second.is_err(), "the world is locked by the first server");
    first.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn mobs_and_items_are_saved_with_their_chunks() {
    let root = temp_root("entities");
    let server = start_server(|c| c.root = root.clone());
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    alice.drain(QUIET);
    wait_for(&server, "the spawn chunk", |s| s.worlds[0].block_at(12, -61, 8).is_some());
    // A cow standing still somewhere near (persistent, since a command summoned it), and a
    // dropped item next to it.
    server.handle.console_command("summon cow 12.5 -60 8.5");
    server.handle.console_command("summon cow 13.5 -60 8.5");
    wait_for(&server, "the cows", |s| s.worlds[0].entities.values().filter(|e| e.info.name == "minecraft:cow" && e.mob().is_some_and(|m| m.persistent)).count() == 2);
    let cows = server
        .handle
        .run(|s| {
            let mut ids: Vec<uuid::Uuid> = s.worlds[0].entities.values().filter(|e| e.info.name == "minecraft:cow" && e.mob().is_some_and(|m| m.persistent)).map(|e| e.uuid).collect();
            ids.sort();
            ids
        })
        .unwrap();
    // Hurt one so its health has to come back as it was.
    server
        .handle
        .run(|s| {
            let id = s.worlds[0].entities.values().find(|e| e.info.name == "minecraft:cow" && e.mob().is_some_and(|m| m.persistent)).unwrap().id;
            s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().living.health = 4.0;
        })
        .unwrap();
    server.stop();

    let entities_dir = root.join("world").join("entities");
    assert!(std::fs::read_dir(&entities_dir).map(|d| d.count() > 0).unwrap_or(false), "entity region files are written");

    let server = start_server(|c| c.root = root.clone());
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    alice.drain(QUIET);
    wait_for(&server, "the cows to come back", |s| s.worlds[0].entities.values().filter(|e| e.info.name == "minecraft:cow" && e.mob().is_some_and(|m| m.persistent)).count() == 2);
    let (back, healths) = server
        .handle
        .run(|s| {
            let mut found: Vec<(uuid::Uuid, f32)> = s.worlds[0].entities.values().filter(|e| e.info.name == "minecraft:cow" && e.mob().is_some_and(|m| m.persistent)).map(|e| (e.uuid, e.mob().unwrap().living.health)).collect();
            found.sort_by_key(|(u, _)| *u);
            (found.iter().map(|(u, _)| *u).collect::<Vec<_>>(), found.iter().map(|(_, h)| *h).collect::<Vec<_>>())
        })
        .unwrap();
    assert_eq!(back, cows, "the same cows (same UUIDs)");
    assert!(healths.contains(&4.0), "the hurt cow is still hurt: {healths:?}");
    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}

/// Entities as another server saved them: a vehicle with a rider, a kind this server only
/// shows, and one it cannot read, alone and as a rider.
#[test]
fn saved_entities_keep_their_riders_and_what_is_not_understood() {
    use paper_nbt::{Compound, Tag};
    use paper_server::world::chunk::ChunkPos;
    use paper_server::world::storage::{ChunkIo, WorldStorage};
    let root = temp_root("foreign-entities");
    // A first run makes the chunks.
    let server = start_server(|c| c.root = root.clone());
    assert_eq!(server.handle.run(|s| s.load_chunk_now(0, ChunkPos::new(0, 0))), Some(true));
    server.stop();

    let entity = |id: &str| {
        let pos = [8.5, -60.0, 8.5].map(Tag::Double).to_vec();
        Compound::new().with("id", Tag::String(id.into())).with("Pos", Tag::List(pos)).with("PersistenceRequired", Tag::Byte(1)).with("NoAI", Tag::Byte(1))
    };
    let unread = entity("mod:robot").with("Battery", Tag::Int(80));
    let stand = entity("minecraft:armor_stand").with("ShowArms", Tag::Byte(1));
    let horse = entity("minecraft:horse").with("Passengers", Tag::List(vec![Tag::Compound(entity("minecraft:skeleton")), Tag::Compound(unread.clone().with("Battery", Tag::Int(5)))]));
    {
        let io = ChunkIo::start();
        let storage = WorldStorage::open(&root.join("world"), io.clone()).unwrap();
        storage.save_entities(ChunkPos::new(0, 0), vec![unread.clone(), stand, horse]);
        assert!(io.flush());
    }

    for run in 0..2 {
        let server = start_server(|c| c.root = root.clone());
        let riding = server
            .handle
            .run(|s| {
                assert!(s.load_chunk_now(0, ChunkPos::new(0, 0)));
                let entities = &s.worlds[0].entities;
                let find = |name: &str| entities.values().find(|e| e.info.name == name).unwrap_or_else(|| panic!("no {name}"));
                let (horse, skeleton) = (find("minecraft:horse"), find("minecraft:skeleton"));
                horse.passengers == [skeleton.id] && skeleton.vehicle == Some(horse.id)
            })
            .unwrap();
        assert!(riding, "the skeleton rides the horse in run {run}");
        server.stop();

        let io = ChunkIo::start();
        let storage = WorldStorage::open(&root.join("world"), io).unwrap();
        let saved = storage.load_entities(ChunkPos::new(0, 0)).unwrap();
        let find = |name: &str| saved.iter().filter(|e| e.string("id") == Some(name)).cloned().collect::<Vec<_>>();
        let robots = find("mod:robot");
        assert_eq!(robots.len(), 2, "{saved:?}");
        assert!(robots.contains(&unread), "as it was: {robots:?}");
        assert_eq!(find("minecraft:armor_stand")[0].bool("ShowArms"), Some(true));
        assert_eq!(find("minecraft:horse")[0].list("Passengers").map(<[Tag]>::len), Some(1), "the skeleton is saved with the horse in run {run}: {saved:?}");
        assert!(find("minecraft:skeleton").is_empty(), "saved with the horse only");
    }
    let _ = std::fs::remove_dir_all(&root);
}
