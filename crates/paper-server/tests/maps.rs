//! Maps: an empty map used becomes a map of the place, drawn from the world while held and
//! sent in patches with the player's marker; banners and item frames are marked; the
//! cartography table and crafting widen, lock and copy maps; and maps are kept in
//! vanilla's files.

mod common;

use common::*;
use paper_data::{blocks, items};
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::play;
use paper_protocol::text::Component;
use paper_protocol::types::{HashedSlot, Slot};
use paper_server::config::GameMode;
use paper_server::server::containers::MenuKind;
use paper_server::server::maps::{map_id, set_map_id};
use paper_server::RunningServer;
use std::time::{Duration, Instant};

fn item(name: &str) -> i32 {
    items::id(name).unwrap() as i32
}

fn decoration(name: &str) -> i32 {
    paper_data::registries::id("minecraft:map_decoration_type", name).unwrap() as i32
}

fn color(name: &str, brightness: u8) -> u8 {
    (paper_data::map_colors::of_state(blocks::default_state(name).unwrap()) << 2) | brightness
}

/// A map as a client knows it, from the packets it got.
struct Seen {
    id: i32,
    colors: Vec<u8>,
    scale: i8,
    locked: bool,
    decorations: Vec<play::MapDecoration>,
    packets: usize,
}

impl Seen {
    fn new(id: i32) -> Seen {
        Seen { id, colors: vec![0; 128 * 128], scale: -1, locked: false, decorations: Vec::new(), packets: 0 }
    }

    fn take(&mut self, packet: play::MapItemData) {
        if packet.map_id != self.id {
            return;
        }
        self.packets += 1;
        (self.scale, self.locked) = (packet.scale, packet.locked);
        if let Some(d) = packet.decorations {
            self.decorations = d;
        }
        if let Some(p) = packet.patch {
            for y in 0..p.height as usize {
                let row = (p.y as usize + y) * 128 + p.x as usize;
                self.colors[row..row + p.width as usize].copy_from_slice(&p.colors[y * p.width as usize..][..p.width as usize]);
            }
        }
    }

    fn at(&self, x: usize, y: usize) -> u8 {
        self.colors[y * 128 + x]
    }

    fn marker(&self, kind: &str) -> Option<&play::MapDecoration> {
        self.decorations.iter().find(|d| d.kind == decoration(kind))
    }

    /// Reads packets until what is awaited is seen.
    fn wait(&mut self, client: &mut Client, what: &str, done: impl Fn(&Seen) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what} ({} packets, markers {:?})", self.packets, self.decorations);
            if let Some(p) = client.try_expect::<play::MapItemData>(Duration::from_millis(100)) {
                self.take(p);
            }
        }
    }
}

fn set(server: &RunningServer, x: i32, y: i32, z: i32, state: &str) {
    let state = blocks::parse_state(state).unwrap();
    server.handle.run(move |s| assert!(s.set_block_with_flags(0, BlockPos::new(x, y, z), state, paper_server::world::block_updates::flags::CLIENTS | paper_server::world::block_updates::flags::KNOWN_SHAPE | paper_server::world::block_updates::flags::SKIP_ON_PLACE))).unwrap();
}

fn held(server: &RunningServer, id: i32) -> Slot {
    server.handle.run(move |s| s.players[&id].inventory[36].clone()).unwrap()
}

fn put(server: &RunningServer, id: i32, slot: usize, stack: Slot) {
    server.handle.run(move |s| s.set_inventory_slot(id, slot, stack)).unwrap();
}

fn click(window_id: i32, slot: i16, button: i8, mode: i32) -> play::ContainerClick {
    play::ContainerClick { window_id, state_id: 0, slot, button, mode, changed_slots: Vec::new(), carried: HashedSlot(None) }
}

fn send_click(server: &RunningServer, client: &mut Client, packet: &play::ContainerClick) {
    client.send(packet);
    client.drain(Duration::from_millis(150));
    server.handle.run(|_| ()).unwrap();
}

