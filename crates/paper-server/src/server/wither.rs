//! The wither's own ways (`WitherBoss`, `WitherSkull`): it flies after what it is after,
//! each of its three heads shoots skulls at its own target, it breaks the blocks around it
//! after it was hurt, shrugs off arrows and wind charges from half health down, shows a boss
//! bar to whoever sees it and leaves a nether star. Building it and its charge-up are in
//! `server::golems`.

use super::combat::clip_blocks;
use super::survival::Damage;
use super::Server;
use crate::config::{Difficulty, GameMode};
use crate::world::entity::{Entity, EntityKind, Vec3};
use paper_data::blocks;
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play;
use paper_protocol::text::Component;
use paper_protocol::types::Slot;
use rand::Rng;
use uuid::Uuid;

pub const WITHER: &str = "minecraft:wither";
pub const SKULL: &str = "minecraft:wither_skull";
/// What a skull does, and heals its shooter by when it kills (`WitherSkull.onHitEntity`).
const SKULL_DAMAGE: f32 = 8.0;
const SKULL_KILL_HEAL: f32 = 5.0;
/// `Attributes.FOLLOW_RANGE`, and how far the side heads shoot (30 blocks) and pick (20).
const FOLLOW: f64 = 40.0;
const HEAD_REACH: f64 = 30.0;
const HEAD_PICK: f64 = 20.0;
/// `RangedAttackGoal(this, 1.0, 40, 20.0F)`: the middle head's pause between shots.
const SHOT_PAUSE: i32 = 40;
/// Purple, a plain bar, and a darkened sky (`ServerBossEvent`).
const BAR_COLOR: i32 = 5;
const BAR_FLAGS: u8 = 1;

/// What a wither has beyond other mobs. None of it is saved (the charge-up is `spawn_charge`).
#[derive(Clone, Debug, Default)]
pub struct WitherBrain {
    /// The entity ids its heads face (0: none): the middle one, then the side ones
    /// (`DATA_TARGET_A` to `C`).
    pub targets: [i32; 3],
    /// For the side heads: the age at which each next thinks, and the thoughts gone by
    /// without a shot.
    next_update: [i32; 2],
    idle: [i32; 2],
    /// Ticks until it breaks the blocks around it (0: not about to).
    pub destroy_ticks: i32,
    wander: Option<Vec3>,
}

/// A wither's boss bar and who has been shown it.
#[derive(Clone, Debug)]
pub struct WitherBar {
    uuid: Uuid,
    viewers: crate::world::FastSet<i32>,
    progress: f32,
    title: Component,
}

/// The brain of a mob that is a wither.
pub(crate) fn brain_of(name: &str) -> Option<Box<WitherBrain>> {
    (name == WITHER).then(Default::default)
}

/// From half health down it is "powered" (`isPowered`): arrows bounce off, and it comes down
/// to its target's height.
fn powered(e: &Entity) -> bool {
    e.mob().is_some_and(|m| m.living.health <= m.living.max_health / 2.0)
}

/// `WITHER_FRIENDS`: the undead, which it neither attacks nor can be hurt by.
fn friend(e: &Entity) -> bool {
    paper_data::synced::tag("minecraft:entity_type", "minecraft:wither_friends").is_some_and(|ids| ids.contains(&e.info.id))
}

/// Where a head is (`getHeadX`, `getHeadY`, `getHeadZ`).
fn head_position(pos: Vec3, yaw: f32, head: usize) -> Vec3 {
    if head == 0 {
        return Vec3::new(pos.x, pos.y + 3.0, pos.z);
    }
    let angle = (yaw as f64 + 180.0 * (head as f64 - 1.0)).to_radians();
    Vec3::new(pos.x + angle.cos() * 1.3, pos.y + 2.2, pos.z + angle.sin() * 1.3)
}

/// Whether the wither's blast or breaking may take a block (`canDestroy`).
pub(super) fn destroys(state: u32) -> bool {
    let immune = paper_data::synced::tag("minecraft:block", "minecraft:wither_immune").is_some_and(|ids| ids.contains(&(blocks::block_id_of_state(state) as i32)));
    !blocks::is_air(state) && !immune
}

