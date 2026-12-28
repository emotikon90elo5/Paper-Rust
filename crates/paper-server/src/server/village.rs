//! Villagers' lives: beds and the day's schedule (vanilla's `villager_schedule` timeline),
//! meeting at bells, gossip, farming and sharing food, children, and calling iron golems.
//!
//! A village of a hundred must not cost much: what is around is looked up once for all
//! (every ten ticks), beds and bells are kept per chunk, and each villager thinks only every
//! tenth tick.

use super::mobs::SpawnReason;
use super::villagers::{center, merchant_mut, merchant_of, VILLAGER};
use super::Server;
use crate::world::chunk::ChunkPos;
use crate::world::entity::{collides, Aabb, EntityKind, Vec3};
use crate::world::merchant::{GossipType, Life, Merchant};
use paper_data::{blocks, items};
use paper_protocol::codec::{BlockPos, VarInt};
use paper_protocol::packets::{encode_packet, play};
use paper_protocol::types::{ItemStack, Slot};
use rand::seq::SliceRandom;
use rand::Rng;
use std::collections::{HashMap, HashSet};

/// How long a chunk's beds and bells are believed.
const POI_AGE: i64 = 100;
/// How far a villager looks for a bed or a bell.
const POI_RANGE: i32 = 48;

#[derive(Default)]
pub(crate) struct Cache {
    worlds: HashMap<usize, Nearby>,
    poi: HashMap<(usize, ChunkPos), Poi>,
}

/// What the villagers of a world may run into.
#[derive(Default)]
struct Nearby {
    villagers: Vec<(i32, Vec3)>,
    /// Monsters villagers flee, and how close is too close.
    hostiles: Vec<(Vec3, f64)>,
    golems: Vec<Vec3>,
}

struct Poi {
    scanned: i64,
    beds: Vec<BlockPos>,
    bells: Vec<BlockPos>,
}

/// What the day is for (`minecraft:gameplay/villager_activity` and `baby_villager_activity`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Work,
    Meet,
    Play,
    Rest,
}

pub fn activity(day_time: i64, baby: bool) -> Activity {
    let t = day_time.rem_euclid(24000);
    if !(10..12000).contains(&t) {
        return Activity::Rest;
    }
    match t {
        _ if baby => match t {
            3000..6000 | 10000..12000 => Activity::Play,
            _ => Activity::Idle,
        },
        2000..9000 => Activity::Work,
        9000..11000 => Activity::Meet,
        _ => Activity::Idle,
    }
}

/// How far villagers keep from a monster (`VillagerHostilesSensor`).
fn hostile_range(name: &str) -> Option<f64> {
    Some(match name.strip_prefix("minecraft:")? {
        "drowned" | "husk" | "vex" | "zombie" | "zombie_villager" => 8.0,
        "vindicator" | "zoglin" => 10.0,
        "evoker" | "illusioner" | "ravager" => 12.0,
        "pillager" => 15.0,
        _ => return None,
    })
}

/// `VillagerFood.nutrition`.
fn food_points(item: i32) -> i32 {
    match items::get(item as u32).map(|i| i.name) {
        Some("minecraft:bread") => 4,
        Some("minecraft:potato" | "minecraft:carrot" | "minecraft:beetroot") => 1,
        _ => 0,
    }
}

fn item_name(item: i32) -> &'static str {
    items::get(item as u32).map_or("", |i| i.name)
}

/// The block a villager plants from a seed (`villager_plantable_seeds`).
fn crop_of(seed: &str) -> Option<&'static str> {
    Some(match seed {
        "minecraft:wheat_seeds" => "minecraft:wheat",
        "minecraft:potato" => "minecraft:potatoes",
        "minecraft:carrot" => "minecraft:carrots",
        "minecraft:beetroot_seeds" => "minecraft:beetroots",
        "minecraft:torchflower_seeds" => "minecraft:torchflower_crop",
        "minecraft:pitcher_pod" => "minecraft:pitcher_crop",
        _ => return None,
    })
}

/// Whether villagers pick an item up (`villager_picks_up`, food, and a farmer's bone meal).
fn wants_item(profession: &str, item: i32) -> bool {
    let name = item_name(item);
    food_points(item) > 0 || crop_of(name).is_some() || name == "minecraft:wheat" || profession == "minecraft:farmer" && name == "minecraft:bone_meal"
}

/// A crop fully grown (`CropBlock.isMaxAge`).
fn ripe(state: u32) -> bool {
    let max = match blocks::block_of_state(state).name {
        "minecraft:wheat" | "minecraft:carrots" | "minecraft:potatoes" => "7",
        "minecraft:beetroots" => "3",
        _ => return false,
    };
    blocks::property(state, "age") == Some(max)
}

pub fn food_in(life: &Life) -> i32 {
    life.inventory.iter().map(|s| food_points(s.item) * s.count).sum()
}

fn count_item(life: &Life, name: &str) -> i32 {
    life.inventory.iter().filter(|s| item_name(s.item) == name).map(|s| s.count).sum()
}

