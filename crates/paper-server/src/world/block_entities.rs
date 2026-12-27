//! The block entities of a chunk, and which of them have a turn every tick: furnaces,
//! spawners, brewing stands and hoppers are found without looking through all the others.

use super::World;
use paper_nbt::{Compound, Tag};
use paper_protocol::codec::BlockPos;
use std::collections::btree_map::{self, BTreeMap};
use std::ops::Deref;

/// Where in its chunk a block entity is: `(y, z, x)` with chunk-local x/z.
pub type Key = (i32, u8, u8);

/// The kinds of block entities that have a turn every tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ticking {
    /// Smokers and blast furnaces too.
    Furnace,
    Spawner,
    BrewingStand,
    Hopper,
}

impl Ticking {
    fn of(nbt: &Compound) -> Option<Self> {
        match nbt.string("id")? {
            "minecraft:furnace" | "minecraft:smoker" | "minecraft:blast_furnace" => Some(Self::Furnace),
            "minecraft:mob_spawner" => Some(Self::Spawner),
            "minecraft:brewing_stand" => Some(Self::BrewingStand),
            "minecraft:hopper" => Some(Self::Hopper),
            _ => None,
        }
    }
}

/// How many changes are noted at most before they are looked over.
const MAX_CHANGED: usize = 64;

/// The block entities of a chunk. Read like the map it is; it only changes through the
/// methods here, which note every place that may have changed. Those are looked at again
/// before [`BlockEntities::ticking`] answers, so the index cannot be out of date, whoever
/// changes the map and however (a new `id` in the data of one that is there included).
#[derive(Clone, Debug, Default)]
pub struct BlockEntities {
    all: BTreeMap<Key, Compound>,
    ticking: BTreeMap<Key, Ticking>,
    changed: Vec<Key>,
}

impl BlockEntities {
    pub fn insert(&mut self, key: Key, nbt: Compound) -> Option<Compound> {
        self.note(key);
        self.all.insert(key, nbt)
    }

    pub fn remove(&mut self, key: &Key) -> Option<Compound> {
        self.note(*key);
        self.all.remove(key)
    }

    pub fn get_mut(&mut self, key: &Key) -> Option<&mut Compound> {
        self.note(*key);
        self.all.get_mut(key)
    }

    pub fn entry(&mut self, key: Key) -> btree_map::Entry<'_, Key, Compound> {
        self.note(key);
        self.all.entry(key)
    }

    /// Sets one value in the data of a block entity that is there; false if none is. For what
    /// changes tick by tick (cooldowns, progress): only a new `id` is a change to look over.
    pub fn set(&mut self, key: &Key, field: &str, value: Tag) -> bool {
        if field == "id" {
            self.note(*key);
        }
        let Some(nbt) = self.all.get_mut(key) else { return false };
        nbt.insert(field, value);
        true
    }

    /// The block entities of a kind that has a turn every tick, in the map's order.
    pub fn ticking(&mut self, kind: Ticking) -> impl Iterator<Item = Key> + '_ {
        self.look_over_changes();
        self.ticking.iter().filter(move |(_, k)| **k == kind).map(|(key, _)| *key)
    }

    /// `key` is about to change.
    fn note(&mut self, key: Key) {
        // (Often the same one several times in a row.)
        if self.changed.last() == Some(&key) {
            return;
        }
        if self.changed.len() >= MAX_CHANGED {
            self.look_over_changes();
        }
        self.changed.push(key);
    }

    fn look_over_changes(&mut self) {
        for key in self.changed.drain(..) {
            match self.all.get(&key).and_then(Ticking::of) {
                Some(kind) => self.ticking.insert(key, kind),
                None => self.ticking.remove(&key),
            };
        }
    }
}

impl Deref for BlockEntities {
    type Target = BTreeMap<Key, Compound>;

    fn deref(&self) -> &Self::Target {
        &self.all
    }
}

impl<'a> IntoIterator for &'a BlockEntities {
    type Item = (&'a Key, &'a Compound);
    type IntoIter = btree_map::Iter<'a, Key, Compound>;

    fn into_iter(self) -> Self::IntoIter {
        self.all.iter()
    }
}

impl World {
    /// Where the block entities of a kind that has a turn every tick are, chunk by chunk in
    /// the order of the chunk map; with `ready`, only in chunks that are lit.
    pub fn ticking_block_entities(&mut self, kind: Ticking, ready: bool) -> Vec<BlockPos> {
        let mut out = Vec::new();
        for (pos, chunk) in self.chunks.iter_mut() {
            // (Most chunks have none.)
            if chunk.block_entities.is_empty() || ready && !chunk.lit {
                continue;
            }
            let at = |(y, z, x): Key| BlockPos::new(pos.x * 16 + x as i32, y, pos.z * 16 + z as i32);
            out.extend(chunk.block_entities.ticking(kind).map(at));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::{Rng, SeedableRng};

    /// Whatever is done to the map, in whatever order and however long nobody asks, the index
    /// says what a look through the whole map does.
    #[test]
    fn the_index_follows_every_change() {
        const KINDS: [Ticking; 4] = [Ticking::Furnace, Ticking::Spawner, Ticking::BrewingStand, Ticking::Hopper];
        let mut rng = StdRng::seed_from_u64(7);
        let mut entities = BlockEntities::default();
        let data = |rng: &mut StdRng| {
            let id = ["furnace", "smoker", "blast_furnace", "mob_spawner", "brewing_stand", "hopper", "chest", "sign"][rng.gen_range(0..8)];
            Compound::new().with("id", Tag::String(format!("minecraft:{id}")))
        };
        for _ in 0..500 {
            for _ in 0..rng.gen_range(0..200) {
                let key = (rng.gen_range(-3..3), rng.gen_range(0..4), rng.gen_range(0..4));
                let new = data(&mut rng);
                match rng.gen_range(0..7) {
                    0 => drop(entities.insert(key, new)),
                    1 | 2 => drop(entities.remove(&key)),
                    3 => {
                        entities.entry(key).or_insert(new);
                    }
                    4 => drop(entities.set(&key, "id", new.get("id").unwrap().clone())),
                    5 => {
                        if let Some(nbt) = entities.get_mut(&key) {
                            *nbt = new;
                        }
                    }
                    _ => {
                        if let Some(nbt) = entities.get_mut(&key) {
                            nbt.remove("id");
                        }
                    }
                }
            }
            if rng.gen_bool(0.1) {
                entities = entities.clone();
            }
            for kind in KINDS {
                let looked_up: Vec<Key> = entities.iter().filter(|(_, nbt)| Ticking::of(nbt) == Some(kind)).map(|(key, _)| *key).collect();
                assert_eq!(entities.ticking(kind).collect::<Vec<_>>(), looked_up);
            }
        }
    }
}
