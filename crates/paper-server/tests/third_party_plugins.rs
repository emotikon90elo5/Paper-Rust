//! Popular plugins on the real plugin host: EssentialsX, WorldEdit and WorldGuard, which are
//! not part of this repository. Point `PAPER_RS_TEST_PLUGINS` at a folder holding their jars
//! (`EssentialsX-*.jar`, `worldedit-bukkit-*.jar` or `worldedit.jar`, `worldguard-*.jar`) to
//! run these tests;
//! without it, or without Java 25 and the built plugin host, they print why and pass.

mod common;

use common::*;
use paper_data::blocks;
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::play;
use paper_protocol::types::Slot;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

/// The plugin jars whose file names start with any of `prefixes`, if the folder is set.
fn jars(prefixes: &[&str]) -> Option<Vec<PathBuf>> {
    let Ok(dir) = std::env::var("PAPER_RS_TEST_PLUGINS") else {
        eprintln!("skipping: set PAPER_RS_TEST_PLUGINS to a folder with the plugin jars");
        return None;
    };
    let host = repo_root().join("plugin-host/host/target/paper-rs-plugin-host.jar");
    if !host.is_file() || !Path::new("/opt/jdk25/bin/java").is_file() && std::env::var("PAPER_RS_TEST_JAVA").is_err() {
        eprintln!("skipping: build the plugin host (mvn package in plugin-host/) and have Java 25");
        return None;
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.ends_with(".jar") && prefixes.iter().any(|p| name.starts_with(p)) {
            out.push(entry.path());
        }
    }
    if out.len() < prefixes.len() {
        eprintln!("skipping: not all of {prefixes:?} are in {dir}");
        return None;
    }
    Some(out)
}

/// The log of this test process (all its servers'), warnings and errors.
fn log_file() -> PathBuf {
    std::env::temp_dir().join(format!("paper-rs-third-party-logs-{}", std::process::id())).join("latest.log")
}

/// Lines logged so far about something the host does not have or a listener that failed.
fn plugin_failures() -> Vec<String> {
    let log = std::fs::read_to_string(log_file()).expect("the log");
    let bad = ["not supported by Paper-RS", "Could not pass event", "NoSuchMethodError", "NoClassDefFoundError", "Error occurred while"];
    log.lines().filter(|l| bad.iter().any(|b| l.contains(b))).map(str::to_owned).collect()
}

/// A server with the plugins in a folder of its own (`name`: tests run side by side).
fn start(name: &str, jars: &[PathBuf]) -> (paper_server::RunningServer, PathBuf) {
    // The first logger stays: one that writes a file the tests can read.
    let level = std::env::var("PAPER_TEST_LOG").ok().and_then(|l| l.parse().ok()).unwrap_or(log::LevelFilter::Warn);
    paper_server::logging::init(log_file().parent(), level);
    let dir = std::env::temp_dir().join(format!("paper-rs-third-party-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let plugins_dir = dir.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    for jar in jars {
        std::fs::copy(jar, plugins_dir.join(jar.file_name().unwrap())).unwrap();
    }
    let java = std::env::var("PAPER_RS_TEST_JAVA").unwrap_or_else(|_| "/opt/jdk25/bin/java".into());
    let host_dir = repo_root().join("plugin-host/host/target");
    let server = start_server_with_host(
        |c| {
            c.root = dir.clone();
            c.paper.plugins.java = java;
            c.paper.plugins.host_dir = host_dir.display().to_string();
            c.paper.plugins.plugins_dir = plugins_dir.display().to_string();
            c.paper.plugins.jvm_args = vec!["-Xmx1G".into()];
            c.paper.plugins.startup_timeout_seconds = 180;
        },
        paper_server::plugins::java_launcher(),
    );
    (server, dir)
}

/// Runs a command and returns what the player was told until the server went quiet.
fn run(client: &mut Client, command: &str) -> Vec<String> {
    client.clear_backlog();
    client.command(command);
    let mut out = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(1500);
    while Instant::now() < deadline {
        if let Some(chat) = client.try_expect::<play::SystemChat>(Duration::from_millis(100)) {
            out.push(chat.content.to_plain());
        }
    }
    out
}

fn block_name(server: &paper_server::RunningServer, x: i32, y: i32, z: i32) -> &'static str {
    server.handle.run(move |s| blocks::block_of_state(s.worlds[0].block_at(x, y, z).unwrap()).name).unwrap()
}

