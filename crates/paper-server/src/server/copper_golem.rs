//! The copper golem's own ways (`CopperGolem`, `TransportItemsBetweenContainers`): it takes
//! up to 16 items out of a copper chest and carries them to a chest or trapped chest that is
//! empty or holds the same item; it oxidises, can be waxed, scraped and shorn, and once
//! fully oxidised sets into a statue, which an axe brings back to life. It presses nothing.
//!
//! What it carries is its main hand's item, saved with it and dropped whenever it dies or
//! becomes a statue. Items only ever change places within one tick.

use super::containers::ContainerBlock;
use super::doors::{DOOR_OPEN, DOOR_SHUT};
use super::entities::{max_stack, same_item};
use super::mobs::{find_path, SpawnReason};
use super::survival::category;
use super::Server;
use crate::config::GameMode;
use crate::world::entity::{Entity, Vec3};
use paper_data::{blocks, items};
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::play;
use paper_protocol::text::Component;
use paper_protocol::types::Slot;
use rand::Rng;

pub const COPPER_GOLEM: &str = "minecraft:copper_golem";
/// Copper golems go through doors (`setCanOpenDoors`).
const DOORS: u8 = DOOR_OPEN | DOOR_SHUT;
/// Where its poppy sits (`EQUIPMENT_SLOT_ANTENNA`, the saddle's place).
const ANTENNA: usize = 7;
/// `nextWeatheringTick`: not set yet, and waxed.
const UNSET: i64 = -1;
const WAXED: i64 = -2;
/// Ticks between two stages of oxidation.
const WEATHERING: std::ops::RangeInclusive<i64> = 504_000..=552_000;
/// The chance each tick that a fully oxidised golem sets into a statue.
const STATUE_CHANCE: f32 = 0.0058;
/// `TransportItemsBetweenContainers`: how far it looks, how many it takes at once, how long
/// it spends at a chest (and when it makes its noise), how long it rests when there is
/// nothing to do, and how many chests it remembers, for how long.
const SEARCH: (i32, i32) = (32, 8);
const CARRIES: i32 = 16;
const INTERACTION: i32 = 60;
const SOUND_AT: i32 = 9;
const COOLDOWN: i32 = 140;
const VISITED: usize = 10;
const UNREACHABLE: usize = 50;
const MEMORY: i32 = 6000;

/// What it does at the chest it is at (`ContainerInteractionState`); the number is also its
/// `CopperGolemState` for the client's animation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interaction {
    Get = 1,
    GetNothing = 2,
    Drop = 3,
    DropNothing = 4,
}

impl Interaction {
    fn sound(self) -> &'static str {
        match self {
            Interaction::Get => "minecraft:entity.copper_golem.no_item_get",
            Interaction::GetNothing => "minecraft:entity.copper_golem.no_item_no_get",
            Interaction::Drop => "minecraft:entity.copper_golem.item_drop",
            Interaction::DropNothing => "minecraft:entity.copper_golem.item_no_drop",
        }
    }
}

/// What a copper golem has beyond other mobs. Only its next oxidation is saved (its stage is
/// its `variant`, what it carries is its equipment).
#[derive(Clone, Debug)]
pub struct CopperBrain {
    /// The world's time of its next stage ([`UNSET`], or [`WAXED`]).
    pub next_weathering: i64,
    /// The `CopperGolemState` the client animates.
    pub state: i32,
    /// The chest it is going to, or is at.
    pub target: Option<BlockPos>,
    interaction: Option<Interaction>,
    ticks: i32,
    /// Ticks until it looks for a chest again.
    pub cooldown: i32,
    visited: Vec<BlockPos>,
    unreachable: Vec<BlockPos>,
    /// The age at which it forgets which chests it has tried.
    forget_at: i32,
    /// The chest whose lid it holds up.
    opened: Option<BlockPos>,
}

impl Default for CopperBrain {
    fn default() -> Self {
        Self { next_weathering: UNSET, state: 0, target: None, interaction: None, ticks: 0, cooldown: 0, visited: Vec::new(), unreachable: Vec::new(), forget_at: 0, opened: None }
    }
}

/// The brain of a mob that is a copper golem.
pub(crate) fn brain_of(name: &str) -> Option<Box<CopperBrain>> {
    (name == COPPER_GOLEM).then(Default::default)
}

