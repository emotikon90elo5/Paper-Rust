//! The warden: it comes up out of the ground and digs back down, gets angry at whoever
//! disturbs it, sniffs players out, goes to what it hears and shrieks with a sonic boom.

mod common;

use common::*;
use paper_data::items;
use paper_protocol::packets::play;
use paper_protocol::types::Slot;
use paper_server::config::{Difficulty, GameMode};
use paper_server::server::player::Location;
use paper_server::server::survival::Damage;
use paper_server::server::mobs::SpawnReason;
use paper_server::server::warden::{Activity, AngerLevel, WardenBrain, WARDEN};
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

fn spawn(server: &RunningServer, name: &'static str, at: Vec3) -> i32 {
    server.handle.run(move |s| s.spawn_mob(0, name, at, SpawnReason::Command).unwrap()).unwrap()
}

/// Something happening by Alice's doing, as a vibration.
fn noise(server: &RunningServer, at: Vec3, by: Option<i32>) {
    server.handle.run(move |s| s.game_event(0, "minecraft:block_place", at, by, None)).unwrap();
}

fn anger(server: &RunningServer, id: i32) -> i32 {
    brain(server, id, |w| w.anger()).expect("the warden")
}

fn health(server: &RunningServer, id: i32) -> f32 {
    server.handle.run(move |s| s.players[&id].health).unwrap()
}

/// Keeps it where it is put.
fn hold_still(server: &RunningServer, id: i32) {
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().attributes.set_base("movement_speed", 0.0)).unwrap();
}

#[test]
fn the_warden_grows_angry_at_what_it_hears_and_then_attacks() {
    let server = server();
    let mut alice = join(&server, "Alice");
    let player = alice.entity_id;
    move_player(&server, player, 0.5, 40.5);
    let id = spawn(&server, WARDEN, Vec3::new(0.5, -60.0, 0.5));
    hold_still(&server, id);
    std::thread::sleep(Duration::from_millis(200));
    move_player(&server, player, 0.5, 10.5);
    let source = Vec3::new(0.5, -60.0, 10.5);

    // A first noise: the vibration travels there, and it is wary, not yet after her.
    noise(&server, source, Some(player));
    // CLIENT_ANGER_LEVEL, index 16, an int: the client beats its heart by it.
    alice.find(TIMEOUT, |m: &play::SetEntityData| m.entity_id.0 == id && m.metadata.0.windows(3).any(|w| w == [16, 1, 35])).expect("the anger");
    assert_eq!(anger(&server, id), 35);
    assert_eq!(brain(&server, id, |w| w.attack_target), Some(None));
    // Unheard: a second noise within two seconds, and what a sneaking player does.
    noise(&server, source, Some(player));
    assert!(anger(&server, id) <= 35);
    wait_reading(&mut alice, "it to calm a little", TIMEOUT, || anger(&server, id) < 35);

    // Two more, and it is angry: it roars, and only then comes for her.
    for _ in 0..2 {
        with_brain(&server, id, |w| w.dig_cooldown = 600);
        let before = anger(&server, id);
        wait_reading(&mut alice, "it to hear again", TIMEOUT, || {
            noise(&server, source, Some(player));
            anger(&server, id) > before
        });
    }
    assert_eq!(AngerLevel::of(anger(&server, id)), AngerLevel::Angry);
    wait_reading(&mut alice, "the roar", TIMEOUT, || brain(&server, id, |w| w.activity) == Some(Activity::Roaring));
    alice.find(TIMEOUT, |m: &play::SetEntityData| posed(m, id, 11)).expect("the roaring pose");
    assert_eq!(health(&server, player), 20.0);
    wait_reading(&mut alice, "the hunt", TIMEOUT, || brain(&server, id, |w| w.attack_target) == Some(Some(player)));

    // What anger there is, is saved with it.
    let loaded = server.handle.run(move |s| paper_server::world::entity_nbt::entity_from_nbt(1, &paper_server::world::entity_nbt::entity_to_nbt(&s.worlds[0].entities[&id]).unwrap())).unwrap().unwrap();
    let saved = &loaded.mob().unwrap().warden.as_ref().unwrap().suspects;
    assert_eq!(saved.len(), 1);

    // In reach, it hits her: 30 damage is the end of her.
    move_player(&server, player, 0.5, 1.8);
    wait_reading(&mut alice, "the blow", TIMEOUT, || health(&server, player) < 20.0);
    server.stop();
}

