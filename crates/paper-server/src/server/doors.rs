//! Mobs and doors. Villagers, piglins and copper golems walk through closed wooden and
//! copper doors (`minecraft:mob_interactable_doors`), open them and shut them behind them
//! (vanilla's `InteractWithDoor`); zombies that can, break them on hard (`BreakDoorGoal`).
//!
//! Vindicators only use doors during a raid, and there are no raids yet.

use super::Server;
use crate::config::Difficulty;
use crate::world::block_updates::state::kind;
use crate::world::block_updates::{doors, Kind, Level};
use crate::world::entity::{Mob, Vec3};
use paper_data::blocks;
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::{encode_packet, play};
use rand::Rng;
use std::collections::HashMap;

/// What the pathfinder may take a mob through (see `mobs::find_path`): an open door, a shut
/// one that opens by hand, and whether the way through it runs along x (else along z).
pub(super) const DOOR_OPEN: u8 = 4;
pub(super) const DOOR_SHUT: u8 = 8;
pub(super) const DOOR_ALONG_X: u8 = 16;

/// Ticks a `BreakDoorGoal` takes.
const BREAK_TIME: i32 = 240;
/// Widest mob that fits through a doorway.
const DOORWAY: f32 = 0.8;

#[derive(Default)]
pub(crate) struct Memory {
    mobs: HashMap<(usize, i32), Doorman>,
    breaking: HashMap<(usize, i32), Breaking>,
}

#[derive(Default)]
struct Doorman {
    /// Lower halves of the doors it opened or went through (`DOORS_TO_CLOSE`).
    to_close: Vec<BlockPos>,
    /// Ticks until it tries again a door plugins kept shut.
    refused: i32,
}

struct Breaking {
    /// The upper half, as `DoorInteractGoal.doorPos`.
    door: BlockPos,
    time: i32,
    progress: i32,
}

/// The door bits of a block state.
pub(super) fn path_bits(state: u32) -> u8 {
    let Kind::Door { by_hand } = kind(state) else { return 0 };
    let bit = if blocks::property(state, "open") == Some("true") {
        DOOR_OPEN
    } else if by_hand {
        DOOR_SHUT
    } else {
        return 0;
    };
    bit | if matches!(blocks::property(state, "facing"), Some("east" | "west")) { DOOR_ALONG_X } else { 0 }
}

fn uses_doors(name: &str) -> bool {
    matches!(name, "minecraft:villager" | "minecraft:piglin" | "minecraft:piglin_brute" | "minecraft:copper_golem")
}

/// Zombies of the kinds that may be able to break doors (`Zombie` and its subclasses).
pub(crate) fn is_zombie(name: &str) -> bool {
    matches!(name, "minecraft:zombie" | "minecraft:husk" | "minecraft:drowned" | "minecraft:zombie_villager" | "minecraft:zombified_piglin")
}

/// The doors a mob's path may lead through.
pub(super) fn path_doors(name: &str, width: f32, can_break: bool) -> u8 {
    let open = if width <= DOORWAY { DOOR_OPEN } else { 0 };
    open | if uses_doors(name) || can_break { DOOR_SHUT } else { 0 }
}

/// Whether the door at `pos` is one mobs open and zombies break (not iron).
fn hand_door(state: u32) -> bool {
    matches!(kind(state), Kind::Door { by_hand: true })
}

fn open(state: u32) -> bool {
    blocks::property(state, "open") == Some("true")
}

fn pos_of(node: (i32, i32, i32)) -> BlockPos {
    BlockPos::new(node.0, node.1, node.2)
}

fn centre(pos: BlockPos) -> Vec3 {
    Vec3::new(pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5)
}

impl Server {
    /// `DifficultyInstance.getSpecialMultiplier` (the time players have spent in a chunk is
    /// not counted, as it is not tracked).
    fn special_multiplier(&self, world: usize) -> f32 {
        let difficulty = self.difficulty;
        if difficulty == Difficulty::Peaceful {
            return 0.0;
        }
        let w = &self.worlds[world];
        let time = ((w.day_time as f32 - 72000.0) / 1_440_000.0).clamp(0.0, 1.0) * 0.25;
        let mut local = (super::mobs::moon_brightness(w) * 0.25).clamp(0.0, time);
        if difficulty == Difficulty::Easy {
            local *= 0.5;
        }
        let effective = difficulty as i32 as f32 * (0.75 + time + local);
        ((effective - 2.0) / 2.0).clamp(0.0, 1.0)
    }

    /// Whether a zombie just made can break doors (`Zombie.finalizeSpawn`, and the leaders
    /// of `handleAttributes`).
    pub(super) fn init_door_breaker(&self, world: usize, name: &str, mob: &mut Mob) {
        if is_zombie(name) {
            let special = self.special_multiplier(world);
            let mut rng = rand::thread_rng();
            mob.can_break_doors = rng.gen::<f32>() < special * 0.1 || rng.gen::<f32>() < special * 0.05;
        }
    }