fn use_item(client: &mut Client) {
    client.send(&play::UseItem { hand: VarInt(0), sequence: VarInt(1), yaw: 0.0, pitch: 0.0 });
}

fn use_on(pos: BlockPos, face: i32) -> play::UseItemOn {
    play::UseItemOn { hand: VarInt(0), pos, face: VarInt(face), cursor_x: 0.5, cursor_y: 0.5, cursor_z: 0.5, inside_block: false, world_border_hit: false, sequence: VarInt(2) }
}

/// Alice in survival on flat ground, holding a map made from an empty one.
fn with_map(server: &RunningServer) -> (Client, i32, Seen, BlockPos) {
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    let id = alice.entity_id;
    put(server, id, 36, Slot::of(item("minecraft:map"), 2));
    alice.drain(Duration::from_millis(300));
    use_item(&mut alice);
    let deadline = Instant::now() + TIMEOUT;
    let new = loop {
        let found = server.handle.run(move |s| s.players[&id].inventory.iter().find(|i| i.0.as_ref().is_some_and(|i| i.item == item("minecraft:filled_map"))).cloned()).unwrap();
        if let Some(found) = found {
            break found;
        }
        assert!(Instant::now() < deadline, "no filled map");
        alice.drain(Duration::from_millis(50));
    };
    assert_eq!(held(server, id), Slot::of(item("minecraft:map"), 1), "one empty map used up");
    let map = map_id(new.0.as_ref().unwrap()).expect("a map number");
    // Into the hand.
    server
        .handle
        .run(move |s| {
            let from = s.players[&id].inventory.iter().position(|i| *i == new).unwrap();
            s.set_inventory_slot(id, from, Slot::EMPTY);
            s.set_inventory_slot(id, 36, new);
        })
        .unwrap();
    let at = server.handle.run(move |s| { let l = s.players[&id].loc; BlockPos::new(l.x.floor() as i32, l.y.floor() as i32, l.z.floor() as i32) }).unwrap();
    (alice, id, Seen::new(map), at)
}

#[test]
fn held_maps_are_drawn_and_marked() {
    let server = start_server(|c| c.properties.gamemode = GameMode::Survival);
    let (mut alice, id, mut seen, at) = with_map(&server);
    let (center_x, center_z) = server.handle.run(move |s| s.maps.peek(seen_id(s, id)).map(|m| (m.center_x, m.center_z)).unwrap()).unwrap();
    let pixel = move |x: i32, z: i32| ((x - center_x + 64) as usize, (z - center_z + 64) as usize);
    let ground = at.y - 1;
    // A pool one block deep and a wall two blocks high, a little to the east.
    for dz in 0..3 {
        set(&server, at.x + 10, ground, at.z + dz, "water");
        set(&server, at.x + 14, ground + 1, at.z + dz, "stone");
        set(&server, at.x + 14, ground + 2, at.z + dz, "stone");
    }
    let (px, pz) = pixel(at.x + 10, at.z + 1);
    let water = color("minecraft:water", 2);
    seen.wait(&mut alice, "the pool", |s| s.at(px, pz) == water);
    let (gx, gz) = pixel(at.x + 6, at.z + 1);
    assert_eq!(seen.at(gx, gz), color("minecraft:grass_block", 1), "flat grass");
    let (wx, wz) = pixel(at.x + 14, at.z + 1);
    seen.wait(&mut alice, "the wall", |s| s.at(wx, wz) >> 2 == color("minecraft:stone", 0) >> 2);
    // North of higher ground is bright, south of it dark.
    let (_, first) = pixel(0, at.z);
    let (_, after) = pixel(0, at.z + 3);
    assert_eq!(seen.at(wx, first), color("minecraft:stone", 2));
    assert_eq!(seen.at(wx, after), color("minecraft:grass_block", 0));
    assert_eq!((seen.scale, seen.locked), (0, false));
    let me = seen.marker("minecraft:player").expect("the player's marker");
    assert_eq!((me.x as i32, me.y as i32), ((at.x - center_x) * 2 + 1, (at.z - center_z) * 2 + 1));

    // A banner used with the map is marked on it, and the mark goes with the banner.
    set(&server, at.x + 2, ground + 1, at.z, "red_banner");
    alice.send(&use_on(BlockPos::new(at.x + 2, ground + 1, at.z), 1));
    seen.wait(&mut alice, "the banner's marker", |s| s.marker("minecraft:banner_red").is_some());
    set(&server, at.x + 2, ground + 1, at.z, "air");
    seen.wait(&mut alice, "the banner's marker gone", |s| s.marker("minecraft:banner_red").is_none());

    // Under a roof (the Nether) only noise shows: dirt and stone.
    let number = seen.id;
    let drawn = server
        .handle
        .run(move |s| {
            let p = &s.players[&id];
            let map = s.maps.peek(number).unwrap();
            paper_server::server::maps::render::draw(&s.worlds[0], map, p.loc.x, p.loc.z, 1, true).pixels
        })
        .unwrap();
    let noise: std::collections::BTreeSet<u8> = drawn.iter().map(|(_, _, c)| c >> 2).collect();
    assert_eq!(noise.into_iter().collect::<Vec<_>>(), vec![10, 11]);

    // A carried pumpkin does not hide the wearer from their own map.
    put(&server, id, 5, Slot::of(item("minecraft:carved_pumpkin"), 1));
    alice.drain(Duration::from_millis(300));
    alice.clear_backlog();
    assert!(seen.marker("minecraft:player").is_some());
}

