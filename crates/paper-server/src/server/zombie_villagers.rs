//! Zombie villagers: villagers zombies kill rise again as them (`Zombie.killedEntity`),
//! keeping their profession, level, trades and gossip, and are cured with weakness and a
//! golden apple (`ZombieVillager`).

use super::effects::ActiveEffect;
use super::mobs::SpawnReason;
use super::survival::Damage;
use super::villagers::{villager_type_for_biome, VILLAGER};
use super::Server;
use crate::config::Difficulty;
use crate::world::entity::{Mob, Vec3};
use crate::world::merchant::{GossipType, Merchant, ZombieVillager};
use paper_data::{blocks, entity_types};
use paper_protocol::codec::BlockPos;
use paper_protocol::metadata::Metadata;
use paper_protocol::types::Slot;
use rand::Rng;

pub const ZOMBIE_VILLAGER: &str = "minecraft:zombie_villager";

/// The professions a zombie villager spawned in the wild may have been.
const PROFESSIONS: [&str; 15] = [
    "minecraft:none",
    "minecraft:armorer",
    "minecraft:butcher",
    "minecraft:cartographer",
    "minecraft:cleric",
    "minecraft:farmer",
    "minecraft:fisherman",
    "minecraft:fletcher",
    "minecraft:leatherworker",
    "minecraft:librarian",
    "minecraft:mason",
    "minecraft:nitwit",
    "minecraft:shepherd",
    "minecraft:toolsmith",
    "minecraft:weaponsmith",
];

/// Whether a mob is a zombie that hunts villagers and turns those it kills.
pub fn infects(name: &str) -> bool {
    matches!(name, "minecraft:zombie" | "minecraft:husk" | "minecraft:drowned" | ZOMBIE_VILLAGER)
}

pub(super) fn metadata(mut m: Metadata, info: &entity_types::EntityTypeInfo, z: &ZombieVillager, spawning: bool) -> Metadata {
    if let Some(i) = info.data_index("DATA_VILLAGER_DATA") {
        let ty = paper_data::registries::id("minecraft:villager_type", &z.data.villager_type).unwrap_or(2) as i32;
        let profession = paper_data::registries::id("minecraft:villager_profession", &z.data.profession).unwrap_or(0) as i32;
        m = m.villager_data(i, ty, profession, z.data.level);
    }
    if let Some(i) = info.data_index("DATA_VILLAGER_DATA_FINALIZED") {
        m = m.boolean(i, true);
    }
    if let Some(i) = info.data_index("DATA_CONVERTING_ID") {
        if z.conversion.is_some() || !spawning {
            m = m.boolean(i, z.conversion.is_some());
        }
    }
    m
}

impl Server {
    /// A new zombie villager's past (`finalizeSpawn`).
    pub(super) fn init_zombie_villager(&self, world: usize, name: &str, pos: Vec3, mob: &mut Mob) {
        if name != ZOMBIE_VILLAGER {
            return;
        }
        let biome = self.biome_at(world, pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32);
        let profession = PROFESSIONS[rand::thread_rng().gen_range(0..PROFESSIONS.len())];
        mob.zombie = Some(Box::new(ZombieVillager::new(Merchant::new(villager_type_for_biome(biome), profession))));
    }

    /// A zombie killed a villager: on hard always, on normal half the time, it rises again as
    /// a zombie villager. Returns whether it did (then it did not die).
    pub(super) fn infect(&mut self, world: usize, id: i32, damage: &Damage) -> bool {
        let w = &self.worlds[world];
        if w.entities.get(&id).is_none_or(|e| e.info.name != VILLAGER) {
            return false;
        }
        if !damage.attacker.and_then(|a| w.entities.get(&a)).is_some_and(|a| infects(&a.info.name)) {
            return false;
        }
        match self.difficulty {
            Difficulty::Hard => {}
            Difficulty::Normal if rand::thread_rng().gen::<bool>() => {}
            _ => return false,
        }
        self.zombify(world, id).is_some()
    }