impl Server {
    fn wither_brain(&mut self, world: usize, id: i32) -> Option<&mut WitherBrain> {
        self.worlds[world].entities.get_mut(&id)?.mob_mut()?.wither.as_deref_mut()
    }

    /// Whether a wither takes a hit at all (`WitherBoss.hurtServer`), and what one it takes
    /// sets off: it is about to break out, and its side heads grow restless.
    pub(super) fn wither_takes(&mut self, world: usize, id: i32, damage: &Damage) -> bool {
        let entities = &self.worlds[world].entities;
        let Some(e) = entities.get(&id) else { return false };
        let attacker = damage.attacker.and_then(|a| entities.get(&a));
        if damage.is("wither_immune_to") || attacker.is_some_and(|a| a.info.name == WITHER || friend(a)) {
            return false;
        }
        let shot = damage.direct.and_then(|d| entities.get(&d)).is_some_and(|d| matches!(d.kind, EntityKind::Arrow { .. }) || d.info.name.ends_with("wind_charge"));
        if shot && powered(e) && !damage.is("bypasses_invulnerability") {
            return false;
        }
        if let Some(w) = self.wither_brain(world, id) {
            if w.destroy_ticks <= 0 {
                w.destroy_ticks = 20;
            }
            w.idle.iter_mut().for_each(|i| *i += 3);
        }
        true
    }

    /// Whether the wither may go for a player or mob (`canAttack`, `LIVING_ENTITY_SELECTOR`).
    fn wither_may_target(&self, world: usize, wither: i32, id: i32) -> bool {
        if let Some(p) = self.players.get(&id) {
            return self.difficulty != Difficulty::Peaceful && p.world == world && !p.dead && !p.api.invulnerable && matches!(p.game_mode, GameMode::Survival | GameMode::Adventure);
        }
        let Some(e) = self.worlds[world].entities.get(&id) else { return false };
        id != wither && !e.removed && !e.flags.invulnerable && e.info.name != "minecraft:armor_stand" && !friend(e) && e.mob().is_some_and(|m| !m.living.is_dead())
    }

    /// Where someone's feet and eyes are.
    fn wither_sight(&self, world: usize, id: i32) -> Option<(Vec3, Vec3)> {
        if let Some(p) = self.players.get(&id) {
            let at = Vec3::new(p.loc.x, p.loc.y, p.loc.z);
            return (p.world == world).then_some((at, Vec3::new(at.x, at.y + p.eye_height(), at.z)));
        }
        self.worlds[world].entities.get(&id).map(|e| (e.pos, e.eye_pos()))
    }

    /// Who is within `range` of the wither, in its sight and fit to be attacked.
    fn wither_candidates(&self, world: usize, id: i32, range: f64, height: f64) -> Vec<(i32, f64)> {
        let Some(e) = self.worlds[world].entities.get(&id) else { return Vec::new() };
        let (pos, eye) = (e.pos, e.eye_pos());
        let area = e.bounding_box().inflate(range, height, range);
        let players = self.players.values().filter(|p| p.world == world).map(|p| p.entity_id);
        players
            .chain(self.worlds[world].entities_in(&area))
            .filter(|c| self.wither_may_target(world, id, *c))
            .filter_map(|c| {
                let (at, their_eye) = self.wither_sight(world, c)?;
                let visible = self.players.get(&c).map_or(1.0, |p| if p.sneaking { 0.8 } else { 1.0 });
                let d = at.distance_squared(pos);
                (d <= (range * visible) * (range * visible) && (at.y - pos.y).abs() <= height + 3.5 && clip_blocks(&self.worlds[world], eye, their_eye).is_none()).then_some((c, d))
            })
            .collect()
    }