fn seen_id(server: &paper_server::server::Server, player: i32) -> i32 {
    map_id(server.players[&player].inventory[36].0.as_ref().unwrap()).unwrap()
}

#[test]
fn maps_in_item_frames_are_sent_with_the_frames_marker() {
    let server = start_server(|c| c.properties.gamemode = GameMode::Survival);
    let (mut alice, id, mut seen, at) = with_map(&server);
    seen.wait(&mut alice, "the map", |s| s.packets > 0);
    let map = held(&server, id);
    // Hung on a block two south of the player, the map in it.
    set(&server, at.x, at.y, at.z + 2, "stone");
    put(&server, id, 36, Slot::of(item("minecraft:item_frame"), 1));
    put(&server, id, 9, map);
    alice.send(&use_on(BlockPos::new(at.x, at.y, at.z + 2), 2));
    let deadline = Instant::now() + TIMEOUT;
    let frame = loop {
        let frame = server.handle.run(|s| s.worlds[0].entities.values().find(|e| e.info.name == "minecraft:item_frame").map(|e| e.id)).unwrap();
        if let Some(frame) = frame {
            break frame;
        }
        assert!(Instant::now() < deadline);
        alice.drain(Duration::from_millis(50));
    };
    server
        .handle
        .run(move |s| {
            let map = s.players[&id].inventory[9].clone();
            s.set_frame_item(0, frame, map, false);
            s.set_inventory_slot(id, 9, Slot::EMPTY);
        })
        .unwrap();
    // Nobody holds it now: the markers are the frame's alone.
    seen.wait(&mut alice, "the frame's marker", |s| s.marker("minecraft:frame").is_some() && s.marker("minecraft:player").is_none());
    let number = seen.id;
    server.handle.run(move |s| s.break_hanging(0, frame, None)).unwrap();
    let marked = server.handle.run(move |s| { let m = s.maps.peek(number).unwrap(); (m.frames.len(), m.decorations.len()) }).unwrap();
    assert_eq!(marked, (0, 0), "the marker left with the frame");
}

fn open(server: &RunningServer, client: &mut Client, id: i32, kind: MenuKind, menu: &'static str) -> i32 {
    server.handle.run(move |s| assert!(s.open_menu(id, kind, menu, Component::text("table")))).unwrap();
    let screen: play::OpenScreen = client.expect();
    client.drain(Duration::from_millis(100));
    client.clear_backlog();
    screen.window_id.0
}

