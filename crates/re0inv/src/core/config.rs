//! `re0inv.ini` reader.
//!
//! Flat `key=value` lookup: section headers are skipped and keys are unique
//! across the whole file. `;` and `#` start a comment.

use std::collections::HashMap;
use std::path::Path;

use crate::core::logging::Level;
use crate::game::inventory::BAG_SIZE;

/// Slots per character when the ini says nothing. Double the stock six.
pub const DEFAULT_SLOTS: usize = 12;

/// Slots in the item box when the ini says nothing.
pub const DEFAULT_BOX_SLOTS: usize = 24;

/// Upper bound on slots. Exists to turn a typo into a warning instead of an
/// absurd allocation.
pub const MAX_SLOTS: usize = 32;

/// Upper bound on the box. Looser than the inventory's, since the box is
/// never scrolled by the game's own code; still bounded, because every
/// out-of-view search sweeps the box one page at a time.
pub const MAX_BOX_SLOTS: usize = 256;

#[derive(Clone)]
pub struct Config {
    pub enabled: bool,
    pub log_level: Level,
    pub log_path: String,
    /// Inventory slots per character. Must be even: the game lays the inventory
    /// out in rows of 2, and two-slot items break on an odd count.
    pub slots: usize,
    pub doors: DoorsConfig,
    pub item_box: ItemBoxConfig,
    pub backup: BackupConfig,
    pub save_anywhere: SaveAnywhereConfig,
    /// Give back items of the story that were picked up, are still needed and
    /// are nowhere.
    pub recover_items: bool,
    pub debug: DebugConfig,
    /// Numeric settings whose value did not parse, kept for `sanitize` to
    /// report. Silently keeping the default is how a player who typed
    /// `Slots=8 slots` came to ask why nothing changed.
    unreadable: Vec<String>,
    /// Key settings naming a key this mod cannot read, reported the same way.
    unknown_keys: Vec<String>,
}

/// Backups kept when the ini says nothing.
pub const DEFAULT_BACKUPS_KEPT: usize = 10;

/// Upper bound on backups kept. Each is a copy of the game's save, a little
/// over two megabytes.
pub const MAX_BACKUPS_KEPT: usize = 200;

/// Copies of the save, kept beside the game.
#[derive(Clone)]
pub struct BackupConfig {
    pub enabled: bool,
    /// How many copies to keep before the oldest is removed.
    pub keep: usize,
}

/// The key that saves anywhere when the ini names none: F5.
pub const DEFAULT_SAVE_KEY: i32 = 0x74;

/// Opening the save screen without a typewriter.
#[derive(Clone)]
pub struct SaveAnywhereConfig {
    pub enabled: bool,
    /// Virtual-key code of the key that asks for it.
    pub key: i32,
    /// Whether it needs an ink ribbon and uses it up, as a typewriter does.
    pub needs_ribbon: bool,
}

/// Storage shown in place of the partner's bag.
#[derive(Clone)]
pub struct ItemBoxConfig {
    pub enabled: bool,
    /// How much the box holds. Even, for the same reason the inventory is.
    pub slots: usize,
}

/// Skipping the animation played when walking through a door.
#[derive(Clone)]
pub struct DoorsConfig {
    pub skip: bool,
    /// Also shorten the fades around the transition. Without this the wait is
    /// gone but the screen still fades out and back in around a glimpse of the
    /// door.
    pub shorten_fades: bool,
}

