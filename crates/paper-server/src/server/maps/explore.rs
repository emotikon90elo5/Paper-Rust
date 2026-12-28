//! Explorer maps (`ExplorationMapFunction`): cartographers' trades and treasure maps in
//! chests point at the nearest structure of a kind, over an outline of its coasts.
//!
//! Finding a structure can take long, so it is done ahead of time on the worker pool: for
//! the chests with such loot when their chunk loads, and for a cartographer before it takes
//! up the level that offers such maps. A chest opened before the search is done stays shut
//! for that click, and a villager levels up once it is done. Only where the loot cannot wait
//! (a plugin, a hopper, an explosion) is a search made on the spot.
//!
//! While loot is rolled the maps it makes are only held by the [`Explorer`], under numbers
//! below zero; [`Server::keep_explorer_maps`] then gives them their real numbers.

use super::data::{self, MapData};
use super::{map_id, render, set_map_id, Server};
use crate::server::enchanting::set_component;
use crate::vanilla::VanillaData;
use crate::world::generator::Generator;
use crate::world::staged::VanillaGenerator;
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::BlockPos;
use paper_protocol::types::{ItemStack, Slot};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// What a search is for: a chest or a villager (or other merchant).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    Block(usize, BlockPos),
    Entity(usize, i32),
}

/// The arguments of one `exploration_map` item modifier.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Params {
    /// Structure ids or `#tag`s.
    destination: Vec<String>,
    decoration: String,
    zoom: u8,
    radius: i32,
    skip_known: bool,
}

impl Params {
    pub fn parse(f: &Value) -> Params {
        let destination = match &f["destination"] {
            Value::String(s) => vec![s.clone()],
            Value::Array(list) => list.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        };
        Params {
            destination,
            decoration: f["decoration"].as_str().unwrap_or("minecraft:mansion").to_owned(),
            zoom: f["zoom"].as_i64().unwrap_or(2).clamp(0, 4) as u8,
            radius: f["search_radius"].as_i64().unwrap_or(50).clamp(0, 100) as i32,
            skip_known: f["skip_existing_chunks"].as_bool().unwrap_or(true),
        }
    }
}

/// The structure a search found, with the outline its map starts with.
pub struct Found {
    at: paper_worldgen::structure::Located,
    center: (i32, i32),
    colors: Vec<u8>,
}

enum State {
    Running,
    Done(Option<Arc<Found>>),
}

type Results = Arc<Mutex<HashMap<(Owner, Params), State>>>;

/// The searches made and under way.
#[derive(Default, Clone)]
pub struct Searches(Results);

fn structure_ids(vanilla: &VanillaData, names: &[String], depth: u32, out: &mut Vec<String>) {
    for name in names {
        match name.strip_prefix('#') {
            Some(tag) if depth < 8 => {
                let (ns, path) = tag.split_once(':').unwrap_or(("minecraft", tag));
                let Some(json) = vanilla.read_json(&format!("data/{ns}/tags/worldgen/structure/{path}.json")) else { continue };
                let values: Vec<String> =
                    json["values"].as_array().into_iter().flatten().filter_map(|v| v.as_str().or_else(|| v["id"].as_str()).map(str::to_owned)).collect();
                structure_ids(vanilla, &values, depth + 1, out);
            }
            Some(_) => {}
            None => out.push(name.clone()),
        }
    }
}

/// `findNearestMapStructure`, and the outline of the map to it (`renderBiomePreviewMap`).
fn search(generator: &VanillaGenerator, ids: &[String], dimension: &str, at: BlockPos, params: &Params) -> Option<Found> {
    let world = &generator.inner;
    let distance = |l: &paper_worldgen::structure::Located| (f64::from(l.x - at.x)).powi(2) + (f64::from(l.z - at.z)).powi(2);
    let found = ids
        .iter()
        .filter_map(|id| if params.skip_known { world.locate_unexplored(id, at.x, at.z, params.radius) } else { world.locate(id, at.x, at.z, params.radius) })
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    let center = data::center_for(f64::from(found.x), f64::from(found.z), params.zoom);
    let mut map = MapData::new(dimension, center, params.zoom, true, true, false);
    let watery = paper_data::synced::tag("minecraft:worldgen/biome", "minecraft:water_on_map_outlines").unwrap_or(&[]);
    let mut climate = world.climate_sampler();
    let sea = world.sea_level() >> 2;
    render::biome_preview(&mut map, |x, z| watery.contains(&i32::from(world.biome_at_quart_with(&mut climate, x >> 2, sea, z >> 2))));
    Some(Found { at: found, center, colors: map.colors.to_vec() })
}

/// What rolling loot needs to make explorer maps.
pub struct Explorer {
    searches: Searches,
    generator: Arc<dyn Generator>,
    vanilla: Option<Arc<VanillaData>>,
    /// The key of the world the map is of.
    dimension: String,
    at: BlockPos,
    owner: Owner,
    /// The maps made, under the numbers -1, -2, ...
    made: Mutex<Vec<MapData>>,
}