    /// Turns a villager into a zombie villager (`convertVillagerToZombieVillager`), unless
    /// plugins stop it (`EntityTransformEvent`, `INFECTION`). Returns the zombie.
    pub fn zombify(&mut self, world: usize, id: i32) -> Option<i32> {
        let e = self.worlds[world].entities.get(&id).filter(|e| !e.removed && e.info.name == VILLAGER)?;
        let pos = e.pos;
        let data = e.mob()?.merchant.as_deref()?.clone();
        if let Some(player) = data.trading_player {
            self.close_menu(player, true);
        }
        self.stop_villager_sleeping(world, id);
        let new = self.spawn_mob_unannounced(world, ZOMBIE_VILLAGER, pos, SpawnReason::Infection)?;
        // Its offers are worked out now if they never were, so that it keeps them.
        if data.profession != "minecraft:none" {
            self.merchant_offers(world, id);
        }
        let Some(e) = self.worlds[world].entities.get(&id) else {
            self.worlds[world].remove_entity(new);
            return None;
        };
        let mob = e.mob()?;
        let mut data = mob.merchant.as_deref().cloned().unwrap_or(data);
        // What it carried, its home and its plans do not survive.
        data.life = Default::default();
        data.job_site = None;
        data.potential_job_site = None;
        data.trading_player = None;
        let kept = (e.yaw, e.pitch, e.custom_name.clone(), e.custom_name_visible, e.pdc.clone(), mob.baby, mob.age, mob.equipment.clone(), mob.persistent);
        if let Some(n) = self.worlds[world].entities.get_mut(&new) {
            let (yaw, pitch, name, visible, pdc, baby, age, equipment, persistent) = kept;
            (n.yaw, n.pitch, n.head_yaw, n.custom_name, n.custom_name_visible, n.pdc) = (yaw, pitch, yaw, name, visible, pdc);
            n.equipment_dirty = true;
            if let Some(m) = n.mob_mut() {
                (m.baby, m.age, m.equipment) = (baby, age, equipment);
                m.persistent = persistent || data.xp > 0;
                m.zombie = Some(Box::new(ZombieVillager::new(data)));
            }
        }
        if !crate::plugins::events::on_villager_transform(self, world, id, new, "INFECTION") {
            self.worlds[world].remove_entity(new);
            return None;
        }
        crate::plugins::events::on_creature_spawn(self, world, new, SpawnReason::Infection);
        if let Some(e) = self.worlds[world].entities.get_mut(&id) {
            e.removed = true;
        }
        self.broadcast_level_event(world, 1026, BlockPos::new(pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32), 0, false);
        Some(new)
    }

    /// A player gives a zombie villager a golden apple: under weakness, its cure begins.
    pub(super) fn cure_with_apple(&mut self, player: i32, world: usize, target: i32, hand: i32) {
        if self.effect_level(world, target, "minecraft:weakness").is_none() {
            return;
        }
        let Some(uuid) = self.players.get(&player).map(|p| p.uuid()) else { return };
        self.use_held(player, hand);
        let time = rand::thread_rng().gen_range(3600..=6000);
        self.start_converting(world, target, time, Some(uuid));
    }

    /// `startConverting`.
    pub fn start_converting(&mut self, world: usize, id: i32, time: i32, starter: Option<uuid::Uuid>) {
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let Some(m) = e.mob_mut() else { return };
        let Some(z) = m.zombie.as_mut() else { return };
        z.conversion = Some(time.max(0));
        z.starter = starter;
        m.persistent = true;
        e.metadata_dirty = true;
        let weakness = paper_data::effects::by_name("minecraft:weakness").map(|w| w.id);
        if let Some(weakness) = weakness {
            self.remove_effect(world, id, weakness, "CONVERSION");
        }
        if let Some(strength) = ActiveEffect::new("minecraft:strength", time, 0) {
            self.add_effect(world, id, strength, "CONVERSION");
        }
        self.entity_event(world, id, 16);
    }