#[derive(Clone)]
pub struct DebugConfig {
    /// Dump the code section once Steam DRM has decrypted it. The on-disk
    /// executable ships `.text` encrypted and cannot be disassembled.
    pub dump_text: bool,
    pub dump_path: String,
    /// Enables the hotkey-driven memory probe.
    pub probe: bool,
    /// Write a dump beside the game when its window stops responding.
    pub hang_dump: bool,
    /// Value the probe searches for. Re-read on every hotkey press.
    pub probe_value: i32,
    /// Start with the partner's bag unseen by the store. Only read while the
    /// probe is enabled; see `hook::accessor::set_partner_unseen`.
    pub partner_unseen: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            log_level: Level::Info,
            log_path: "re0inv.log".to_string(),
            slots: DEFAULT_SLOTS,
            doors: DoorsConfig {
                skip: false,
                shorten_fades: true,
            },
            item_box: ItemBoxConfig {
                enabled: false,
                slots: DEFAULT_BOX_SLOTS,
            },
            backup: BackupConfig {
                enabled: true,
                keep: DEFAULT_BACKUPS_KEPT,
            },
            save_anywhere: SaveAnywhereConfig {
                // On wherever it is built in, so an ini from before the
                // setting existed still gets it. A build without it stays
                // off rather than warn about a line nobody wrote.
                enabled: cfg!(feature = "saveanywhere"),
                key: DEFAULT_SAVE_KEY,
                needs_ribbon: false,
            },
            recover_items: true,
            debug: DebugConfig {
                dump_text: false,
                dump_path: "re0hd_text_dump.bin".to_string(),
                probe: false,
                hang_dump: true,
                probe_value: 0,
                partner_unseen: false,
            },
            unreadable: Vec::new(),
            unknown_keys: Vec::new(),
        }
    }
}

impl Config {
    /// A missing or unreadable file is not an error: defaults apply.
    pub fn load(path: &Path) -> Config {
        std::fs::read_to_string(path).map_or_else(|_| Config::default(), |text| Config::read(&text))
    }

    /// Reads the settings out of the file's text.
    fn read(text: &str) -> Config {
        let mut cfg = Config::default();
        let entries = parse(text);
        let get = |k: &str| entries.get(k).map(|s| s.as_str());

        if let Some(v) = get("mod") {
            cfg.enabled = parse_bool(v, cfg.enabled);
        }
        if let Some(v) = get("slots") {
            match v.parse::<usize>() {
                Ok(n) => cfg.slots = n,
                Err(_) => cfg.unreadable.push(format!("Slots={v}")),
            }
        }
        if let Some(v) = get("level") {
            cfg.log_level = Level::parse(v);
        }
        if let Some(v) = get("path") {
            if !v.is_empty() {
                cfg.log_path = v.to_string();
            }
        }
        if let Some(v) = get("itembox") {
            cfg.item_box.enabled = parse_bool(v, cfg.item_box.enabled);
        }
        if let Some(v) = get("boxslots") {
            match v.parse::<usize>() {
                Ok(n) => cfg.item_box.slots = n,
                Err(_) => cfg.unreadable.push(format!("BoxSlots={v}")),
            }
        }
        if let Some(v) = get("backups") {
            cfg.backup.enabled = parse_bool(v, cfg.backup.enabled);
        }
        if let Some(v) = get("backupskept") {
            match v.parse::<usize>() {
                Ok(n) => cfg.backup.keep = n,
                Err(_) => cfg.unreadable.push(format!("BackupsKept={v}")),
            }
        }
        if let Some(v) = get("saveanywhere") {
            cfg.save_anywhere.enabled = parse_bool(v, cfg.save_anywhere.enabled);
        }
        if let Some(v) = get("savekey") {
            match parse_key(v) {
                Some(key) => cfg.save_anywhere.key = key,
                None => cfg.unknown_keys.push(format!("SaveKey={v}")),
            }
        }
        if let Some(v) = get("saveneedsribbon") {
            cfg.save_anywhere.needs_ribbon = parse_bool(v, cfg.save_anywhere.needs_ribbon);
        }
        if let Some(v) = get("recoveritems") {
            cfg.recover_items = parse_bool(v, cfg.recover_items);
        }
        if let Some(v) = get("skipdoors") {
            cfg.doors.skip = parse_bool(v, cfg.doors.skip);
        }
        if let Some(v) = get("shortenfades") {
            cfg.doors.shorten_fades = parse_bool(v, cfg.doors.shorten_fades);
        }
        if let Some(v) = get("dumptext") {
            cfg.debug.dump_text = parse_bool(v, cfg.debug.dump_text);
        }
        if let Some(v) = get("dumppath") {
            if !v.is_empty() {
                cfg.debug.dump_path = v.to_string();
            }
        }
        if let Some(v) = get("probe") {
            cfg.debug.probe = parse_bool(v, cfg.debug.probe);
        }
        if let Some(v) = get("hangdump") {
            cfg.debug.hang_dump = parse_bool(v, cfg.debug.hang_dump);
        }
        if let Some(v) = get("probevalue") {
            cfg.debug.probe_value = parse_i32(v).unwrap_or(cfg.debug.probe_value);
        }
        if let Some(v) = get("partnerunseen") {
            cfg.debug.partner_unseen = parse_bool(v, cfg.debug.partner_unseen);
        }

        cfg
    }

