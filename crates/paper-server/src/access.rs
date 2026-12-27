//! Operators, the whitelist and bans, stored in vanilla's JSON files (`ops.json`,
//! `whitelist.json`, `banned-players.json`, `banned-ips.json`).

use crate::config::ServerProperties;
use crate::world::storage::write_atomically;
use anyhow::Result;
use paper_protocol::text::Component;
use paper_protocol::types::GameProfile;
use parking_lot::RwLock;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OpEntry {
    pub uuid: Uuid,
    pub name: String,
    pub level: u8,
    #[serde(rename = "bypassesPlayerLimit", default)]
    pub bypasses_player_limit: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WhitelistEntry {
    pub uuid: Uuid,
    pub name: String,
}

fn default_source() -> String {
    "Server".into()
}

fn default_expires() -> String {
    "forever".into()
}

fn default_reason() -> String {
    "Banned by an operator.".into()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BanEntry {
    pub uuid: Uuid,
    pub name: String,
    #[serde(default)]
    pub created: String,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default = "default_expires")]
    pub expires: String,
    #[serde(default = "default_reason")]
    pub reason: String,
}

/// What a plugin says of a ban; vanilla's defaults for the rest.
#[derive(Clone, Debug, Default)]
pub struct BanTerms {
    pub created: Option<String>,
    pub source: Option<String>,
    pub expires: Option<String>,
    pub reason: Option<String>,
}

impl BanTerms {
    /// When it was made, by whom, until when and why.
    fn filled(self) -> [String; 4] {
        // `BanListEntry`: a ban without a source is by "(Unknown)".
        [
            self.created.unwrap_or_else(now_string),
            self.source.unwrap_or_else(|| "(Unknown)".into()),
            self.expires.unwrap_or_else(default_expires),
            self.reason.unwrap_or_else(default_reason),
        ]
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct IpBanEntry {
    pub ip: String,
    #[serde(default)]
    pub created: String,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default = "default_expires")]
    pub expires: String,
    #[serde(default = "default_reason")]
    pub reason: String,
}

const DATE_FORMAT: &str = "%Y-%m-%d %H:%M:%S %z";

/// The current time in the format vanilla writes to the ban lists.
pub fn now_string() -> String {
    chrono::Local::now().format(DATE_FORMAT).to_string()
}

/// Whether a ban with this `expires` value is still in force.
fn in_force(expires: &str) -> bool {
    if expires.eq_ignore_ascii_case("forever") || expires.trim().is_empty() {
        return true;
    }
    match chrono::DateTime::parse_from_str(expires, DATE_FORMAT) {
        Ok(until) => until > chrono::Local::now(),
        // An unreadable date must not silently lift a ban.
        Err(_) => true,
    }
}

const OPS: &str = "ops.json";
const WHITELIST: &str = "whitelist.json";
const BANNED_PLAYERS: &str = "banned-players.json";
const BANNED_IPS: &str = "banned-ips.json";

#[derive(Debug, Default)]
pub struct AccessLists {
    root: PathBuf,
    /// Files that are there but could not be read. They are never written, so whoever repairs
    /// one still has all of it; it is read again before the list is next used or changed (see
    /// [`Self::reread`]).
    unreadable: BTreeSet<&'static str>,
    pub ops: Vec<OpEntry>,
    pub whitelist: Vec<WhitelistEntry>,
    pub banned_players: Vec<BanEntry>,
    pub banned_ips: Vec<IpBanEntry>,
}

/// Reads a list. A file that does not exist, or has nothing in it, is an empty list.
fn load_list<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    match fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(Vec::new()),
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

/// Writes a list whole or not at all: a crash leaves the old file or the new one.
fn save_list<T: Serialize>(path: &Path, list: &[T]) {
    // A link stays one: the file it leads to is replaced.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let written = serde_json::to_vec_pretty(list).map_err(Into::into).and_then(|bytes| write_atomically(&target, &bytes));
    if let Err(e) = written {
        log::warn!("Could not write {}: {e:#}", path.display());
    }
}