    /// Shoots a skull from a head at a point (`performRangedAttack`), blue if `dangerous`.
    fn shoot_skull(&mut self, world: usize, id: i32, head: usize, target: Vec3, dangerous: bool) {
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let (from, silent, pos) = (head_position(e.pos, e.yaw, head), e.flags.silent, e.pos);
        if !silent {
            self.broadcast_level_event(world, 1024, BlockPos::new(pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32), 0, false);
        }
        if let Some(skull) = self.spawn_thrown(world, SKULL, from, target.sub(from), 0.1, 0.0, 0.0, Slot::EMPTY, Some(id)) {
            if let Some(s) = self.worlds[world].entities.get_mut(&skull) {
                s.flags.dangerous = dangerous;
            }
        }
    }

    /// Shoots a head's skull at someone: at the middle of them up to the eyes. Only the middle
    /// head's are now and then blue.
    fn shoot_skull_at(&mut self, world: usize, id: i32, head: usize, target: i32) {
        let Some((at, eye)) = self.wither_sight(world, target) else { return };
        let aim = Vec3::new(at.x, at.y + (eye.y - at.y) * 0.5, at.z);
        let dangerous = head == 0 && rand::thread_rng().gen::<f32>() < 0.001;
        self.shoot_skull(world, id, head, aim, dangerous);
    }

    /// A wither's turn once charged, before it moves (`aiStep`, `customServerAiStep` and its
    /// goals).
    pub(super) fn tick_wither(&mut self, world: usize, id: i32) {
        self.wither_pick_target(world, id);
        self.wither_side_heads(world, id);
        self.wither_middle_head(world, id);
        self.wither_fly(world, id);
        self.wither_break_out(world, id);
        if let Some(e) = self.worlds[world].entities.get_mut(&id) {
            if e.age % 20 == 0 {
                if let Some(m) = e.mob_mut() {
                    m.living.health = (m.living.health + 1.0).min(m.living.max_health);
                    e.metadata_dirty = true;
                }
            }
        }
    }

    /// Whom the wither is after: whoever hurt it (set when it was hurt), else the nearest
    /// living thing that is not undead.
    fn wither_pick_target(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let (pos, age) = (e.pos, e.age);
        let Some(target) = e.mob().map(|m| m.brain.target) else { return };
        let valid = |t: i32| self.wither_may_target(world, id, t) && self.wither_sight(world, t).is_some_and(|(at, _)| at.distance_squared(pos) <= FOLLOW * FOLLOW);
        let kept = target.filter(|t| valid(*t));
        let mut found = None;
        if kept.is_none() && age % 2 == 0 {
            found = self.wither_candidates(world, id, FOLLOW, FOLLOW).into_iter().min_by(|a, b| a.1.total_cmp(&b.1)).map(|c| c.0);
        }
        // Plugins may keep it from going for them (`EntityTargetLivingEntityEvent`).
        let found = found.filter(|t| {
            let reason = if self.players.contains_key(t) { "CLOSEST_PLAYER" } else { "CLOSEST_ENTITY" };
            crate::plugins::events::on_entity_target(self, world, id, *t, reason)
        });
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let Some(m) = e.mob_mut() else { return };
        // (A plugin may have given it a target meanwhile.)
        if m.brain.target == target {
            let next = kept.or(found);
            if next != target {
                m.brain.target = next;
                m.brain.attack_cooldown = SHOT_PAUSE;
            }
        }
        let main = m.brain.target.unwrap_or(0);
        if let Some(w) = m.wither.as_deref_mut() {
            if w.targets[0] != main {
                w.targets[0] = main;
                e.metadata_dirty = true;
            }
        }
    }

