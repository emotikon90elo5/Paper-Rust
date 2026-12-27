//! Blocks players use (note blocks, bells, cakes, candles, flower pots, cauldrons), wind
//! charges thrown by players and what bursts work, and what is counted of it.

mod common;

use common::*;
use paper_data::{blocks, items};
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::play;
use paper_protocol::types::Slot;
use paper_server::config::GameMode;
use paper_server::server::Server;
use std::time::{Duration, Instant};

const CUSTOM: &str = "minecraft:custom";
const QUIET: Duration = Duration::from_millis(300);

struct Game {
    server: paper_server::RunningServer,
    alice: Client,
    id: i32,
    sequence: i32,
}

fn item(name: &str) -> i32 {
    items::id(name).unwrap() as i32
}

impl Game {
    fn start() -> Game {
        let server = start_server(|c| c.properties.gamemode = GameMode::Survival);
        server.handle.console_command("gamerule spawn_monsters false");
        Game::join(server)
    }

    fn join(server: paper_server::RunningServer) -> Game {
        let mut alice = Client::join(server.port(), "Alice");
        alice.expect::<play::PlayerPosition>();
        alice.find(TIMEOUT, |c: &play::LevelChunkWithLight| c.x == 0 && c.z == 0).expect("spawn chunk");
        alice.drain(QUIET);
        let id = alice.entity_id;
        let mut game = Game { server, alice, id, sequence: 0 };
        game.stand(8.5, -60.0, 8.5);
        game
    }

    /// Puts Alice there, on the ground.
    fn stand(&mut self, x: f64, y: f64, z: f64) {
        let id = self.id;
        self.run(move |s| s.teleport(id, paper_server::server::player::Location { x, y, z, yaw: 0.0, pitch: 0.0 }));
        self.alice.find(TIMEOUT, |p: &play::PlayerPosition| p.y == y && p.x == x).expect("teleported");
        self.alice.move_to(x, y, z);
        self.alice.drain(QUIET);
        self.alice.clear_backlog();
    }

    fn run<T: Send + 'static>(&self, f: impl FnOnce(&mut Server) -> T + Send + 'static) -> T {
        self.server.handle.run(f).unwrap()
    }

    /// Waits for `f`, reading what the server sends meanwhile.
    fn until(&mut self, what: &str, f: impl Fn(&Server, i32) -> bool + Send + Clone + 'static) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let (check, id) = (f.clone(), self.id);
            if self.run(move |s| check(s, id)) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.alice.drain(Duration::from_millis(50));
        }
    }

    fn set(&mut self, pos: BlockPos, state: &str) {
        let state = blocks::parse_state(state).unwrap_or_else(|| panic!("no state {state}"));
        self.run(move |s| s.set_block_and_update(0, pos, state));
    }

    fn block(&self, pos: BlockPos) -> String {
        self.run(move |s| blocks::state_to_string(s.worlds[0].block_at(pos.x, pos.y, pos.z).unwrap()))
    }

    fn wait_block(&mut self, pos: BlockPos, wanted: &'static str) {
        self.until(wanted, move |s, _| blocks::state_to_string(s.worlds[0].block_at(pos.x, pos.y, pos.z).unwrap()).contains(wanted));
    }

    fn hold(&mut self, name: &str, count: i32) {
        let id = self.id;
        let slot = if name.is_empty() { Slot::EMPTY } else { Slot::of(item(name), count) };
        self.run(move |s| {
            let held = 36 + s.players[&id].held_slot as usize;
            s.set_inventory_slot(id, held, slot);
        });
    }

    fn held(&self) -> String {
        let id = self.id;
        self.run(move |s| s.players[&id].held_item().0.as_ref().map_or(String::new(), |i| items::get(i.item as u32).unwrap().name.to_owned()))
    }

    fn stat(&self, kind: &'static str, key: &'static str) -> i32 {
        let id = self.id;
        self.run(move |s| s.players[&id].stats.get(kind, key))
    }

    /// Right-clicks a block on a face, at a height on it.
    fn use_on(&mut self, pos: BlockPos, face: i32, y: f32) {
        self.sequence += 1;
        self.alice.send(&play::UseItemOn { hand: VarInt(0), pos, face: VarInt(face), cursor_x: 0.5, cursor_y: y, cursor_z: 0.5, inside_block: false, world_border_hit: false, sequence: VarInt(self.sequence) });
        let sequence = self.sequence;
        self.alice.find(TIMEOUT, |a: &play::BlockChangedAck| a.sequence.0 == sequence).expect("the click is answered");
    }

    fn click(&mut self, pos: BlockPos) {
        self.use_on(pos, 1, 1.0);
    }

    fn use_item(&mut self, yaw: f32, pitch: f32) {
        self.sequence += 1;
        self.alice.send(&play::UseItem { hand: VarInt(0), sequence: VarInt(self.sequence), yaw, pitch });
    }

    fn sound(&mut self, name: &str) {
        let id = paper_data::registries::id("minecraft:sound_event", name).unwrap_or_else(|| panic!("no sound {name}")) as i32;
        self.alice.find(TIMEOUT, |p: &play::Sound| matches!(p.sound, play::SoundRef::Id(i) if i == id)).unwrap_or_else(|| panic!("no {name}"));
    }
}