#[test]
fn touching_or_hurting_the_warden_angers_it() {
    let server = server();
    let mut alice = join(&server, "Alice");
    let player = alice.entity_id;
    move_player(&server, player, 0.5, 40.5);
    let id = spawn(&server, WARDEN, Vec3::new(0.5, -60.0, 0.5));
    let cow = spawn(&server, "minecraft:cow", Vec3::new(0.8, -60.0, 0.5));
    wait_reading(&mut alice, "it to mind the cow", TIMEOUT, || anger(&server, id) > 0);
    assert!(anger(&server, id) <= 35, "agitated at most by one touch");
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&cow).unwrap().removed = true).unwrap();

    // Hit by hand: at once after whoever did it.
    move_player(&server, player, 0.5, 4.5);
    assert!(hurt(&server, id, player, 1.0));
    assert_eq!(brain(&server, id, |w| w.attack_target), Some(Some(player)));
    assert_eq!(anger(&server, id), 100);

    // A player it may not be angry at is forgotten.
    server.handle.run(move |s| s.players.get_mut(&player).unwrap().game_mode = GameMode::Creative).unwrap();
    wait_reading(&mut alice, "it to give up", TIMEOUT, || brain(&server, id, |w| w.attack_target) == Some(None));
    wait_reading(&mut alice, "it to forget", TIMEOUT, || anger(&server, id) == 0);
    server.stop();
}

#[test]
fn the_warden_darkens_the_sight_of_players_near() {
    let server = server();
    let mut alice = join(&server, "Alice");
    let player = alice.entity_id;
    move_player(&server, player, 0.5, 15.5);
    spawn(&server, WARDEN, Vec3::new(0.5, -60.0, 0.5));
    let darkness = paper_data::effects::by_name("minecraft:darkness").unwrap().id;
    // Every six seconds.
    wait_reading(&mut alice, "darkness", Duration::from_secs(30), || server.handle.run(move |s| s.players[&player].effects.iter().any(|e| e.id == darkness)).unwrap());
    server.stop();
}

#[test]
fn the_warden_goes_to_what_it_hears_and_sniffs_players_out() {
    let server = server();
    let mut alice = join(&server, "Alice");
    let player = alice.entity_id;
    move_player(&server, player, 0.5, 40.5);
    let id = spawn(&server, WARDEN, Vec3::new(0.5, -60.0, 0.5));
    wait_reading(&mut alice, "it to stand", TIMEOUT, || server.handle.run(move |s| s.worlds[0].entities[&id].on_ground).unwrap());

    // Something with nobody behind it: nothing to be angry at, but worth a look.
    let heard = Vec3::new(10.5, -60.0, 0.5);
    let distance = |server: &RunningServer| server.handle.run(move |s| s.worlds[0].entities[&id].pos.distance_squared(heard)).unwrap();
    noise(&server, heard, None);
    wait_reading(&mut alice, "it to go there", Duration::from_secs(30), || distance(&server) < 9.0);
    assert_eq!(anger(&server, id), 0);

    // A player near is sniffed for, and, within six blocks, held against them.
    hold_still(&server, id);
    // She comes near unheard (what a creative player does goes unnoticed).
    let mode = |mode: GameMode| server.handle.run(move |s| s.players.get_mut(&player).unwrap().game_mode = mode).unwrap();
    mode(GameMode::Creative);
    let at = server.handle.run(move |s| s.worlds[0].entities[&id].pos).unwrap();
    move_player(&server, player, at.x + 4.0, at.z);
    alice.drain(Duration::from_secs(2));
    assert_eq!(anger(&server, id), 0);
    mode(GameMode::Survival);
    with_brain(&server, id, |w| {
        w.disturbance = None;
        w.sniff_cooldown = 0;
    });
    alice.clear_backlog();
    alice.find(TIMEOUT, |m: &play::SetEntityData| posed(m, id, 12)).expect("the sniffing pose");
    assert_eq!(brain(&server, id, |w| w.activity), Some(Activity::Sniffing));
    wait_reading(&mut alice, "it to smell her", Duration::from_secs(30), || anger(&server, id) > 0);
    assert!(brain(&server, id, |w| w.disturbance.is_some()).unwrap());
    server.stop();
}

