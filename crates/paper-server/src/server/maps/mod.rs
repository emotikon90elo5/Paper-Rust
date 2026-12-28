//! Maps: the maps there are (kept in `data/minecraft/maps/` of the first world, in vanilla's
//! format), making one from an empty map, drawing the held ones and sending them to those
//! who look, their markers (players, item frames, banners, explorers' targets), and the
//! copies the cartography table and crafting make.
//!
//! See [`data`] for a map itself, [`render`] for the drawing, `tables` for scaling, copying
//! and locking, and `explore` for explorer maps.

pub mod data;
pub mod explore;
pub mod render;
mod tables;
pub(crate) use self::tables::to_be_scaled;

use self::data::{Banner, Frame, MapData};
use super::player::{Player, HOTBAR_START, OFFHAND_SLOT};
use super::survival::category;
use super::Server;
use crate::plugins::maps::PluginMap;
use crate::config::GameMode;
use crate::world::entity::{EntityKind, Vec3};
use crate::world::storage::{self, WorldStorage};
use crate::world::World;
use paper_data::items;
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::{BlockPos, Encode, Reader, VarInt};
use paper_protocol::packets::play;
use paper_protocol::types::{ItemStack, Slot};
use parking_lot::RwLock;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

/// The sound of a map being made, at an empty map's use or a cartography table.
const TAKE_SOUND: &str = "minecraft:ui.cartography_table.take_result";

/// The maps of scale 4, which crafting cannot widen (shared with the recipes).
pub type WidestMaps = Arc<RwLock<HashSet<i32>>>;

enum Entry {
    Loaded(Box<MapData>),
    /// No file has this id.
    Missing,
    /// The file cannot be read: it is left as it is.
    Unreadable,
}

/// The server's maps, read when first asked for and kept from then on.
#[derive(Default)]
pub struct MapStore {
    /// `data` of the first world; `None` keeps maps in memory only.
    dir: Option<PathBuf>,
    maps: BTreeMap<i32, Entry>,
    /// The highest id handed out; read when first needed.
    last_id: Option<i32>,
    last_id_dirty: bool,
    pub widest: WidestMaps,
    /// The maps plugins added renderers to (or took the vanilla one from).
    pub plugin: std::collections::HashMap<i32, PluginMap>,
    /// Maps made or read since plugins were last told (`MapInitializeEvent`).
    fresh: Vec<i32>,
    /// Structures being looked for, for explorer maps.
    pub searches: explore::Searches,
}

fn load_file(path: &std::path::Path) -> Entry {
    let root = match storage::read_gzip_nbt(path) {
        Ok(Some(root)) => root,
        Ok(None) => return Entry::Missing,
        Err(e) => {
            log::error!("Could not read the map {}: {e:#}", path.display());
            return Entry::Unreadable;
        }
    };
    let newer = root.i32("DataVersion").is_some_and(|v| v > storage::data_version());
    match root.compound("data").filter(|_| !newer).and_then(MapData::from_nbt) {
        Some(map) => Entry::Loaded(Box::new(map)),
        None => {
            log::error!("The map {} is of a newer version or not a map; it is left as it is", path.display());
            Entry::Unreadable
        }
    }
}

fn saved(data: Compound) -> Compound {
    Compound::new().with("DataVersion", Tag::Int(storage::data_version())).with("data", Tag::Compound(data))
}

impl MapStore {
    /// The maps of a server whose first world is in `storage`.
    pub fn new(storage: Option<&WorldStorage>) -> MapStore {
        MapStore { dir: storage.map(|s| s.dir.join("data")), ..Default::default() }
    }