const Y: i32 = -60;

fn at(x: i32, z: i32) -> BlockPos {
    BlockPos::new(x, Y, z)
}

#[test]
fn note_blocks_are_tuned_punched_and_powered() {
    let mut g = Game::start();
    let note = at(8, 10);
    g.set(note, "note_block");
    g.click(note);
    g.wait_block(note, "note=1,");
    g.sound("minecraft:block.note_block.harp");
    g.alice.find(TIMEOUT, |e: &play::BlockEvent| e.pos == note).expect("the note's particle");
    assert_eq!(g.stat(CUSTOM, "minecraft:tune_noteblock"), 1);

    g.alice.send(&play::PlayerAction { status: VarInt(play::player_action::START_DESTROY_BLOCK), pos: note, face: 1, sequence: VarInt(50) });
    g.sound("minecraft:block.note_block.harp");
    g.until("the punch counted", |s, id| s.players[&id].stats.get(CUSTOM, "minecraft:play_noteblock") == 1);
    assert!(g.block(note).contains("note=1,"), "a punch does not tune");

    // The block below gives the instrument, a head above another; redstone plays it.
    g.set(BlockPos::new(8, Y - 1, 10), "gold_block");
    g.wait_block(note, "instrument=bell");
    g.alice.clear_backlog();
    g.set(at(9, 10), "redstone_block");
    g.sound("minecraft:block.note_block.bell");
    g.set(at(9, 10), "air");
    g.set(BlockPos::new(8, Y + 1, 10), "zombie_head");
    g.wait_block(note, "instrument=zombie");
    g.set(at(9, 10), "redstone_block");
    g.sound("minecraft:block.note_block.imitate.zombie");
    // Every instrument a state can name has its sound.
    let note_block = blocks::default_state("minecraft:note_block").unwrap();
    for instrument in ["harp", "basedrum", "snare", "hat", "bass", "flute", "bell", "guitar", "chime", "xylophone", "iron_xylophone", "cow_bell", "didgeridoo", "bit", "banjo", "pling", "trumpet", "trumpet_exposed", "trumpet_oxidized", "trumpet_weathered", "zombie", "skeleton", "creeper", "dragon", "wither_skeleton", "piglin"] {
        assert!(blocks::with_property(note_block, "instrument", instrument).is_some(), "{instrument}");
        let (sound, _) = paper_server::world::block_updates::redstone::note_sound(instrument, 0).unwrap();
        assert!(paper_data::registries::id("minecraft:sound_event", &sound).is_some(), "{sound}");
    }
    g.server.stop();
}

