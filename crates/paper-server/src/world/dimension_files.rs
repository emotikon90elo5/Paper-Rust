//! The folder layout worlds have since Minecraft 26.1: one folder with a dimension each in
//! `dimensions/<namespace>/<name>` (regions, and in `data` what `level.dat` used to hold),
//! players in `players/data` and `players/stats`.
//!
//! This server makes worlds in CraftBukkit's older layout (which Paper converts when it
//! starts), but a world that vanilla or Paper keep in the new one is used where it is. Its
//! files are changed, not replaced: what this server does not know in them stays.

use super::storage::{data_version, gzip_nbt, read_gzip_nbt, ChunkIo};
use anyhow::Result;
use paper_nbt::{Compound, Tag};
use std::path::{Path, PathBuf};

/// Fields of a file and what `level.dat` called them.
const WEATHER: &[(&str, &str)] =
    &[("raining", "raining"), ("thundering", "thundering"), ("rain_time", "rainTime"), ("thunder_time", "thunderTime"), ("clear_weather_time", "clearWeatherTime")];
const BORDER: &[(&str, &str)] = &[
    ("center_x", "BorderCenterX"),
    ("center_z", "BorderCenterZ"),
    ("size", "BorderSize"),
    ("lerp_time", "BorderSizeLerpTime"),
    ("lerp_target", "BorderSizeLerpTarget"),
    ("safe_zone", "BorderSafeZone"),
    ("damage_per_block", "BorderDamagePerBlock"),
];
const TRADER: &[(&str, &str)] = &[("spawn_delay", "WanderingTraderSpawnDelay"), ("spawn_chance", "WanderingTraderSpawnChance")];
const FIGHT: &[(&str, &str)] = &[
    ("needs_state_scanning", "NeedsStateScanning"),
    ("dragon_killed", "DragonKilled"),
    ("previously_killed", "PreviouslyKilled"),
    ("gateways", "Gateways"),
    ("dragon_uuid", "Dragon"),
    ("exit_portal_location", "ExitPortalLocation"),
];
/// The generator of a world a plugin made here, when it is none of vanilla's.
const GENERATOR: &str = "paper-rs:generator";

/// Whether the main world in `dir` is in the new layout. One that was opened by this server
/// before it knew that layout has chunks in both places.
pub fn is_used(dir: &Path) -> bool {
    let has_chunks = |p: PathBuf| std::fs::read_dir(p).is_ok_and(|d| d.flatten().any(|f| f.path().extension().is_some_and(|e| e == "mca")));
    let new = dir.join("dimensions").join("minecraft").join("overworld");
    if !new.is_dir() {
        return false;
    }
    if has_chunks(dir.join("region")) {
        log::warn!(
            "{} has chunks both in region and in {}. The ones in region are used; to use the others, move the region folder away",
            dir.display(),
            new.join("region").display()
        );
        return false;
    }
    true
}

/// The files of one dimension.
pub struct DimensionFiles {
    /// The world's folder, with `level.dat`.
    root: PathBuf,
    dir: PathBuf,
    /// The dimension's key.
    key: String,
}

fn copy(from: &Compound, to: &mut Compound, names: impl Iterator<Item = (&'static str, &'static str)>) {
    for (from_name, to_name) in names {
        if let Some(value) = from.get(from_name) {
            to.insert(to_name, value.clone());
        }
    }
}

fn renamed(table: &'static [(&'static str, &'static str)]) -> impl Iterator<Item = (&'static str, &'static str)> {
    table.iter().map(|(new, old)| (*old, *new))
}