#[test]
fn worldedit_edits_the_world_through_the_paper_rs_adapter() {
    let Some(jars) = jars(&["worldedit"]) else { return };
    let (server, _dir) = start("worldedit", &jars);
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    server.handle.console_command("op Alice");
    alice.drain(Duration::from_millis(500));

    // `//pos1` is the command `/pos1`: the second slash is part of its name.
    assert_eq!(run(&mut alice, "/pos1 0,-61,0"), ["First position set to (0, -61, 0)."]);
    assert!(run(&mut alice, "/pos2 4,-59,4")[0].starts_with("Second position set to (4, -59, 4)"));
    assert_eq!(run(&mut alice, "/set stone"), ["Operation completed (75 blocks affected)."]);
    assert_eq!((block_name(&server, 0, -61, 0), block_name(&server, 4, -59, 4)), ("minecraft:stone", "minecraft:stone"));
    assert_eq!(run(&mut alice, "/replace stone oak_stairs[facing=east]"), ["75 blocks have been replaced."]);
    let stairs = server.handle.run(|s| blocks::state_to_string(s.worlds[0].block_at(2, -60, 2).unwrap())).unwrap();
    assert!(stairs.starts_with("minecraft:oak_stairs[facing=east"), "{stairs}");
    assert_eq!(run(&mut alice, "/undo"), ["Undid 1 available edits."]);
    assert_eq!(block_name(&server, 2, -60, 2), "minecraft:stone");
    assert_eq!(run(&mut alice, "/undo"), ["Undid 1 available edits."]);
    // The flat world's grass and air are back.
    assert_eq!((block_name(&server, 0, -61, 0), block_name(&server, 0, -60, 0)), ("minecraft:grass_block", "minecraft:air"));
    server.stop();
}

/// What a command answers, waiting up to `limit` for a message with `done` in it.
fn run_until(client: &mut Client, command: &str, done: &str, limit: Duration) -> (Duration, Option<String>) {
    client.clear_backlog();
    let start = Instant::now();
    client.command(command);
    let answer = client.find(limit, |c: &play::SystemChat| c.content.to_plain().contains(done)).map(|c| c.content.to_plain());
    (start.elapsed(), answer)
}

#[test]
fn worldedit_large_edits_are_quick_and_apply_their_side_effects() {
    let Some(jars) = jars(&["worldedit"]) else { return };
    let (server, _dir) = start("worldedit-large", &jars);
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    server.handle.console_command("op Alice");
    alice.drain(Duration::from_millis(500));

    // 30 x 30 x 30 blocks: each change once crossed the plugin bridge on its own (17 seconds
    // of a frozen server); now they go in batches.
    run(&mut alice, "/pos1 0,-61,0");
    run(&mut alice, "/pos2 29,-32,29");
    let (took, answer) = run_until(&mut alice, "/set tnt", "Operation completed", Duration::from_secs(60));
    assert_eq!(answer.as_deref(), Some("Operation completed (27000 blocks affected)."));
    assert!(took < Duration::from_secs(5), "the edit took {took:?}");
    let tnt = blocks::default_state("minecraft:tnt").unwrap();
    let left = server.handle.run(move |s| (0..30).flat_map(|x| (0..30).flat_map(move |z| (-61..-31).map(move |y| (x, y, z)))).filter(|&(x, y, z)| s.worlds[0].block_at(x, y, z) != Some(tnt)).count()).unwrap();
    assert_eq!(left, 0, "every block is TNT");

    let (took, answer) = run_until(&mut alice, "/undo", "Undid", Duration::from_secs(60));
    assert_eq!(answer.as_deref(), Some("Undid 1 available edits."));
    assert!(took < Duration::from_secs(5), "the undo took {took:?}");
    assert_eq!((block_name(&server, 29, -61, 29), block_name(&server, 29, -32, 29)), ("minecraft:grass_block", "minecraft:air"));

    // Water set in the air flows once the edit is done, as WorldEdit applies the side effects
    // (here the water's onPlace and its neighbours' updates) after the edit.
    run(&mut alice, "/pos1 40,-55,40");
    run(&mut alice, "/pos2 40,-55,40");
    run(&mut alice, "/set water");
    let deadline = Instant::now() + TIMEOUT;
    while block_name(&server, 40, -56, 40) != "minecraft:water" {
        assert!(Instant::now() < deadline, "the water flows down");
        std::thread::sleep(Duration::from_millis(50));
    }
    server.stop();
}