#[test]
fn bells_ring_by_hand_arrow_and_redstone() {
    let mut g = Game::start();
    let bell = at(8, 10);
    g.set(bell, "bell[attachment=floor,facing=north]");
    let rang = |g: &mut Game, how: &str| {
        let event: play::BlockEvent = g.alice.find(TIMEOUT, |e: &play::BlockEvent| e.pos == bell && e.action == 1).unwrap_or_else(|| panic!("the bell does not swing: {how}"));
        g.sound("minecraft:block.bell.use");
        event.param
    };
    // From above, on the yoke and on the side the floor bell does not take: no ring.
    g.use_on(bell, 1, 1.0);
    g.use_on(bell, 2, 0.9);
    g.use_on(bell, 4, 0.5);
    assert_eq!(g.stat(CUSTOM, "minecraft:bell_ring"), 0);
    g.use_on(bell, 2, 0.5);
    assert_eq!(rang(&mut g, "by hand"), 2, "struck on its north side");
    assert_eq!(g.stat(CUSTOM, "minecraft:bell_ring"), 1);

    g.set(at(9, 10), "redstone_block");
    rang(&mut g, "redstone");
    g.wait_block(bell, "powered=true");
    assert_eq!(g.stat(CUSTOM, "minecraft:bell_ring"), 1, "redstone counts for no one");
    g.set(at(9, 10), "air");

    // Alice shoots it from the south with a snowball.
    g.stand(8.5, -60.0, 13.5);
    g.hold("minecraft:snowball", 1);
    g.alice.send(&play::MovePlayerRot { yaw: 180.0, pitch: 21.0, flags: play::move_flags::ON_GROUND });
    g.use_item(180.0, 21.0);
    rang(&mut g, "snowball");
    g.until("the hit counted", |s, id| s.players[&id].stats.get(CUSTOM, "minecraft:bell_ring") == 2);
    g.server.stop();
}

#[test]
fn cakes_candles_and_flower_pots() {
    let mut g = Game::start();
    let id = g.id;
    let cake = at(8, 10);
    g.set(cake, "cake");
    g.click(cake);
    assert!(g.block(cake).contains("bites=0"), "a full player does not eat");
    g.run(move |s| {
        let p = s.players.get_mut(&id).unwrap();
        (p.food, p.saturation) = (10, 0.0);
    });
    g.hold("minecraft:red_candle", 2);
    g.click(cake);
    g.wait_block(cake, "red_candle_cake[lit=false]");
    g.sound("minecraft:block.cake.add_candle");
    assert_eq!(g.stat("minecraft:used", "minecraft:red_candle"), 1);
    g.hold("minecraft:flint_and_steel", 1);
    g.click(cake);
    g.wait_block(cake, "lit=true");
    assert_eq!(g.stat("minecraft:used", "minecraft:flint_and_steel"), 1);
    // A hand on the candle puts it out; on the cake, a slice, and the candle drops.
    g.hold("", 0);
    g.use_on(cake, 2, 0.8);
    g.wait_block(cake, "lit=false");
    g.use_on(cake, 2, 0.2);
    g.wait_block(cake, "cake[bites=1]");
    let (food, saturation) = g.run(move |s| (s.players[&id].food, s.players[&id].saturation));
    assert_eq!(food, 12);
    assert!((saturation - 0.4).abs() < 1.0e-5, "{saturation}");
    assert_eq!(g.stat(CUSTOM, "minecraft:eat_cake_slice"), 1);
    g.until("the candle on the ground", |s, id| {
        let candle = item("minecraft:red_candle");
        let held = s.players[&id].inventory.iter().any(|i| i.0.as_ref().is_some_and(|i| i.item == candle && i.count == 2));
        held || s.worlds[0].entities.values().any(|e| matches!(&e.kind, paper_server::world::entity::EntityKind::Item { stack: i, .. } if i.0.as_ref().is_some_and(|i| i.item == candle)))
    });
    // The last slice takes the cake.
    g.set(cake, "cake[bites=6]");
    g.click(cake);
    g.wait_block(cake, "air");

    let pot = at(8, 7);
    g.set(pot, "flower_pot");
    g.hold("minecraft:flowering_azalea", 1);
    g.click(pot);
    g.wait_block(pot, "potted_flowering_azalea_bush");
    assert_eq!(g.held(), "");
    assert_eq!(g.stat(CUSTOM, "minecraft:pot_flower"), 1);
    g.hold("minecraft:poppy", 1);
    g.click(pot);
    assert!(g.block(pot).contains("azalea"), "a full pot takes nothing");
    assert_eq!(g.held(), "minecraft:poppy");
    g.hold("", 0);
    g.click(pot);
    g.wait_block(pot, "minecraft:flower_pot");
    assert_eq!(g.held(), "minecraft:flowering_azalea");
    g.server.stop();
}