    /// The middle head shoots at the target every two seconds it can see it.
    fn wither_middle_head(&mut self, world: usize, id: i32) {
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let eye = e.eye_pos();
        let Some(m) = e.mob() else { return };
        let Some(target) = m.brain.target else { return };
        let cooldown = m.brain.attack_cooldown - 1;
        let seen = cooldown <= 0 && self.wither_sight(world, target).is_some_and(|(_, their_eye)| clip_blocks(&self.worlds[world], eye, their_eye).is_none());
        if let Some(m) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
            m.brain.attack_cooldown = if cooldown <= 0 { SHOT_PAUSE } else { cooldown };
        }
        if seen {
            self.shoot_skull_at(world, id, 0, target);
        }
    }

    /// The side heads each pick their own target; on normal and hard, one left with nothing to
    /// shoot at for a while sends a blue skull somewhere near.
    fn wither_side_heads(&mut self, world: usize, id: i32) {
        let harsh = matches!(self.difficulty, Difficulty::Normal | Difficulty::Hard);
        for side in 0..2 {
            let mut rng = rand::thread_rng();
            let Some(e) = self.worlds[world].entities.get(&id) else { return };
            let (age, pos, eye) = (e.age, e.pos, e.eye_pos());
            let Some(w) = e.mob().and_then(|m| m.wither.as_deref()) else { return };
            if age < w.next_update[side] {
                continue;
            }
            let (target, idle) = (w.targets[side + 1], w.idle[side]);
            let Some(w) = self.wither_brain(world, id) else { return };
            w.next_update[side] = age + 10 + rng.gen_range(0..10);
            if harsh {
                w.idle[side] += 1;
                if idle > 15 {
                    w.idle[side] = 0;
                    let at = Vec3::new(pos.x + rng.gen_range(-10.0..10.0), pos.y + rng.gen_range(-5.0..5.0), pos.z + rng.gen_range(-10.0..10.0));
                    self.shoot_skull(world, id, side + 1, at, true);
                }
            }
            if target > 0 {
                let ok = self.wither_may_target(world, id, target) && self.wither_sight(world, target).is_some_and(|(at, their_eye)| at.distance_squared(pos) <= HEAD_REACH * HEAD_REACH && clip_blocks(&self.worlds[world], eye, their_eye).is_none());
                if ok {
                    self.shoot_skull_at(world, id, side + 1, target);
                    if let Some(w) = self.wither_brain(world, id) {
                        w.next_update[side] = age + 40 + rng.gen_range(0..20);
                        w.idle[side] = 0;
                    }
                    continue;
                }
            }
            let next = if target > 0 {
                0
            } else {
                let near = self.wither_candidates(world, id, HEAD_PICK, 8.0);
                match near.is_empty() {
                    true => continue,
                    false => near[rng.gen_range(0..near.len())].0,
                }
            };
            if let Some(e) = self.worlds[world].entities.get_mut(&id) {
                e.metadata_dirty = true;
                if let Some(w) = e.mob_mut().and_then(|m| m.wither.as_deref_mut()) {
                    w.targets[side + 1] = next;
                }
            }
        }
    }

    /// Its flight: up to its target (above it until powered) and after it until within three
    /// blocks; with no target it strays about and settles.
    fn wither_fly(&mut self, world: usize, id: i32) {
        let target = self.worlds[world].entities.get(&id).and_then(|e| e.mob()).and_then(|m| m.brain.target);
        let target = target.and_then(|t| self.wither_sight(world, t)).map(|(at, _)| at);
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let powered = powered(e);
        let (pos, on_ground, mut vel) = (e.pos, e.on_ground, e.vel);
        let Some(w) = e.mob_mut().and_then(|m| m.wither.as_deref_mut()) else { return };
        vel.y *= 0.6;
        if let Some(at) = target {
            if pos.y < at.y || !powered && pos.y < at.y + 5.0 {
                vel.y = vel.y.max(0.0);
                vel.y += 0.3 - vel.y * 0.6;
            }
            let d = Vec3::new(at.x - pos.x, 0.0, at.z - pos.z);
            if d.x * d.x + d.z * d.z > 9.0 {
                let d = d.normalize();
                vel.x += d.x * 0.3 - vel.x * 0.6;
                vel.z += d.z * 0.3 - vel.z * 0.6;
            }
            w.wander = None;
        } else {
            let mut rng = rand::thread_rng();
            if w.wander.is_none() && rng.gen_range(0..120) == 0 {
                w.wander = Some(Vec3::new(pos.x + rng.gen_range(-10.0..10.0), pos.y + rng.gen_range(-4.0..7.0), pos.z + rng.gen_range(-10.0..10.0)));
            }
            match w.wander.filter(|at| at.distance_squared(pos) > 2.0) {
                Some(at) => vel = vel.add(at.sub(pos).normalize().scale(0.04)),
                None => {
                    w.wander = None;
                    if !on_ground {
                        vel.y -= 0.08;
                    }
                }
            }
        }
        if vel.x * vel.x + vel.z * vel.z > 0.05 {
            e.yaw = (vel.z.atan2(vel.x).to_degrees() as f32) - 90.0;
        }
        e.vel = vel;
    }

    /// A second after it was hurt it breaks the blocks it is in and around, with mob
    /// griefing, unless plugins spare them (`EntityChangeBlockEvent`).
    fn wither_break_out(&mut self, world: usize, id: i32) {
        let Some(w) = self.wither_brain(world, id) else { return };
        if w.destroy_ticks <= 0 {
            return;
        }
        w.destroy_ticks -= 1;
        if w.destroy_ticks > 0 || !self.worlds[world].rules.bool("mob_griefing") {
            return;
        }
        let Some(e) = self.worlds[world].entities.get(&id) else { return };
        let (pos, width, height) = (e.pos, e.info.width, e.info.height);
        let (reach, up) = ((width / 2.0 + 1.0).floor() as i32, height.floor() as i32);
        let (x, y, z) = (pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32);
        let drops = self.worlds[world].rules.bool("block_drops");
        let mut broke = false;
        for bx in x - reach..=x + reach {
            for by in y..=y + up {
                for bz in z - reach..=z + reach {
                    let Some(state) = self.worlds[world].block_at(bx, by, bz).filter(|s| destroys(*s)) else { continue };
                    // Water and lava stay: there is nothing to break.
                    if matches!(blocks::block_of_state(state).name, "minecraft:water" | "minecraft:lava") {
                        continue;
                    }
                    let at = BlockPos::new(bx, by, bz);
                    if !crate::plugins::events::on_entity_change_block(self, world, id, at, blocks::AIR, false) {
                        continue;
                    }
                    if drops {
                        self.drop_block_loot(world, at, state, None, None);
                    }
                    self.set_block_and_update(world, at, blocks::AIR);
                    broke = true;
                }
            }
        }
        if broke {
            self.broadcast_level_event(world, 1022, BlockPos::new(x, y, z), 0, false);
        }
    }

    /// A wither skull hits (`WitherSkull.onHitEntity`, `onHit`): 8 damage and the wither
    /// effect by difficulty, the shooter healing on a kill, then a blast of power 1.
    pub(super) fn wither_skull_hits(&mut self, world: usize, id: i32, at: Vec3, victim: Option<i32>) {
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let EntityKind::Thrown { owner, .. } = e.kind else { return };
        e.removed = true;
        e.pos = at;
        if let Some(v) = victim {
            let shooter = owner.filter(|o| self.players.contains_key(o) || self.worlds[world].entities.get(o).is_some_and(|e| e.mob().is_some()));
            let hit = match shooter {
                Some(o) => self.hurt_entity(world, v, Damage { kind: "minecraft:wither_skull", attacker: Some(o), direct: Some(id), position: Some(at) }, SKULL_DAMAGE),
                None => self.hurt_entity(world, v, Damage::new("minecraft:magic"), 5.0),
            };
            if hit {
                let killed = self.players.get(&v).map(|p| p.dead).unwrap_or_else(|| self.worlds[world].entities.get(&v).and_then(|e| e.mob()).is_some_and(|m| m.living.is_dead()));
                if let Some(o) = shooter.filter(|_| killed) {
                    if let Some(m) = self.worlds[world].entities.get_mut(&o).and_then(|e| e.mob_mut()) {
                        m.living.health = (m.living.health + SKULL_KILL_HEAL).min(m.living.max_health);
                    }
                }
                let seconds = match self.difficulty {
                    Difficulty::Normal => 10,
                    Difficulty::Hard => 40,
                    _ => 0,
                };
                if let Some(effect) = super::effects::ActiveEffect::new("minecraft:wither", 20 * seconds, 1).filter(|_| seconds > 0 && !killed) {
                    self.add_effect(world, v, effect, "ATTACK");
                }
            }
        }
        let griefing = self.worlds[world].rules.bool("mob_griefing");
        if let Some((radius, fire)) = crate::plugins::events::on_explosion_prime(self, world, id, 1.0, false) {
            self.explode_with(world, at, radius, griefing, fire, Some(id));
        }
    }

    /// A mob that dies by the wither's
    /// hand leaves a wither rose where it stood, or drops one (`createWitherRose`).
    pub(super) fn wither_rose(&mut self, world: usize, pos: Vec3) {
        let at = BlockPos::new(pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32);
        let Some(rose) = blocks::default_state("minecraft:wither_rose") else { return };
        let room = self.worlds[world].block_at(at.x, at.y, at.z).is_some_and(blocks::is_air);
        if self.worlds[world].rules.bool("mob_griefing") && room && crate::world::block_updates::Level::new(&mut self.worlds[world]).can_survive(rose, at) {
            self.set_block_and_update(world, at, rose);
        } else if let Some(item) = paper_data::items::id("minecraft:wither_rose") {
            self.spawn_item(world, pos, Slot::of(item as i32, 1), Vec3::new(0.0, 0.2, 0.0), 10);
        }
    }

    /// Shows each wither's boss bar to those who see the wither, and takes it from those who
    /// no longer do (`startSeenByPlayer`, `stopSeenByPlayer`, `setProgress`).
    pub(super) fn update_wither_bars(&mut self, world: usize) {
        if self.worlds[world].wither_bars.is_empty() {
            return;
        }
        let mut bars = std::mem::take(&mut self.worlds[world].wither_bars);
        bars.retain(|id, bar| {
            let wither = self.worlds[world].entities.get(id).filter(|e| !e.removed && e.is_alive());
            let viewers = wither.map(|e| e.viewers.clone()).unwrap_or_default();
            for v in bar.viewers.difference(&viewers) {
                self.send(*v, &play::BossEvent { uuid: bar.uuid, action: play::BossEventAction::Remove });
            }
            let Some((e, mob)) = wither.and_then(|e| Some((e, e.mob()?))) else { return false };
            let progress = if mob.spawn_charge > 0 {
                1.0 - mob.spawn_charge as f32 / super::golems::SPAWN_CHARGE as f32
            } else {
                mob.living.health / mob.living.max_health
            }
            .clamp(0.0, 1.0);
            let title = e.custom_name.clone().unwrap_or_else(|| Component::translatable("entity.minecraft.wither", vec![]));
            for v in &viewers {
                if !bar.viewers.contains(v) {
                    self.send(*v, &play::BossEvent { uuid: bar.uuid, action: play::BossEventAction::Add { title: title.clone(), health: progress, color: BAR_COLOR, division: 0, flags: BAR_FLAGS } });
                    continue;
                }
                if progress != bar.progress {
                    self.send(*v, &play::BossEvent { uuid: bar.uuid, action: play::BossEventAction::UpdateHealth(progress) });
                }
                if title != bar.title {
                    self.send(*v, &play::BossEvent { uuid: bar.uuid, action: play::BossEventAction::UpdateTitle(title.clone()) });
                }
            }
            (bar.viewers, bar.progress, bar.title) = (viewers, progress, title);
            true
        });
        self.worlds[world].wither_bars = bars;
    }

    /// Notes a wither that has a turn, so that its bar is shown.
    pub(super) fn keep_wither_bar(&mut self, world: usize, id: i32) {
        self.worlds[world].wither_bars.entry(id).or_insert_with(|| WitherBar { uuid: Uuid::new_v4(), viewers: Default::default(), progress: -1.0, title: Component::translatable("entity.minecraft.wither", vec![]) });
    }
}