/// Puts a stack in a villager's inventory; returns how many did not fit.
fn add_item(life: &mut Life, stack: &ItemStack) -> i32 {
    let max = super::entities::max_stack(stack);
    let mut left = stack.count;
    for have in life.inventory.iter_mut().filter(|s| super::entities::same_item(s, stack)) {
        let take = (max - have.count).clamp(0, left);
        have.count += take;
        left -= take;
    }
    while left > 0 && life.inventory.len() < Life::SLOTS {
        life.inventory.push(stack.with_count(left.min(max)));
        left -= left.min(max);
    }
    left
}

fn remove_items(life: &mut Life, name: &str, mut n: i32) {
    for s in life.inventory.iter_mut().filter(|s| item_name(s.item) == name) {
        let take = s.count.min(n);
        s.count -= take;
        n -= take;
    }
    life.inventory.retain(|s| s.count > 0);
}

/// `eatAndDigestFood`: eats until full, then spends a meal.
fn eat_and_digest(life: &mut Life) {
    for s in life.inventory.iter_mut() {
        let points = food_points(s.item);
        while points > 0 && life.food < 12 && s.count > 0 {
            life.food += points;
            s.count -= 1;
        }
    }
    life.inventory.retain(|s| s.count > 0);
    life.food = (life.food - 12).max(0);
}

fn near(pos: Vec3, block: BlockPos, distance: f64) -> bool {
    center(block).distance_squared(pos) < distance * distance
}

fn block_of(pos: Vec3) -> (i32, i32, i32) {
    (pos.x.floor() as i32, pos.y.floor() as i32, pos.z.floor() as i32)
}

impl Server {
    /// Every ten ticks: where villagers, monsters and golems are.
    pub(super) fn look_around_villages(&mut self, world: usize) {
        if self.worlds[world].age % 10 != 0 {
            return;
        }
        let mut n = Nearby::default();
        for (id, e) in self.worlds[world].entities.iter().filter(|(_, e)| e.is_alive()) {
            match &e.info.name[..] {
                VILLAGER => n.villagers.push((*id, e.pos)),
                "minecraft:iron_golem" => n.golems.push(e.pos),
                name => {
                    if let Some(range) = hostile_range(name).filter(|_| e.mob().is_some()) {
                        n.hostiles.push((e.pos, range));
                    }
                }
            }
        }
        // Found in the same order every time, whatever the map does.
        n.villagers.sort_unstable_by_key(|(id, _)| *id);
        self.village.worlds.insert(world, n);
    }

    /// The nearest villager a zombie at `eye` can see.
    pub(super) fn village_prey(&self, world: usize, eye: Vec3, range: f64) -> Option<i32> {
        let w = &self.worlds[world];
        let mut near: Vec<(f64, i32, Vec3)> = self.village.worlds.get(&world)?.villagers.iter().map(|(id, p)| (p.distance_squared(eye), *id, *p)).filter(|(d, _, _)| *d < range * range).collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.into_iter().take(4).find(|(_, id, at)| w.entities.get(id).is_some_and(|e| e.is_alive()) && super::combat::clip_blocks(w, eye, Vec3::new(at.x, at.y + 1.5, at.z)).is_none()).map(|(_, id, _)| id)
    }

    /// The beds and bells of a chunk, looked up again when old.
    fn chunk_poi(&mut self, world: usize, at: ChunkPos) -> Option<&Poi> {
        let age = self.worlds[world].age;
        let Some(chunk) = self.worlds[world].chunks.get(&at) else {
            self.village.poi.remove(&(world, at));
            return None;
        };
        if self.village.poi.get(&(world, at)).is_none_or(|p| age - p.scanned >= POI_AGE || age < p.scanned) {
            let mut poi = Poi { scanned: age, beds: Vec::new(), bells: Vec::new() };
            let wanted = |state: u16| {
                let name = blocks::block_of_state(state as u32).name;
                name == "minecraft:bell" || name.ends_with("_bed") && name != "minecraft:straw_bed"
            };
            for (si, section) in chunk.sections.iter().enumerate() {
                if !section.contains_where(wanted) {
                    continue;
                }
                let base = chunk.min_y + si as i32 * 16;
                for y in 0..16 {
                    for z in 0..16 {
                        for x in 0..16 {
                            let state = section.get(x, y, z);
                            if !wanted(state as u16) {
                                continue;
                            }
                            let pos = BlockPos::new(at.x * 16 + x as i32, base + y as i32, at.z * 16 + z as i32);
                            if blocks::block_of_state(state).name == "minecraft:bell" {
                                poi.bells.push(pos);
                            } else if blocks::property(state, "part") == Some("head") {
                                poi.beds.push(pos);
                            }
                        }
                    }
                }
            }
            self.village.poi.insert((world, at), poi);
        }
        self.village.poi.get(&(world, at))
    }