#[test]
fn cauldrons_fill_empty_wash_douse_and_collect_rain() {
    let mut g = Game::start();
    let id = g.id;
    let pot = at(8, 10);
    g.set(pot, "cauldron");
    g.hold("minecraft:water_bucket", 1);
    g.click(pot);
    g.wait_block(pot, "water_cauldron[level=3]");
    g.sound("minecraft:item.bucket.empty");
    assert_eq!(g.held(), "minecraft:bucket");
    assert_eq!((g.stat(CUSTOM, "minecraft:fill_cauldron"), g.stat("minecraft:used", "minecraft:water_bucket")), (1, 1));
    g.click(pot);
    g.wait_block(pot, "minecraft:cauldron");
    assert_eq!(g.held(), "minecraft:water_bucket");
    g.click(pot);
    g.hold("minecraft:glass_bottle", 1);
    g.click(pot);
    g.wait_block(pot, "water_cauldron[level=2]");
    assert_eq!(g.held(), "minecraft:potion");
    g.click(pot);
    g.wait_block(pot, "water_cauldron[level=3]");
    assert_eq!(g.held(), "minecraft:glass_bottle");

    // Washing: a dyed helmet, and a coloured shulker box.
    g.run(move |s| {
        let mut helmet = paper_protocol::types::ItemStack::new(item("minecraft:leather_helmet"), 1);
        paper_server::server::enchanting::set_component(&mut helmet, "minecraft:dyed_color", 0x123456u32.to_be_bytes().to_vec());
        let held = 36 + s.players[&id].held_slot as usize;
        s.set_inventory_slot(id, held, Slot(Some(helmet)));
    });
    g.click(pot);
    g.wait_block(pot, "water_cauldron[level=2]");
    assert!(g.run(move |s| s.players[&id].held_item().0.as_ref().is_some_and(|i| i.added.is_empty())), "the dye is gone");
    assert_eq!(g.stat(CUSTOM, "minecraft:clean_armor"), 1);
    g.hold("minecraft:red_shulker_box", 1);
    g.click(pot);
    g.wait_block(pot, "water_cauldron[level=1]");
    assert_eq!(g.held(), "minecraft:shulker_box");
    assert_eq!(g.stat(CUSTOM, "minecraft:clean_shulker_box"), 1);

    // Lava, and the comparator reading it.
    g.hold("minecraft:lava_bucket", 1);
    g.click(pot);
    g.wait_block(pot, "lava_cauldron");

    // Standing in water puts a burning player out, and takes a level.
    g.set(pot, "water_cauldron[level=3]");
    g.stand(8.5, -59.7, 10.5);
    g.run(move |s| s.players.get_mut(&id).unwrap().fire_ticks = 100);
    g.alice.move_to(8.5, -59.69, 10.5);
    g.wait_block(pot, "water_cauldron[level=2]");
    assert_eq!(g.run(move |s| s.players[&id].fire_ticks), 0);
    g.stand(8.5, -60.0, 8.5);

    g.set(pot, "cauldron");
    g.server.handle.console_command("weather rain 100000");
    g.until("the rain", |s, _| s.worlds[0].weather.is_raining());
    // Its column is rained on again and again, one chance in twenty each time.
    g.run(move |s| (0..2000).for_each(|_| s.precipitation_at(0, pot.x, pot.z)));
    g.wait_block(pot, "water_cauldron[level=3]");
    g.server.stop();
}