#[test]
fn essentials_teleports_heals_and_sets_homes() {
    let Some(jars) = jars(&["essentialsx"]) else { return };
    let (server, _dir) = start("essentials", &jars);
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    server.handle.console_command("op Alice");
    alice.drain(Duration::from_millis(500));

    assert_eq!(run(&mut alice, "sethome"), ["Home set to current location."]);
    assert_eq!(run(&mut alice, "tppos 200 -60 200"), ["Teleporting..."]);
    let x = server.handle.run(|s| s.player_by_name("Alice").unwrap().loc.x).unwrap();
    assert!((x - 200.5).abs() < 1.0, "teleported to {x}");
    assert_eq!(run(&mut alice, "home"), ["Teleporting to home."]);
    let x = server.handle.run(|s| s.player_by_name("Alice").unwrap().loc.x).unwrap();
    assert!(x < 50.0, "home again at {x}");
    assert_eq!(run(&mut alice, "heal"), ["You have been healed."]);
    assert_eq!(run(&mut alice, "speed 2"), ["Set walking speed to 2 for Alice."]);
    assert!(run(&mut alice, "weather storm")[0].contains("storm"));
    let raining = server.handle.run(|s| s.worlds[0].weather.raining).unwrap();
    assert!(raining, "Essentials made it rain");
    server.stop();
}

/// A big edit's side effects all land, whatever batches its changes go in (a batch never
/// splits one block's side effects): a field of 10,000 fences connects everywhere. Block
/// entities that hold items are emptied before WorldEdit replaces them, as on Paper: a
/// brewing stand drops nothing, and //undo brings it back with its potion, once.
#[test]
fn worldedit_side_effects_land_in_big_edits_and_holders_are_emptied_first() {
    use paper_nbt::{Compound, Tag};
    let Some(jars) = jars(&["worldedit"]) else { return };
    let (server, _dir) = start("worldedit-fences", &jars);
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    server.handle.console_command("op Alice");
    alice.drain(Duration::from_millis(500));

    run(&mut alice, "/pos1 0,-60,0");
    run(&mut alice, "/pos2 99,-60,99");
    let (_, answer) = run_until(&mut alice, "/set oak_fence", "Operation completed", Duration::from_secs(60));
    assert_eq!(answer.as_deref(), Some("Operation completed (10000 blocks affected)."));
    let gaps = server
        .handle
        .run(|s| {
            (1..99)
                .flat_map(|x| (1..99).map(move |z| (x, z)))
                .filter(|&(x, z)| {
                    let state = s.worlds[0].block_at(x, -60, z).unwrap();
                    ["north", "east", "south", "west"].iter().any(|side| blocks::property(state, side) != Some("true"))
                })
                .count()
        })
        .unwrap();
    assert_eq!(gaps, 0, "every fence inside the field connects all round");

    let stand = blocks::default_state("minecraft:brewing_stand").unwrap();
    server
        .handle
        .run(move |s| {
            s.set_block_with_flags(0, paper_protocol::codec::BlockPos::new(120, -60, 120), stand, paper_server::world::block_updates::flags::ALL);
            let chunk = s.worlds[0].chunks.get_mut(&paper_server::world::chunk::ChunkPos::of_block(120, 120)).unwrap();
            let potion = Compound::new().with("Slot", Tag::Byte(0)).with("id", Tag::String("minecraft:potion".into())).with("count", Tag::Int(1));
            chunk.block_entities.get_mut(&(-60, 120 & 15, 120 & 15)).expect("the stand's block entity").insert("Items", Tag::List(vec![Tag::Compound(potion)]));
        })
        .unwrap();
    let items_near = |server: &paper_server::RunningServer| server.handle.run(|s| s.worlds[0].entities.values().filter(|e| e.info.name == "minecraft:item" && (e.pos.x - 120.5).abs() < 4.0 && (e.pos.z - 120.5).abs() < 4.0).count()).unwrap();
    run(&mut alice, "/pos1 120,-60,120");
    run(&mut alice, "/pos2 120,-60,120");
    run(&mut alice, "/set air");
    assert_eq!(block_name(&server, 120, -60, 120), "minecraft:air");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(items_near(&server), 0, "the stand was emptied, nothing dropped");
    assert_eq!(run(&mut alice, "/undo"), ["Undid 1 available edits."]);
    // Nobody is near: the chunk may have been unloaded again since.
    server.handle.run(|s| s.load_chunk_now(0, paper_server::world::chunk::ChunkPos::of_block(120, 120))).unwrap();
    let potions = server.handle.run(|s| s.worlds[0].chunks[&paper_server::world::chunk::ChunkPos::of_block(120, 120)].block_entities.get(&(-60, 120 & 15, 120 & 15)).and_then(|b| b.list("Items").map(|l| l.len()))).unwrap();
    assert_eq!((block_name(&server, 120, -60, 120), potions), ("minecraft:brewing_stand", Some(1)), "back with its potion");
    server.stop();
}