impl AccessLists {
    /// Loads the lists from `root`, creating empty files for those that do not exist.
    pub fn load(root: &Path) -> Self {
        let mut lists = Self { root: root.to_path_buf(), unreadable: [OPS, WHITELIST, BANNED_PLAYERS, BANNED_IPS].into(), ..Self::default() };
        lists.reread();
        for file in [OPS, WHITELIST, BANNED_PLAYERS, BANNED_IPS] {
            let path = root.join(file);
            if !lists.unreadable.contains(file) && !path.exists() {
                let _ = fs::write(&path, "[]");
            }
        }
        for file in &lists.unreadable {
            let meanwhile = match *file {
                OPS => "nobody is an operator",
                WHITELIST => "nobody counts as whitelisted",
                _ => "only operators may join, as it cannot be told who is banned",
            };
            log::error!("Until {file} is repaired (no restart is needed), {meanwhile}. The file is left as it is, and changes to the list are not saved.");
        }
        lists
    }

    /// Reads the files again that could not be read, in case they were repaired. Bans made
    /// meanwhile are kept, and saved; of the other lists the file has the last word.
    fn reread(&mut self) {
        fn retry<T: DeserializeOwned + Serialize>(root: &Path, unreadable: &mut BTreeSet<&'static str>, file: &'static str, list: &mut Vec<T>, same: Option<fn(&T, &T) -> bool>) {
            if !unreadable.contains(file) {
                return;
            }
            let path = root.join(file);
            match load_list(&path) {
                Ok(read) => {
                    unreadable.remove(file);
                    let added = std::mem::replace(list, read);
                    if let Some(same) = same.filter(|_| !added.is_empty()) {
                        list.retain(|old| !added.iter().any(|new| same(old, new)));
                        list.extend(added);
                        save_list(&path, list);
                    }
                }
                Err(e) => log::error!("Could not read {}: {e:#}", path.display()),
            }
        }
        let Self { root, unreadable, ops, whitelist, banned_players, banned_ips } = self;
        retry(root, unreadable, OPS, ops, None);
        retry(root, unreadable, WHITELIST, whitelist, None);
        retry(root, unreadable, BANNED_PLAYERS, banned_players, Some(|a, b| a.uuid == b.uuid));
        retry(root, unreadable, BANNED_IPS, banned_ips, Some(|a, b| a.ip == b.ip));
    }

    /// Lists that are never written to disk (tests).
    pub fn in_memory() -> Self {
        Self::default()
    }

    fn persistent(&self) -> bool {
        !self.root.as_os_str().is_empty()
    }

    fn save<T: Serialize>(&self, file: &'static str, list: &[T]) {
        if self.unreadable.contains(file) {
            log::error!("{file} could not be read, so the change to it is not saved");
        } else if self.persistent() {
            save_list(&self.root.join(file), list);
        }
    }

    fn save_ops(&self) {
        self.save(OPS, &self.ops);
    }

    fn save_whitelist(&self) {
        self.save(WHITELIST, &self.whitelist);
    }

    fn save_banned_players(&self) {
        self.save(BANNED_PLAYERS, &self.banned_players);
    }

    fn save_banned_ips(&self) {
        self.save(BANNED_IPS, &self.banned_ips);
    }

    /// Operator permission level of a player (0 if not an operator).
    pub fn op_level(&self, uuid: Uuid) -> u8 {
        self.ops.iter().find(|op| op.uuid == uuid).map_or(0, |op| op.level)
    }

    /// Makes a player an operator. Returns `false` if they already were one.
    pub fn op(&mut self, uuid: Uuid, name: &str, level: u8) -> bool {
        self.reread();
        if self.ops.iter().any(|op| op.uuid == uuid) {
            return false;
        }
        self.ops.push(OpEntry { uuid, name: name.to_owned(), level, bypasses_player_limit: false });
        self.save_ops();
        true
    }

    /// Removes operator status. Returns `false` if the player was not an operator.
    pub fn deop(&mut self, uuid: Uuid) -> bool {
        self.reread();
        let before = self.ops.len();
        self.ops.retain(|op| op.uuid != uuid);
        let changed = self.ops.len() != before;
        if changed {
            self.save_ops();
        }
        changed
    }

    /// The ban in force for a player, if any.
    pub fn ban_of(&self, uuid: Uuid) -> Option<&BanEntry> {
        self.banned_players.iter().find(|b| b.uuid == uuid && in_force(&b.expires))
    }

    pub fn is_whitelisted(&self, uuid: Uuid) -> bool {
        self.whitelist.iter().any(|e| e.uuid == uuid)
    }

    pub fn whitelist_add(&mut self, uuid: Uuid, name: &str) -> bool {
        self.reread();
        if self.is_whitelisted(uuid) {
            return false;
        }
        self.whitelist.push(WhitelistEntry { uuid, name: name.to_owned() });
        self.save_whitelist();
        true
    }