#[test]
fn mobs_catch_fire_and_weapons_count_as_used_and_broken() {
    let mut g = Game::start();
    let id = g.id;
    g.set(at(8, 14), "fire");
    let pig = g.run(|s| s.spawn_mob(0, "minecraft:pig", paper_server::world::entity::Vec3::new(8.5, -60.0, 14.5), paper_server::server::mobs::SpawnReason::Command).unwrap());
    g.until("the pig to catch fire", move |s, _| s.worlds[0].entities.get(&pig).and_then(|e| e.mob()).is_none_or(|m| m.living.fire_ticks > 0));

    let cow = g.run(|s| s.spawn_mob(0, "minecraft:cow", paper_server::world::entity::Vec3::new(8.5, -60.0, 10.0), paper_server::server::mobs::SpawnReason::Command).unwrap());
    g.run(move |s| {
        let mut sword = paper_protocol::types::ItemStack::new(item("minecraft:wooden_sword"), 1);
        paper_server::server::enchanting::set_component(&mut sword, "minecraft:damage", vec![58]);
        let held = 36 + s.players[&id].held_slot as usize;
        s.set_inventory_slot(id, held, Slot(Some(sword)));
    });
    g.alice.send(&play::Attack { entity_id: VarInt(cow) });
    g.until("the sword to break", |s, id| s.players[&id].stats.get("minecraft:broken", "minecraft:wooden_sword") == 1);
    assert_eq!(g.stat("minecraft:used", "minecraft:wooden_sword"), 1);
    g.server.stop();
}

#[test]
fn a_thrown_wind_charge_works_blocks_and_lifts_without_fall_damage() {
    let mut g = Game::start();
    let id = g.id;
    g.set(at(8, 12), "oak_door[half=lower,facing=north]");
    g.set(BlockPos::new(8, Y + 1, 12), "oak_door[half=upper,facing=north]");
    g.set(at(9, 12), "oak_button[face=floor]");
    g.set(at(7, 12), "lever[face=floor]");
    g.set(at(7, 11), "candle[lit=true]");
    g.set(at(9, 10), "iron_trapdoor");
    // Thrown at the ground just before the door.
    g.stand(8.5, -60.0, 9.5);
    g.hold("minecraft:wind_charge", 3);
    g.use_item(0.0, 36.0);
    let cooldown: play::Cooldown = g.alice.find(TIMEOUT, |c: &play::Cooldown| c.group == "minecraft:wind_charge").expect("cooldown");
    assert_eq!(cooldown.duration.0, 10);
    g.wait_block(at(8, 12), "open=true");
    g.wait_block(at(9, 12), "powered=true");
    g.wait_block(at(7, 12), "powered=true");
    g.wait_block(at(7, 11), "lit=false");
    assert!(g.block(at(9, 10)).contains("open=false"), "iron stays shut");
    g.alice.find(TIMEOUT, |e: &play::Explode| e.radius == 1.2).expect("the burst");
    assert_eq!(g.stat("minecraft:used", "minecraft:wind_charge"), 1);

    // At her own feet: up she goes, and coming down does not hurt.
    g.stand(3.5, -60.0, 3.5);
    g.alice.clear_backlog();
    g.use_item(0.0, 90.0);
    let burst: play::Explode = g.alice.find(TIMEOUT, |e: &play::Explode| e.knockback.is_some()).expect("thrown up");
    assert!(burst.knockback.unwrap().1 > 0.3, "{:?}", burst.knockback);
    for y in [-58.0, -55.0, -52.0] {
        g.alice.send(&play::MovePlayerPos { x: 3.5, y, z: 3.5, flags: 0 });
    }
    for y in [-55.0, -58.0] {
        g.alice.send(&play::MovePlayerPos { x: 3.5, y, z: 3.5, flags: 0 });
    }
    g.alice.send(&play::MovePlayerPos { x: 3.5, y: -60.0, z: 3.5, flags: play::move_flags::ON_GROUND });
    g.until("the landing", |s, id| s.players[&id].loc.y == -60.0 && s.players[&id].on_ground);
    assert_eq!(g.run(move |s| s.players[&id].health), 20.0, "no damage from the lift");
    // The next fall hurts as ever.
    for y in [-57.0, -54.0, -57.0] {
        g.alice.send(&play::MovePlayerPos { x: 3.5, y, z: 3.5, flags: 0 });
    }
    g.alice.send(&play::MovePlayerPos { x: 3.5, y: -60.0, z: 3.5, flags: play::move_flags::ON_GROUND });
    g.until("fall damage", |s, id| s.players[&id].health < 20.0);
    g.server.stop();
}