fn block_name(state: u32) -> &'static str {
    blocks::block_of_state(state).name
}

/// Whether a golem with its hands empty, or full, wants this block.
fn wanted(state: u32, carrying: bool) -> bool {
    let name = block_name(state);
    if carrying {
        matches!(name, "minecraft:chest" | "minecraft:trapped_chest")
    } else {
        name.ends_with("copper_chest")
    }
}

fn centre(pos: BlockPos) -> Vec3 {
    Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)
}

/// Whether a golem standing with its feet at `at` can reach a chest from `range` away: its
/// box, raised by half its height, meets the chest's, widened by the range.
fn reaches(at: Vec3, chest: BlockPos, range: f64, width: f64, height: f64) -> bool {
    let half = width / 2.0;
    let (low, high) = (at.y, at.y + height);
    let overlaps = |a: f64, b: f64, c: f64, d: f64| a < d && c < b;
    let (x, y, z) = (chest.x as f64, chest.y as f64, chest.z as f64);
    overlaps(at.x - half, at.x + half, x + 0.0625 - range, x + 0.9375 + range)
        && overlaps(low, high, y - 0.5, y + 0.875 + 0.5)
        && overlaps(at.z - half, at.z + half, z + 0.0625 - range, z + 0.9375 + range)
}

impl Server {
    fn copper_mut(&mut self, world: usize, id: i32) -> Option<&mut CopperBrain> {
        self.worlds[world].entities.get_mut(&id)?.mob_mut()?.copper.as_deref_mut()
    }

    fn set_golem_state(&mut self, world: usize, id: i32, state: i32) {
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        if let Some(c) = e.mob_mut().and_then(|m| m.copper.as_deref_mut()) {
            if c.state != state {
                c.state = state;
                e.metadata_dirty = true;
            }
        }
    }

    fn golem_sound(&mut self, world: usize, id: i32, sound: &str, category: i32) {
        let Some(e) = self.worlds[world].entities.get(&id).filter(|e| !e.flags.silent) else { return };
        self.play_sound(world, e.pos, sound, category, 1.0, 1.0, None);
    }