    pub fn whitelist_remove(&mut self, name: &str) -> bool {
        self.reread();
        let before = self.whitelist.len();
        self.whitelist.retain(|e| !e.name.eq_ignore_ascii_case(name));
        let changed = self.whitelist.len() != before;
        if changed {
            self.save_whitelist();
        }
        changed
    }

    pub fn reload_whitelist(&mut self) {
        if self.persistent() {
            match load_list(&self.root.join(WHITELIST)) {
                Ok(list) => {
                    self.whitelist = list;
                    self.unreadable.remove(WHITELIST);
                }
                // The list as it was still says who may join.
                Err(e) => {
                    self.unreadable.insert(WHITELIST);
                    log::error!("Could not read {WHITELIST}: {e:#}. The whitelist stays as it was, and changes to it are not saved until the file is repaired.");
                }
            }
        }
    }

    pub fn ban(&mut self, uuid: Uuid, name: &str, source: &str, reason: Option<&str>) -> bool {
        self.reread();
        if self.banned_players.iter().any(|b| b.uuid == uuid && in_force(&b.expires)) {
            return false;
        }
        self.banned_players.retain(|b| b.uuid != uuid);
        self.banned_players.push(BanEntry {
            uuid,
            name: name.to_owned(),
            created: now_string(),
            source: source.to_owned(),
            expires: default_expires(),
            reason: reason.map_or_else(default_reason, str::to_owned),
        });
        self.save_banned_players();
        true
    }

    /// The bans of players in force.
    pub fn player_bans(&self) -> impl Iterator<Item = &BanEntry> {
        self.banned_players.iter().filter(|b| in_force(&b.expires))
    }

    /// The bans of addresses in force.
    pub fn ip_bans(&self) -> impl Iterator<Item = &IpBanEntry> {
        self.banned_ips.iter().filter(|b| in_force(&b.expires))
    }

    /// Bans a player in place of any ban they have (a plugin's `BanList.addBan`, `BanEntry.save`).
    pub fn put_ban(&mut self, uuid: Uuid, name: &str, terms: BanTerms) -> BanEntry {
        self.reread();
        self.banned_players.retain(|b| b.uuid != uuid);
        let [created, source, expires, reason] = terms.filled();
        let entry = BanEntry { uuid, name: name.to_owned(), created, source, expires, reason };
        self.banned_players.push(entry.clone());
        self.save_banned_players();
        entry
    }

    /// Bans an address in place of any ban it has.
    pub fn put_ip_ban(&mut self, ip: &str, terms: BanTerms) -> IpBanEntry {
        self.reread();
        self.banned_ips.retain(|b| b.ip != ip);
        let [created, source, expires, reason] = terms.filled();
        let entry = IpBanEntry { ip: ip.to_owned(), created, source, expires, reason };
        self.banned_ips.push(entry.clone());
        self.save_banned_ips();
        entry
    }

    pub fn pardon_uuid(&mut self, uuid: Uuid) -> bool {
        self.reread();
        let before = self.banned_players.len();
        self.banned_players.retain(|b| b.uuid != uuid);
        let changed = self.banned_players.len() != before;
        if changed {
            self.save_banned_players();
        }
        changed
    }

    pub fn pardon(&mut self, name: &str) -> bool {
        self.reread();
        let before = self.banned_players.len();
        self.banned_players.retain(|b| !b.name.eq_ignore_ascii_case(name));
        let changed = self.banned_players.len() != before;
        if changed {
            self.save_banned_players();
        }
        changed
    }

    pub fn ban_ip(&mut self, ip: &str, source: &str, reason: Option<&str>) -> bool {
        self.reread();
        if self.banned_ips.iter().any(|b| b.ip == ip && in_force(&b.expires)) {
            return false;
        }
        self.banned_ips.retain(|b| b.ip != ip);
        self.banned_ips.push(IpBanEntry { ip: ip.to_owned(), created: now_string(), source: source.to_owned(), expires: default_expires(), reason: reason.map_or_else(default_reason, str::to_owned) });
        self.save_banned_ips();
        true
    }

    pub fn pardon_ip(&mut self, ip: &str) -> bool {
        self.reread();
        let before = self.banned_ips.len();
        self.banned_ips.retain(|b| b.ip != ip);
        let changed = self.banned_ips.len() != before;
        if changed {
            self.save_banned_ips();
        }
        changed
    }

