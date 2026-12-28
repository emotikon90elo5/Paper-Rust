//! Villagers' lives: zombies turn them, weakness and a golden apple bring them back; they
//! sleep in beds at night, farmers harvest and replant, fed villagers have children, and
//! frightened ones call an iron golem.

mod common;

use common::*;
use paper_data::{blocks, items};
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::play;
use paper_protocol::types::{ItemStack, LpVec3, Slot};
use paper_server::config::{Difficulty, GameMode};
use paper_server::server::mobs::SpawnReason;
use paper_server::server::player::Location;
use paper_server::server::Server;
use paper_server::world::entity::Vec3;
use paper_server::world::merchant::{ItemCost, Merchant, Offer};
use std::time::{Duration, Instant};

fn server(day_time: i64) -> paper_server::RunningServer {
    let server = start_server(|c| {
        c.properties.gamemode = GameMode::Creative;
        c.properties.difficulty = Difficulty::Hard;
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
    server
}

fn join(server: &paper_server::RunningServer) -> Client {
    let mut client = Client::join(server.port(), "Alice");
    client.expect::<play::PlayerPosition>();
    client.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
    client.drain(Duration::from_millis(300));
    client.clear_backlog();
    client
}

fn item(name: &str) -> i32 {
    items::id(name).unwrap() as i32
}

fn state(name: &str, props: &[(&str, &str)]) -> u32 {
    props.iter().fold(blocks::default_state(name).unwrap(), |s, (k, v)| blocks::with_property(s, k, v).unwrap())
}

fn wait_until(what: &str, client: &mut Client, timeout: Duration, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        client.drain(Duration::from_millis(10));
    }
}

/// Lets the server run for a while (`Client::drain` waits for quiet, which a busy village
/// never gives).
fn pause(client: &mut Client, time: Duration) {
    let end = Instant::now() + time;
    wait_until("the time to pass", client, time + TIMEOUT, || Instant::now() >= end);
}

fn run<T: Send + 'static>(server: &paper_server::RunningServer, f: impl FnOnce(&mut Server) -> T + Send + 'static) -> T {
    server.handle.run(f).unwrap()
}

fn merchant(server: &paper_server::RunningServer, id: i32) -> Option<Merchant> {
    run(server, move |s| s.worlds[0].entities.get(&id).and_then(|e| e.mob()).and_then(|m| m.merchant.as_deref().cloned()))
}

fn with_merchant(server: &paper_server::RunningServer, id: i32, f: impl FnOnce(&mut Merchant) + Send + 'static) {
    run(server, move |s| f(s.worlds[0].entities.get_mut(&id).unwrap().mob_mut().unwrap().merchant.as_deref_mut().unwrap()))
}

fn spawn(server: &paper_server::RunningServer, name: &'static str, x: f64, z: f64) -> i32 {
    run(server, move |s| s.spawn_mob(0, name, Vec3::new(x, -60.0, z), SpawnReason::Command).unwrap())
}

fn of_type(server: &paper_server::RunningServer, name: &'static str) -> Vec<i32> {
    run(server, move |s| s.worlds[0].entities.iter().filter(|(_, e)| e.info.name == name && e.is_alive()).map(|(id, _)| *id).collect())
}

fn place_bed(server: &paper_server::RunningServer, x: i32, z: i32) -> BlockPos {
    run(server, move |s| {
        s.set_block_and_update(0, BlockPos::new(x, -60, z), state("minecraft:red_bed", &[("facing", "south"), ("part", "foot")]));
        s.set_block_and_update(0, BlockPos::new(x, -60, z + 1), state("minecraft:red_bed", &[("facing", "south"), ("part", "head")]));
    });
    BlockPos::new(x, -60, z + 1)
}

fn occupied(server: &paper_server::RunningServer, head: BlockPos) -> bool {
    run(server, move |s| blocks::property(s.worlds[0].block_at(head.x, head.y, head.z).unwrap(), "occupied") == Some("true"))
}