    /// Oxidation (`updateWeathering`). Returns whether it turned into a statue.
    pub(super) fn copper_golem_weathers(&mut self, world: usize, id: i32) -> bool {
        let now = self.worlds[world].age as i64;
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return false };
        let pos = e.pos;
        let Some(m) = e.mob_mut() else { return false };
        let weather = m.variant;
        let Some(c) = m.copper.as_deref_mut() else { return false };
        if c.next_weathering == WAXED {
            return false;
        }
        let mut rng = rand::thread_rng();
        if c.next_weathering == UNSET {
            c.next_weathering = now + rng.gen_range(WEATHERING);
            return false;
        }
        if weather < 3 {
            if now >= c.next_weathering {
                c.next_weathering = if weather == 2 { 0 } else { c.next_weathering + rng.gen_range(WEATHERING) };
                m.variant += 1;
                e.metadata_dirty = true;
            }
            return false;
        }
        let at = BlockPos::new(pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32);
        if rng.gen::<f32>() > STATUE_CHANCE || !self.worlds[world].block_at(at.x, at.y, at.z).is_some_and(blocks::is_air) {
            return false;
        }
        self.golem_to_statue(world, id, at)
    }

    /// `turnToStatue`: the statue block takes its place, and what it held falls.
    fn golem_to_statue(&mut self, world: usize, id: i32, at: BlockPos) -> bool {
        let Some(e) = self.worlds[world].entities.get(&id) else { return false };
        let (yaw, name) = (e.yaw, e.custom_name.clone());
        let facing = ["south", "west", "north", "east"][((yaw / 90.0 + 0.5).floor() as i32).rem_euclid(4) as usize];
        let poses = ["standing", "sitting", "running", "star"];
        let pose = poses[rand::thread_rng().gen_range(0..poses.len())];
        let Some(statue) = blocks::default_state("minecraft:oxidized_copper_golem_statue") else { return false };
        let statue = blocks::with_property(statue, "facing", facing).unwrap_or(statue);
        let statue = blocks::with_property(statue, "copper_golem_pose", pose).unwrap_or(statue);
        self.golem_close(world, id);
        self.set_block_and_update(world, at, statue);
        if let Some(name) = name {
            self.set_block_entity_value(world, at, "components", Tag::Compound(Compound::new().with("minecraft:custom_name", name.to_nbt())));
        }
        self.golem_sound(world, id, "minecraft:entity.copper_golem_become_statue", category::NEUTRAL);
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return true };
        let pos = e.pos;
        e.removed = true;
        let held: Vec<Slot> = e.mob_mut().map(|m| m.equipment.iter_mut().map(std::mem::take).filter(|s| !s.is_empty()).collect()).unwrap_or_default();
        for stack in held {
            self.spawn_item(world, pos, stack, Vec3::new(0.0, 0.2, 0.0), 10);
        }
        true
    }

    /// An axe or honeycomb used on a golem statue. An axe brings a clean one back to life
    /// (`WeatheringCopperGolemStatueBlock.useItemOn`), and otherwise scrapes off its wax or a
    /// stage of oxidation; honeycomb waxes it. Returns whether the click was used.
    pub(super) fn use_on_golem_statue(&mut self, id: i32, slot: usize, world: usize, pos: BlockPos, state: u32, item: &str) -> bool {
        let block = block_name(state);
        let Some(bare) = block.strip_prefix("minecraft:") else { return false };
        let (waxed, bare) = match bare.strip_prefix("waxed_") {
            Some(rest) => (true, rest),
            None => (false, bare),
        };
        let stage = ["exposed_", "weathered_", "oxidized_"].iter().position(|s| bare.starts_with(s)).map_or(0, |i| i + 1);
        let named = |waxed: bool, stage: usize| format!("minecraft:{}{}copper_golem_statue", if waxed { "waxed_" } else { "" }, ["", "exposed_", "weathered_", "oxidized_"][stage]);
        let creative = self.players.get(&id).is_some_and(|p| p.game_mode == GameMode::Creative);
        let axe = item.ends_with("_axe");
        let (next, sound, event) = if item == "minecraft:honeycomb" && !waxed {
            (named(true, stage), "minecraft:item.honeycomb.wax_on", 3003)
        } else if axe && waxed {
            (named(false, stage), "minecraft:item.axe.wax_off", 3004)
        } else if axe && stage > 0 {
            (named(false, stage - 1), "minecraft:item.axe.scrape", 3005)
        } else if axe {
            return self.revive_statue(id, slot, world, pos, state, creative);
        } else {
            return false;
        };
        let Some(mut new) = blocks::default_state(&next) else { return false };
        for property in ["facing", "copper_golem_pose", "waterlogged"] {
            if let Some(value) = blocks::property(state, property) {
                new = blocks::with_property(new, property, value).unwrap_or(new);
            }
        }
        // Replacing the block would drop what its block entity keeps: it is carried over.
        let (chunk, key) = (crate::world::chunk::ChunkPos::of_block(pos.x, pos.z), (pos.y, (pos.z & 15) as u8, (pos.x & 15) as u8));
        let kept = self.worlds[world].chunks.get(&chunk).and_then(|c| c.block_entities.get(&key)).and_then(|n| n.get("components")).cloned();
        self.set_block_and_update(world, pos, new);
        if let Some(components) = kept {
            self.set_block_entity_value(world, pos, "components", components);
        }
        self.play_sound(world, centre(pos), sound, category::BLOCKS, 1.0, 1.0, None);
        self.broadcast_level_event(world, event, pos, 0, false);
        if axe && !creative {
            self.wear_hand(id, slot);
        } else if !creative {
            let Some(mut left) = self.players.get(&id).map(|p| p.inventory[slot].clone()) else { return true };
            if let Some(s) = left.0.as_mut() {
                s.count -= 1;
            }
            let left = if left.0.as_ref().is_some_and(|s| s.count <= 0) { Slot::EMPTY } else { left };
            self.set_inventory_slot(id, slot, left);
        }
        true
    }

    fn wear_hand(&mut self, id: i32, slot: usize) {
        self.wear_player_item(id, slot, 1, false);
        if let Some(tool) = self.players.get(&id).map(|p| p.inventory[slot].clone()) {
            self.set_inventory_slot(id, slot, tool);
        }
    }

    /// The statue becomes a golem again, unless plugins refuse it: then the statue stays.
    fn revive_statue(&mut self, id: i32, slot: usize, world: usize, pos: BlockPos, state: u32, creative: bool) -> bool {
        let name = self
            .block_entity_data(world, pos)
            .and_then(|n| n.compound("components"))
            .and_then(|c| c.get("minecraft:custom_name"))
            .map(Component::from_nbt);
        let at = Vec3::new(pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5);
        let yaw = match blocks::property(state, "facing") {
            Some("west") => 90.0,
            Some("north") => 180.0,
            Some("east") => 270.0,
            _ => 0.0,
        };
        let Some(golem) = self.spawn_mob(world, COPPER_GOLEM, at, SpawnReason::Built) else { return true };
        let Some(e) = self.worlds[world].entities.get_mut(&golem).filter(|e| !e.removed) else { return true };
        (e.yaw, e.head_yaw, e.custom_name) = (yaw, yaw, name);
        if let Some(m) = e.mob_mut() {
            m.persistent = true;
        }
        self.set_block_and_update(world, pos, blocks::AIR);
        self.play_sound(world, at, "minecraft:item.axe.scrape", category::BLOCKS, 1.0, 1.0, None);
        if !creative {
            self.wear_hand(id, slot);
        }
        true
    }

    /// Right-click on a copper golem (`CopperGolem.mobInteract`): an empty hand takes what it
    /// carries (it is thrown to the player), honeycomb waxes it, an axe takes off the wax or
    /// a stage of oxidation, and shears take its poppy. Returns whether the click was used.
    pub(super) fn copper_golem_interact(&mut self, id: i32, world: usize, target: i32, hand: i32) -> bool {
        let slot = self.hand_slot(id, hand);
        let Some(p) = self.players.get(&id) else { return false };
        let (player_at, creative) = (Vec3::new(p.loc.x, p.loc.y, p.loc.z), p.game_mode == GameMode::Creative);
        let held = p.inventory[slot].0.as_ref().map(|s| items::get(s.item as u32).map_or("", |i| i.name));
        let Some(e) = self.worlds[world].entities.get_mut(&target) else { return false };
        let pos = e.pos;
        let eye = e.eye_pos();
        let Some(m) = e.mob_mut() else { return false };
        let weather = m.variant;
        let Some(next) = m.copper.as_deref().map(|c| c.next_weathering) else { return false };
        let Some(item) = held else {
            if m.equipment[0].is_empty() {
                return false;
            }
            // Out of its hand first, and back if plugins keep the item from appearing.
            let stack = std::mem::take(&mut m.equipment[0]);
            e.equipment_dirty = true;
            let from = Vec3::new(eye.x, eye.y - 0.3, eye.z);
            let throw = player_at.sub(pos).normalize().scale(0.3);
            if self.spawn_item(world, from, stack.clone(), Vec3::new(throw.x, throw.y + 0.1, throw.z), 10).is_none() {
                if let Some(e) = self.worlds[world].entities.get_mut(&target) {
                    if let Some(m) = e.mob_mut() {
                        m.equipment[0] = stack;
                    }
                    e.equipment_dirty = true;
                }
            }
            return true;
        };
        if item == "minecraft:shears" {
            let poppy = paper_data::synced::tag("minecraft:item", "minecraft:shearable_from_copper_golem");
            if !m.equipment[ANTENNA].0.as_ref().is_some_and(|s| poppy.is_some_and(|ids| ids.contains(&s.item))) {
                return false;
            }
            let stack = std::mem::take(&mut m.equipment[ANTENNA]);
            e.equipment_dirty = true;
            self.golem_sound(world, target, "minecraft:entity.copper_golem.shear", category::PLAYERS);
            self.spawn_item(world, Vec3::new(pos.x, pos.y + 1.5, pos.z), stack, Vec3::new(0.0, 0.2, 0.0), 10);
            if !creative {
                self.wear_hand(id, slot);
            }
            return true;
        }
        let axe = item.ends_with("_axe");
        let (next, weather, sound, event) = if item == "minecraft:honeycomb" && next != WAXED {
            (WAXED, weather, "minecraft:item.honeycomb.wax_on", 3003)
        } else if axe && next == WAXED {
            (UNSET, weather, "minecraft:item.axe.scrape", 3004)
        } else if axe && weather > 0 {
            (UNSET, weather - 1, "minecraft:item.axe.scrape", 3005)
        } else {
            return false;
        };
        m.variant = weather;
        if let Some(c) = m.copper.as_deref_mut() {
            c.next_weathering = next;
        }
        e.metadata_dirty = true;
        self.play_sound(world, pos, sound, category::BLOCKS, 1.0, 1.0, None);
        self.broadcast_level_event(world, event, BlockPos::new(pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32), 0, false);
        if axe && !creative {
            self.wear_hand(id, slot);
        } else if !axe {
            self.use_held(id, hand);
        }
        true
    }

    /// Lightning scrapes a stage of oxidation off it (`CopperGolem.thunderHit`).
    pub(super) fn copper_golem_struck(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let Some(m) = e.mob_mut() else { return };
        if m.copper.is_none() || m.variant == 0 {
            return;
        }
        m.variant -= 1;
        if let Some(c) = m.copper.as_deref_mut() {
            c.next_weathering = UNSET;
        }
        e.metadata_dirty = true;
    }

    /// Whether another golem has this chest, or its other half, open.
    fn chest_taken(&self, world: usize, id: i32, positions: &[BlockPos]) -> bool {
        positions.iter().any(|pos| {
            let at = centre(*pos);
            let reach = Vec3::new(4.0, 4.0, 4.0);
            self.worlds[world].entities_in(&crate::world::entity::Aabb::new(at.sub(reach), at.add(reach))).into_iter().any(|o| {
                o != id && self.worlds[world].entities.get(&o).and_then(|e| e.mob()).and_then(|m| m.copper.as_deref()).is_some_and(|c| c.opened.is_some_and(|p| positions.contains(&p)))
            })
        })
    }

    /// The lid of a chest rises or falls for a golem, with the sound, and sculk hears it.
    fn golem_lid(&mut self, world: usize, id: i32, pos: BlockPos, open: bool) {
        let Some((ContainerBlock::Chest, positions)) = self.container_positions(world, pos) else { return };
        let viewers = self.players.values().filter(|p| p.world == world && matches!(&p.open_menu, Some(m) if matches!(&m.kind, super::containers::MenuKind::Container { positions: theirs, .. } if theirs.iter().any(|t| positions.contains(t))))).count();
        let count = (viewers + open as usize).min(255) as u8;
        for p in &positions {
            let Some(state) = self.worlds[world].block_at(p.x, p.y, p.z) else { continue };
            let block = blocks::block_id_of_state(state) as i32;
            self.broadcast_to_chunk_viewers(world, crate::world::chunk::ChunkPos::of_block(p.x, p.z), &play::BlockEvent { pos: *p, action: 1, param: count, block: VarInt(block) });
        }
        if viewers == 0 {
            self.play_sound_at(world, pos, if open { "minecraft:block.chest.open" } else { "minecraft:block.chest.close" }, 0.5);
            self.game_event(world, if open { "minecraft:container_open" } else { "minecraft:container_close" }, centre(pos), Some(id), None);
        }
    }

    /// Lets go of the chest whose lid it holds up (also when it dies).
    pub(super) fn golem_close(&mut self, world: usize, id: i32) {
        if let Some(pos) = self.copper_mut(world, id).and_then(|c| c.opened.take()) {
            self.golem_lid(world, id, pos, false);
        }
    }

    /// Gives up on the chest it was after (`stopTargetingCurrentTarget`).
    fn golem_give_up(&mut self, world: usize, id: i32) {
        self.golem_close(world, id);
        self.set_golem_state(world, id, 0);
        let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) else { return };
        m.brain.path.clear();
        m.brain.look_at = None;
        if let Some(c) = m.copper.as_deref_mut() {
            (c.target, c.interaction, c.ticks) = (None, None, 0);
        }
    }

    /// Nothing to do: it forgets the chests it tried and rests (`enterCooldown...`).
    fn golem_rest(&mut self, world: usize, id: i32) {
        self.golem_give_up(world, id);
        if let Some(c) = self.copper_mut(world, id) {
            c.cooldown = COOLDOWN;
            c.visited.clear();
            c.unreachable.clear();
        }
    }

    /// A copper golem's turn, before it moves.
    pub(super) fn tick_copper_golem(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let (pos, age) = (e.pos, e.age);
        let Some(m) = e.mob_mut() else { return };
        // Hurt, it runs about instead of fighting back (`AnimalPanic`).
        if m.brain.target.take().is_some() {
            m.brain.panic_ticks = 60 + rand::thread_rng().gen_range(0..40);
            m.brain.path.clear();
        }
        if m.brain.panic_ticks > 0 {
            m.brain.panic_ticks -= 1;
            m.brain.speed_factor = 1.5;
            if m.brain.path.is_empty() {
                self.golem_stroll(world, id, 5);
            }
            if self.copper_mut(world, id).is_some_and(|c| c.target.is_some()) {
                self.golem_give_up(world, id);
                self.golem_stroll(world, id, 5);
            }
            return;
        }
        m.brain.speed_factor = 1.0;
        let Some(c) = m.copper.as_deref_mut() else { return };
        if age >= c.forget_at {
            c.visited.clear();
            c.unreachable.clear();
        }
        if c.cooldown > 0 {
            c.cooldown -= 1;
            if m.brain.path.is_empty() && rand::thread_rng().gen_range(0..90) == 0 {
                self.golem_stroll(world, id, 2);
            }
            return;
        }
        let carrying = !m.equipment[0].is_empty();
        let target = c.target;
        // A chest that went, changed or was covered up is given up.
        let fine = |p: BlockPos| {
            let block = self.worlds[world].block_at(p.x, p.y, p.z);
            let covered = self.worlds[world].block_at(p.x, p.y + 1, p.z).is_some_and(|s| blocks::flags(s) & blocks::FLAG_FULL_CUBE != 0);
            block.is_some_and(|s| wanted(s, carrying)) && !covered
        };
        let Some(chest) = target.filter(|t| fine(*t)) else {
            if target.is_some() {
                self.golem_give_up(world, id);
            }
            self.golem_find_chest(world, id);
            return;
        };
        let Some((_, positions)) = self.container_positions(world, chest) else { return };
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let (width, height) = (e.info.width as f64, e.info.height as f64);
        let Some(m) = e.mob() else { return };
        let (walking, interaction) = (!m.brain.path.is_empty(), m.copper.as_deref().and_then(|c| c.interaction));
        let within = |range: f64| reaches(pos, chest, range, width, height);
        if let Some(interaction) = interaction {
            if !within(2.0) {
                self.golem_close(world, id);
                self.set_golem_state(world, id, 0);
                if let Some(c) = self.copper_mut(world, id) {
                    (c.interaction, c.ticks) = (None, 0);
                }
                return;
            }
            self.golem_at_chest(world, id, chest, interaction);
        } else if within(3.0) && self.chest_taken(world, id, &positions) {
            // It waits its turn.
            if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
                m.brain.path.clear();
                m.brain.look_at = Some(centre(chest));
            }
        } else if within(if walking { 0.5 } else { 1.0 }) {
            let items = self.golem_chest_items(world, chest);
            let interaction = match self.worlds[world].entities.get(&id).and_then(|e| e.mob()).map(|m| m.equipment[0].0.clone()) {
                Some(Some(held)) if items.iter().all(Slot::is_empty) || items.iter().any(|s| s.0.as_ref().is_some_and(|s| s.item == held.item)) => Interaction::Drop,
                Some(Some(_)) => Interaction::DropNothing,
                Some(None) if items.iter().all(Slot::is_empty) => Interaction::GetNothing,
                _ => Interaction::Get,
            };
            if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
                m.brain.path.clear();
                if let Some(c) = m.copper.as_deref_mut() {
                    (c.interaction, c.ticks) = (Some(interaction), 0);
                }
            }
        } else if !walking {
            self.golem_walk_to(world, id, chest);
        }
    }

    /// Walks a few blocks any way.
    fn golem_stroll(&mut self, world: usize, id: i32, range: i32) {
        let Some(pos) = self.worlds[world].entities.get(&id).map(|e| e.pos) else { return };
        let mut rng = rand::thread_rng();
        let from = (pos.x.floor() as i32, (pos.y + 0.01).floor() as i32, pos.z.floor() as i32);
        let to = (from.0 + rng.gen_range(-range..=range), from.1, from.2 + rng.gen_range(-range..=range));
        let path = find_path(&self.worlds[world], from, to, 1, 64, DOORS);
        if let (Some(path), Some(m)) = (path, self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut())) {
            m.brain.path = path;
            m.brain.path_ticks = 0;
        }
    }

    /// Sets off towards its chest, or notes that it cannot get there.
    fn golem_walk_to(&mut self, world: usize, id: i32, chest: BlockPos) {
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        if !e.on_ground {
            return;
        }
        let (pos, width, height) = (e.pos, e.info.width as f64, e.info.height as f64);
        let from = (pos.x.floor() as i32, (pos.y + 0.01).floor() as i32, pos.z.floor() as i32);
        let w = &self.worlds[world];
        let path = find_path(w, from, (chest.x, chest.y, chest.z), 1, 1000, DOORS);
        // Where the path ends it must reach the chest and see one of its sides.
        let end = path.as_ref().and_then(|p| p.last()).map_or(pos, |n| Vec3::new(n.0 as f64 + 0.5, n.1 as f64, n.2 as f64 + 0.5));
        let eye = Vec3::new(end.x, end.y + height / 2.0, end.z);
        let seen = [(0.5, 0.0, 0.0), (-0.5, 0.0, 0.0), (0.0, 0.375, 0.0), (0.0, -0.5, 0.0), (0.0, 0.0, 0.5), (0.0, 0.0, -0.5)]
            .iter()
            .any(|&(x, y, z)| super::combat::clip_blocks(w, eye, centre(chest).add(Vec3::new(x * 0.8, y * 0.8, z * 0.8))).is_none_or(|(_, hit)| hit == chest));
        match path.filter(|_| reaches(end, chest, 1.0, width, height) && seen) {
            Some(path) => {
                if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
                    m.brain.path = path;
                    m.brain.path_ticks = 0;
                    m.brain.look_at = None;
                }
            }
            None => {
                self.golem_give_up(world, id);
                if let Some(c) = self.copper_mut(world, id) {
                    c.visited.retain(|p| *p != chest);
                    c.unreachable.push(chest);
                    if c.unreachable.len() > UNREACHABLE {
                        c.cooldown = COOLDOWN;
                        c.unreachable.clear();
                    }
                }
            }
        }
    }

    /// Picks the nearest chest it wants and has not tried (`getTransportTarget`).
    fn golem_find_chest(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let pos = e.pos;
        let Some(m) = e.mob() else { return };
        let Some(c) = m.copper.as_deref() else { return };
        let carrying = !m.equipment[0].is_empty();
        let at = (pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32);
        let tried = |p: BlockPos| c.visited.contains(&p) || c.unreachable.contains(&p);
        let w = &self.worlds[world];
        let mut best: Option<(f64, BlockPos)> = None;
        let reach = SEARCH.0 / 16 + 1;
        for cx in (at.0 >> 4) - reach..=(at.0 >> 4) + reach {
            for cz in (at.2 >> 4) - reach..=(at.2 >> 4) + reach {
                let chunk_pos = crate::world::chunk::ChunkPos { x: cx, z: cz };
                let Some(chunk) = w.chunks.get(&chunk_pos) else { continue };
                for (&(y, z, x), nbt) in &chunk.block_entities {
                    let p = BlockPos::new((cx << 4) + x as i32, y, (cz << 4) + z as i32);
                    if (p.x - at.0).abs() > SEARCH.0 || (p.z - at.2).abs() > SEARCH.0 || (p.y - at.1).abs() > SEARCH.1 {
                        continue;
                    }
                    let distance = centre(p).distance_squared(pos);
                    // (The order of block entities is not kept: ties go by position.)
                    if best.is_some_and(|(d, b)| (d, b.x, b.y, b.z) <= (distance, p.x, p.y, p.z)) {
                        continue;
                    }
                    if !w.block_at(p.x, p.y, p.z).is_some_and(|s| wanted(s, carrying)) || nbt.get("lock").is_some() {
                        continue;
                    }
                    if self.container_positions(world, p).is_some_and(|(_, halves)| halves.into_iter().any(tried)) {
                        continue;
                    }
                    best = Some((distance, p));
                }
            }
        }
        let Some((_, chest)) = best else {
            self.golem_rest(world, id);
            return;
        };
        let age = e.age;
        let Some(c) = self.copper_mut(world, id) else { return };
        c.visited.push(chest);
        c.forget_at = age + MEMORY;
        if c.visited.len() > VISITED {
            self.golem_rest(world, id);
        } else {
            c.target = Some(chest);
        }
    }

    /// The slots of a chest, both halves of a double one, loot rolled first.
    fn golem_chest_items(&mut self, world: usize, pos: BlockPos) -> Vec<Slot> {
        let Some((_, positions)) = self.container_positions(world, pos) else { return Vec::new() };
        positions
            .into_iter()
            .flat_map(|p| {
                self.unpack_loot(world, p);
                self.container_items(world, p)
            })
            .collect()
    }

    /// Its time at the chest: the lid goes up, it makes its noise, and at the end the items
    /// change places.
    fn golem_at_chest(&mut self, world: usize, id: i32, chest: BlockPos, interaction: Interaction) {
        let Some(c) = self.copper_mut(world, id) else { return };
        c.ticks += 1;
        let ticks = c.ticks;
        if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
            m.brain.path.clear();
            m.brain.look_at = Some(centre(chest));
        }
        if ticks == 1 {
            if let Some(c) = self.copper_mut(world, id) {
                c.opened = Some(chest);
            }
            self.golem_lid(world, id, chest, true);
            self.set_golem_state(world, id, interaction as i32);
        }
        if ticks == SOUND_AT {
            self.golem_sound(world, id, interaction.sound(), category::NEUTRAL);
        }
        if ticks < INTERACTION {
            return;
        }
        self.golem_close(world, id);
        let done = self.golem_move_items(world, id, chest);
        self.golem_give_up(world, id);
        if done {
            if let Some(c) = self.copper_mut(world, id) {
                c.visited.clear();
                c.unreachable.clear();
            }
        }
    }

    /// Takes the first stack's worth out of the chest into its empty hand, or puts what it
    /// holds into the chest. Returns whether it got what it came for.
    fn golem_move_items(&mut self, world: usize, id: i32, chest: BlockPos) -> bool {
        let Some((_, positions)) = self.container_positions(world, chest) else { return false };
        let mut items = self.golem_chest_items(world, chest);
        let Some(m) = self.worlds[world].entities.get(&id).and_then(|e| e.mob()) else { return false };
        let mut hand = m.equipment[0].clone();
        let mut changed = Vec::new();
        let done = match hand.0.clone() {
            None => match items.iter().position(|s| !s.is_empty()) {
                Some(i) => {
                    if let Some(stack) = items[i].0.clone() {
                        let taken = stack.count.min(CARRIES);
                        hand = Slot(Some(stack.with_count(taken)));
                        items[i] = if stack.count > taken { Slot(Some(stack.with_count(stack.count - taken))) } else { Slot::EMPTY };
                        changed.push(i);
                    }
                    true
                }
                None => false,
            },
            Some(mut held) => {
                // As vanilla's: a chest that holds other things only is left alone.
                if items.iter().any(|s| !s.is_empty()) && !items.iter().any(|s| s.0.as_ref().is_some_and(|s| s.item == held.item)) {
                    return false;
                }
                for (i, slot) in items.iter_mut().enumerate() {
                    if held.count <= 0 {
                        break;
                    }
                    match slot.0.as_mut() {
                        None => {
                            *slot = Slot(Some(held.clone()));
                            held.count = 0;
                            changed.push(i);
                        }
                        Some(there) if same_item(there, &held) && there.count < max_stack(there) => {
                            let moved = (max_stack(there) - there.count).min(held.count);
                            there.count += moved;
                            held.count -= moved;
                            changed.push(i);
                        }
                        _ => {}
                    }
                }
                hand = if held.count > 0 { Slot(Some(held)) } else { Slot::EMPTY };
                hand.is_empty()
            }
        };
        if changed.is_empty() {
            return done;
        }
        if let Some(e) = self.worlds[world].entities.get_mut(&id) {
            if let Some(m) = e.mob_mut() {
                m.equipment[0] = hand;
            }
            e.equipment_dirty = true;
        }
        let per = items.len() / positions.len();
        for (i, p) in positions.iter().enumerate() {
            if changed.iter().any(|c| c / per == i) {
                self.set_container_items(world, *p, &items[i * per..(i + 1) * per]);
            }
        }
        self.broadcast_container_slots(-1, world, &positions, &items, &changed);
        done
    }
}

/// Its client metadata: the animation it plays.
pub(super) fn state_of(e: &Entity) -> Option<i32> {
    e.mob().and_then(|m| m.copper.as_deref()).map(|c| c.state)
}