#[test]
fn the_cartography_table_and_crafting_widen_lock_and_copy_maps() {
    let server = start_server(|c| c.properties.gamemode = GameMode::Survival);
    let (mut alice, id, mut seen, at) = with_map(&server);
    seen.wait(&mut alice, "the map drawn", |s| s.colors.iter().any(|c| *c != 0));
    let original = held(&server, id);
    let first = seen.id;
    let pos = BlockPos::new(at.x, at.y, at.z);
    put(&server, id, 36, Slot::EMPTY);
    put(&server, id, 9, Slot::EMPTY);
    let data = |number: i32| server.handle.run(move |s| s.maps.peek(number).map(|m| (m.scale, m.locked, m.colors.iter().filter(|c| **c != 0).count()))).unwrap();
    // What the table makes of the map with each thing, shift-clicked in from the hotbar.
    let make = |alice: &mut Client, with: &str| {
        let window = open(&server, alice, id, MenuKind::Cartography { world: 0, pos }, "minecraft:cartography_table");
        put(&server, id, 36, original.clone());
        put(&server, id, 37, Slot::of(item(with), 1));
        // Hotbar slots 0 and 1 of the window.
        send_click(&server, alice, &click(window, 30, 0, 1));
        send_click(&server, alice, &click(window, 31, 0, 1));
        send_click(&server, alice, &click(window, 2, 0, 0));
        let carried = server.handle.run(move |s| std::mem::replace(&mut s.players.get_mut(&id).unwrap().carried, Slot::EMPTY)).unwrap();
        server.handle.run(move |s| s.close_menu(id, true)).unwrap();
        carried.0.unwrap_or_else(|| panic!("nothing made with {with}"))
    };
    let wider = make(&mut alice, "minecraft:paper");
    let wider_id = map_id(&wider).unwrap();
    assert_ne!(wider_id, first);
    assert_eq!(data(wider_id).map(|(scale, locked, _)| (scale, locked)), Some((1, false)));
    let locked = make(&mut alice, "minecraft:glass_pane");
    let locked_id = map_id(&locked).unwrap();
    assert!(locked_id != first && locked_id != wider_id);
    let (before, after) = (data(first).unwrap(), data(locked_id).unwrap());
    assert_eq!((after.0, after.1), (0, true));
    assert!(after.2 > 0 && before.2 > 0, "the picture is copied");
    let copies = make(&mut alice, "minecraft:map");
    assert_eq!((copies.count, map_id(&copies)), (2, Some(first)));

    // Crafting: eight paper widen, empty maps copy.
    server.handle.run(move |s| {
        for slot in 9..45 {
            s.set_inventory_slot(id, slot, Slot::EMPTY);
        }
    }).unwrap();
    let window = open(&server, &mut alice, id, MenuKind::CraftingTable, "minecraft:crafting");
    let grid = |server: &RunningServer, stacks: Vec<Slot>| {
        server.handle.run(move |s| s.players.get_mut(&id).unwrap().open_menu.as_mut().unwrap().craft_grid = [vec![Slot::EMPTY], stacks].concat()).unwrap();
    };
    let take = |alice: &mut Client| {
        send_click(&server, alice, &click(window, 0, 0, 0));
        server.handle.run(move |s| std::mem::replace(&mut s.players.get_mut(&id).unwrap().carried, Slot::EMPTY)).unwrap().0
    };
    let mut stacks = vec![Slot::of(item("minecraft:paper"), 1); 9];
    stacks[4] = original.clone();
    grid(&server, stacks);
    let widened = take(&mut alice).expect("a wider map");
    assert_eq!(data(map_id(&widened).unwrap()).unwrap().0, 1);
    let mut stacks = vec![Slot::EMPTY; 9];
    stacks[0] = original.clone();
    stacks[1] = Slot::of(item("minecraft:map"), 1);
    stacks[5] = Slot::of(item("minecraft:map"), 1);
    grid(&server, stacks);
    let cloned = take(&mut alice).expect("copies");
    assert_eq!((cloned.count, map_id(&cloned)), (3, Some(first)));
    // A map as wide as they get is not widened.
    let widest = server.handle.run(move |s| s.create_map(0, 0, 0, 4, true, false)).unwrap();
    let mut stacks = vec![Slot::of(item("minecraft:paper"), 1); 9];
    let mut map = original.0.clone().unwrap();
    set_map_id(&mut map, widest);
    stacks[4] = Slot(Some(map));
    grid(&server, stacks);
    assert!(take(&mut alice).is_none());
}