#[test]
fn the_warden_booms_at_what_it_cannot_reach() {
    let server = server();
    server.handle.run(|s| s.set_game_rule(0, "natural_health_regeneration", paper_data::game_rules::Value::Bool(false))).unwrap();
    let mut alice = join(&server, "Alice");
    let player = alice.entity_id;
    move_player(&server, player, 0.5, 40.5);
    let id = spawn(&server, WARDEN, Vec3::new(0.5, -60.0, 0.5));
    hold_still(&server, id);
    // In armour, which is no help.
    let armour = ["diamond_helmet", "diamond_chestplate", "diamond_leggings", "diamond_boots"].map(|n| items::id(&format!("minecraft:{n}")).unwrap() as i32);
    server.handle.run(move |s| (0..4).for_each(|i| s.set_inventory_slot(player, 5 + i as usize, Slot::of(armour[i], 1)))).unwrap();
    move_player(&server, player, 0.5, 4.5);
    assert!(hurt(&server, id, player, 1.0));
    move_player(&server, player, 0.5, 10.5);
    alice.clear_backlog();
    // (Once she sees it, so that she sees it charge.)
    wait_reading(&mut alice, "her to see it", TIMEOUT, || server.handle.run(move |s| s.worlds[0].entities[&id].viewers.contains(&player)).unwrap());
    with_brain(&server, id, |w| w.boom_cooldown = 0);
    alice.find(TIMEOUT, |e: &play::EntityEvent| e.entity_id == id && e.status == 62).expect("the charge");
    assert_eq!(health(&server, player), 20.0, "not before it has charged");
    let thrown = alice.find(TIMEOUT, |m: &play::SetEntityMotion| m.entity_id.0 == player && m.velocity.2 > 2.0).expect("the throw");
    assert!(thrown.velocity.1 > 0.0, "up too: {}", thrown.velocity.1);
    assert_eq!(health(&server, player), 10.0, "armour does not help");
    // And not again at once: it waits once the boom is over.
    wait_reading(&mut alice, "it to recover", TIMEOUT, || brain(&server, id, |w| w.boom_cooldown > 0) == Some(true));
    assert_eq!(health(&server, player), 10.0);
    server.stop();
}

#[test]
fn the_warden_sniffs_out_mobs_and_its_blows_disable_shields() {
    let server = server();
    let mut alice = join(&server, "Alice");
    let player = alice.entity_id;
    server.handle.run(move |s| s.players.get_mut(&player).unwrap().game_mode = GameMode::Creative).unwrap();
    move_player(&server, player, 0.5, 40.5);
    let id = spawn(&server, WARDEN, Vec3::new(0.5, -60.0, 0.5));
    hold_still(&server, id);
    // No player it may be angry at: a cow is what it smells out.
    let cow = spawn(&server, "minecraft:cow", Vec3::new(4.5, -60.0, 0.5));
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&cow).unwrap().flags.no_ai = true).unwrap();
    wait_reading(&mut alice, "it to sniff the cow out", Duration::from_secs(30), || anger(&server, id) > 0);
    server.handle.run(move |s| s.worlds[0].entities.get_mut(&cow).unwrap().removed = true).unwrap();

    // A raised shield takes the blow, and is then lowered and cooling down.
    server
        .handle
        .run(move |s| {
            let p = s.players.get_mut(&player).unwrap();
            p.game_mode = GameMode::Survival;
            p.inventory[45] = Slot::of(items::id("minecraft:shield").unwrap() as i32, 1);
            p.using_item = Some((1, 72000 - 100));
            (p.loc.x, p.loc.z, p.loc.yaw) = (0.5, 2.0, 180.0);
        })
        .unwrap();
    let blocked = server
        .handle
        .run(move |s| {
            let damage = Damage { kind: "minecraft:mob_attack", attacker: Some(id), direct: Some(id), position: Some(Vec3::new(0.5, -60.0, 0.5)) };
            s.hurt_entity(0, player, damage, 30.0);
            (s.players[&player].health, s.players[&player].using_item.is_some(), s.players[&player].cooldowns.contains_key("minecraft:shield"))
        })
        .unwrap();
    assert_eq!(blocked, (20.0, false, true));
    server.stop();
}
