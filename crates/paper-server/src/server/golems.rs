//! Golems built from blocks (`CarvedPumpkinBlock.trySpawnGolem`): a carved pumpkin or jack
//! o'lantern put on two snow blocks makes a snow golem, and on a T of four iron blocks (with
//! nothing beside its head or its leg) an iron golem, and on a copper block a copper golem.
//! The blocks become the golem (the copper block a copper chest). As with
//! vanilla's `BlockPattern`, the shapes count in any orientation, sideways and upside down
//! too.
//!
//! The wither is built the same way (`WitherSkullBlock.checkSpawn`): three wither skeleton
//! skulls over a T of soul sand or soul soil, with air either side of its foot.

use super::mobs::SpawnReason;
use super::Server;
use crate::config::Difficulty;
use crate::world::entity::{Entity, Vec3};
use crate::world::World;
use paper_data::blocks;
use paper_protocol::codec::BlockPos;
use paper_protocol::packets::play;

const COPPER_GOLEM: &str = "minecraft:copper_golem";
pub const WITHER: &str = "minecraft:wither";
/// How long a new wither charges up, in ticks.
pub const SPAWN_CHARGE: i32 = 220;

const DIRS: [(i32, i32, i32); 6] = [(0, 1, 0), (0, -1, 0), (1, 0, 0), (-1, 0, 0), (0, 0, 1), (0, 0, -1)];

fn is_head(name: &str) -> bool {
    matches!(name, "minecraft:carved_pumpkin" | "minecraft:jack_o_lantern")
}

fn step(p: BlockPos, (dx, dy, dz): (i32, i32, i32), n: i32) -> BlockPos {
    BlockPos::new(p.x + dx * n, p.y + dy * n, p.z + dz * n)
}

/// The golem the blocks around `head` make: its kind, its blocks, and the block it stands in.
/// Without `head_placed` the head may still be missing (a dispenser asking whether a pumpkin
/// would make one).
pub fn golem_at(world: &World, head: BlockPos, head_placed: bool) -> Option<(&'static str, Vec<BlockPos>, BlockPos)> {
    let name = |p: BlockPos| world.block_at(p.x, p.y, p.z).map(|s| blocks::block_of_state(s).name);
    if head_placed && !name(head).is_some_and(is_head) {
        return None;
    }
    let is = |p: BlockPos, block: &str| name(p) == Some(block);
    let air = |p: BlockPos| world.block_at(p.x, p.y, p.z).is_some_and(blocks::is_air);
    // Two snow blocks below the head make a snow golem (tried first).
    for up in DIRS {
        let down = (-up.0, -up.1, -up.2);
        let (body, base) = (step(head, down, 1), step(head, down, 2));
        if is(body, "minecraft:snow_block") && is(base, "minecraft:snow_block") {
            return Some(("minecraft:snow_golem", vec![head, body, base], base));
        }
    }
    // An iron body with arms either side and a leg below, with air beside the head and leg.
    for up in DIRS {
        let down = (-up.0, -up.1, -up.2);
        for side in DIRS {
            if side == up || side == down {
                continue;
            }
            let (body, leg) = (step(head, down, 1), step(head, down, 2));
            let arms = [step(body, side, 1), step(body, side, -1)];
            let iron = |p: BlockPos| is(p, "minecraft:iron_block");
            let clear = [step(head, side, 1), step(head, side, -1), step(leg, side, 1), step(leg, side, -1)];
            if iron(body) && iron(leg) && arms.iter().all(|a| iron(*a)) && clear.iter().all(|c| air(*c)) {
                return Some(("minecraft:iron_golem", vec![head, body, arms[0], arms[1], leg], leg));
            }
        }
    }
    // A block of copper below the head, whatever its age or wax.
    for up in DIRS {
        let body = step(head, up, -1);
        if world.block_at(body.x, body.y, body.z).is_some_and(|s| in_tag(s, "minecraft:copper")) {
            return Some((COPPER_GOLEM, vec![head, body], head));
        }
    }
    None
}

/// How weathered a copper block is, counted as `WeatherState` does.
fn weathering(name: &str) -> i32 {
    ["exposed_", "weathered_", "oxidized_"].iter().position(|age| name.contains(age)).map_or(0, |i| i as i32 + 1)
}

fn is_wither_skull(name: &str) -> bool {
    matches!(name, "minecraft:wither_skeleton_skull" | "minecraft:wither_skeleton_wall_skull")
}

/// The wither's T of soul blocks, wherever `skull` is one of the three places for skulls on
/// it: the skulls' places, the blocks below them, and whether the wither faces along the x
/// axis. Without `skulls_placed` the skulls may still be missing.
pub fn wither_at(world: &World, skull: BlockPos, skulls_placed: bool) -> Option<(Vec<BlockPos>, BlockPos, bool)> {
    let name = |p: BlockPos| world.block_at(p.x, p.y, p.z).map(|s| blocks::block_of_state(s).name);
    let base = |p: BlockPos| world.block_at(p.x, p.y, p.z).is_some_and(|s| in_tag(s, "minecraft:wither_summon_base_blocks"));
    let air = |p: BlockPos| world.block_at(p.x, p.y, p.z).is_some_and(blocks::is_air);
    for up in DIRS {
        let down = (-up.0, -up.1, -up.2);
        for side in DIRS {
            if side == up || side == down {
                continue;
            }
            for offset in [0, 1, -1] {
                let head = step(skull, side, offset);
                let heads = [head, step(head, side, 1), step(head, side, -1)];
                let body = step(head, down, 1);
                let foot = step(head, down, 2);
                let t = [body, step(body, side, 1), step(body, side, -1), foot];
                if t.iter().all(|p| base(*p)) && air(step(foot, side, 1)) && air(step(foot, side, -1)) && (!skulls_placed || heads.iter().all(|p| name(*p).is_some_and(is_wither_skull))) {
                    let mut parts = heads.to_vec();
                    parts.extend(t);
                    // It faces out of the plane of the T.
                    let along_x = up.0 == 0 && side.0 == 0;
                    return Some((parts, foot, along_x));
                }
            }
        }
    }
    None
}