    /// Clamps invalid values and reports what changed. Correcting silently
    /// would hide the gap between the requested and the applied setting.
    pub fn sanitize(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();

        for setting in self.unreadable.drain(..) {
            warnings.push(format!("{setting} is not a whole number; using the default."));
        }

        for setting in self.unknown_keys.drain(..) {
            warnings.push(format!(
                "{setting} is not a key this mod reads (F1 to F12, a letter or a digit); using {}.",
                key_name(DEFAULT_SAVE_KEY)
            ));
        }

        if self.slots < BAG_SIZE {
            warnings.push(format!(
                "Slots={} is below the stock {}; using {}.",
                self.slots, BAG_SIZE, BAG_SIZE
            ));
            self.slots = BAG_SIZE;
        }

        if !self.slots.is_multiple_of(2) {
            let fixed = self.slots + 1;
            warnings.push(format!(
                "Slots={} is odd and would break two-slot items; using {}.",
                self.slots, fixed
            ));
            self.slots = fixed;
        }

        if self.slots > MAX_SLOTS {
            warnings.push(format!(
                "Slots={} exceeds the supported maximum; using {}.",
                self.slots, MAX_SLOTS
            ));
            self.slots = MAX_SLOTS;
        }

        // The same three rules for the box. The store would force the first
        // two on its own, but silently: the player who wrote BoxSlots=25 and
        // sees 26 deserves to be told why.
        let box_slots = self.item_box.slots;

        if box_slots < BAG_SIZE {
            warnings.push(format!(
                "BoxSlots={box_slots} is below the minimum {BAG_SIZE}; using {BAG_SIZE}."
            ));
            self.item_box.slots = BAG_SIZE;
        }

        if !self.item_box.slots.is_multiple_of(2) {
            let fixed = self.item_box.slots + 1;
            warnings.push(format!(
                "BoxSlots={} is odd and would break two-slot items; using {fixed}.",
                self.item_box.slots
            ));
            self.item_box.slots = fixed;
        }

        if self.item_box.slots > MAX_BOX_SLOTS {
            warnings.push(format!(
                "BoxSlots={} exceeds the supported maximum; using {MAX_BOX_SLOTS}.",
                self.item_box.slots
            ));
            self.item_box.slots = MAX_BOX_SLOTS;
        }

        if self.backup.keep == 0 {
            warnings.push(
                "BackupsKept=0 would keep nothing; using 1. Set Backups=0 to turn backups off."
                    .to_string(),
            );
            self.backup.keep = 1;
        }

        if self.backup.keep > MAX_BACKUPS_KEPT {
            warnings.push(format!(
                "BackupsKept={} exceeds the supported maximum; using {MAX_BACKUPS_KEPT}.",
                self.backup.keep
            ));
            self.backup.keep = MAX_BACKUPS_KEPT;
        }

        warnings
    }
}

fn parse(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.starts_with(';')
            || line.starts_with('#')
            || line.starts_with('[')
        {
            continue;
        }

        let Some((key, value)) = line.split_once('=') else {
            continue;
        };

        // Trailing comment: `Slots=8 ; note`
        let value = value.split(';').next().unwrap_or(value);
        map.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
    }

    map
}

/// Reads a key from the configuration: `F1` to `F12`, a letter or a digit.
/// The answer is a Windows virtual-key code.
pub fn parse_key(text: &str) -> Option<i32> {
    let text = text.trim().to_ascii_uppercase();

    if let Some(number) = text.strip_prefix('F').and_then(|n| n.parse::<i32>().ok()) {
        return (1..=12).contains(&number).then_some(0x6F + number);
    }

    let mut characters = text.chars();
    match (characters.next(), characters.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(c as i32),
        _ => None,
    }
}

/// A key's name as the configuration spells it.
pub fn key_name(key: i32) -> String {
    match key {
        0x70..=0x7B => format!("F{}", key - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from(key as u8).to_string(),
        other => format!("key 0x{other:02X}"),
    }
}

fn parse_bool(v: &str, default: bool) -> bool {
    match v.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => default,
    }
}

