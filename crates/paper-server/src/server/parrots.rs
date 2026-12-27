//! Parrots on shoulders (`ShoulderRidingEntity`, `Player.setEntityOnShoulder`): a tamed
//! parrot that is not told to sit gets on its owner's shoulder when it touches them, and is
//! kept in the player's data as its saved form until it gets off again: when the player is
//! hurt, falls, swims, sinks into powder snow, flies, lies down to sleep or dies.

use super::mobs::SpawnReason;
use super::survival::{self, category, Fluid};
use super::Server;
use crate::config::GameMode;
use crate::world::entity::{Aabb, Vec3};
use paper_data::blocks;
use paper_nbt::Compound;
use rand::Rng;

/// The parrots on a player's shoulders.
#[derive(Clone, Debug, Default)]
pub struct Shoulders {
    pub left: Option<Compound>,
    pub right: Option<Compound>,
    /// The tick the last one sat down: none gets off for a second after that.
    sat_at: u64,
    /// Whether clients were told of parrots that came with the player's data.
    shown: bool,
}

impl Server {
    /// `LandOnOwnersShoulderGoal`, for a tamed parrot that is not sitting: onto a free
    /// shoulder of its owner, if it touches them and has been about for five seconds.
    /// Returns whether it did (the entity is then gone).
    pub(super) fn land_on_shoulder(&mut self, world: usize, id: i32, owner: i32) -> bool {
        let w = &self.worlds[world];
        let (Some(e), Some(p)) = (w.entities.get(&id), self.players.get(&owner)) else { return false };
        if e.age <= 100 || e.vehicle.is_some() || p.world != world || p.dead || p.game_mode == GameMode::Spectator || p.flying || p.vehicle.is_some() || !p.on_ground {
            return false;
        }
        if p.shoulders.left.is_some() && p.shoulders.right.is_some() {
            return false;
        }
        let at = Vec3::new(p.loc.x, p.loc.y, p.loc.z);
        let area = Aabb::of_entity(at, 0.6, 1.8);
        if !e.bounding_box().intersects(&area) || survival::box_in_fluid(w, &area, Fluid::Water) || in_powder_snow(w, at) {
            return false;
        }
        let Some(nbt) = crate::world::entity_nbt::entity_to_nbt(e) else { return false };
        let tick = self.tick;
        let Some(p) = self.players.get_mut(&owner) else { return false };
        let shoulder = if p.shoulders.left.is_none() { &mut p.shoulders.left } else { &mut p.shoulders.right };
        *shoulder = Some(nbt);
        p.shoulders.sat_at = tick;
        p.shoulders.shown = true;
        p.metadata_dirty = true;
        if let Some(e) = self.worlds[world].entities.get_mut(&id) {
            e.removed = true;
        }
        true
    }

    /// Each tick: parrots get off where their player's state calls for it, and chatter now
    /// and then.
    pub(super) fn tick_shoulders(&mut self) {
        let carrying: Vec<i32> = self.players.values().filter(|p| p.shoulders.left.is_some() || p.shoulders.right.is_some()).map(|p| p.entity_id).collect();
        for id in carrying {
            let Some(p) = self.players.get_mut(&id) else { continue };
            if !p.shoulders.shown {
                p.shoulders.shown = true;
                p.metadata_dirty = true;
            }
            let (world, at, dead) = (p.world, Vec3::new(p.loc.x, p.loc.y, p.loc.z), p.dead);
            let w = &self.worlds[world];
            let off = p.fall_distance > 0.5
                || p.flying
                || p.sleeping.is_some()
                || p.game_mode == GameMode::Spectator
                || survival::box_in_fluid(w, &Aabb::of_entity(at, 0.6, 1.8), Fluid::Water)
                || in_powder_snow(w, at);
            // (The dead drop theirs at once, so that none is stuck on a corpse.)
            if off || dead {
                self.release_parrots(id, dead);
            }
            let Some(p) = self.players.get(&id) else { continue };
            let chatter = [&p.shoulders.left, &p.shoulders.right].into_iter().flatten().filter(|c| c.bool("Silent") != Some(true)).filter(|_| rand::thread_rng().gen_range(0..200) == 0).count();
            for _ in 0..chatter {
                let pitch = (rand::thread_rng().gen::<f32>() - rand::thread_rng().gen::<f32>()) * 0.2 + 1.0;
                self.play_sound(world, at, "minecraft:entity.parrot.ambient", category::PLAYERS, 1.0, pitch, None);
            }
        }
    }

    /// `removeEntitiesOnShoulder`: the parrots come back into the world above the player,
    /// unless one sat down within the last second (`force` gets them off all the same) or a
    /// plugin cancels the `CreatureSpawnEvent` (`SHOULDER_ENTITY`), which keeps it on.
    pub(super) fn release_parrots(&mut self, id: i32, force: bool) {
        let Some(p) = self.players.get(&id) else { return };
        if !force && self.tick <= p.shoulders.sat_at + 20 {
            return;
        }
        let (world, uuid) = (p.world, p.uuid());
        let at = Vec3::new(p.loc.x, p.loc.y + 0.7, p.loc.z);
        for left in [true, false] {
            let Some(p) = self.players.get_mut(&id) else { return };
            let shoulder = if left { &mut p.shoulders.left } else { &mut p.shoulders.right };
            let Some(nbt) = shoulder.take() else { continue };
            p.metadata_dirty = true;
            let entity = self.next_entity_id();
            let Some(mut e) = crate::world::entity_nbt::entity_from_nbt(entity, &nbt) else { continue };
            e.pos = at;
            e.vel = Vec3::ZERO;
            e.flags.spawn_reason = Some(SpawnReason::Shoulder.bukkit_name(&e.info.name).to_owned());
            if let Some(m) = e.mob_mut() {
                (m.tamed, m.owner) = (true, Some(uuid));
            }
            self.spawn_entity(world, e);
            crate::plugins::events::on_creature_spawn(self, world, entity, SpawnReason::Shoulder);
            if self.worlds[world].entities.get(&entity).is_none_or(|e| e.removed) {
                if let Some(p) = self.players.get_mut(&id) {
                    *(if left { &mut p.shoulders.left } else { &mut p.shoulders.right }) = Some(nbt);
                }
            }
        }
    }
}

fn in_powder_snow(w: &crate::world::World, at: Vec3) -> bool {
    w.block_at(at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32).is_some_and(|s| blocks::block_of_state(s).name == "minecraft:powder_snow")
}