    /// After the mobs `moved` have moved: doors are opened, shut and broken.
    pub(super) fn tick_doors(&mut self, world: usize, moved: &[i32]) {
        for &id in moved {
            let Some(e) = self.worlds[world].entities.get(&id).filter(|e| e.is_alive()) else { continue };
            let Some(mob) = e.mob() else { continue };
            if uses_doors(&e.info.name) {
                self.interact_with_doors(world, id);
            } else if mob.can_break_doors {
                self.break_door(world, id);
            }
        }
        // Those gone or dying leave no cracks behind.
        let entities = &self.worlds[world].entities;
        let gone = |id: &i32| entities.get(id).is_none_or(|e| !e.is_alive());
        self.doors.mobs.retain(|(w, id), _| *w != world || !gone(id));
        let stopped: Vec<i32> = self.doors.breaking.keys().filter(|(w, id)| *w == world && gone(id)).map(|k| k.1).collect();
        for id in stopped {
            self.stop_breaking(world, id);
        }
    }

    /// The node a mob's path leaves and the one it heads for.
    fn path_step(&self, world: usize, id: i32) -> Option<(BlockPos, BlockPos)> {
        let brain = &self.worlds[world].entities.get(&id)?.mob()?.brain;
        Some((pos_of(brain.last_node?), pos_of(*brain.path.first()?)))
    }

    fn door_at(&self, world: usize, pos: BlockPos) -> Option<u32> {
        self.worlds[world].block_at(pos.x, pos.y, pos.z).filter(|s| hand_door(*s))
    }

    fn interact_with_doors(&mut self, world: usize, id: i32) {
        let Some((previous, next)) = self.path_step(world, id) else { return };
        let memory = self.doors.mobs.get_mut(&(world, id));
        let mut wait = memory.map_or(0, |m| {
            m.refused -= 1;
            m.refused.max(0)
        });
        for (door, first) in [(previous, true), (next, false)] {
            let Some(state) = self.door_at(world, door) else { continue };
            let mut remember = first;
            if !open(state) {
                if wait > 0 {
                    continue;
                }
                if !crate::plugins::events::on_entity_interact(self, world, id, door) {
                    wait = 20;
                    self.doors.mobs.entry((world, id)).or_default().refused = wait;
                    continue;
                }
                // (A listener may have done away with the mob or the door.)
                if !self.worlds[world].entities.contains_key(&id) {
                    return;
                }
                let Some(state) = self.door_at(world, door).filter(|s| !open(*s)) else { continue };
                self.set_door(world, door, state, true);
                remember = true;
            }
            if remember {
                let m = self.doors.mobs.entry((world, id)).or_default();
                if !m.to_close.contains(&door) {
                    m.to_close.push(door);
                }
            }
        }
        self.close_doors(world, id, Some((previous, next)));
    }

    /// `closeDoorsThatIHaveOpenedOrPassedThrough`: shuts the remembered doors it is past.
    pub(super) fn close_doors(&mut self, world: usize, id: i32, step: Option<(BlockPos, BlockPos)>) {
        let Some(list) = self.doors.mobs.get_mut(&(world, id)).map(|m| std::mem::take(&mut m.to_close)) else { return };
        let mut keep = Vec::new();
        for door in list {
            if step.is_some_and(|(a, b)| a == door || b == door) {
                keep.push(door);
                continue;
            }
            let Some(e) = self.worlds[world].entities.get(&id) else { return };
            let (pos, name) = (e.pos, e.info.name.clone());
            // Too far away, gone or shut already: forgotten.
            if centre(door).distance_squared(pos) >= 9.0 {
                continue;
            }
            let Some(state) = self.door_at(world, door).filter(|s| open(*s)) else { continue };
            // Left to another of its kind that is on the way through.
            let w = &self.worlds[world];
            let coming = w.entities.iter().any(|(o, e)| {
                *o != id && e.is_alive() && e.info.name == name && centre(door).distance_squared(e.pos) < 4.0 && self.path_step(world, *o).is_some_and(|(a, b)| a == door || b == door)
            });
            if coming {
                continue;
            }
            // Not in the face of whoever stands in the doorway: it waits.
            let cell = crate::world::entity::Aabb::new(Vec3::new(door.x as f64, door.y as f64, door.z as f64), Vec3::new(door.x as f64 + 1.0, door.y as f64 + 2.0, door.z as f64 + 1.0));
            let blocked = w.entities_in(&cell).into_iter().any(|o| o != id && w.entities.get(&o).is_some_and(|e| e.mob().is_some() && e.is_alive() && e.bounding_box().intersects(&cell)));
            if blocked {
                keep.push(door);
                continue;
            }
            self.set_door(world, door, state, false);
        }
        if let Some(m) = self.doors.mobs.get_mut(&(world, id)) {
            m.to_close.extend(keep);
        }
    }