    fn path(&self, id: i32) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("minecraft").join("maps").join(format!("{id}.dat")))
    }

    /// Reads a map if it was not asked for yet.
    fn load(&mut self, id: i32) {
        if self.maps.contains_key(&id) {
            return;
        }
        let entry = match (&self.dir, self.path(id)) {
            (Some(dir), Some(path)) => match load_file(&path) {
                // Where vanilla kept maps before 26.1.
                Entry::Missing => load_file(&dir.join(format!("map_{id}.dat"))),
                entry => entry,
            },
            _ => Entry::Missing,
        };
        if matches!(&entry, Entry::Loaded(m) if m.scale >= 4) {
            self.widest.write().insert(id);
        }
        if matches!(entry, Entry::Loaded(_)) {
            self.fresh.push(id);
        }
        self.maps.insert(id, entry);
    }

    pub fn get_mut(&mut self, id: i32) -> Option<&mut MapData> {
        self.load(id);
        match self.maps.get_mut(&id) {
            Some(Entry::Loaded(map)) => Some(map),
            _ => None,
        }
    }

    /// A map that was read already (everything in an inventory was).
    pub fn peek(&self, id: i32) -> Option<&MapData> {
        match self.maps.get(&id) {
            Some(Entry::Loaded(map)) => Some(map),
            _ => None,
        }
    }

    /// `getFreeMapId`.
    pub fn next_id(&mut self) -> i32 {
        let last = self.last_id.unwrap_or_else(|| self.read_last_id());
        let mut id = last.saturating_add(1).max(0);
        // Never a number whose file exists, whatever the counter says.
        while self.maps.get(&id).is_some_and(|e| !matches!(e, Entry::Missing)) || self.path(id).is_some_and(|p| p.exists()) {
            id += 1;
        }
        self.last_id = Some(id);
        self.last_id_dirty = true;
        id
    }

    fn read_last_id(&self) -> i32 {
        let Some(dir) = &self.dir else { return -1 };
        let read = |path: PathBuf| storage::read_gzip_nbt(&path).ok().flatten().and_then(|r| r.compound("data").and_then(|d| d.i32("map")));
        read(dir.join("minecraft").join("maps").join("last_id.dat")).or_else(|| read(dir.join("idcounts.dat"))).unwrap_or(-1)
    }

    /// Keeps a new map under a new id.
    pub fn insert(&mut self, map: MapData) -> i32 {
        let id = self.next_id();
        if map.scale >= 4 {
            self.widest.write().insert(id);
        }
        self.maps.insert(id, Entry::Loaded(Box::new(map)));
        self.fresh.push(id);
        id
    }

    /// Queues the changed maps and the counter for writing.
    pub fn save(&mut self, storage: &WorldStorage) {
        let dir = storage.dir.join("data").join("minecraft").join("maps");
        for (id, entry) in &mut self.maps {
            let Entry::Loaded(map) = entry else { continue };
            if !map.dirty {
                continue;
            }
            match storage::gzip_nbt(&saved(map.to_nbt())) {
                Ok(bytes) => {
                    storage.io().write_file(dir.join(format!("{id}.dat")), bytes);
                    map.dirty = false;
                }
                Err(e) => log::error!("Could not save the map {id}: {e:#}"),
            }
        }
        if let Some(last) = self.last_id.filter(|_| self.last_id_dirty) {
            match storage::gzip_nbt(&saved(Compound::new().with("map", Tag::Int(last)))) {
                Ok(bytes) => {
                    storage.io().write_file(dir.join("last_id.dat"), bytes);
                    self.last_id_dirty = false;
                }
                Err(e) => log::error!("Could not save the last map id: {e:#}"),
            }
        }
    }
}

// --- map items ------------------------------------------------------------------------------

fn component(name: &str) -> Option<i32> {
    paper_data::registries::id("minecraft:data_component_type", name).map(|i| i as i32)
}

fn component_data<'a>(stack: &'a ItemStack, name: &str) -> Option<&'a [u8]> {
    let ty = component(name)?;
    stack.added.iter().find(|(t, _)| *t == ty).map(|(_, d)| d.as_slice())
}

/// Whether an item is a filled map of some kind (`MapItem`: the clonable ones).
pub fn is_map_item(item: i32) -> bool {
    paper_data::synced::tag("minecraft:item", "minecraft:clonable_maps").is_some_and(|t| t.contains(&item))
}