    /// The nearest bed head or bell within reach of `from` that is not `taken`.
    fn nearest_poi(&mut self, world: usize, from: Vec3, bed: bool, taken: &HashSet<BlockPos>) -> Option<BlockPos> {
        let (x, _, z) = block_of(from);
        let mut best: Option<(f64, BlockPos)> = None;
        for cx in (x - POI_RANGE) >> 4..=(x + POI_RANGE) >> 4 {
            for cz in (z - POI_RANGE) >> 4..=(z + POI_RANGE) >> 4 {
                let Some(poi) = self.chunk_poi(world, ChunkPos::new(cx, cz)) else { continue };
                for &pos in if bed { &poi.beds } else { &poi.bells } {
                    let d = center(pos).distance_squared(from);
                    if d <= (POI_RANGE * POI_RANGE) as f64 && !taken.contains(&pos) && best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, pos));
                    }
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// The state of the bed whose head is at `head`, if it is (still) there.
    fn bed_head(&self, world: usize, head: BlockPos) -> Option<u32> {
        let state = self.worlds[world].block_at(head.x, head.y, head.z)?;
        (blocks::block_of_state(state).name.ends_with("_bed") && blocks::property(state, "part") == Some("head")).then_some(state)
    }

    /// An unclaimed, free bed for a villager (or its child).
    fn vacant_bed(&mut self, world: usize, from: Vec3) -> Option<BlockPos> {
        let mut taken: HashSet<BlockPos> = self.worlds[world].entities.values().filter_map(|e| e.mob()?.merchant.as_deref()?.life.home).collect();
        // Beds someone lies in, and beds gone since they were last looked up.
        loop {
            let bed = self.nearest_poi(world, from, true, &taken)?;
            match self.bed_head(world, bed) {
                Some(s) if blocks::property(s, "occupied") != Some("true") => return Some(bed),
                _ => taken.insert(bed),
            };
        }
    }

    /// One villager's turn. Returns whether it has something better to do than work.
    pub(super) fn tick_village(&mut self, world: usize, id: i32) -> bool {
        let w = &self.worlds[world];
        let (age, day_time) = (w.age, w.day_time);
        let Some(e) = w.entities.get(&id) else { return true };
        if e.flags.no_ai || e.flags.unaware {
            return false;
        }
        let pos = e.pos;
        let Some(mob) = e.mob() else { return true };
        let (baby, hurt) = (mob.baby, mob.living.hurt_time > 0);
        let Some(m) = mob.merchant.as_deref() else { return true };
        let now = activity(day_time, baby);
        if let Some(bed) = m.life.sleeping {
            let frightened = (age + id as i64) % 10 == 0 && self.threat(world, pos).is_some();
            if now != Activity::Rest || hurt || frightened || self.bed_head(world, bed).is_none() {
                self.stop_villager_sleeping(world, id);
            }
            return true;
        }
        if (age + id as i64) % 10 != 0 {
            return m.life.busy;
        }
        let busy = self.think(world, id, now, age);
        if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
            m.life.busy = busy;
        }
        busy
    }

    /// The nearest monster close enough to flee.
    fn threat(&self, world: usize, pos: Vec3) -> Option<Vec3> {
        let hostiles = &self.village.worlds.get(&world)?.hostiles;
        hostiles.iter().filter(|(p, range)| p.distance_squared(pos) < range * range).map(|(p, _)| *p).min_by(|a, b| a.distance_squared(pos).total_cmp(&b.distance_squared(pos)))
    }

