//! Wind charges (`WindCharge`): they fly straight, and burst where they hit, throwing what
//! is near without harming it or the blocks. A direct hit does one point of damage.

use super::survival::Damage;
use super::Server;
use crate::config::GameMode;
use crate::world::block_updates::Level;
use crate::world::entity::{Aabb, EntityKind, Vec3};
use paper_data::blocks;
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play;
use paper_protocol::types::Slot;
use rand::Rng;

pub const WIND_CHARGE: &str = "minecraft:wind_charge";

/// `WindCharge`'s burst: its radius and how strongly it throws.
const RADIUS: f32 = 1.2;
const KNOCKBACK: f64 = 1.22;

impl Server {
    pub(super) fn wind_charge_bursts(&mut self, world: usize, id: i32, center: Vec3, victim: Option<i32>) {
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let EntityKind::Thrown { owner, .. } = e.kind else { return };
        e.removed = true;
        e.pos = center;
        if let Some(victim) = victim {
            self.hurt_entity(world, victim, Damage { kind: WIND_CHARGE, attacker: owner, direct: Some(id), position: Some(center) }, 1.0);
        }
        self.game_event(world, "minecraft:explode", center, Some(id), None);

        let reach = RADIUS as f64 * 2.0;
        let area = Aabb::of_entity(center, 0.25, 0.25).inflate(reach + 1.0, reach + 1.0, reach + 1.0);
        let mut targets: Vec<(i32, Aabb, f64, bool)> = self
            .players
            .values()
            .filter(|p| p.world == world && !p.dead && p.game_mode != GameMode::Spectator && !(p.game_mode == GameMode::Creative && p.flying))
            .map(|p| (p.entity_id, Aabb::of_entity(Vec3::new(p.loc.x, p.loc.y, p.loc.z), 0.6, 1.8), p.eye_height(), true))
            .collect();
        for cand in self.worlds[world].entities_in(&area) {
            if let Some(c) = self.worlds[world].entities.get(&cand).filter(|c| cand != id && !c.removed && !matches!(c.kind, EntityKind::Hanging(_) | EntityKind::Crystal { .. })) {
                targets.push((cand, c.bounding_box(), c.info.eye_height as f64, false));
            }
        }
        let mut player_pushes: Vec<(i32, Vec3)> = Vec::new();
        for (target, b, eye_height, is_player) in targets {
            let feet = Vec3::new((b.min.x + b.max.x) / 2.0, b.min.y, (b.min.z + b.max.z) / 2.0);
            let distance = feet.sub(center).length() / reach;
            let dir = feet.add(Vec3::new(0.0, eye_height, 0.0)).sub(center);
            if distance > 1.0 || dir.length_squared() < 1.0e-12 {
                continue;
            }
            let impact = (1.0 - distance) * super::combat::seen_percent(&self.worlds[world], center, &b) * KNOCKBACK;
            let push = dir.normalize().scale(impact);
            let velocity = self.worlds[world].entities.get(&target).map_or(Vec3::new(0.0, 0.0, 0.0), |e| e.vel);
            let living = is_player || self.worlds[world].entities.get(&target).is_some_and(|e| e.mob().is_some());
            let push = if living { crate::plugins::events::on_knockback(self, world, target, owner.or(Some(id)), "EXPLOSION", impact, push, velocity).unwrap_or(Vec3::new(0.0, 0.0, 0.0)) } else { push };
            if is_player {
                let tick = self.tick;
                if let Some(p) = self.players.get_mut(&target) {
                    p.wind_impulse = Some((p.loc.y, tick));
                }
                player_pushes.push((target, push));
            } else if let Some(e) = self.worlds[world].entities.get_mut(&target) {
                e.vel = e.vel.add(push);
                e.force_sync = true;
            }
        }

        self.burst_works_blocks(world, center);

        // The clients show the gust, and throw their own player.
        let particle = paper_data::registries::id("minecraft:particle_type", "minecraft:gust_emitter_small").unwrap_or(0) as i32;
        let name = "minecraft:entity.wind_charge.wind_burst";
        let sound = match paper_data::registries::id("minecraft:sound_event", name) {
            Some(i) => play::SoundRef::Id(i as i32),
            None => play::SoundRef::Named { name: name.into(), fixed_range: None },
        };
        let recipients: Vec<i32> = self.players.values().filter(|p| p.world == world && Vec3::new(p.loc.x, p.loc.y, p.loc.z).distance_squared(center) < 4096.0).map(|p| p.entity_id).collect();
        for r in recipients {
            let knockback = player_pushes.iter().find(|(p, _)| *p == r).map(|(_, v)| (v.x, v.y, v.z));
            self.send(r, &play::Explode { center: (center.x, center.y, center.z), radius: RADIUS, block_count: 0, knockback, particle, sound: sound.clone() });
        }
    }