/// The `map_id` of an item.
pub fn map_id(stack: &ItemStack) -> Option<i32> {
    Reader::new(component_data(stack, "minecraft:map_id")?).varint().ok()
}

/// The map a slot's item shows, if it is a map item with one.
pub fn map_in(slot: &Slot) -> Option<i32> {
    slot.0.as_ref().filter(|s| s.count > 0 && is_map_item(s.item)).and_then(map_id)
}

pub fn set_map_id(stack: &mut ItemStack, id: i32) {
    let mut data = Vec::new();
    VarInt(id).encode(&mut data);
    super::enchanting::set_component(stack, "minecraft:map_id", data);
}

const DECORATIONS: &str = "minecraft:map_decorations";

/// A map item's components as vanilla saves them: `map_id` and `map_decorations`.
pub(crate) fn item_components_to_nbt(stack: &ItemStack) -> Compound {
    let mut out = Compound::new();
    if let Some(id) = map_id(stack) {
        out.insert("minecraft:map_id", Tag::Int(id));
    }
    if let Some(mut data) = component_data(stack, DECORATIONS) {
        if let Ok(Some(tag)) = paper_nbt::read_network(&mut data, 1 << 16) {
            out.insert(DECORATIONS, tag);
        }
    }
    out
}

/// Reads them back from an item vanilla or Paper saved.
pub(crate) fn item_components_from_nbt(stack: &mut ItemStack, components: &Compound) {
    if let Some(id) = components.i32("minecraft:map_id") {
        set_map_id(stack, id);
    }
    if let Some(tag) = components.get(DECORATIONS) {
        let mut data = Vec::new();
        paper_nbt::write_network(&mut data, tag);
        super::enchanting::set_component(stack, DECORATIONS, data);
    }
}

/// The targets an explorer map carries (`map_decorations`): key, type, x, z, rotation.
fn targets(stack: &ItemStack) -> Vec<(String, i32, f64, f64, f64)> {
    let Some(mut data) = component_data(stack, DECORATIONS) else { return Vec::new() };
    let Ok(Some(Tag::Compound(entries))) = paper_nbt::read_network(&mut data, 1 << 16) else { return Vec::new() };
    entries
        .iter()
        .filter_map(|(key, entry)| {
            let e = entry.as_compound()?;
            let number = |k: &str| e.get(k).and_then(Tag::as_f64);
            let kind = paper_data::registries::id("minecraft:map_decoration_type", e.string("type")?)? as i32;
            Some((key.to_string(), kind, number("x")?, number("z")?, number("rotation").unwrap_or(0.0)))
        })
        .collect()
}

/// Whether a player wears what hides them from maps (a carved pumpkin, anywhere but in hand).
fn hidden_from_maps(p: &Player) -> bool {
    let Some(tag) = paper_data::synced::tag("minecraft:item", "minecraft:map_invisibility_equipment") else { return false };
    (5..=8).any(|i| p.inventory[i].0.as_ref().is_some_and(|s| tag.contains(&s.item)))
}

fn has_map(p: &Player, id: i32) -> bool {
    p.inventory.iter().any(|slot| map_in(slot) == Some(id))
}