/// Accepts decimal and `0x` hex.
fn parse_i32(v: &str) -> Option<i32> {
    let v = v.trim();
    match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok().map(|n| n as i32),
        None => v.parse::<i32>().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_read_and_named_the_same_way() {
        assert_eq!(parse_key("F5"), Some(0x74));
        assert_eq!(parse_key(" f12 "), Some(0x7B));
        assert_eq!(parse_key("K"), Some(0x4B));
        assert_eq!(parse_key("7"), Some(0x37));

        assert_eq!(parse_key("F0"), None);
        assert_eq!(parse_key("F13"), None);
        assert_eq!(parse_key("Home"), None);
        assert_eq!(parse_key(""), None);

        for text in ["F1", "F5", "F12", "K", "7"] {
            assert_eq!(key_name(parse_key(text).unwrap()), text);
        }
    }

    #[test]
    fn a_key_the_mod_cannot_read_is_reported_and_the_default_kept() {
        let mut cfg = Config::default();
        cfg.unknown_keys.push("SaveKey=Home".to_string());

        let warnings = cfg.sanitize();

        assert_eq!(cfg.save_anywhere.key, DEFAULT_SAVE_KEY);
        assert!(warnings.iter().any(|w| w.contains("SaveKey=Home") && w.contains("F5")));
    }

    #[test]
    fn saving_anywhere_is_on_where_it_is_built_in_and_backups_are_on() {
        let cfg = Config::default();
        assert_eq!(cfg.save_anywhere.enabled, cfg!(feature = "saveanywhere"));
        assert!(cfg.backup.enabled);
        assert_eq!(cfg.backup.keep, DEFAULT_BACKUPS_KEPT);
    }

    /// Free unless asked for, also with an ini from before the setting.
    #[test]
    fn the_key_costs_a_ribbon_only_when_the_ini_says_so() {
        for (text, needed) in [
            ("SaveAnywhere=1", false),
            ("SaveNeedsRibbon=0", false),
            ("SaveNeedsRibbon=1", true),
            ("saveneedsribbon = yes ; please", true),
            ("SaveNeedsRibbon=maybe", false),
        ] {
            assert_eq!(Config::read(text).save_anywhere.needs_ribbon, needed, "{text}");
        }
    }

    /// The file every package is made from: each line of it is read, and it
    /// says what the mod does without one.
    #[test]
    fn the_ini_that_ships_holds_the_defaults() {
        let text = include_str!("../../../../re0inv.ini");
        let mut cfg = Config::read(text);
        assert!(cfg.sanitize().is_empty());

        let default = Config::default();
        assert_eq!(cfg.enabled, default.enabled);
        assert_eq!(cfg.slots, default.slots);
        assert_eq!(cfg.item_box.enabled, default.item_box.enabled);
        assert_eq!(cfg.item_box.slots, default.item_box.slots);
        assert!(cfg.save_anywhere.enabled);
        assert_eq!(cfg.save_anywhere.key, default.save_anywhere.key);
        assert_eq!(cfg.save_anywhere.needs_ribbon, default.save_anywhere.needs_ribbon);
        assert_eq!(cfg.recover_items, default.recover_items);
        assert_eq!(cfg.backup.enabled, default.backup.enabled);
        assert_eq!(cfg.backup.keep, default.backup.keep);
        assert_eq!(cfg.doors.skip, default.doors.skip);
        assert_eq!(cfg.doors.shorten_fades, default.doors.shorten_fades);
        assert_eq!(cfg.log_path, default.log_path);
        assert_eq!(cfg.debug.hang_dump, default.debug.hang_dump);
        assert_eq!(cfg.debug.probe, default.debug.probe);

        let mut keys: Vec<String> = parse(text).into_keys().collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "backups", "backupskept", "boxslots", "dumppath", "dumptext", "hangdump", "itembox", "level", "mod",
                "partnerunseen", "path", "probe", "probevalue", "recoveritems", "saveanywhere", "savekey",
                "saveneedsribbon", "shortenfades", "skipdoors", "slots",
            ]
        );
    }
}