#[test]
fn zombies_turn_villagers_and_apples_cure_them() {
    let server = server(18000);
    let mut alice = join(&server);
    let id = alice.entity_id;
    let emerald = item("minecraft:emerald");
    let villager = spawn(&server, "minecraft:villager", 4.5, 4.5);
    with_merchant(&server, villager, move |m| {
        m.profession = "minecraft:librarian".into();
        m.level = 3;
        m.xp = 80;
        m.offers = Some(vec![Offer::new(ItemCost::new(emerald, 20), None, ItemStack::new(item("minecraft:book"), 1), 12, 2, 0.2)]);
    });
    // Walled in, or the villager would run off.
    run(&server, |s| {
        for x in 3..=8 {
            for z in 3..=6 {
                if x == 3 || x == 8 || z == 3 || z == 6 {
                    for y in -60..-57 {
                        s.set_block_and_update(0, BlockPos::new(x, y, z), state("minecraft:stone", &[]));
                    }
                }
            }
        }
    });
    let zombie = spawn(&server, "minecraft:zombie", 6.5, 4.5);
    // On hard every villager a zombie kills rises again.
    wait_until("the infection", &mut alice, Duration::from_secs(60), || !of_type(&server, "minecraft:zombie_villager").is_empty());
    run(&server, move |s| s.worlds[0].entities.get_mut(&zombie).unwrap().removed = true);
    let sick = of_type(&server, "minecraft:zombie_villager")[0];
    assert!(of_type(&server, "minecraft:villager").is_empty());
    let data = run(&server, move |s| s.worlds[0].entities[&sick].mob().unwrap().zombie.clone().unwrap().data);
    assert_eq!((data.profession.as_str(), data.level, data.xp, data.offers.as_ref().map(Vec::len)), ("minecraft:librarian", 3, 80, Some(1)));

    // A golden apple does nothing without weakness; a splash potion gives it that.
    run(&server, move |s| {
        let e = s.worlds[0].entities.get_mut(&sick).unwrap();
        e.mob_mut().unwrap().brain.idle_ticks = 1_000_000;
        e.flags.unaware = true;
        let at = e.pos;
        s.players.get_mut(&id).unwrap().game_mode = GameMode::Survival;
        s.teleport(id, Location { x: at.x + 1.5, y: at.y, z: at.z, yaw: 90.0, pitch: 90.0 });
        s.set_inventory_slot(id, 36, Slot::of(item("minecraft:golden_apple"), 2));
    });
    wait_until("the teleport", &mut alice, TIMEOUT, || run(&server, move |s| s.players[&id].pending_teleport.is_none()));
    let apple = play::Interact { entity_id: VarInt(sick), hand: VarInt(0), target: LpVec3(0.0, 1.0, 0.0), sneaking: false };
    alice.send(&apple);
    alice.drain(Duration::from_millis(300));
    let converting = move |s: &mut Server| s.worlds[0].entities.get(&sick).and_then(|e| e.mob()?.zombie.as_ref()?.conversion);
    assert_eq!(run(&server, converting), None);
    let potion = paper_data::registries::id("minecraft:potion", "minecraft:weakness").unwrap() as i32;
    let contents = paper_data::registries::id("minecraft:data_component_type", "minecraft:potion_contents").unwrap() as i32;
    run(&server, move |s| {
        let mut stack = ItemStack::new(item("minecraft:splash_potion"), 1);
        stack.added.push((contents, paper_server::server::loot::potion_contents(potion)));
        s.set_inventory_slot(id, 37, Slot(Some(stack)));
    });
    alice.send(&play::SetCarriedItem { slot: 1 });
    alice.send(&play::UseItem { hand: VarInt(0), sequence: VarInt(1), yaw: 90.0, pitch: 90.0 });
    wait_until("weakness", &mut alice, TIMEOUT, || run(&server, move |s| s.effect_level(0, sick, "minecraft:weakness").is_some()));
    alice.send(&play::SetCarriedItem { slot: 0 });
    alice.send(&apple);
    wait_until("the cure to start", &mut alice, TIMEOUT, || run(&server, converting).is_some());
    let time = run(&server, converting).unwrap();
    assert!((3500..=6000).contains(&time), "{time}");
    assert!(run(&server, move |s| s.effect_level(0, sick, "minecraft:weakness").is_none() && s.effect_level(0, sick, "minecraft:strength").is_some()));
    assert_eq!(run(&server, move |s| s.players[&id].inventory[36].0.as_ref().map(|i| i.count)), Some(1), "one apple eaten");

    // Nearly done.
    run(&server, move |s| s.worlds[0].entities.get_mut(&sick).unwrap().mob_mut().unwrap().zombie.as_mut().unwrap().conversion = Some(5));
    wait_until("the cure", &mut alice, TIMEOUT, || !of_type(&server, "minecraft:villager").is_empty());
    let cured = of_type(&server, "minecraft:villager")[0];
    assert!(of_type(&server, "minecraft:zombie_villager").is_empty());
    let m = merchant(&server, cured).unwrap();
    assert_eq!((m.profession.as_str(), m.level, m.xp, m.offers.as_ref().map(Vec::len)), ("minecraft:librarian", 3, 80, Some(1)));
    let uuid = run(&server, move |s| s.players[&id].uuid());
    assert_eq!(m.reputation(uuid), 20 * 5 + 25);
    // The thanks is a discount.
    run(&server, move |s| assert!(s.start_trading(id, 0, cured)));
    assert!(merchant(&server, cured).unwrap().offers.unwrap()[0].special_price < 0);
    server.stop();
}