impl Explorer {
    /// The `exploration_map` modifier: points the item at the nearest structure, or leaves
    /// it as it is when there is none.
    pub fn apply(&self, f: &Value, stack: &mut ItemStack) {
        let params = Params::parse(f);
        let Some(generator) = self.generator.staged() else { return };
        let key = (self.owner, params.clone());
        let ready = match self.searches.0.lock().remove(&key) {
            Some(State::Done(found)) => Some(found),
            _ => None,
        };
        let found = ready.unwrap_or_else(|| {
            let Some(vanilla) = self.vanilla.as_ref() else { return None };
            let mut ids = Vec::new();
            structure_ids(vanilla, &params.destination, 0, &mut ids);
            search(generator, &ids, &self.dimension, self.at, &params).map(Arc::new)
        });
        let Some(found) = found else { return };
        if params.skip_known {
            generator.inner.mark_explored(&found.at);
        }
        let mut map = MapData::new(&self.dimension, found.center, params.zoom, true, true, false);
        map.colors.copy_from_slice(&found.colors);
        let mut made = self.made.lock();
        made.push(map);
        set_map_id(stack, -(made.len() as i32));
        // `addTargetDecoration`.
        let target = Compound::new()
            .with("type", Tag::String(params.decoration.clone()))
            .with("x", Tag::Double(f64::from(found.at.x)))
            .with("z", Tag::Double(f64::from(found.at.z)))
            .with("rotation", Tag::Float(180.0));
        let mut data = Vec::new();
        paper_nbt::write_network(&mut data, &Tag::Compound(Compound::new().with("+", Tag::Compound(target))));
        set_component(stack, "minecraft:map_decorations", data);
    }
}

/// The `exploration_map` modifiers anywhere in a loot table or trade.
pub(crate) fn modifiers<'v>(v: &'v Value, out: &mut Vec<&'v Value>) {
    match v {
        Value::Object(o) => {
            if v["type"].as_str().or_else(|| v["function"].as_str()) == Some("minecraft:exploration_map") {
                out.push(v);
            }
            o.values().for_each(|v| modifiers(v, out));
        }
        Value::Array(list) => list.iter().for_each(|v| modifiers(v, out)),
        _ => {}
    }
}

impl Server {
    /// What rolling loot for a chest or a villager at `at` needs to make explorer maps.
    pub(crate) fn explorer(&self, world: usize, owner: Owner, at: BlockPos) -> Explorer {
        let w = &self.worlds[world];
        Explorer {
            searches: self.maps.searches.clone(),
            generator: w.generator.clone(),
            vanilla: self.vanilla.clone(),
            dimension: w.key.clone(),
            at,
            owner,
            made: Mutex::new(Vec::new()),
        }
    }

    /// Gives the maps rolled into `stacks` their numbers.
    pub(crate) fn keep_explorer_maps<'a>(&mut self, explorer: Explorer, stacks: impl Iterator<Item = &'a mut ItemStack>) {
        let made = explorer.made.into_inner();
        if made.is_empty() {
            return;
        }
        let ids: Vec<i32> = made.into_iter().map(|map| self.add_map(map)).collect();
        for stack in stacks {
            if let Some(number) = map_id(stack).filter(|n| *n < 0) {
                if let Some(&id) = ids.get((-1 - number) as usize) {
                    set_map_id(stack, id);
                }
            }
        }
    }

    pub(crate) fn keep_explorer_maps_in(&mut self, explorer: Explorer, slots: &mut [Slot]) {
        self.keep_explorer_maps(explorer, slots.iter_mut().filter_map(|s| s.0.as_mut()));
    }

    /// Starts the searches these modifiers need, if not under way; true when all are done.
    pub(crate) fn search_ahead(&self, world: usize, owner: Owner, at: BlockPos, modifiers: &[&Value]) -> bool {
        let w = &self.worlds[world];
        let (true, Some(vanilla)) = (w.generator.staged().is_some(), self.vanilla.as_ref()) else { return true };
        let mut ready = true;
        for f in modifiers {
            let params = Params::parse(f);
            let key = (owner, params.clone());
            let mut results = self.maps.searches.0.lock();
            match results.get(&key) {
                Some(State::Done(_)) => {}
                Some(State::Running) => ready = false,
                None => {
                    ready = false;
                    results.insert(key.clone(), State::Running);
                    drop(results);
                    let mut ids = Vec::new();
                    structure_ids(vanilla, &params.destination, 0, &mut ids);
                    let (searches, generator, dimension) = (self.maps.searches.clone(), w.generator.clone(), w.key.clone());
                    self.workers().pool.spawn(move || {
                        let found = generator.staged().and_then(|g| search(g, &ids, &dimension, at, &params)).map(Arc::new);
                        searches.0.lock().insert(key, State::Done(found));
                    });
                }
            }
        }
        ready
    }

    /// Whether a container's loot can be rolled without searching on the spot; starts the
    /// searches its explorer maps need.
    pub(crate) fn explorer_loot_ready(&self, world: usize, pos: BlockPos) -> bool {
        let Some(table) = self.block_entity_data(world, pos).and_then(|n| n.string("LootTable")) else { return true };
        let Some(json) = self.loot.table(table) else { return true };
        let mut found = Vec::new();
        modifiers(&json, &mut found);
        found.is_empty() || self.search_ahead(world, Owner::Block(world, pos), pos, &found)
    }

    /// Looks for what the treasure maps in a loaded chunk's chests will point at.
    pub(crate) fn prepare_explorer_loot(&self, world: usize, pos: crate::world::chunk::ChunkPos) {
        let Some(chunk) = self.worlds[world].chunks.get(&pos) else { return };
        let chests: Vec<BlockPos> = chunk
            .block_entities
            .iter()
            .filter(|(_, nbt)| nbt.string("LootTable").is_some())
            .map(|(&(y, z, x), _)| BlockPos::new((pos.x << 4) + i32::from(x), y, (pos.z << 4) + i32::from(z)))
            .collect();
        for chest in chests {
            self.explorer_loot_ready(world, chest);
        }
    }
}