    /// Counts the cures down.
    pub(super) fn tick_zombie_villagers(&mut self, world: usize) {
        let curing: Vec<i32> = self.worlds[world].entities.iter().filter(|(_, e)| e.is_alive() && !e.flags.no_ai && e.mob().is_some_and(|m| m.zombie.as_ref().is_some_and(|z| z.conversion.is_some()))).map(|(id, _)| *id).collect();
        for id in curing {
            let speed = self.conversion_speed(world, id);
            let Some(z) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()).and_then(|m| m.zombie.as_mut()) else { continue };
            let Some(left) = z.conversion.as_mut() else { continue };
            *left -= speed;
            if *left <= 0 {
                self.cure(world, id);
            }
        }
    }

    /// `getConversionProgress`: beds and iron bars around speed the cure up now and then.
    fn conversion_speed(&self, world: usize, id: i32) -> i32 {
        let mut rng = rand::thread_rng();
        let mut speed = 1;
        if rng.gen::<f32>() >= 0.01 {
            return speed;
        }
        let w = &self.worlds[world];
        let Some(at) = w.entities.get(&id).map(|e| e.pos) else { return speed };
        let (x, y, z) = (at.x.floor() as i32, at.y.floor() as i32, at.z.floor() as i32);
        let mut found = 0;
        for dx in -4..4 {
            for dy in -4..4 {
                for dz in -4..4 {
                    let Some(state) = w.block_at(x + dx, y + dy, z + dz) else { continue };
                    let name = blocks::block_of_state(state).name;
                    if found < 14 && (name == "minecraft:iron_bars" || name.ends_with("_bed")) {
                        if rng.gen::<f32>() < 0.3 {
                            speed += 1;
                        }
                        found += 1;
                    }
                }
            }
        }
        speed
    }

    /// `finishConversion`: the villager again, grateful to whoever cured it, unless plugins
    /// stop it (`EntityTransformEvent`, `CURED`).
    fn cure(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let pos = e.pos;
        let kept = (e.yaw, e.pitch, e.custom_name.clone(), e.custom_name_visible, e.pdc.clone());
        let Some(m) = e.mob_mut() else { return };
        let (baby, equipment) = (m.baby, m.equipment.clone());
        let Some(z) = m.zombie.as_mut() else { return };
        // Whatever comes of it, the cure is over.
        z.conversion = None;
        let (mut data, starter) = (z.data.clone(), z.starter);
        e.metadata_dirty = true;
        let Some(new) = self.spawn_mob_unannounced(world, VILLAGER, pos, SpawnReason::Cured) else { return };
        if let Some(uuid) = starter {
            data.add_gossip(uuid, GossipType::MajorPositive, 20);
            data.add_gossip(uuid, GossipType::MinorPositive, 25);
        }
        if let Some(n) = self.worlds[world].entities.get_mut(&new) {
            let (yaw, pitch, name, visible, pdc) = kept;
            (n.yaw, n.pitch, n.head_yaw, n.custom_name, n.custom_name_visible, n.pdc) = (yaw, pitch, yaw, name, visible, pdc);
            if let Some(m) = n.mob_mut() {
                // (Zombies do not age: a child has all its childhood ahead again.)
                (m.baby, m.age) = (baby, if baby { -24000 } else { 0 });
                m.merchant = Some(Box::new(data));
            }
        }
        if !crate::plugins::events::on_villager_transform(self, world, id, new, "CURED") {
            self.worlds[world].remove_entity(new);
            return;
        }
        crate::plugins::events::on_creature_spawn(self, world, new, SpawnReason::Cured);
        if let Some(e) = self.worlds[world].entities.get_mut(&id) {
            e.removed = true;
        }
        // What was put on the zombie falls off it.
        for stack in equipment.into_iter().filter(|s| !s.is_empty()) {
            self.spawn_item(world, Vec3::new(pos.x, pos.y + 0.5, pos.z), Slot(stack.0), Vec3::ZERO, 10);
        }
        if let Some(nausea) = ActiveEffect::new("minecraft:nausea", 200, 0) {
            self.add_effect(world, new, nausea, "CONVERSION");
        }
        self.broadcast_level_event(world, 1027, BlockPos::new(pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32), 0, false);
    }
}