#[test]
fn maps_are_kept_in_vanillas_files() {
    let root = std::env::temp_dir().join(format!("paper-rs-maps-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let maps = root.join("world").join("data").join("minecraft").join("maps");
    std::fs::create_dir_all(&maps).unwrap();
    // A map and a counter as vanilla writes them.
    let colors: Vec<u8> = (0..128 * 128).map(|i| (i % 7) as u8 + 4).collect();
    let data = Compound::new()
        .with("dimension", Tag::String("minecraft:overworld".into()))
        .with("xCenter", Tag::Int(640))
        .with("zCenter", Tag::Int(-640))
        .with("scale", Tag::Byte(2))
        .with("colors", Tag::ByteArray(colors.clone()))
        .with("locked", Tag::Byte(1))
        .with("banners", Tag::List(vec![Tag::Compound(Compound::new().with("pos", Tag::IntArray(vec![640, 70, -640])).with("color", Tag::String("lime".into())).with("name", Tag::String("Camp".into())))]))
        .with("another:thing", Tag::Int(3));
    let file = |data: Compound| paper_server::world::storage::gzip_nbt(&Compound::new().with("DataVersion", Tag::Int(paper_server::world::storage::data_version())).with("data", Tag::Compound(data))).unwrap();
    std::fs::write(maps.join("12.dat"), file(data)).unwrap();
    std::fs::write(maps.join("last_id.dat"), file(Compound::new().with("map", Tag::Int(12)))).unwrap();

    let start = || {
        let root = root.clone();
        start_server(move |c| {
            c.root = root;
            c.properties.gamemode = GameMode::Survival;
        })
    };
    let server = start();
    let (mut alice, id, mut made, _) = with_map(&server);
    assert_eq!(made.id, 13, "the counter goes on");
    made.wait(&mut alice, "the new map", |s| s.colors.iter().any(|c| *c != 0));
    // The old map in hand: its picture and its banner as saved.
    let mut old = held(&server, id).0.unwrap();
    set_map_id(&mut old, 12);
    put(&server, id, 36, Slot(Some(old)));
    let mut seen = Seen::new(12);
    seen.wait(&mut alice, "the old map", |s| s.packets > 0 && s.marker("minecraft:banner_lime").is_some());
    assert_eq!(seen.colors, colors);
    assert!(seen.locked);
    assert_eq!(seen.marker("minecraft:banner_lime").unwrap().name, Some(Tag::String("Camp".into())));
    server.handle.run(|s| assert!(s.save_all(true))).unwrap();
    server.stop();

    let read = |id: i32| paper_server::world::storage::read_gzip_nbt(&maps.join(format!("{id}.dat"))).unwrap().unwrap().compound("data").unwrap().clone();
    let kept = read(12);
    assert_eq!(kept.i32("another:thing"), Some(3));
    assert_eq!(kept.byte_array("colors"), Some(colors.as_slice()));
    assert_eq!(kept.list("banners").map(<[_]>::len), Some(1));
    assert!(read(13).byte_array("colors").unwrap().iter().any(|c| *c != 0));
    let last = paper_server::world::storage::read_gzip_nbt(&maps.join("last_id.dat")).unwrap().unwrap();
    assert_eq!(last.compound("data").unwrap().i32("map"), Some(13));

    // The player comes back holding it.
    let server = start();
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    assert_eq!(map_id(held(&server, alice.entity_id).0.as_ref().unwrap()), Some(12));
    let mut seen = Seen::new(12);
    seen.wait(&mut alice, "the map again", |s| s.colors == colors);
    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}

/// A vanilla world, for explorer maps: structures are found through its generator.
fn vanilla_world(view_distance: i32) -> Option<RunningServer> {
    std::env::var_os("PAPER_RS_VANILLA_JAR")?;
    let server = start_server(|c| {
        c.properties.gamemode = GameMode::Survival;
        c.properties.level_seed = "7".into();
        c.properties.view_distance = view_distance;
        c.paper.world.generator = "vanilla".into();
        c.properties.max_players = 40;
    });
    server
        .handle
        .run(|s| s.set_game_rule(0, "spawn_mobs", paper_data::game_rules::Value::Bool(false)))
        .unwrap();
    Some(server)
}

#[test]
fn treasure_maps_and_cartographers_point_at_structures() {
    let Some(server) = vanilla_world(3) else { return };
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    let id = alice.entity_id;
    server.handle.run(move |s| s.players.get_mut(&id).unwrap().game_mode = GameMode::Creative).unwrap();
    alice.find(TIMEOUT, |_: &play::LevelChunkWithLight| true).expect("a chunk");
    let at = server.handle.run(move |s| { let l = s.players[&id].loc; BlockPos::new(l.x.floor() as i32, l.y.floor() as i32, l.z.floor() as i32) }).unwrap();

    // A shipwreck's map chest: its map is of buried treasure.
    let chest = BlockPos::new(at.x + 1, at.y, at.z);
    set(&server, chest.x, chest.y, chest.z, "chest");
    server
        .handle
        .run(move |s| {
            let chunk = paper_server::world::chunk::ChunkPos::of_block(chest.x, chest.z);
            let c = s.worlds[0].chunks.get_mut(&chunk).unwrap();
            let nbt = c.block_entities.get_mut(&(chest.y, (chest.z & 15) as u8, (chest.x & 15) as u8)).unwrap();
            nbt.insert("LootTable", Tag::String("minecraft:chests/shipwreck_map".into()));
        })
        .unwrap();
    // The first click starts the search; the chest opens once it is done.
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        alice.send(&use_on(chest, 1));
        if alice.try_expect::<play::OpenScreen>(Duration::from_millis(200)).is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "the chest never opened");
    }
    let mut treasure = server
        .handle
        .run(move |s| {
            let items = s.players[&id].open_menu.as_ref().map(|_| ()).and_then(|()| {
                let c = s.block_entity_data(0, chest)?;
                Some(c.list("Items")?.iter().filter_map(|t| t.as_compound().cloned()).collect::<Vec<_>>())
            })?;
            items.iter().find(|i| i.string("id") == Some("minecraft:buried_treasure_map")).cloned()
        })
        .unwrap()
        .expect("a buried treasure map");
    // As it is written to files.
    paper_server::plugins::item_format::add_vanilla_components(&mut treasure);
    let components = treasure.compound("components").unwrap();
    let map = components.i32("minecraft:map_id").unwrap();
    assert!(map >= 0);
    let target = components.compound("minecraft:map_decorations").unwrap().compound("+").unwrap().clone();
    assert_eq!(target.string("type"), Some("minecraft:red_x"));
    let (scale, unlimited, outline) = server.handle.run(move |s| { let m = s.maps.peek(map).unwrap(); (m.scale, m.unlimited_tracking, m.colors.iter().filter(|c| **c != 0).count()) }).unwrap();
    assert_eq!((scale, unlimited), (1, true));
    assert!(outline > 0, "coasts are drawn");

    // A cartographer of level 2 levels up: its level 3 offers a monument or trial chambers map.
    let villager = server
        .handle
        .run(move |s| {
            let pos = paper_server::world::entity::Vec3::new(at.x as f64 - 1.5, at.y as f64, at.z as f64 + 0.5);
            let v = s.spawn_mob(0, "minecraft:villager", pos, paper_server::server::mobs::SpawnReason::Command).unwrap();
            let m = s.worlds[0].entities.get_mut(&v).unwrap().mob_mut().unwrap().merchant.as_deref_mut().unwrap();
            m.profession = "minecraft:cartographer".into();
            m.level = 2;
            m.offers = Some(Vec::new());
            (m.level_up_pending, m.level_up_timer) = (true, 1);
            v
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    let offer = loop {
        let offers = server.handle.run(move |s| s.worlds[0].entities[&villager].mob().unwrap().merchant.as_deref().map(|m| (m.level, m.offers.clone().unwrap_or_default())).unwrap()).unwrap();
        if offers.0 == 3 {
            break offers.1.into_iter().find(|o| map_id(&o.result).is_some()).expect("an explorer map among the offers");
        }
        assert!(Instant::now() < deadline, "no level up");
        alice.drain(Duration::from_millis(100));
        alice.clear_backlog();
    };
    let number = map_id(&offer.result).unwrap();
    assert!(number > map, "a map of its own");
    server.handle.run(move |s| assert!(s.maps.peek(number).is_some())).unwrap();
}

/// What maps cost a tick with thirty players holding one each, and all holding the same.
/// `cargo test --release -p paper-server --test maps -- --ignored --nocapture`.
#[test]
#[ignore]
fn thirty_players_with_maps() {
    let Some(server) = vanilla_world(10) else { return };
    let mut clients: Vec<Client> = (0..30).map(|i| {
        let mut c = Client::join(server.port(), &format!("p{i}"));
        c.expect::<play::PlayerPosition>();
        c
    }).collect();
    let ids: Vec<i32> = clients.iter().map(|c| c.entity_id).collect();
    let mut pump = |clients: &mut Vec<Client>, time: Duration| {
        let until = Instant::now() + time;
        while Instant::now() < until {
            for c in clients.iter_mut() {
                c.drain(Duration::from_millis(1));
                c.clear_backlog();
            }
        }
    };
    // Spread over a square, all inside the loaded spawn area and a little beyond.
    let spread = ids.clone();
    server.handle.run(move |s| {
        for id in &spread {
            let p = s.players.get_mut(id).unwrap();
            p.game_mode = GameMode::Creative;
            p.allow_flight = true;
            p.flying = true;
        }
    }).unwrap();
    pump(&mut clients, Duration::from_secs(20));
    let measure = |server: &RunningServer, clients: &mut Vec<Client>, pump: &mut dyn FnMut(&mut Vec<Client>, Duration), what: &str| {
        pump(clients, Duration::from_secs(3));
        server.handle.run(|s| { s.take_profile(); }).unwrap();
        pump(clients, Duration::from_secs(20));
        let (ticks, maps, total) = server.handle.run(|s| {
            let p = s.take_profile();
            let per = p.per_tick();
            (p.ticks, per.iter().find(|(n, _)| *n == "maps").map_or(0.0, |x| x.1), per.iter().filter(|(n, _)| !n.contains('/')).map(|x| x.1).sum::<f64>())
        }).unwrap();
        eprintln!("{what}: maps {maps:.3} ms a tick over {ticks} ticks (whole tick {total:.3} ms)");
    };
    measure(&server, &mut clients, &mut pump, "no maps");
    for scale in [0u8, 4] {
        let holders = ids.clone();
        server.handle.run(move |s| {
            for id in holders {
                let p = &s.players[&id];
                let (x, z) = (p.loc.x as i32, p.loc.z as i32);
                let number = s.create_map(0, x, z, scale, true, false);
                let mut stack = paper_protocol::types::ItemStack::new(item("minecraft:filled_map"), 1);
                set_map_id(&mut stack, number);
                s.set_inventory_slot(id, 36, Slot(Some(stack)));
            }
        }).unwrap();
        measure(&server, &mut clients, &mut pump, &format!("30 maps of scale {scale}"));
    }
    let holders = ids.clone();
    server.handle.run(move |s| {
        let number = s.create_map(0, 0, 0, 0, true, false);
        for id in holders {
            let mut stack = paper_protocol::types::ItemStack::new(item("minecraft:filled_map"), 1);
            set_map_id(&mut stack, number);
            s.set_inventory_slot(id, 36, Slot(Some(stack)));
        }
    }).unwrap();
    measure(&server, &mut clients, &mut pump, "one map held by all 30");
}