/// With WorldEdit's `//reorder none`, a block an edit leaves as it was is no change: its
/// neighbours get no updates (a floating sand block next to it stays), as on Paper, also
/// while the side effects of blocks it did change still wait to go out.
#[test]
fn worldedit_leaves_unchanged_blocks_alone() {
    use paper_server::world::block_updates::flags;
    let Some(jars) = jars(&["worldedit"]) else { return };
    let (server, _dir) = start("worldedit-unchanged", &jars);
    let mut alice = Client::join(server.port(), "Alice");
    alice.expect::<play::PlayerPosition>();
    server.handle.console_command("op Alice");
    alice.drain(Duration::from_millis(500));
    let (stone, sand) = (blocks::default_state("minecraft:stone").unwrap(), blocks::default_state("minecraft:sand").unwrap());
    let deadline = Instant::now() + TIMEOUT;
    while !server.handle.run(|s| [(50, 40), (50, 60)].iter().all(|&(x, z)| s.worlds[0].is_ready(paper_server::world::chunk::ChunkPos::of_block(x, z)))).unwrap() {
        assert!(Instant::now() < deadline, "the chunks near the spawn");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Every other block of the line is stone already, with sand in the air beside it, placed
    // without updates: any update makes the sand fall. WorldEdit replays an edit in its own
    // order; whichever it takes, changed blocks (whose side effects wait to go out) come
    // before unchanged ones.
    server
        .handle
        .run(move |s| {
            let quiet = flags::CLIENTS | flags::KNOWN_SHAPE | flags::SKIP_ON_PLACE;
            for z in (40..=60).step_by(2) {
                assert!(s.set_block_with_flags(0, paper_protocol::codec::BlockPos::new(50, -56, z), stone, quiet));
                assert!(s.set_block_with_flags(0, paper_protocol::codec::BlockPos::new(51, -56, z), sand, quiet));
            }
        })
        .unwrap();
    run(&mut alice, "/reorder none");
    run(&mut alice, "/pos1 50,-56,40");
    run(&mut alice, "/pos2 50,-56,60");
    let (_, answer) = run_until(&mut alice, "/set stone", "Operation completed", Duration::from_secs(30));
    assert!(answer.is_some(), "the edit finished");
    std::thread::sleep(Duration::from_secs(1));
    let fallen: Vec<i32> = (40..=60).step_by(2).filter(|&z| block_name(&server, 51, -56, z) != "minecraft:sand").collect();
    assert_eq!((block_name(&server, 50, -56, 41), fallen), ("minecraft:stone", vec![]), "all the sand stays up");
    server.stop();
}

// --- WorldGuard --------------------------------------------------------------------------------

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + TIMEOUT;
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A server with WorldEdit and WorldGuard, an operator who has made the region `home`
/// ((20, -64, 20) to (30, -45, 30)), and where everything stands.
fn guarded(name: &str) -> Option<(paper_server::RunningServer, Client)> {
    let jars = jars(&["worldedit", "worldguard"])?;
    let (server, _dir) = start(name, &jars);
    let mut admin = Client::join(server.port(), "Admin");
    admin.expect::<play::PlayerPosition>();
    server.handle.console_command("op Admin");
    server.handle.console_command("difficulty normal");
    server.handle.console_command("gamerule spawn_mobs false");
    admin.drain(Duration::from_millis(500));
    wait_until("the chunks near the spawn", || server.handle.run(|s| [(20, 20), (30, 30), (40, 40)].iter().all(|&(x, z)| s.worlds[0].is_ready(paper_server::world::chunk::ChunkPos::of_block(x, z)))).unwrap());
    run(&mut admin, "/pos1 20,-64,20");
    run(&mut admin, "/pos2 30,-45,30");
    let (_, answer) = run_until(&mut admin, "rg define home", "home", TIMEOUT);
    assert!(answer.as_deref().is_some_and(|a| a.contains("A new region has been made named 'home'")), "{answer:?}");
    Some((server, admin))
}

fn flag(admin: &mut Client, region: &str, flag: &str, value: &str) {
    let (_, answer) = run_until(admin, &format!("rg flag {region} {flag} {value}"), &format!("Region flag {flag} set on '{region}'"), TIMEOUT);
    assert!(answer.is_some(), "setting {flag}");
}

/// A player in survival mode, without rights, standing at `at`.
fn visitor(server: &paper_server::RunningServer, name: &str, at: (f64, f64, f64)) -> Client {
    let mut client = Client::join(server.port(), name);
    client.expect::<play::PlayerPosition>();
    server.handle.console_command(&format!("gamemode survival {name}"));
    go(server, &mut client, at);
    // Players just joined cannot be hurt; the client says it has loaded.
    client.send(&play::PlayerLoaded {});
    client.drain(Duration::from_millis(300));
    client
}

fn go(server: &paper_server::RunningServer, client: &mut Client, (x, y, z): (f64, f64, f64)) {
    let name = client.profile.as_ref().unwrap().name.clone();
    client.clear_backlog();
    server.handle.console_command(&format!("tp {name} {x} {y} {z}"));
    client.find(TIMEOUT, |p: &play::PlayerPosition| (p.x - x).abs() < 0.01 && (p.z - z).abs() < 0.01).expect("teleported");
    // It stands (a player in the air digs five times slower).
    client.move_to(x, y, z);
}

fn hold(server: &paper_server::RunningServer, client: &Client, item: &str, count: i32) {
    let (id, item) = (client.entity_id, paper_data::items::id(item).unwrap() as i32);
    server.handle.run(move |s| s.set_inventory_slot(id, 36, Slot::of(item, count))).unwrap();
}

/// Digs a block as a client in survival mode does, slowly enough for dirt.
fn dig(client: &mut Client, pos: BlockPos) {
    client.send(&play::PlayerAction { status: VarInt(play::player_action::START_DESTROY_BLOCK), pos, face: 1, sequence: VarInt(1) });
    client.drain(Duration::from_millis(100));
    std::thread::sleep(Duration::from_millis(1200));
    client.send(&play::PlayerAction { status: VarInt(play::player_action::STOP_DESTROY_BLOCK), pos, face: 1, sequence: VarInt(2) });
    client.drain(Duration::from_millis(200));
}

fn click_top(client: &mut Client, pos: BlockPos) {
    client.send(&play::UseItemOn { hand: VarInt(0), pos, face: VarInt(1), cursor_x: 0.5, cursor_y: 1.0, cursor_z: 0.5, inside_block: false, world_border_hit: false, sequence: VarInt(3) });
    client.drain(Duration::from_millis(300));
}

/// Whether the client is told something with `text` in it; if not, what it was told instead.
fn told(client: &mut Client, text: &str) -> Result<(), Vec<String>> {
    if client.find(Duration::from_secs(3), |c: &play::SystemChat| c.content.to_plain().contains(text)).is_some() {
        return Ok(());
    }
    Err(std::iter::from_fn(|| client.try_expect::<play::SystemChat>(Duration::ZERO)).map(|c| c.content.to_plain()).collect())
}

#[test]
fn worldguard_keeps_strangers_from_building_in_a_region() {
    let Some((server, mut admin)) = guarded("worldguard-build") else { return };
    let mut bob = visitor(&server, "Bob", (25.5, -60.0, 25.5));

    // Inside: neither breaking nor placing, and WorldGuard says so.
    dig(&mut bob, BlockPos::new(26, -61, 25));
    assert_eq!(block_name(&server, 26, -61, 25), "minecraft:grass_block");
    assert_eq!(told(&mut bob, "you can't break that block here"), Ok(()));
    // (WorldGuard tells a player so at most every half a second.)
    std::thread::sleep(Duration::from_millis(600));
    hold(&server, &bob, "minecraft:dirt", 8);
    click_top(&mut bob, BlockPos::new(27, -61, 25));
    assert_eq!(block_name(&server, 27, -60, 25), "minecraft:air");
    assert_eq!(told(&mut bob, "you can't place that block here"), Ok(()));
    // Nor opening a chest there; the operator may.
    server.handle.run(|s| s.set_block_and_update(0, BlockPos::new(25, -60, 27), blocks::default_state("minecraft:chest").unwrap())).unwrap();
    hold(&server, &bob, "minecraft:stick", 1);
    std::thread::sleep(Duration::from_millis(600));
    bob.clear_backlog();
    click_top(&mut bob, BlockPos::new(25, -60, 27));
    assert!(!bob.has::<play::OpenScreen>(), "the chest stays shut");
    assert_eq!(told(&mut bob, "you can't open that here"), Ok(()));
    go(&server, &mut admin, (24.5, -60.0, 25.5));
    click_top(&mut admin, BlockPos::new(25, -60, 27));
    assert!(admin.has::<play::OpenScreen>(), "the operator opens it");

    // Outside both work.
    go(&server, &mut bob, (40.5, -60.0, 40.5));
    dig(&mut bob, BlockPos::new(41, -61, 40));
    assert_eq!(block_name(&server, 41, -61, 40), "minecraft:air");
    hold(&server, &bob, "minecraft:dirt", 8);
    click_top(&mut bob, BlockPos::new(42, -61, 40));
    assert_eq!(block_name(&server, 42, -60, 40), "minecraft:dirt");

    // A member builds inside.
    let (_, answer) = run_until(&mut admin, "rg addmember home Bob", "home", TIMEOUT);
    assert!(answer.is_some_and(|a| a.contains("updated with new members")));
    go(&server, &mut bob, (25.5, -60.0, 25.5));
    dig(&mut bob, BlockPos::new(26, -61, 25));
    assert_eq!(block_name(&server, 26, -61, 25), "minecraft:air", "a member breaks blocks");
    click_top(&mut bob, BlockPos::new(27, -61, 25));
    assert_eq!(block_name(&server, 27, -60, 25), "minecraft:dirt");
    assert_eq!(plugin_failures(), Vec::<String>::new());
    server.stop();
}

#[test]
fn worldguard_follows_players_who_walk_sneak_and_swim() {
    let Some((server, mut admin)) = guarded("worldguard-moves") else { return };
    flag(&mut admin, "home", "greeting", "Welcome to the home");
    flag(&mut admin, "home", "farewell", "Until next time");
    let mut bob = visitor(&server, "Bob", (18.5, -60.0, 25.5));
    let walk = |bob: &mut Client, from: f64, to: f64, y: f64| {
        let steps = ((to - from).abs() / 0.25) as i32;
        for i in 1..=steps {
            bob.move_to(from + (to - from) * i as f64 / steps as f64, y, 25.5);
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    bob.clear_backlog();
    walk(&mut bob, 18.5, 22.5, -60.0);
    assert_eq!(told(&mut bob, "Welcome to the home"), Ok(()));
    bob.send(&play::PlayerInput { flags: play::input_flags::SNEAK });
    walk(&mut bob, 22.5, 18.5, -60.0);
    assert_eq!(told(&mut bob, "Until next time"), Ok(()));
    bob.send(&play::PlayerInput { flags: 0 });

    // Nobody gets in; whoever tries stays outside.
    flag(&mut admin, "home", "entry", "deny");
    walk(&mut bob, 18.5, 21.5, -60.0);
    assert_eq!(told(&mut bob, "not permitted to enter"), Ok(()));
    let x = server.handle.run(|s| s.player_by_name("Bob").unwrap().loc.x).unwrap();
    assert!(x < 20.0, "Bob is kept out, at {x}");
    flag(&mut admin, "home", "entry", "allow");

    // Swimming through a pool, out of the region and back in.
    run(&mut admin, "/pos1 14,-60,22");
    run(&mut admin, "/pos2 28,-57,28");
    assert!(run_until(&mut admin, "/set water", "Operation completed", TIMEOUT).1.is_some());
    go(&server, &mut bob, (17.5, -59.5, 25.5));
    bob.send(&play::PlayerCommand { entity_id: VarInt(bob.entity_id), action: VarInt(play::player_command::START_SPRINTING), jump_boost: VarInt(0) });
    let swims = |server: &paper_server::RunningServer| server.handle.run(|s| s.player_by_name("Bob").unwrap().is_swimming()).unwrap();
    wait_until("Bob to swim", || swims(&server));
    bob.clear_backlog();
    walk(&mut bob, 17.5, 22.5, -59.5);
    assert_eq!(told(&mut bob, "Welcome to the home"), Ok(()));
    assert!(swims(&server));
    walk(&mut bob, 22.5, 17.5, -59.5);
    assert_eq!(told(&mut bob, "Until next time"), Ok(()));
    bob.send(&play::PlayerCommand { entity_id: VarInt(bob.entity_id), action: VarInt(play::player_command::STOP_SPRINTING), jump_boost: VarInt(0) });
    wait_until("Bob to stop swimming", || !swims(&server));
    assert_eq!(plugin_failures(), Vec::<String>::new());
    server.stop();
}

#[test]
fn worldguard_flags_stop_fights_damage_and_explosions() {
    let Some((server, mut admin)) = guarded("worldguard-damage") else { return };
    flag(&mut admin, "home", "pvp", "deny");
    flag(&mut admin, "home", "fall-damage", "deny");
    flag(&mut admin, "home", "tnt", "deny");
    let mut bob = visitor(&server, "Bob", (25.5, -60.0, 25.5));
    let mut carol = visitor(&server, "Carol", (26.5, -60.0, 25.5));
    let health = |name: &'static str| server.handle.run(move |s| s.player_by_name(name).unwrap().health).unwrap();
    // WorldGuard and the server leave players who just joined or teleported alone for a while.
    std::thread::sleep(Duration::from_secs(3));
    bob.clear_backlog();
    bob.send(&play::Attack { entity_id: VarInt(carol.entity_id) });
    assert_eq!(told(&mut bob, "you can't PvP here"), Ok(()));
    assert_eq!(health("Carol"), 20.0);

    let fall = |client: &mut Client, x: f64, z: f64| {
        for y in [-59.0, -57.0, -55.0, -53.0, -52.0] {
            client.send(&play::MovePlayerPos { x, y, z, flags: 0 });
        }
        for y in [-54.0, -56.0, -58.0] {
            client.send(&play::MovePlayerPos { x, y, z, flags: 0 });
        }
        client.move_to(x, -60.0, z);
        client.drain(Duration::from_millis(300));
    };
    fall(&mut carol, 26.5, 25.5);
    assert_eq!(health("Carol"), 20.0, "no fall damage in the region");

    // Outside, both hurt.
    go(&server, &mut bob, (40.5, -60.0, 40.5));
    go(&server, &mut carol, (41.5, -60.0, 40.5));
    std::thread::sleep(Duration::from_secs(1));
    bob.send(&play::Attack { entity_id: VarInt(carol.entity_id) });
    wait_until("Carol to be hurt", || health("Carol") < 20.0);
    let before = health("Carol");
    std::thread::sleep(Duration::from_secs(1));
    fall(&mut carol, 41.5, 40.5);
    assert!(health("Carol") < before, "falling hurts outside");

    // TNT does not go off in the region and leaves no hole; outside it does.
    server
        .handle
        .run(|s| {
            s.prime_tnt(0, BlockPos::new(25, -60, 25), 10, None);
            s.prime_tnt(0, BlockPos::new(50, -60, 20), 10, None);
        })
        .unwrap();
    wait_until("the TNT outside to go off", || block_name(&server, 50, -61, 20) == "minecraft:air");
    assert_eq!(block_name(&server, 25, -61, 25), "minecraft:grass_block");

    // The report names the server's configuration and data packs.
    let (_, answer) = run_until(&mut admin, "wg report", "report", TIMEOUT);
    assert!(answer.as_deref().is_some_and(|a| a.contains("report written to")), "{answer:?}");
    assert_eq!(plugin_failures(), Vec::<String>::new());
    server.stop();
}

/// Everything else WorldGuard listens to goes by without a method the host lacks: riding,
/// falling blocks, lightning, explosions by creepers, items, bans.
#[test]
fn worldguard_hears_of_mobs_blocks_and_rides() {
    use paper_server::server::mobs::SpawnReason;
    use paper_server::world::entity::Vec3;
    let Some((server, mut admin)) = guarded("worldguard-events") else { return };
    flag(&mut admin, "home", "creeper-explosion", "deny");
    flag(&mut admin, "home", "lightning", "deny");
    flag(&mut admin, "home", "item-drop", "deny");
    flag(&mut admin, "home", "sleep", "deny");
    let mut bob = visitor(&server, "Bob", (25.5, -60.0, 25.5));

    // Items stay in the hand.
    hold(&server, &bob, "minecraft:dirt", 8);
    bob.send(&play::PlayerAction { status: VarInt(play::player_action::DROP_ITEM), pos: BlockPos::new(0, 0, 0), face: 0, sequence: VarInt(0) });
    bob.drain(Duration::from_millis(300));
    let id = bob.entity_id;
    let held = server.handle.run(move |s| s.players[&id].inventory[36].0.as_ref().map(|i| i.count)).unwrap();
    assert_eq!(held, Some(8), "nothing dropped");

    // Lightning strikes outside only; sand falls and lands, a creeper leaves the ground whole.
    let struck = server.handle.run(|s| [27, 45].map(|x| s.strike_lightning(0, BlockPos::new(x, -60, 22), "CUSTOM").is_some())).unwrap();
    assert_eq!(struck, [false, true]);
    server
        .handle
        .run(|s| {
            s.set_block_and_update(0, BlockPos::new(29, -52, 29), blocks::default_state("minecraft:sand").unwrap());
            let creeper = s.spawn_mob(0, "minecraft:creeper", Vec3::new(22.5, -60.0, 22.5), SpawnReason::Command).unwrap();
            s.explode(0, Vec3::new(22.5, -60.0, 22.5), 3.0, true, Some(creeper));
        })
        .unwrap();
    wait_until("the sand to land", || block_name(&server, 29, -60, 29) == "minecraft:sand");
    assert_eq!(block_name(&server, 22, -61, 22), "minecraft:grass_block");

    // A pig without a saddle, then with one, is right-clicked; WorldGuard minds only riding.
    let pig = server.handle.run(|s| s.spawn_mob(0, "minecraft:pig", Vec3::new(26.5, -60.0, 25.5), SpawnReason::Command).unwrap()).unwrap();
    let click = |bob: &mut Client| {
        bob.send(&play::Interact { entity_id: VarInt(pig), hand: VarInt(0), target: paper_protocol::types::LpVec3(0.0, 0.5, 0.0), sneaking: false });
        bob.drain(Duration::from_millis(700));
    };
    hold(&server, &bob, "minecraft:saddle", 1);
    click(&mut bob);
    hold(&server, &bob, "minecraft:stick", 1);
    click(&mut bob);
    let hurt = |bob: &mut Client| bob.send(&play::Attack { entity_id: VarInt(pig) });
    hurt(&mut bob);
    bob.drain(Duration::from_millis(300));
    // Chat, hands, an empty bucket and leaving.
    bob.chat("hello");
    bob.send(&play::PlayerAction { status: VarInt(play::player_action::SWAP_ITEM_WITH_OFFHAND), pos: BlockPos::new(0, 0, 0), face: 0, sequence: VarInt(0) });
    hold(&server, &bob, "minecraft:water_bucket", 1);
    click_top(&mut bob, BlockPos::new(25, -61, 26));
    assert_eq!(block_name(&server, 25, -60, 26), "minecraft:air", "no water poured");
    drop(bob);
    wait_until("Bob to leave", || server.handle.run(|s| s.player_by_name("Bob").is_none()).unwrap());
    assert_eq!(plugin_failures(), Vec::<String>::new());
    server.stop();
}