impl DimensionFiles {
    pub fn new(root: &Path, key: &str) -> DimensionFiles {
        let (namespace, name) = key.split_once(':').unwrap_or(("minecraft", key));
        // Keys come from plugins too: one folder name each, which stays inside.
        let folder = |part: &str| part.replace(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')), "_").replace("..", "__");
        DimensionFiles { root: root.to_owned(), dir: root.join("dimensions").join(folder(namespace)).join(folder(name)), key: key.to_owned() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join("data").join(name)
    }

    fn read(&self, name: &str) -> Result<Option<Compound>> {
        Ok(read_gzip_nbt(&self.path(name))?.and_then(|r| r.compound("data").cloned()))
    }

    fn clock(&self) -> &str {
        if self.key == "minecraft:the_end" { "minecraft:the_end" } else { "minecraft:overworld" }
    }

    /// What `level.dat` would say of this dimension in the old layout, if it was saved.
    pub fn read_level(&self) -> Result<Option<Compound>> {
        let Some(worldgen) = self.read("minecraft/world_gen_settings.dat")? else { return Ok(None) };
        let mut data = Compound::new();
        if self.key == "minecraft:overworld" {
            if let Some(level) = read_gzip_nbt(&self.root.join("level.dat"))?.and_then(|r| r.compound("Data").cloned()) {
                data = level;
            }
        }
        // `LevelData` takes the generator from the overworld's place.
        let dimensions = worldgen.compound("dimensions");
        let own = dimensions.and_then(|d| d.compound(&self.key)).cloned().unwrap_or_default();
        data.insert(
            "WorldGenSettings",
            Tag::Compound(
                Compound::new()
                    .with("seed", Tag::Long(worldgen.i64("seed").unwrap_or(0)))
                    .with("dimensions", Tag::Compound(Compound::new().with("minecraft:overworld", Tag::Compound(own)))),
            ),
        );
        if let Some(generator) = worldgen.string(GENERATOR) {
            data.insert("paper-rs", Tag::Compound(Compound::new().with("generator", Tag::String(generator.to_owned()))));
        }
        if let Some(level) = self.read("paper/level_overrides.dat")? {
            copy(&level, &mut data, [("game_time", "Time"), ("game_type", "GameType"), ("spawn", "spawn")].into_iter());
            if let Some(hardcore) = level.compound("difficulty_settings").and_then(|d| d.get("hardcore")) {
                data.insert("hardcore", hardcore.clone());
            }
        }
        for (file, fields) in [("weather", WEATHER), ("world_border", BORDER), ("wandering_trader", TRADER)] {
            if let Some(saved) = self.read(&format!("minecraft/{file}.dat"))? {
                copy(&saved, &mut data, fields.iter().copied());
                if file == "world_border" {
                    // In ticks here.
                    let number = |k: &str| saved.get(k).and_then(Tag::as_f64);
                    if let Some(blocks) = number("warning_blocks") {
                        data.insert("BorderWarningBlocks", Tag::Double(blocks));
                    }
                    if let Some(ticks) = number("warning_time") {
                        data.insert("BorderWarningTime", Tag::Double(ticks / 20.0));
                    }
                }
            }
        }
        if let Some(ticks) = self.read("minecraft/world_clocks.dat")?.and_then(|c| c.compound(self.clock())?.i64("total_ticks")) {
            data.insert("DayTime", Tag::Long(ticks));
        }
        if let Some(saved) = self.read("minecraft/ender_dragon_fight.dat")? {
            let mut fight = Compound::new();
            copy(&saved, &mut fight, FIGHT.iter().copied());
            fight.insert("IsRespawning", Tag::Byte(saved.contains_key("respawn_stage") as i8));
            data.insert("DragonFight", Tag::Compound(fight));
        }
        Ok(Some(Compound::new().with("Data", Tag::Compound(data))))
    }

    /// Queues a change of a file, which keeps the fields not in `change`.
    fn update(&self, io: &ChunkIo, name: &str, change: impl FnOnce(&mut Compound)) -> Result<()> {
        // A file that cannot be read is not written over.
        let mut data = self.read(name)?.unwrap_or_default();
        change(&mut data);
        let root = Compound::new().with("data", Tag::Compound(data)).with("DataVersion", Tag::Int(data_version()));
        io.write_file(self.path(name), gzip_nbt(&root)?);
        Ok(())
    }

    /// Queues for writing what the old layout's `level.dat` (`root`) says.
    pub fn save_level(&self, io: &ChunkIo, root: &Compound) -> Result<()> {
        let Some(level) = root.compound("Data") else { return Ok(()) };
        let spawn = level.compound("spawn").cloned().unwrap_or_default();
        self.update(io, "paper/level_overrides.dat", |data| {
            copy(level, data, [("Time", "game_time"), ("GameType", "game_type")].into_iter());
            let mut place = spawn.clone();
            place.remove("dimension");
            data.insert("spawn", Tag::Compound(place));
            data.insert("initialized", Tag::Byte(1));
        })?;
        self.update(io, "minecraft/weather.dat", |data| copy(level, data, renamed(WEATHER)))?;
        self.update(io, "minecraft/world_border.dat", |data| {
            copy(level, data, renamed(BORDER));
            let number = |k: &str| level.f64(k).unwrap_or(0.0);
            data.insert("warning_blocks", Tag::Int(number("BorderWarningBlocks") as i32));
            data.insert("warning_time", Tag::Int((number("BorderWarningTime") * 20.0) as i32));
        })?;
        self.update(io, "minecraft/world_clocks.dat", |data| {
            let mut clock = data.compound(self.clock()).cloned().unwrap_or_default();
            clock.insert("total_ticks", Tag::Long(level.i64("DayTime").unwrap_or(0)));
            data.insert(self.clock(), Tag::Compound(clock));
        })?;
        if let Some(fight) = level.compound("DragonFight") {
            self.update(io, "minecraft/ender_dragon_fight.dat", |data| {
                for (new, _) in FIGHT {
                    data.remove(new);
                }
                copy(fight, data, renamed(FIGHT));
                if !fight.bool("IsRespawning").unwrap_or(false) {
                    data.remove("respawn_stage");
                    data.remove("respawn_crystals");
                }
            })?;
        }
        if self.key == "minecraft:overworld" {
            self.update(io, "minecraft/wandering_trader.dat", |data| copy(level, data, renamed(TRADER)))?;
            let path = self.root.join("level.dat");
            if let Some(mut file) = read_gzip_nbt(&path)? {
                if let Some(Tag::Compound(data)) = file.get_mut("Data") {
                    copy(level, data, ["Time", "GameType", "LastPlayed", "spawn"].into_iter().map(|k| (k, k)));
                }
                io.write_file(path, gzip_nbt(&file)?);
            }
        }
        if !self.path("minecraft/world_gen_settings.dat").exists() {
            self.write_world_gen(io, level)?;
        }
        Ok(())
    }

    /// The generator of a dimension made here (for a plugin).
    fn write_world_gen(&self, io: &ChunkIo, level: &Compound) -> Result<()> {
        let old = level.compound("WorldGenSettings").cloned().unwrap_or_default();
        self.update(io, "minecraft/world_gen_settings.dat", |data| {
            copy(&old, data, [("seed", "seed"), ("bonus_chest", "bonus_chest"), ("generate_features", "generate_structures")].into_iter());
            data.insert("dimensions", old.get("dimensions").cloned().unwrap_or(Tag::Compound(Compound::new())));
            if let Some(generator) = level.compound("paper-rs").and_then(|p| p.get("generator")) {
                data.insert(GENERATOR, generator.clone());
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::storage::{LevelData, WorldStorage};

    fn write(path: PathBuf, key: &str, data: Compound) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, gzip_nbt(&Compound::new().with(key, Tag::Compound(data))).unwrap()).unwrap();
    }

    /// A world as Paper 26.3 leaves it is read, saved in place and read again; what this
    /// server does not know is still there.
    #[test]
    fn worlds_in_the_new_layout_are_used_in_place() {
        let dir = std::env::temp_dir().join(format!("paper-rs-new-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let own = |dimension: &str, file: &str| dir.join("dimensions/minecraft").join(dimension).join("data").join(file);
        let compound = |name: &str, value: Tag| Compound::new().with(name, value);
        write(dir.join("level.dat"), "Data", compound("LevelName", Tag::String("Mine".into())).with("Unknown", Tag::Int(4)));
        let flat = compound("generator", Tag::Compound(compound("type", Tag::String("minecraft:flat".into()))));
        let worldgen = compound("seed", Tag::Long(77)).with("dimensions", Tag::Compound(compound("minecraft:overworld", Tag::Compound(flat))));
        for dimension in ["overworld", "the_nether"] {
            write(own(dimension, "minecraft/world_gen_settings.dat"), "data", worldgen.clone());
        }
        let spawn = compound("pos", Tag::IntArray(vec![5, 70, 6])).with("yaw", Tag::Float(90.0));
        write(own("overworld", "paper/level_overrides.dat"), "data", compound("game_time", Tag::Long(1000)).with("spawn", Tag::Compound(spawn)).with("kept", Tag::Int(9)));
        write(own("overworld", "minecraft/weather.dat"), "data", compound("raining", Tag::Byte(1)).with("rain_time", Tag::Int(33)));
        write(own("overworld", "minecraft/world_border.dat"), "data", compound("size", Tag::Double(500.0)).with("warning_time", Tag::Int(300)));
        write(own("overworld", "minecraft/world_clocks.dat"), "data", compound("minecraft:overworld", Tag::Compound(compound("total_ticks", Tag::Long(6000)))));

        let io = ChunkIo::start();
        let world = WorldStorage::open(&dir, io.clone()).unwrap();
        assert_eq!(world.dimension_dir, dir.join("dimensions/minecraft/overworld"));
        let mut level = world.read_level().unwrap().unwrap();
        assert_eq!((level.name.as_str(), level.seed, level.generator.as_str(), level.spawn, level.spawn_yaw), ("Mine", 77, "flat", (5, 70, 6), 90.0));
        assert_eq!((level.age, level.day_time, level.weather.raining, level.weather.rain_time), (1000, 6000, true, 33));
        assert_eq!((level.border.size, level.border.warning_time), (500.0, 15));
        let nether = world.sibling("minecraft:the_nether").unwrap().unwrap();
        assert_eq!(nether.read_level().unwrap().unwrap().generator, "vanilla");

        (level.age, level.day_time, level.spawn) = (2000, 7000, (1, 2, 3));
        level.weather.raining = false;
        level.weather.rain_level = 0.0;
        world.save_level(&level).unwrap();
        assert!(io.flush());
        assert_eq!(world.read_level().unwrap().unwrap(), level);
        let read = |path: PathBuf, key: &str| read_gzip_nbt(&path).unwrap().unwrap().compound(key).unwrap().clone();
        assert_eq!(read(dir.join("level.dat"), "Data").i32("Unknown"), Some(4));
        assert_eq!(read(own("overworld", "paper/level_overrides.dat"), "data").i32("kept"), Some(9));
        assert_eq!(read(own("overworld", "minecraft/world_border.dat"), "data").i32("warning_time"), Some(300));

        // A plugin's world is made beside them, and its key leads nowhere else.
        let made = world.sibling("plugin:../../Arena 1").unwrap().unwrap();
        assert!(made.read_level().unwrap().is_none());
        made.save_level(&LevelData { generator: "end".into(), ..level.clone() }).unwrap();
        assert!(io.flush());
        assert_eq!(made.read_level().unwrap().unwrap().generator, "end");
        assert_eq!(made.dimension_dir.parent().unwrap(), dir.join("dimensions/plugin"));
        // The old layout, as long as there are chunks in it.
        assert!(is_used(&dir));
        std::fs::create_dir_all(dir.join("region")).unwrap();
        assert!(is_used(&dir));
        std::fs::write(dir.join("region/r.0.0.mca"), []).unwrap();
        assert!(!is_used(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