/// `tickCarriedBy`: keeps the markers of a map as they are for one who holds it, or (with
/// `frame`) sees it in an item frame, and drops those who no longer do.
#[allow(clippy::too_many_arguments)]
fn carried(map: &mut MapData, id: i32, players: &crate::world::FastMap<i32, Player>, worlds: &[World], tick: u64, player: i32, stack: &ItemStack, frame: Option<Frame>) {
    let holder = map.holder(player);
    if frame.is_some() {
        holder.framed_until = tick + 20;
    }
    let Some(p) = players.get(&player) else { return };
    if !has_map(p, id) {
        map.remove_decoration(p.name());
    }
    let mut at = 0;
    while at < map.holders.len() {
        let (other, framed_until) = (map.holders[at].player, map.holders[at].framed_until);
        let Some(o) = players.get(&other) else {
            map.holders.remove(at);
            prune_players(map, players);
            continue;
        };
        let has = has_map(o, id);
        if !(frame.is_some() || tick < framed_until || has) {
            map.remove_decoration(o.name());
            map.holders.remove(at);
            continue;
        }
        at += 1;
        if frame.is_none() && has && map.tracking_position {
            let w = &worlds[o.world];
            if w.key == map.dimension {
                let kind = data::decoration_type("minecraft:player");
                map.add_decoration(kind, o.name(), o.loc.x, o.loc.z, f64::from(o.loc.yaw), None, Some(w.age));
            } else {
                map.remove_decoration(o.name());
            }
        }
        if other != player && hidden_from_maps(o) {
            map.remove_decoration(o.name());
        }
    }
    let game_time = players.get(&player).map_or(0, |p| worlds[p.world].age);
    if let Some(frame) = frame.filter(|_| map.tracking_position) {
        map.mark_frame(frame, game_time);
    }
    for (key, kind, x, z, rotation) in targets(stack) {
        if !map.has_decoration(&key) {
            map.add_decoration(kind, &key, x, z, rotation, None, Some(game_time));
        }
    }
}

/// Takes away the markers of players who are gone.
fn prune_players(map: &mut MapData, players: &crate::world::FastMap<i32, Player>) {
    let kinds = ["minecraft:player", "minecraft:player_off_map", "minecraft:player_off_limits"].map(data::decoration_type);
    let gone: Vec<String> = map.decorations.iter().filter(|(key, d)| kinds.contains(&d.kind) && !players.values().any(|p| p.name() == key)).map(|(key, _)| key.clone()).collect();
    for key in gone {
        map.remove_decoration(&key);
    }
}

/// A map to draw for the player holding it.
struct Job {
    player: i32,
    id: i32,
    world: usize,
    x: f64,
    z: f64,
    step: u32,
    ceiling: bool,
}

impl Server {
    /// A new map of the place a block is in (`MapItem.create`); plugins hear of it
    /// (`MapInitializeEvent`). Returns its id.
    pub fn create_map(&mut self, world: usize, x: i32, z: i32, scale: u8, tracking_position: bool, unlimited_tracking: bool) -> i32 {
        let center = data::center_for(f64::from(x), f64::from(z), scale);
        let map = MapData::new(&self.worlds[world].key, center, scale, tracking_position, unlimited_tracking, false);
        self.add_map(map)
    }

    /// Keeps a new map under a new id and tells plugins.
    pub fn add_map(&mut self, map: MapData) -> i32 {
        let id = self.maps.insert(map);
        self.announce_maps();
        id
    }

    fn announce_maps(&mut self) {
        for id in std::mem::take(&mut self.maps.fresh) {
            crate::plugins::maps::on_initialize(self, id);
        }
    }

    /// An empty map used (`EmptyMapItem.use`): it becomes a map of where the player is.
    pub(super) fn use_empty_map(&mut self, id: i32, hand: i32) {
        let slot = self.hand_slot(id, hand);
        let Some(p) = self.players.get(&id) else { return };
        let (world, creative) = (p.world, p.game_mode == GameMode::Creative);
        let at = Vec3::new(p.loc.x, p.loc.y, p.loc.z);
        let Some(mut stack) = p.inventory[slot].0.clone() else { return };
        let Some(filled) = items::id("minecraft:filled_map") else { return };
        let map = self.create_map(world, at.x.floor() as i32, at.z.floor() as i32, 0, true, false);
        // Plugins hearing of the map may have moved things, or made the player leave.
        let Some(p) = self.players.get(&id) else { return };
        if p.inventory[slot].0.as_ref() != Some(&stack) {
            return;
        }
        let mut new = ItemStack::new(filled as i32, 1);
        set_map_id(&mut new, map);
        if !creative {
            stack.count -= 1;
        }
        self.award_stat(id, "minecraft:used", "minecraft:map", 1);
        self.play_sound(world, at, TAKE_SOUND, category::PLAYERS, 1.0, 1.0, None);
        if !self.players.contains_key(&id) {
            return;
        }
        if stack.count <= 0 {
            self.set_inventory_slot(id, slot, Slot(Some(new)));
        } else {
            self.set_inventory_slot(id, slot, Slot(Some(stack)));
            if self.add_to_inventory(id, &new) > 0 {
                self.player_drop(id, Slot(Some(new)), false);
            }
        }
    }