    fn set_door(&mut self, world: usize, door: BlockPos, state: u32, to: bool) {
        if let Some(new) = blocks::with_property(state, "open", if to { "true" } else { "false" }) {
            doors::swing(&mut Level::new(&mut self.worlds[world]), new, door);
            self.publish_block_updates(world);
        }
    }

    /// The upper half of a shut door in the way of a zombie that pushes against it.
    fn door_in_the_way(&self, world: usize, id: i32) -> Option<BlockPos> {
        let e = self.worlds[world].entities.get(&id)?;
        let brain = &e.mob()?.brain;
        if !e.horizontal_collision || brain.path.is_empty() {
            return None;
        }
        let shut = |p: &BlockPos| self.door_at(world, *p).is_some_and(|s| !open(s));
        let near = brain.last_node.iter().chain(brain.path.iter().take(2)).map(|n| BlockPos::new(n.0, n.1 + 1, n.2)).find(|p| {
            let (dx, dy, dz) = (p.x as f64 - e.pos.x, p.y as f64 - e.pos.y, p.z as f64 - e.pos.z);
            dx * dx + dy * dy + dz * dz <= 2.25 && shut(p)
        });
        near.or_else(|| Some(BlockPos::new(e.pos.x.floor() as i32, e.pos.y.floor() as i32 + 1, e.pos.z.floor() as i32)).filter(shut))
    }

    /// `BreakDoorGoal`: a while of banging on a wooden door on hard, then it is gone.
    fn break_door(&mut self, world: usize, id: i32) {
        let hard = self.difficulty == Difficulty::Hard;
        if !self.doors.breaking.contains_key(&(world, id)) {
            if hard && self.worlds[world].rules.bool("mob_griefing") {
                if let Some(door) = self.door_in_the_way(world, id) {
                    self.doors.breaking.insert((world, id), Breaking { door, time: 0, progress: -1 });
                }
            }
            return;
        }
        let Some(pos) = self.worlds[world].entities.get(&id).map(|e| e.pos) else { return };
        let Some(b) = self.doors.breaking.get_mut(&(world, id)) else { return };
        let door = b.door;
        let there = self.worlds[world].block_at(door.x, door.y, door.z).is_some_and(|s| hand_door(s) && !open(s));
        if !hard || !there || centre(door).distance_squared(pos) >= 4.0 {
            self.stop_breaking(world, id);
            return;
        }
        b.time += 1;
        let (time, progress) = (b.time, (b.time as f32 / BREAK_TIME as f32 * 10.0) as i32);
        let cracked = progress != std::mem::replace(&mut b.progress, progress);
        if rand::thread_rng().gen_range(0..20) == 0 {
            // `SOUND_ZOMBIE_WOODEN_DOOR`, with a swing of the arm.
            self.send_near(world, door, 64.0, None, &play::LevelEvent { event: 1019, pos: door, data: 0, global: false });
            let swing = bytes::Bytes::from(encode_packet(&play::SwingAnimation { entity_id: VarInt(id), hand: VarInt(0), animation_type: VarInt(1), duration: VarInt(6) }));
            self.broadcast_entity(world, id, swing);
        }
        if cracked {
            self.door_cracks(world, id, door, progress);
        }
        if time < BREAK_TIME {
            return;
        }
        if !crate::plugins::events::on_entity_break_door(self, world, id, door) {
            // It starts over (Paper).
            if let Some(b) = self.doors.breaking.get_mut(&(world, id)) {
                b.time = 0;
            }
            return;
        }
        self.stop_breaking(world, id);
        if self.door_at(world, door).is_none() {
            return;
        }
        self.remove_block(world, door);
        self.send_near(world, door, 64.0, None, &play::LevelEvent { event: 1021, pos: door, data: 0, global: false });
        let left = self.worlds[world].block_at(door.x, door.y, door.z).unwrap_or(blocks::AIR);
        self.send_near(world, door, 64.0, None, &play::LevelEvent { event: 2001, pos: door, data: left as i32, global: false });
    }

    fn stop_breaking(&mut self, world: usize, id: i32) {
        if let Some(b) = self.doors.breaking.remove(&(world, id)) {
            self.door_cracks(world, id, b.door, -1);
        }
    }

    fn door_cracks(&self, world: usize, id: i32, door: BlockPos, stage: i32) {
        let stage = if stage < 0 { 255 } else { stage.min(9) as u8 };
        self.send_near(world, door, 32.0, None, &play::BlockDestruction { entity_id: VarInt(id), pos: door, stage });
    }
}