#[test]
fn villagers_sleep_at_night_and_get_up_in_the_morning() {
    let server = server(13000);
    let mut alice = join(&server);
    let head = place_bed(&server, 6, 4);
    let villager = spawn(&server, "minecraft:villager", 3.5, 3.5);
    wait_until("the villager in bed", &mut alice, Duration::from_secs(40), || merchant(&server, villager).is_some_and(|m| m.life.sleeping == Some(head)));
    assert!(occupied(&server, head));
    let m = merchant(&server, villager).unwrap();
    assert_eq!(m.life.home, Some(head));
    assert!(m.life.last_slept.is_some());
    // Clients see it lying down (pose sleeping).
    alice.find(TIMEOUT, |d: &play::SetEntityData| d.entity_id.0 == villager && d.metadata.0.windows(3).any(|w| w == [6, 20, 2])).expect("the sleeping pose");

    run(&server, |s| s.worlds[0].day_time = 24000 + 100);
    wait_until("morning", &mut alice, TIMEOUT, || merchant(&server, villager).is_some_and(|m| m.life.sleeping.is_none()));
    assert!(!occupied(&server, head));
    assert!(merchant(&server, villager).unwrap().life.last_woken.is_some());

    // A sleeper who dies leaves the bed free.
    run(&server, move |s| {
        s.worlds[0].day_time = 13000;
        s.worlds[0].entities.get_mut(&villager).unwrap().mob_mut().unwrap().merchant.as_mut().unwrap().life.last_woken = None;
    });
    wait_until("asleep again", &mut alice, Duration::from_secs(40), || occupied(&server, head));
    run(&server, move |s| {
        s.hurt_entity(0, villager, paper_server::server::survival::Damage::new("minecraft:generic_kill"), 1000.0);
    });
    assert!(!occupied(&server, head));
    server.stop();
}

#[test]
fn farmers_harvest_replant_and_bake() {
    let server = server(3000);
    let mut alice = join(&server);
    let composter = BlockPos::new(4, -60, 6);
    let crop = BlockPos::new(6, -60, 3);
    run(&server, move |s| {
        s.set_block_and_update(0, BlockPos::new(6, -61, 3), state("minecraft:farmland", &[("moisture", "7")]));
        s.set_block_and_update(0, crop, state("minecraft:wheat", &[("age", "7")]));
        s.set_block_and_update(0, composter, state("minecraft:composter", &[]));
    });
    let villager = spawn(&server, "minecraft:villager", 3.5, 3.5);
    with_merchant(&server, villager, move |m| {
        m.profession = "minecraft:farmer".into();
        m.job_site = Some(composter);
        m.life.inventory = vec![ItemStack::new(item("minecraft:wheat_seeds"), 4), ItemStack::new(item("minecraft:wheat"), 9)];
    });
    let replanted = |s: &mut Server| s.worlds[0].block_at(6, -60, 3).is_some_and(|b| blocks::block_of_state(b).name == "minecraft:wheat" && blocks::property(b, "age") != Some("7"));
    wait_until("the harvest and replanting", &mut alice, Duration::from_secs(60), || run(&server, replanted));
    let count = |name: &str| {
        let id = item(name);
        merchant(&server, villager).unwrap().life.inventory.iter().filter(|s| s.item == id).map(|s| s.count).sum::<i32>()
    };
    wait_until("bread at the composter", &mut alice, Duration::from_secs(60), || count("minecraft:bread") >= 3);
    server.stop();
}