    /// [`Self::check_login`], after another look at the files that could not be read.
    pub fn check_login_now(lists: &RwLock<Self>, profile: &GameProfile, ip: IpAddr, online: usize, props: &ServerProperties) -> Result<(), (Refusal, Component)> {
        if !lists.read().unreadable.is_empty() {
            lists.write().reread();
        }
        lists.read().check_login(profile, ip, online, props)
    }

    /// Decides whether a player may log in, in the order vanilla checks: player ban,
    /// whitelist, IP ban, player limit. While a ban list cannot be read, only operators may.
    pub fn check_login(&self, profile: &GameProfile, ip: IpAddr, online: usize, props: &ServerProperties) -> Result<(), (Refusal, Component)> {
        if let Some(ban) = self.banned_players.iter().find(|b| b.uuid == profile.uuid && in_force(&b.expires)) {
            let mut message = Component::translatable("multiplayer.disconnect.banned.reason", vec![Component::text(ban.reason.clone())]);
            if !ban.expires.eq_ignore_ascii_case("forever") {
                message = message.append(Component::translatable("multiplayer.disconnect.banned.expiration", vec![Component::text(ban.expires.clone())]));
            }
            return Err((Refusal::Banned, message));
        }
        let op = self.ops.iter().find(|op| op.uuid == profile.uuid);
        if op.is_none() && (self.unreadable.contains(BANNED_PLAYERS) || self.unreadable.contains(BANNED_IPS)) {
            return Err((Refusal::Unreadable, Component::text("The server cannot read its ban list, so only operators may join. Please tell the server's administrators.")));
        }
        if props.white_list && op.is_none() && !self.is_whitelisted(profile.uuid) {
            return Err((Refusal::Whitelist, Component::translatable("multiplayer.disconnect.not_whitelisted", vec![])));
        }
        let ip_text = ip.to_string();
        if let Some(ban) = self.banned_ips.iter().find(|b| b.ip == ip_text && in_force(&b.expires)) {
            return Err((Refusal::Banned, Component::translatable("multiplayer.disconnect.banned_ip.reason", vec![Component::text(ban.reason.clone())])));
        }
        if online >= props.max_players as usize && !op.is_some_and(|op| op.bypasses_player_limit) {
            return Err((Refusal::Full, Component::translatable("multiplayer.disconnect.server_full", vec![])));
        }
        Ok(())
    }
}

/// Why a login is refused, as Bukkit's `PlayerLoginEvent.Result` tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Banned,
    Whitelist,
    Full,
    /// A ban list could not be read.
    Unreadable,
}

