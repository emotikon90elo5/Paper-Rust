//! Wind charges (`WindCharge`): they fly straight, and burst where they hit, throwing what
//! is near without harming it or the blocks. A direct hit does one point of damage.

use super::survival::Damage;
use super::Server;
use crate::config::GameMode;
use crate::world::entity::{Aabb, EntityKind, Vec3};
use paper_protocol::packets::play;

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
                player_pushes.push((target, push));
            } else if let Some(e) = self.worlds[world].entities.get_mut(&target) {
                e.vel = e.vel.add(push);
                e.force_sync = true;
            }
        }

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
}