#[test]
fn fed_villagers_share_food_and_have_children() {
    let server = server(9000);
    let mut alice = join(&server);
    for x in [1, 4, 7] {
        place_bed(&server, x, 8);
    }
    // A bell keeps them together.
    run(&server, |s| s.set_block_and_update(0, BlockPos::new(4, -60, 1), state("minecraft:bell", &[])));
    let (a, b) = (spawn(&server, "minecraft:villager", 3.5, 3.5), spawn(&server, "minecraft:villager", 4.5, 3.5));
    with_merchant(&server, a, move |m| {
        m.profession = "minecraft:farmer".into();
        m.life.inventory = vec![ItemStack::new(item("minecraft:bread"), 40)];
    });
    wait_until("shared bread", &mut alice, Duration::from_secs(60), || merchant(&server, b).is_some_and(|m| !m.life.inventory.is_empty() || m.life.food > 0));
    wait_until("a child", &mut alice, Duration::from_secs(90), || of_type(&server, "minecraft:villager").len() == 3);
    let child = of_type(&server, "minecraft:villager").into_iter().find(|v| *v != a && *v != b).unwrap();
    let ages = run(&server, move |s| [a, b, child].map(|v| s.worlds[0].entities[&v].mob().map(|m| (m.age, m.baby)).unwrap()));
    assert!(ages[0].0 > 0 && ages[1].0 > 0, "parents wait: {ages:?}");
    assert!(ages[2].0 < 0 && ages[2].1, "a baby: {ages:?}");
    assert!(merchant(&server, child).unwrap().life.home.is_some());
    // Children grow up.
    run(&server, move |s| s.worlds[0].entities.get_mut(&child).unwrap().mob_mut().unwrap().age = -5);
    wait_until("grown up", &mut alice, TIMEOUT, || run(&server, move |s| !s.worlds[0].entities[&child].mob().unwrap().baby));
    server.stop();
}

#[test]
fn villagers_walk_to_food_lying_near() {
    let server = server(3000);
    let mut alice = join(&server);
    let v = spawn(&server, "minecraft:villager", 3.5, 3.5);
    let bread = item("minecraft:bread");
    run(&server, move |s| s.spawn_item(0, Vec3::new(6.5, -60.0, 5.0), Slot::of(bread, 20), Vec3::ZERO, 0).unwrap());
    // (Well under the time a stroll would take to pass it by chance.)
    wait_until("the bread fetched", &mut alice, Duration::from_secs(10), || merchant(&server, v).is_some_and(|m| m.life.inventory.iter().map(|s| s.count).sum::<i32>() == 20));
    server.stop();
}

#[test]
fn frightened_villagers_call_one_iron_golem() {
    let server = server(3000);
    let mut alice = join(&server);
    let villagers: Vec<i32> = (0..3).map(|i| spawn(&server, "minecraft:villager", 3.5 + i as f64, 3.5)).collect();
    let slept = run(&server, |s| s.worlds[0].age);
    for &v in &villagers {
        with_merchant(&server, v, move |m| m.life.last_slept = Some(slept));
    }
    let zombie = spawn(&server, "minecraft:zombie", 4.5, 8.5);
    run(&server, move |s| {
        let e = s.worlds[0].entities.get_mut(&zombie).unwrap();
        e.flags.no_ai = true;
        e.flags.invulnerable = true;
    });
    // Keep them where the zombie frightens them.
    wait_until("an iron golem", &mut alice, Duration::from_secs(60), || {
        run(&server, {
            let villagers = villagers.clone();
            move |s| {
                for (i, v) in villagers.iter().enumerate() {
                    if let Some(e) = s.worlds[0].entities.get_mut(v) {
                        e.pos = Vec3::new(3.5 + i as f64, -60.0, 3.5);
                    }
                }
            }
        });
        !of_type(&server, "minecraft:iron_golem").is_empty()
    });
    pause(&mut alice, Duration::from_secs(8));
    assert_eq!(of_type(&server, "minecraft:iron_golem").len(), 1);
    server.stop();
}

#[test]
fn a_hundred_villagers_are_cheap() {
    let server = server(13000);
    let mut alice = join(&server);
    for x in 0..10 {
        for z in 0..5 {
            place_bed(&server, x * 2 - 8, z * 3 + 2);
        }
    }
    for i in 0..100 {
        spawn(&server, "minecraft:villager", (i % 10) as f64 - 4.5, (i / 10) as f64 - 4.5);
    }
    pause(&mut alice, Duration::from_secs(10));
    let started = run(&server, |s| s.tick);
    let clock = Instant::now();
    pause(&mut alice, Duration::from_secs(5));
    let ticks = run(&server, |s| s.tick) - started;
    let rate = ticks as f64 / clock.elapsed().as_secs_f64();
    println!("{rate:.1} ticks a second with a hundred villagers");
    assert!(rate > 15.0, "{rate}");
    server.stop();
}