    /// A map used on a banner marks it on the map, or takes the mark away
    /// (`MapItem.useOn`). Returns whether the click was on a banner.
    pub(super) fn use_map_on_banner(&mut self, id: i32, use_on: &play::UseItemOn) -> bool {
        let slot = self.hand_slot(id, use_on.hand.0);
        let Some(p) = self.players.get(&id) else { return false };
        if p.game_mode == GameMode::Spectator {
            return false;
        }
        let world = p.world;
        let Some(map) = map_in(&p.inventory[slot]) else { return false };
        let Some(banner): Option<Banner> = render::banner_at(&self.worlds[world], use_on.pos) else { return false };
        if let Some(map) = self.maps.get_mut(map) {
            map.toggle_banner(banner);
        }
        true
    }

    /// A frame that showed a map was emptied or broken (`ItemFrame.removeFramedMap`).
    pub(super) fn map_left_frame(&mut self, world: usize, frame: i32, item: &Slot) {
        let Some(map) = map_in(item) else { return };
        let Some(e) = self.worlds[world].entities.get(&frame) else { return };
        let EntityKind::Hanging(h) = &e.kind else { return };
        let pos: BlockPos = h.block;
        if let Some(map) = self.maps.get_mut(map) {
            map.removed_from_frame(pos, frame);
        }
    }

    /// Each tick: the maps players carry keep their markers, those in hand are drawn, and
    /// what changed is sent; every half second the maps in item frames go to those who see
    /// the frames.
    pub(super) fn tick_maps(&mut self) {
        let tick = self.tick;
        // (player, map, in hand, the item)
        let mut held: Vec<(i32, i32, bool, usize)> = Vec::new();
        let mut to_process = Vec::new();
        for &player in &self.player_order {
            let Some(p) = self.players.get(&player) else { continue };
            let hand = HOTBAR_START + p.held_slot as usize;
            for (slot, item) in p.inventory.iter().enumerate() {
                let Some(map) = map_in(item) else { continue };
                if tables::needs_processing(item) {
                    to_process.push(player);
                }
                held.push((player, map, slot == hand || slot == OFFHAND_SLOT, slot));
            }
        }
        for player in to_process {
            self.process_new_maps(player);
        }
        let mut jobs: Vec<Job> = Vec::new();
        for &(player, id, in_hand, slot) in &held {
            let Some(map) = self.maps.get_mut(id) else { continue };
            let Some(p) = self.players.get(&player) else { continue };
            let Some(stack) = p.inventory[slot].0.as_ref() else { continue };
            carried(map, id, &self.players, &self.worlds, tick, player, stack, None);
            let w = &self.worlds[p.world];
            if !in_hand || map.locked || w.key != map.dimension || jobs.iter().any(|j| j.player == player && j.id == id) {
                continue;
            }
            let holder = map.holder(player);
            holder.step = holder.step.wrapping_add(1);
            let ceiling = paper_data::synced::dimension_type(&w.dimension).is_some_and(|d| d.has_ceiling);
            jobs.push(Job { player, id, world: p.world, x: p.loc.x, z: p.loc.z, step: holder.step, ceiling });
        }
        // Drawing only reads: the maps of many players are drawn side by side.
        let draw = |job: &Job| self.maps.peek(job.id).map(|map| render::draw(&self.worlds[job.world], map, job.x, job.z, job.step, job.ceiling));
        let drawn: Vec<_> = if jobs.len() < 4 { jobs.iter().map(draw).collect() } else { self.tick_pool.install(|| jobs.par_iter().map(draw).collect()) };
        for (job, drawn) in jobs.iter().zip(drawn) {
            let (Some(drawn), Some(map)) = (drawn, self.maps.get_mut(job.id)) else { continue };
            for (x, y, color) in drawn.pixels {
                map.set_color(x as usize, y as usize, color);
            }
            for key in drawn.gone_banners {
                map.remove_banner(&key);
            }
        }
        // Plugins hear of the maps read just now before anyone is sent them.
        self.announce_maps();
        for &(player, id, in_hand, _) in &held {
            self.send_map_news(player, id, in_hand);
        }
        if tick % 10 == 0 {
            self.tick_framed_maps();
        }
    }