impl Refusal {
    pub fn bukkit_name(self) -> &'static str {
        match self {
            Refusal::Banned => "KICK_BANNED",
            Refusal::Whitelist => "KICK_WHITELIST",
            Refusal::Full => "KICK_FULL",
            Refusal::Unreadable => "KICK_OTHER",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn profile(n: u128, name: &str) -> GameProfile {
        GameProfile { uuid: Uuid::from_u128(n), name: name.into(), properties: vec![] }
    }

    fn props(extra: &[(&str, &str)]) -> ServerProperties {
        ServerProperties::from_map(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>())
    }

    #[test]
    fn login_checks() {
        let ip: IpAddr = "10.0.0.1".parse().unwrap();
        let mut lists = AccessLists::in_memory();
        let steve = profile(1, "Steve");
        assert!(lists.check_login(&steve, ip, 0, &props(&[])).is_ok());

        // Player limit, with the operator bypass flag.
        assert!(lists.check_login(&steve, ip, 20, &props(&[])).is_err());
        lists.ops.push(OpEntry { uuid: steve.uuid, name: "Steve".into(), level: 4, bypasses_player_limit: true });
        assert!(lists.check_login(&steve, ip, 20, &props(&[])).is_ok());
        lists.ops.clear();

        // Whitelist: listed players and operators may join.
        let wl = props(&[("white-list", "true")]);
        assert!(lists.check_login(&steve, ip, 0, &wl).is_err());
        assert!(lists.whitelist_add(steve.uuid, "Steve"));
        assert!(!lists.whitelist_add(steve.uuid, "Steve"));
        assert!(lists.check_login(&steve, ip, 0, &wl).is_ok());
        assert!(lists.whitelist_remove("steve"));
        assert!(lists.op(steve.uuid, "Steve", 4));
        assert!(lists.check_login(&steve, ip, 0, &wl).is_ok());
        assert_eq!(lists.op_level(steve.uuid), 4);
        assert!(lists.deop(steve.uuid));
        assert!(!lists.deop(steve.uuid));

        // Bans.
        assert!(lists.ban(steve.uuid, "Steve", "Console", Some("griefing")));
        let (refusal, err) = lists.check_login(&steve, ip, 0, &props(&[])).unwrap_err();
        assert_eq!(refusal, Refusal::Banned);
        assert!(err.to_json_string().contains("griefing"));
        assert!(lists.pardon("STEVE"));
        assert!(lists.check_login(&steve, ip, 0, &props(&[])).is_ok());
        assert!(lists.ban_ip("10.0.0.1", "Console", None));
        assert!(lists.check_login(&steve, ip, 0, &props(&[])).is_err());
        assert!(lists.pardon_ip("10.0.0.1"));
    }

    #[test]
    fn ban_expiry() {
        assert!(in_force("forever"));
        assert!(in_force("2999-01-01 00:00:00 +0000"));
        assert!(!in_force("2001-01-01 00:00:00 +0000"));
        assert!(in_force("garbage"), "unparseable expiry keeps the ban");
        assert!(chrono::DateTime::parse_from_str(&now_string(), DATE_FORMAT).is_ok());
    }

    #[test]
    fn reads_vanilla_files() {
        let ops: Vec<OpEntry> = serde_json::from_str(r#"[{"uuid":"069a79f4-44e9-4726-a5be-fca90e38aaf5","name":"Notch","level":4,"bypassesPlayerLimit":false}]"#).unwrap();
        assert_eq!(ops[0].level, 4);
        let bans: Vec<BanEntry> = serde_json::from_str(r#"[{"uuid":"069a79f4-44e9-4726-a5be-fca90e38aaf5","name":"Notch","created":"2024-01-01 00:00:00 +0000","source":"Server","expires":"forever","reason":"x"}]"#).unwrap();
        assert_eq!(bans[0].reason, "x");
    }

    #[test]
    fn an_unreadable_list_is_kept_and_lets_nobody_in() {
        let root = std::env::temp_dir().join(format!("paper-rs-access-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let ip: IpAddr = "10.0.0.1".parse().unwrap();
        let (steve, alex, admin) = (profile(1, "Steve"), profile(2, "Alex"), profile(3, "Admin"));
        AccessLists::load(&root).op(admin.uuid, "Admin", 4);
        AccessLists::load(&root).ban(steve.uuid, "Steve", "Console", None);
        AccessLists::load(&root).whitelist_add(alex.uuid, "Alex");
        let (bans, whitelist) = (root.join(BANNED_PLAYERS), root.join(WHITELIST));
        let whole = fs::read_to_string(&bans).unwrap();
        let broken = whole.replacen('}', "},", 1);
        fs::write(&bans, &broken).unwrap();

        // Who is banned is not known: only operators join, and banning does not lose the rest.
        let lists = RwLock::new(AccessLists::load(&root));
        let check = |p: &GameProfile| AccessLists::check_login_now(&lists, p, ip, 0, &props(&[]));
        assert_eq!(check(&steve).unwrap_err().0, Refusal::Unreadable);
        assert_eq!(check(&alex).unwrap_err().0, Refusal::Unreadable);
        assert!(check(&admin).is_ok());
        assert!(lists.write().ban(alex.uuid, "Alex", "Console", None));
        assert_eq!(fs::read_to_string(&bans).unwrap(), broken, "left as it was");

        // Repaired, it counts again without a restart, with the ban made meanwhile.
        fs::write(&bans, &whole).unwrap();
        assert_eq!(check(&steve).unwrap_err().0, Refusal::Banned);
        assert_eq!(check(&alex).unwrap_err().0, Refusal::Banned);
        assert_eq!(AccessLists::load(&root).banned_players.len(), 2);

        // A whitelist that does not reload stays as it was, in memory and on disk.
        fs::write(&whitelist, "[{").unwrap();
        lists.write().reload_whitelist();
        assert!(lists.read().is_whitelisted(alex.uuid));
        assert!(lists.write().whitelist_add(admin.uuid, "Admin"));
        assert_eq!(fs::read_to_string(&whitelist).unwrap(), "[{");
        fs::remove_dir_all(&root).unwrap();
    }
}