fn in_tag(state: u32, tag: &str) -> bool {
    let block = blocks::block_id_of_state(state) as i32;
    paper_data::synced::tag("minecraft:block", tag).is_some_and(|ids| ids.contains(&block))
}

impl Server {
    /// A wither skeleton skull was put down, by a player or a dispenser: the wither its
    /// blocks make, if any. It starts charging up (`WitherBoss.makeInvulnerable`). Not in
    /// peaceful.
    pub(super) fn try_spawn_wither(&mut self, world: usize, skull: BlockPos) {
        let w = &self.worlds[world];
        let placed = w.block_at(skull.x, skull.y, skull.z).is_some_and(|s| is_wither_skull(blocks::block_of_state(s).name));
        if !placed || self.difficulty == Difficulty::Peaceful {
            return;
        }
        let Some((parts, foot, along_x)) = wither_at(w, skull, true) else { return };
        let at = Vec3::new(foot.x as f64 + 0.5, foot.y as f64 + 0.55, foot.z as f64 + 0.5);
        let yaw = if along_x { 0.0 } else { 90.0 };
        self.build_golem(world, WITHER, at, &parts, |e| {
            e.yaw = yaw;
            if let Some(m) = e.mob_mut() {
                m.spawn_charge = SPAWN_CHARGE;
                m.living.health = m.living.max_health / 3.0;
            }
        });
    }

    /// Spawns a built mob and breaks the blocks it was built of, unless plugins refuse it
    /// (`CreatureSpawnEvent`): then the blocks stay. Returns whether it spawned.
    fn build_golem(&mut self, world: usize, kind: &str, at: Vec3, parts: &[BlockPos], set_up: impl FnOnce(&mut Entity)) -> bool {
        let Some(id) = self.spawn_mob_unannounced(world, kind, at, SpawnReason::Built) else { return false };
        if let Some(e) = self.worlds[world].entities.get_mut(&id) {
            set_up(e);
            if let Some(m) = e.mob_mut() {
                m.persistent = true;
            }
        }
        crate::plugins::events::on_creature_spawn(self, world, id, SpawnReason::Built);
        if self.worlds[world].entities.get(&id).is_none_or(|e| e.removed) {
            return false;
        }
        for p in parts {
            let old = self.worlds[world].block_at(p.x, p.y, p.z).unwrap_or(blocks::AIR);
            self.send_near(world, *p, 64.0, None, &play::LevelEvent { event: 2001, pos: *p, data: old as i32, global: false });
            self.set_block_and_update(world, *p, blocks::AIR);
        }
        true
    }

    /// A charging wither's tick (`WitherBoss.customServerAiStep` while invulnerable): it
    /// hangs where it is and heals, and at the end blows up what is around it.
    pub(super) fn charge_wither(&mut self, world: usize, id: i32) {
        let griefing = self.worlds[world].rules.bool("mob_griefing");
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let (age, pos, eye, silent) = (e.age, e.pos, e.eye_pos(), e.flags.silent);
        e.vel = Vec3::new(0.0, 0.0, 0.0);
        e.metadata_dirty = true;
        let Some(m) = e.mob_mut() else { return };
        m.spawn_charge -= 1;
        let done = m.spawn_charge <= 0;
        if age % 10 == 0 {
            m.living.health = (m.living.health + 10.0).min(m.living.max_health);
        }
        if !done {
            return;
        }
        // Plugins may change or stop the blast (`ExplosionPrimeEvent`).
        if let Some((radius, fire)) = crate::plugins::events::on_explosion_prime(self, world, id, 7.0, false) {
            self.explode_with(world, eye, radius, griefing, fire, Some(id));
        }
        if !silent {
            let at = BlockPos::new(pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32);
            self.broadcast_level_event(world, 1023, at, 0, true);
        }
    }

    /// A carved pumpkin or jack o'lantern was placed: the golem its blocks make, if any
    /// (`spawnGolemInWorld`: the blocks break, and the golem stands where the lowest was).
    pub(super) fn try_spawn_golem(&mut self, world: usize, head: BlockPos) {
        let Some((kind, parts, stands)) = golem_at(&self.worlds[world], head, true) else { return };
        let at = Vec3::new(stands.x as f64 + 0.5, stands.y as f64 + 0.05, stands.z as f64 + 0.5);
        // A copper golem takes its age from the copper block, which turns into a copper chest
        // facing as the pumpkin did.
        let copper = (kind == COPPER_GOLEM).then(|| {
            let state = |p: BlockPos| self.worlds[world].block_at(p.x, p.y, p.z).unwrap_or(blocks::AIR);
            let name = blocks::block_of_state(state(parts[1])).name;
            let facing = blocks::property(state(head), "facing").unwrap_or("north");
            let chest = blocks::default_state(&format!("{}_chest", name.trim_end_matches("_block"))).and_then(|c| blocks::with_property(c, "facing", facing));
            (parts[1], chest, weathering(name))
        });
        let spawned = self.build_golem(world, kind, at, &parts, |e| {
            if let (Some((_, _, age)), Some(m)) = (copper, e.mob_mut()) {
                m.variant = age;
            }
        });
        if let Some((pos, Some(chest), _)) = copper.filter(|_| spawned) {
            self.set_block_and_update(world, pos, chest);
        }
    }
}