    /// A player throws a wind charge (`WindChargeItem.use`); the next one half a second later.
    pub(super) fn throw_wind_charge(&mut self, player: i32, hand: i32) {
        let Some((slot, Some(stack))) = self.hand_item(player, hand) else { return };
        let Some(p) = self.players.get(&player) else { return };
        if p.cooldowns.get(WIND_CHARGE).is_some_and(|until| *until > self.tick) {
            return;
        }
        let (world, loc) = (p.world, p.loc);
        let eye = Vec3::new(loc.x, loc.y + p.eye_height(), loc.z);
        let dir = Vec3::from_rotation(loc.yaw, loc.pitch);
        if self.spawn_thrown(world, WIND_CHARGE, eye, dir, 1.5, 1.0, 0.0, Slot(Some(stack.with_count(1))), Some(player)).is_none() {
            // Stopped: the item stays in hand, as in Paper.
            self.resync_inventory(player);
            return;
        }
        let pitch = 0.4 / (rand::thread_rng().gen::<f32>() * 0.4 + 0.8);
        self.play_sound(world, Vec3::new(loc.x, loc.y, loc.z), "minecraft:entity.wind_charge.throw", super::survival::category::NEUTRAL, 0.5, pitch, None);
        self.set_cooldown(player, WIND_CHARGE, 10);
        self.use_up_one(player, slot);
        self.award_stat(player, "minecraft:used", WIND_CHARGE, 1);
    }

    /// The blocks a burst reaches (`ServerExplosion.calculateExplodedPositions`: rays that
    /// blocks do not weaken, but for those immune to wind charges) work as if used: doors,
    /// trapdoors, gates, levers, buttons, bells and candles (`onExplosionHit`).
    fn burst_works_blocks(&mut self, world: usize, center: Vec3) {
        let immune = paper_data::synced::tag("minecraft:block", "minecraft:blocks_wind_charge_explosions");
        let mut rng = rand::thread_rng();
        let mut reached = std::collections::BTreeSet::new();
        let w = &self.worlds[world];
        for j in 0..16 {
            for k in 0..16 {
                for l in 0..16 {
                    if j != 0 && j != 15 && k != 0 && k != 15 && l != 0 && l != 15 {
                        continue;
                    }
                    let dir = Vec3::new(j as f64 / 15.0 * 2.0 - 1.0, k as f64 / 15.0 * 2.0 - 1.0, l as f64 / 15.0 * 2.0 - 1.0).normalize();
                    let mut power = RADIUS * (0.7 + rng.gen::<f32>() * 0.6);
                    let mut p = center;
                    while power > 0.0 {
                        let (x, y, z) = (p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32);
                        let Some(state) = w.block_at(x, y, z) else { break };
                        if !blocks::is_air(state) {
                            if immune.is_some_and(|t| t.contains(&(blocks::block_id_of_state(state) as i32))) {
                                break;
                            }
                            reached.insert((x, y, z));
                        }
                        p = p.add(dir.scale(0.3));
                        power -= 0.225_000_01;
                    }
                }
            }
        }
        for (x, y, z) in reached {
            let pos = BlockPos::new(x, y, z);
            let Some(state) = self.worlds[world].block_at(x, y, z) else { continue };
            if blocks::block_of_state(state).name == "minecraft:bell" {
                self.ring_bell(world, pos, None, None);
                continue;
            }
            crate::world::block_updates::wind::burst(&mut Level::new(&mut self.worlds[world]), state, pos);
            self.publish_block_updates(world);
        }
    }
}