#[test]
fn java_plugins_hear_and_decide_about_usable_blocks() {
    let Some(setup) = setup() else { return };
    let dir = std::env::temp_dir().join(format!("paper-rs-usables-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plugins_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    for jar in &setup.plugins {
        std::fs::copy(jar, plugins_dir.join(jar.file_name().unwrap())).unwrap();
    }
    let server = start_server_with_host(
        |c| {
            c.root = dir.clone();
            c.properties.gamemode = GameMode::Survival;
            c.paper.plugins.java = setup.java.clone();
            c.paper.plugins.host_dir = setup.host_dir.display().to_string();
            c.paper.plugins.plugins_dir = plugins_dir.display().to_string();
            c.paper.plugins.jvm_args = vec!["-Xmx512M".into()];
            c.paper.plugins.startup_timeout_seconds = 120;
        },
        paper_server::plugins::java_launcher(),
    );
    let mut g = Game::join(server);
    let heard = |g: &mut Game, wanted: &str| {
        let wanted = wanted.to_owned();
        g.alice.find(TIMEOUT, |c: &play::SystemChat| c.content.to_plain() == wanted).unwrap_or_else(|| panic!("no line {wanted:?}"));
    };

    let note = at(8, 10);
    g.set(BlockPos::new(8, Y - 1, 10), "emerald_block");
    g.set(note, "note_block[instrument=bit]");
    g.click(note);
    heard(&mut g, "usable: note BIT 1");
    g.sound("minecraft:block.note_block.banjo");

    let bell = at(8, 6);
    g.set(bell, "bell[attachment=floor,facing=north]");
    g.use_on(bell, 3, 0.5);
    heard(&mut g, "usable: bell SOUTH Alice");
    assert_eq!(g.stat(CUSTOM, "minecraft:bell_ring"), 0, "cancelled");
    g.use_on(bell, 2, 0.5);
    heard(&mut g, "usable: bell NORTH Alice");
    g.until("the ring counted", |s, id| s.players[&id].stats.get(CUSTOM, "minecraft:bell_ring") == 1);

    let cauldron = at(10, 8);
    g.set(cauldron, "cauldron");
    g.hold("minecraft:water_bucket", 1);
    g.click(cauldron);
    heard(&mut g, "usable: cauldron BUCKET_EMPTY 0 3");
    g.wait_block(cauldron, "water_cauldron[level=3]");
    g.hold("minecraft:glass_bottle", 1);
    g.click(cauldron);
    heard(&mut g, "usable: cauldron BOTTLE_FILL 3 2");
    assert!(g.block(cauldron).contains("level=3"), "cancelled");
    assert_eq!(g.held(), "minecraft:glass_bottle");

    let pot = at(6, 8);
    g.set(pot, "flower_pot");
    g.hold("minecraft:dandelion", 1);
    g.click(pot);
    heard(&mut g, "usable: pot DANDELION true");
    assert_eq!(g.block(pot), "minecraft:flower_pot", "cancelled");
    assert_eq!(g.held(), "minecraft:dandelion");
    g.server.stop();
}