    /// Sends a player what of a map they have not been told yet. A map with plugin
    /// renderers is drawn and sent only while the player is `looking` at it.
    fn send_map_news(&mut self, player: i32, id: i32, looking: bool) {
        let Some(&how) = self.maps.plugin.get(&id) else {
            if let Some(packet) = self.maps.get_mut(id).and_then(|m| m.next_update(player, id)) {
                self.send(player, &packet);
            }
            return;
        };
        if !looking || !self.players.contains_key(&player) {
            return;
        }
        let drawing = crate::plugins::maps::render(self, player, id, false);
        let Some(map) = self.maps.get_mut(id) else { return };
        if let Some(drawing) = drawing {
            map.set_drawing(player, drawing);
        }
        if let Some(packet) = map.next_plugin_update(player, id, how.vanilla) {
            self.send(player, &packet);
        }
    }

    /// `Player#sendMap`: the whole map, now.
    pub(crate) fn send_whole_map(&mut self, player: i32, id: i32) {
        if !self.players.contains_key(&player) || self.maps.get_mut(id).is_none() {
            return;
        }
        let plugin = self.maps.plugin.get(&id).copied();
        let drawing = plugin.and_then(|_| crate::plugins::maps::render(self, player, id, true));
        let Some(map) = self.maps.get_mut(id) else { return };
        let was_viewing = map.holders.iter().any(|h| h.player == player);
        map.holder(player);
        // Not only what changed: all of it, markers included.
        map.send_all_to(player);
        if let Some(drawing) = drawing {
            map.set_drawing(player, drawing);
        }
        let packet = match plugin {
            Some(how) => map.next_plugin_update(player, id, how.vanilla),
            None => map.next_update(player, id),
        };
        // Kept a while if they do not hold it, so that nothing is sent twice.
        if !was_viewing {
            map.holder(player).framed_until = self.tick + 20;
        }
        if let Some(packet) = packet {
            self.send(player, &packet);
        }
    }

    /// The maps in item frames, for the players who see the frames.
    fn tick_framed_maps(&mut self) {
        let mut shown = Vec::new();
        for (index, world) in self.worlds.iter().enumerate() {
            for e in world.entities.values() {
                let EntityKind::Hanging(h) = &e.kind else { continue };
                let Some(id) = map_in(&h.item).filter(|_| !e.removed && !e.viewers.is_empty()) else { continue };
                // `Direction.get2DDataValue` times 90; -1 for the floor and ceiling.
                let turn = match h.facing {
                    3 => 0,
                    4 => 1,
                    2 => 2,
                    5 => 3,
                    _ => -1,
                };
                let frame = Frame { pos: h.block, rotation: turn * 90, entity_id: e.id };
                let mut viewers: Vec<i32> = e.viewers.iter().copied().collect();
                viewers.sort_unstable();
                shown.push((index, id, frame, h.item.clone(), viewers));
            }
        }
        for (world, id, frame, item, viewers) in shown {
            let Some(stack) = item.0 else { continue };
            for player in viewers {
                if self.players.get(&player).is_none_or(|p| p.world != world) {
                    continue;
                }
                let Some(map) = self.maps.get_mut(id) else { break };
                carried(map, id, &self.players, &self.worlds, self.tick, player, &stack, Some(frame));
                self.send_map_news(player, id, true);
            }
        }
    }

    /// Writes the changed maps with the first world.
    pub(super) fn save_maps(&mut self) {
        if let Some(storage) = self.worlds.first().and_then(|w| w.storage.clone()) {
            self.maps.save(&storage);
        }
    }
}