    fn walk(&mut self, world: usize, id: i32, to: Vec3) {
        if let Some(mob) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
            mob.brain.walk_target = Some(to);
        }
    }

    fn think(&mut self, world: usize, id: i32, now: Activity, age: i64) -> bool {
        let Some(e) = self.worlds[world].entities.get(&id) else { return true };
        let pos = e.pos;
        let Some(mob) = e.mob() else { return true };
        let (panicking, trading) = (mob.brain.panic_ticks > 0, mob.merchant.as_ref().is_some_and(|m| m.trading_player.is_some()));

        // A golem in sight is remembered (`GolemSensor`).
        if self.village.worlds.get(&world).is_some_and(|n| n.golems.iter().any(|g| g.distance_squared(pos) < 16.0 * 16.0)) {
            if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
                m.life.golem_seen_until = age + 599;
            }
        }
        // Fright: away from the monster, calling for a golem now and then.
        let threat = self.threat(world, pos);
        if threat.is_some() || panicking {
            if let Some(from) = threat {
                let away = Vec3::new(pos.x - from.x, 0.0, pos.z - from.z).normalize().scale(8.0);
                self.walk(world, id, pos.add(away));
            }
            if (age / 10 + id as i64) % 10 == 0 {
                self.call_golem(world, id, 3);
            }
            return true;
        }
        if trading {
            return false;
        }
        self.pick_up_food(world, id);
        self.claim_bed(world, id, age);
        if let Some(busy) = self.courting(world, id, age) {
            return busy;
        }
        if self.fetch_food(world, id, age) {
            return true;
        }
        match now {
            Activity::Rest => self.go_to_bed(world, id, age),
            Activity::Work => self.farm(world, id, age),
            Activity::Meet => {
                if self.socialize(world, id, age) {
                    return true;
                }
                self.go_to_bell(world, id)
            }
            Activity::Idle => self.socialize(world, id, age),
            Activity::Play => false,
        }
    }

    fn claim_bed(&mut self, world: usize, id: i32, age: i64) {
        let Some(m) = merchant_of(&self.worlds[world], id) else { return };
        let (home, next) = (m.life.home, m.life.next_bed_search);
        if let Some(home) = home {
            let loaded = self.worlds[world].block_at(home.x, home.y, home.z).is_some();
            if loaded && self.bed_head(world, home).is_none() {
                if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
                    m.life.home = None;
                }
            }
            return;
        }
        if age < next {
            return;
        }
        let Some(pos) = self.worlds[world].entities.get(&id).map(|e| e.pos) else { return };
        let bed = self.vacant_bed(world, pos);
        if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
            m.life.home = bed;
            m.life.next_bed_search = age + 100 + (id as i64 % 7) * 10;
        }
    }

    fn go_to_bed(&mut self, world: usize, id: i32, age: i64) -> bool {
        let Some(m) = merchant_of(&self.worlds[world], id) else { return false };
        let (Some(home), woken) = (m.life.home, m.life.last_woken) else { return false };
        let Some(pos) = self.worlds[world].entities.get(&id).map(|e| e.pos) else { return false };
        let Some(state) = self.bed_head(world, home) else { return false };
        if !near(pos, home, 2.0) {
            if let Some(spot) = self.spot_next_to(world, home) {
                self.walk(world, id, spot);
            }
            return true;
        }
        if blocks::property(state, "occupied") != Some("true") && woken.is_none_or(|t| age - t >= 100 || t > age) {
            self.start_villager_sleeping(world, id, home);
        }
        true
    }

    /// Lays a villager in the bed whose head is at `head` (`startSleeping`). Returns whether
    /// there is a bed there.
    pub fn start_villager_sleeping(&mut self, world: usize, id: i32, head: BlockPos) -> bool {
        let Some(state) = self.bed_head(world, head) else { return false };
        // The doors it came through are shut first (`SleepInBed.start`).
        self.close_doors(world, id, None);
        let age = self.worlds[world].age;
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return false };
        e.pos = Vec3::new(head.x as f64 + 0.5, head.y as f64 + 0.6875, head.z as f64 + 0.5);
        e.vel = Vec3::ZERO;
        e.metadata_dirty = true;
        let Some(mob) = e.mob_mut() else { return false };
        mob.brain.walk_target = None;
        mob.brain.look_at = None;
        mob.brain.path.clear();
        mob.brain.path_request = None;
        let Some(m) = mob.merchant.as_deref_mut() else { return false };
        m.life.sleeping = Some(head);
        m.life.last_slept = Some(age);
        m.life.busy = true;
        m.life.mate = None;
        self.worlds[world].reindex_entity(id);
        if let Some(occupied) = blocks::with_property(state, "occupied", "true") {
            self.set_block_and_update(world, head, occupied);
        }
        true
    }

    /// Gets a villager out of bed, if it is in one (`stopSleeping`).
    pub fn stop_villager_sleeping(&mut self, world: usize, id: i32) {
        let age = self.worlds[world].age;
        let Some(e) = self.worlds[world].entities.get_mut(&id) else { return };
        let yaw = e.yaw;
        let Some(m) = e.mob_mut().and_then(|m| m.merchant.as_deref_mut()) else { return };
        let Some(head) = m.life.sleeping.take() else { return };
        m.life.last_woken = Some(age);
        e.metadata_dirty = true;
        if let Some(state) = self.bed_head(world, head) {
            let up = self.stand_up_position(world, head, yaw).map(|l| Vec3::new(l.x, l.y, l.z));
            if let Some(free) = blocks::with_property(state, "occupied", "false") {
                self.set_block_and_update(world, head, free);
            }
            if let (Some(up), Some(e)) = (up, self.worlds[world].entities.get_mut(&id)) {
                e.pos = up;
                self.worlds[world].reindex_entity(id);
            }
        }
    }

    /// A player uses a bed a villager lies in: out it gets. Returns whether one did.
    pub(super) fn kick_villager_out_of_bed(&mut self, world: usize, head: BlockPos) -> bool {
        let sleeper = self.worlds[world].entities.iter().find(|(_, e)| e.mob().and_then(|m| m.merchant.as_deref()).is_some_and(|m| m.life.sleeping == Some(head))).map(|(id, _)| *id);
        if let Some(id) = sleeper {
            self.stop_villager_sleeping(world, id);
        }
        sleeper.is_some()
    }

    fn go_to_bell(&mut self, world: usize, id: i32) -> bool {
        let Some(pos) = self.worlds[world].entities.get(&id).map(|e| e.pos) else { return false };
        let Some(m) = merchant_of(&self.worlds[world], id) else { return false };
        let bell = match m.life.meeting {
            Some(b) if self.worlds[world].block_at(b.x, b.y, b.z).is_none_or(|s| blocks::block_of_state(s).name == "minecraft:bell") => Some(b),
            _ => {
                let found = self.nearest_poi(world, pos, false, &HashSet::new());
                if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
                    m.life.meeting = found;
                }
                found
            }
        };
        let Some(bell) = bell else { return false };
        if !near(pos, bell, 4.0) {
            if let Some(spot) = self.spot_next_to(world, bell) {
                self.walk(world, id, spot);
            }
        }
        true
    }

    /// The other villagers within `range` of one.
    fn villagers_near(&self, world: usize, id: i32, pos: Vec3, range: f64) -> Vec<i32> {
        let Some(n) = self.village.worlds.get(&world) else { return Vec::new() };
        n.villagers.iter().filter(|(o, p)| *o != id && p.distance_squared(pos) < range * range).map(|(o, _)| *o).filter(|o| self.worlds[world].entities.get(o).is_some_and(|e| e.is_alive())).collect()
    }

    /// Walking up to another villager now and then, to chat and share. Returns whether it is.
    fn socialize(&mut self, world: usize, id: i32, age: i64) -> bool {
        let Some(pos) = self.worlds[world].entities.get(&id).map(|e| e.pos) else { return false };
        let Some(partner) = merchant_of(&self.worlds[world], id).map(|m| m.life.partner) else { return false };
        let partner = partner.and_then(|p| Some((p, self.worlds[world].entities.get(&p).filter(|e| e.is_alive())?.pos))).filter(|(_, at)| at.distance_squared(pos) < 100.0);
        let partner = partner.or_else(|| {
            if !rand::thread_rng().gen_bool(0.1) {
                return None;
            }
            let other = *self.villagers_near(world, id, pos, 8.0).choose(&mut rand::thread_rng())?;
            Some((other, self.worlds[world].entities.get(&other)?.pos))
        });
        if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
            m.life.partner = partner.map(|p| p.0);
        }
        let Some((other, at)) = partner else { return false };
        if let Some(mob) = self.worlds[world].entities.get_mut(&id).and_then(|e| e.mob_mut()) {
            mob.brain.look_at = Some(Vec3::new(at.x, at.y + 1.6, at.z));
        }
        if at.distance_squared(pos) > 5.0 {
            self.walk(world, id, at);
            return true;
        }
        self.gossip(world, id, other, age);
        self.share_food(world, id, other);
        if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
            m.life.partner = None;
        }
        true
    }

    /// `Villager.gossip`: hearing what the other knows, at most once a minute, and calling a
    /// golem if enough villagers have not seen one.
    fn gossip(&mut self, world: usize, id: i32, other: i32, age: i64) {
        let recent = |m: &Merchant| m.life.last_gossip.is_some_and(|t| age >= t && age < t + 1200);
        let w = &self.worlds[world];
        let (Some(mine), Some(theirs)) = (merchant_of(w, id), merchant_of(w, other)) else { return };
        if recent(mine) || recent(theirs) {
            return;
        }
        let mut heard = theirs.gossips.clone();
        heard.shuffle(&mut rand::thread_rng());
        heard.truncate(10);
        if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
            m.life.last_gossip = Some(age);
            for (target, kind, value) in heard {
                // `decayPerTransfer`.
                let value = value - match kind {
                    GossipType::MajorNegative => 10,
                    GossipType::MinorNegative => 20,
                    GossipType::MinorPositive => 5,
                    GossipType::MajorPositive | GossipType::Trading => 20,
                };
                let known = m.gossips.iter().find(|(t, k, _)| *t == target && *k == kind).map_or(0, |g| g.2);
                if value >= 2 && value > known {
                    m.add_gossip(target, kind, value - known);
                }
            }
        }
        if let Some(m) = merchant_mut(&mut self.worlds[world], other) {
            m.life.last_gossip = Some(age);
        }
        self.call_golem(world, id, 5);
    }

    /// `TradeWithVillager`: half a stack of food to one that needs it (farmers give to any).
    fn share_food(&mut self, world: usize, id: i32, other: i32) {
        let w = &self.worlds[world];
        let (Some(mine), Some(theirs)) = (merchant_of(w, id), merchant_of(w, other)) else { return };
        let farmer = mine.profession == "minecraft:farmer";
        let mut gifts: Vec<&str> = Vec::new();
        if food_in(&mine.life) >= 24 && (farmer || food_in(&theirs.life) < 12) {
            gifts.push("food");
        }
        if farmer && count_item(&mine.life, "minecraft:wheat") > 32 {
            gifts.push("minecraft:wheat");
        }
        for gift in gifts {
            let Some(m) = merchant_mut(&mut self.worlds[world], id) else { return };
            // `throwHalfStack`: half of a big stack, or what is above 24.
            let found = m.life.inventory.iter_mut().filter(|s| if gift == "food" { food_points(s.item) > 0 } else { item_name(s.item) == gift }).find_map(|s| {
                let n = if s.count > super::entities::max_stack(s) / 2 { s.count / 2 } else { s.count - 24 };
                (n > 0).then(|| {
                    s.count -= n;
                    s.with_count(n)
                })
            });
            if let Some(stack) = found {
                self.throw_to(world, id, other, stack);
            }
        }
    }

    fn throw_to(&mut self, world: usize, id: i32, other: i32, stack: ItemStack) {
        let w = &self.worlds[world];
        let (Some(from), Some(to)) = (w.entities.get(&id), w.entities.get(&other).map(|e| e.pos)) else { return };
        let (eye, uuid) = (from.eye_pos(), from.uuid);
        let vel = to.sub(from.pos).normalize().scale(0.3);
        let item = self.spawn_item(world, Vec3::new(eye.x, eye.y - 0.3, eye.z), Slot(Some(stack)), vel, 10);
        // Not to be picked up again by the one who threw it.
        if let Some(EntityKind::Item { thrower, .. }) = item.and_then(|i| self.worlds[world].entities.get_mut(&i)).map(|e| &mut e.kind) {
            *thrower = Some(uuid);
        }
    }

    /// Takes the food, seeds and crops lying at its feet (`InventoryCarrier.pickUpItem`).
    fn pick_up_food(&mut self, world: usize, id: i32) {
        if !self.worlds[world].rules.bool("mob_griefing") {
            return;
        }
        let w = &self.worlds[world];
        let Some(e) = w.entities.get(&id) else { return };
        let uuid = e.uuid;
        let area = e.bounding_box().inflate(1.0, 0.0, 1.0);
        let Some(profession) = merchant_of(w, id).map(|m| m.profession.clone()) else { return };
        for item in w.entities_in(&area) {
            let Some(EntityKind::Item { stack: Slot(Some(stack)), pickup_delay, thrower, owner }) = self.worlds[world].entities.get(&item).filter(|e| !e.removed).map(|e| &e.kind) else { continue };
            if *pickup_delay > 0 || *thrower == Some(uuid) || owner.is_some_and(|o| o != uuid) || !wants_item(&profession, stack.item) {
                continue;
            }
            let stack = stack.clone();
            let Some(m) = merchant_mut(&mut self.worlds[world], id) else { return };
            let left = add_item(&mut m.life, &stack);
            if left == stack.count {
                continue;
            }
            let Some(e) = self.worlds[world].entities.get_mut(&item) else { continue };
            let packet = play::TakeItemEntity { collected_id: VarInt(item), collector_id: VarInt(id), count: VarInt(stack.count - left) };
            if left == 0 {
                e.removed = true;
            } else if let EntityKind::Item { stack: Slot(Some(s)), .. } = &mut e.kind {
                s.count = left;
                e.metadata_dirty = true;
            }
            self.broadcast_entity(world, id, bytes::Bytes::from(encode_packet(&packet)));
        }
    }

    /// `GoToWantedItem`: walks to food, seeds or crops lying within four blocks that it has room
    /// for. What it cannot get to in five seconds it leaves for ten. Returns whether it goes.
    fn fetch_food(&mut self, world: usize, id: i32, age: i64) -> bool {
        let w = &self.worlds[world];
        let (Some(e), Some(m)) = (w.entities.get(&id), merchant_of(w, id)) else { return false };
        let until = m.life.fetch_until;
        if !w.rules.bool("mob_griefing") || until.is_some_and(|t| age > t && age < t + 200) {
            return false;
        }
        let area = e.bounding_box().inflate(4.0, 1.5, 4.0);
        let wanted = w.entities_in(&area).into_iter().filter_map(|i| {
            let item = w.entities.get(&i).filter(|i| !i.removed)?;
            let EntityKind::Item { stack: Slot(Some(stack)), thrower, owner, .. } = &item.kind else { return None };
            let allowed = *thrower != Some(e.uuid) && owner.is_none_or(|o| o == e.uuid) && wants_item(&m.profession, stack.item);
            let max = super::entities::max_stack(stack);
            let room = m.life.inventory.len() < Life::SLOTS || m.life.inventory.iter().any(|s| s.count < max && super::entities::same_item(s, stack));
            (allowed && room).then_some(item.pos)
        });
        let Some(at) = wanted.min_by(|a, b| a.distance_squared(e.pos).total_cmp(&b.distance_squared(e.pos))) else { return false };
        if until.is_none_or(|t| age > t) {
            if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
                m.life.fetch_until = Some(age + 100);
            }
        }
        self.walk(world, id, at);
        true
    }

    /// A farmer at work makes bread of its wheat (`WorkAtComposter.makeBread`).
    pub(super) fn bake_bread(&mut self, world: usize, id: i32) {
        let Some(bread) = items::id("minecraft:bread") else { return };
        let Some(m) = merchant_mut(&mut self.worlds[world], id) else { return };
        if count_item(&m.life, "minecraft:bread") > 36 {
            return;
        }
        let loaves = (count_item(&m.life, "minecraft:wheat") / 3).min(3);
        if loaves > 0 {
            remove_items(&mut m.life, "minecraft:wheat", loaves * 3);
            // (Room there is: the wheat just left some, or the bread stacks.)
            add_item(&mut m.life, &ItemStack::new(bread as i32, loaves));
        }
    }

    /// Whether a farmer has something to do at `pos`: a ripe crop, or bare farmland and seeds.
    fn farm_work(&self, world: usize, pos: BlockPos, seeds: bool) -> bool {
        let w = &self.worlds[world];
        let Some(state) = w.block_at(pos.x, pos.y, pos.z) else { return false };
        ripe(state) || seeds && blocks::is_air(state) && w.block_at(pos.x, pos.y - 1, pos.z).is_some_and(|s| blocks::block_of_state(s).name == "minecraft:farmland")
    }

    /// `HarvestFarmland`: walks to farmland near, harvests what is ripe and plants anew.
    fn farm(&mut self, world: usize, id: i32, age: i64) -> bool {
        let w = &self.worlds[world];
        let Some(m) = merchant_of(w, id) else { return false };
        if m.profession != "minecraft:farmer" || !w.rules.bool("mob_griefing") {
            return false;
        }
        let Some(pos) = w.entities.get(&id).map(|e| e.pos) else { return false };
        let seeds = m.life.inventory.iter().any(|s| crop_of(item_name(s.item)).is_some());
        let (mut target, next) = (m.life.farm, m.life.next_farm);
        target = target.filter(|t| self.farm_work(world, *t, seeds) && near(pos, *t, 12.0));
        if target.is_none() && age >= next {
            let (x, y, z) = block_of(pos);
            let mut found = Vec::new();
            for dx in -4..=4 {
                for dy in -2..=2 {
                    for dz in -4..=4 {
                        let at = BlockPos::new(x + dx, y + dy, z + dz);
                        if self.farm_work(world, at, seeds) {
                            found.push(at);
                        }
                    }
                }
            }
            target = found.choose(&mut rand::thread_rng()).copied();
            if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
                m.life.next_farm = age + 40;
            }
        }
        if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
            m.life.farm = target;
        }
        let Some(target) = target else { return false };
        let (dx, dz) = (target.x as f64 + 0.5 - pos.x, target.z as f64 + 0.5 - pos.z);
        if dx * dx + dz * dz > 2.25 || (target.y as f64 - pos.y).abs() > 1.5 {
            self.walk(world, id, Vec3::new(target.x as f64 + 0.5, target.y as f64, target.z as f64 + 0.5));
            return true;
        }
        self.tend(world, id, target);
        if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
            m.life.farm = None;
            m.life.next_farm = age + 20;
        }
        true
    }

    fn tend(&mut self, world: usize, id: i32, at: BlockPos) {
        let Some(state) = self.worlds[world].block_at(at.x, at.y, at.z) else { return };
        if ripe(state) {
            if !crate::plugins::events::on_entity_change_block(self, world, id, at, blocks::AIR, false) {
                return;
            }
            self.destroy_block(world, at, true);
        }
        if !self.farm_work(world, at, true) {
            return;
        }
        let Some(seed) = merchant_of(&self.worlds[world], id).and_then(|m| m.life.inventory.iter().find_map(|s| crop_of(item_name(s.item)).map(|c| (item_name(s.item), c)))) else { return };
        let Some(crop) = blocks::default_state(seed.1) else { return };
        if !crate::plugins::events::on_entity_change_block(self, world, id, at, crop, false) {
            return;
        }
        // (A listener may have done away with the villager.)
        let Some(m) = merchant_mut(&mut self.worlds[world], id) else { return };
        if count_item(&m.life, seed.0) == 0 {
            return;
        }
        remove_items(&mut m.life, seed.0, 1);
        self.set_block_and_update(world, at, crop);
        self.play_sound(world, super::villagers::center(at), "minecraft:item.crop.plant", super::survival::category::BLOCKS, 1.0, 1.0, None);
    }

    /// Whether a villager is ready for a child (`canBreed`).
    fn can_breed(&self, world: usize, id: i32) -> bool {
        self.worlds[world].entities.get(&id).filter(|e| e.is_alive()).and_then(|e| e.mob()).is_some_and(|m| {
            m.age == 0 && !m.baby && m.merchant.as_ref().is_some_and(|v| v.life.sleeping.is_none() && v.life.food + food_in(&v.life) >= 12)
        })
    }

    fn set_mate(&mut self, world: usize, id: i32, mate: Option<(i32, i64)>) {
        if let Some(m) = merchant_mut(&mut self.worlds[world], id) {
            m.life.mate = mate;
        }
    }

    /// `VillagerMakeLove`: two fed villagers court for a quarter of a minute, and have a child
    /// if there is a bed for it. `None` when this one is not courting.
    fn courting(&mut self, world: usize, id: i32, age: i64) -> Option<bool> {
        let now = activity(self.worlds[world].day_time, false);
        let mate = merchant_of(&self.worlds[world], id)?.life.mate;
        if !matches!(now, Activity::Idle | Activity::Meet) || !self.can_breed(world, id) {
            if mate.is_some() {
                self.set_mate(world, id, None);
            }
            return None;
        }
        let pos = self.worlds[world].entities.get(&id)?.pos;
        let Some((other, due)) = mate else {
            let other = self.villagers_near(world, id, pos, 8.0).into_iter().find(|o| self.can_breed(world, *o) && merchant_of(&self.worlds[world], *o).is_some_and(|m| m.life.mate.is_none()))?;
            let due = age + 275 + rand::thread_rng().gen_range(0..50);
            self.set_mate(world, id, Some((other, due)));
            self.set_mate(world, other, Some((id, due)));
            return Some(true);
        };
        let at = self.worlds[world].entities.get(&other).map(|e| e.pos);
        let still = self.can_breed(world, other) && merchant_of(&self.worlds[world], other).is_some_and(|m| m.life.mate.is_some_and(|(o, _)| o == id));
        let Some(at) = at.filter(|at| still && at.distance_squared(pos) < 100.0 && age < due + 100) else {
            self.set_mate(world, id, None);
            return None;
        };
        if at.distance_squared(pos) > 5.0 {
            self.walk(world, id, at);
            return Some(true);
        }
        if age >= due && id < other {
            self.give_birth(world, id, other);
        } else if rand::thread_rng().gen_bool(0.25) {
            self.entity_event(world, id, 12);
        }
        Some(true)
    }

    fn give_birth(&mut self, world: usize, a: i32, b: i32) {
        for parent in [a, b] {
            if let Some(m) = merchant_mut(&mut self.worlds[world], parent) {
                m.life.mate = None;
                eat_and_digest(&mut m.life);
            }
        }
        let w = &self.worlds[world];
        let (Some(pos), Some(types)) = (w.entities.get(&a).map(|e| e.pos), merchant_of(w, a).zip(merchant_of(w, b)).map(|(x, y)| [x.villager_type.clone(), y.villager_type.clone()])) else { return };
        let Some(bed) = self.vacant_bed(world, pos) else {
            self.entity_event(world, a, 13);
            self.entity_event(world, b, 13);
            return;
        };
        let Some(child) = self.spawn_mob_unannounced(world, VILLAGER, pos, SpawnReason::Breeding) else { return };
        // Half the children take after where they are born, a quarter after each parent.
        let kind = match rand::thread_rng().gen_range(0..4) {
            0 => Some(types[0].clone()),
            1 => Some(types[1].clone()),
            _ => None,
        };
        if let Some(m) = self.worlds[world].entities.get_mut(&child).and_then(|e| e.mob_mut()) {
            m.baby = true;
            m.age = -24000;
            if let Some(v) = m.merchant.as_deref_mut() {
                v.life.home = Some(bed);
                if let Some(kind) = kind {
                    v.villager_type = kind;
                }
            }
        }
        if crate::plugins::events::on_breed(self, world, child, a, b, None, 0).is_none() {
            self.worlds[world].remove_entity(child);
            return;
        }
        for parent in [a, b] {
            if let Some(m) = self.worlds[world].entities.get_mut(&parent).and_then(|e| e.mob_mut()) {
                m.age = 6000;
            }
        }
        crate::plugins::events::on_creature_spawn(self, world, child, SpawnReason::Breeding);
        self.entity_event(world, child, 12);
    }

    /// Whether a villager wants a golem now: it slept in the last day and has not seen one.
    fn wants_golem(&self, world: usize, id: i32, age: i64) -> bool {
        merchant_of(&self.worlds[world], id).is_some_and(|m| m.life.golem_seen_until <= age && m.life.last_slept.is_some_and(|t| age - t < 24000))
    }

    /// `spawnGolemIfNeeded`: when `needed` villagers close by (of at most five) want one, an
    /// iron golem appears near.
    pub fn call_golem(&mut self, world: usize, id: i32, needed: usize) -> Option<i32> {
        let age = self.worlds[world].age;
        if !self.wants_golem(world, id, age) {
            return None;
        }
        let pos = self.worlds[world].entities.get(&id)?.pos;
        let mut wanting = vec![id];
        wanting.extend(self.villagers_near(world, id, pos, 10.0).into_iter().filter(|o| self.wants_golem(world, *o, age)).take(4));
        if wanting.len() < needed {
            return None;
        }
        let at = self.golem_spot(world, pos)?;
        let golem = self.spawn_mob(world, "minecraft:iron_golem", at, SpawnReason::VillageDefense)?;
        for v in wanting {
            if let Some(m) = merchant_mut(&mut self.worlds[world], v) {
                m.life.golem_seen_until = age + 599;
            }
        }
        Some(golem)
    }

    /// `SpawnUtil.trySpawnMob` for golems: ten random columns within eight blocks, each
    /// searched down from six blocks above for ground with room.
    fn golem_spot(&self, world: usize, from: Vec3) -> Option<Vec3> {
        let w = &self.worlds[world];
        let (x, y, z) = block_of(from);
        let mut rng = rand::thread_rng();
        for _ in 0..10 {
            let (x, z) = (x + rng.gen_range(-8..=8), z + rng.gen_range(-8..=8));
            for y in (y - 6..=y + 6).rev() {
                let Some(below) = w.block_at(x, y - 1, z) else { break };
                let name = blocks::block_of_state(below).name;
                let ground = blocks::flags(below) & blocks::FLAG_FULL_CUBE != 0 && !name.ends_with("_leaves") && !name.contains("glass") && !name.ends_with("ice") && name != "minecraft:tnt";
                if !ground {
                    continue;
                }
                let at = Vec3::new(x as f64 + 0.5, y as f64, z as f64 + 0.5);
                let area = Aabb::of_entity(at, 1.4, 2.7);
                if !collides(w, &area) && !super::survival::box_in_fluid(w, &area, super::survival::Fluid::Water) && !super::survival::box_in_fluid(w, &area, super::survival::Fluid::Lava) {
                    return Some(at);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_day_of_a_villager() {
        assert_eq!(activity(0, false), Activity::Rest);
        assert_eq!(activity(10, false), Activity::Idle);
        assert_eq!(activity(2000, false), Activity::Work);
        assert_eq!(activity(24000 + 9000, false), Activity::Meet);
        assert_eq!(activity(11000, false), Activity::Idle);
        assert_eq!(activity(12000, false), Activity::Rest);
        assert_eq!(activity(3000, true), Activity::Play);
        assert_eq!(activity(6000, true), Activity::Idle);
    }

    #[test]
    fn food_is_carried_and_eaten() {
        let bread = items::id("minecraft:bread").unwrap() as i32;
        let mut life = Life::default();
        assert_eq!(add_item(&mut life, &ItemStack::new(bread, 70)), 0);
        assert_eq!((life.inventory.len(), food_in(&life)), (2, 280));
        eat_and_digest(&mut life);
        assert_eq!((life.food, count_item(&life, "minecraft:bread")), (0, 67));
        remove_items(&mut life, "minecraft:bread", 66);
        assert_eq!(count_item(&life, "minecraft:bread"), 1);
    }
}
