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
    pub debug: DebugConfig,
    /// Numeric settings whose value did not parse, kept for `sanitize` to
    /// report. Silently keeping the default is how a player who typed
    /// `Slots=8 slots` came to ask why nothing changed.
    unreadable: Vec<String>,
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
            debug: DebugConfig {
                dump_text: false,
                dump_path: "re0hd_text_dump.bin".to_string(),
                probe: false,
                hang_dump: true,
                probe_value: 0,
                partner_unseen: false,
            },
            unreadable: Vec::new(),
        }
    }
}

impl Config {
    /// A missing or unreadable file is not an error: defaults apply.
    pub fn load(path: &Path) -> Config {
        let mut cfg = Config::default();

        let Ok(text) = std::fs::read_to_string(path) else {
            return cfg;
        };

        let entries = parse(&text);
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
