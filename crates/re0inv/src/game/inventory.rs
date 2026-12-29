//! The game's inventory data structures.
//!
//! Layout is taken from third-party reverse engineering and is NOT yet
//! confirmed against this build. Nothing here may be written to game memory
//! until the probe has validated it in a live process.

/// Slots the game itself allocates per character.
pub const BAG_SIZE: usize = 6;

/// Filler placed in the second slot of a two-slot item.
pub const SLOT_TWO_FILLER: i32 = 180;

/// Items that occupy two slots. Their presence forces every design decision:
/// the inventory is addressed as rows of 2, and any slot count must be even.
pub const TWO_SLOT_ITEMS: [i32; 9] = [
    5,   // hunting gun
    6,   // shotgun
    7,   // grenade launcher, grenade rounds
    8,   // grenade launcher, flame rounds
    9,   // grenade launcher, acid rounds
    11,  // sub-machine gun
    12,  // invalid weapon, no name/icon/model
    23,  // rocket launcher
    104, // hookshot
];

pub fn is_two_slot(id: i32) -> bool {
    TWO_SLOT_ITEMS.contains(&id)
}

/// One inventory entry. 8 bytes.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Item {
    pub id: i32,
    pub count: i32,
}

// Used only from the mod's own store, which nothing calls into yet.
#[allow(dead_code)]
impl Item {
    /// An unoccupied slot. The game marks these with id zero.
    pub const EMPTY: Item = Item { id: 0, count: 0 };

    /// The entry that occupies the second slot of a two-slot item, as the
    /// game's own `organize` writes it: `mov [ebp+8], 0xB4` at `0x004DAD3C`
    /// and `mov [..], 1` for the count at `0x004DAD5C`.
    ///
    /// The count matters. A filler written differently is rewritten by the
    /// game the next time it organizes, and the six it was handed are then no
    /// longer the six it was handed.
    pub const fn filler() -> Item {
        Item {
            id: SLOT_TWO_FILLER,
            count: 1,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.id == Item::EMPTY.id
    }

    /// Whether there is nothing left of this, so that the game clears it away
    /// the next time it tidies the six.
    ///
    /// Anything after the weapons (`0x004DAAFF`-`0x004DAB21`), and of the
    /// weapons, which stay when they are empty, the ones that are thrown: 14 by
    /// its id (`0x004DAADE`), 13 and 15 for having a limit of one
    /// (`0x004DAABC`, by the table at `0x00CC6E40`).
    pub fn is_used_up(&self) -> bool {
        self.count == 0 && matches!(self.id, 13..=15 | 0x19..)
    }

    /// The slots this takes up once the game has tidied the six it is in.
    ///
    /// A filler takes none: the game clears them all, and writes one again
    /// next to every two-slot item, which is where it is counted here.
    pub fn width(&self) -> usize {
        if self.is_empty() || self.id == SLOT_TWO_FILLER || self.is_used_up() {
            0
        } else if is_two_slot(self.id) {
            2
        } else {
            1
        }
    }
}

/// The slots these take up between them once the game has tidied them.
pub fn slots_taken(items: &[Item]) -> usize {
    items.iter().map(Item::width).sum()
}

/// A character's inventory as the game stores it. 64 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bag {
    pub unknown00: i32,
    pub items: [Item; BAG_SIZE],
    pub personal_item: Item,
    pub equipped_index: i32,
}

/// Size assumed by every caller in the game that embeds a Bag inline.
pub const BAG_BYTES: usize = 64;

const _: () = assert!(std::mem::size_of::<Bag>() == BAG_BYTES);

impl Bag {
    /// Reads a Bag out of a raw 64-byte buffer.
    pub fn from_bytes(buf: &[u8; BAG_BYTES]) -> Bag {
        let at = |o: usize| i32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);

        let mut items = [Item::default(); BAG_SIZE];
        for (i, item) in items.iter_mut().enumerate() {
            let o = 0x04 + i * 8;
            *item = Item {
                id: at(o),
                count: at(o + 4),
            };
        }

        Bag {
            unknown00: at(0x00),
            items,
            personal_item: Item {
                id: at(0x34),
                count: at(0x38),
            },
            equipped_index: at(0x3C),
        }
    }

    /// Whether the contents are consistent with the game's own rules. Used to
    /// rank probe candidates: random memory almost never satisfies all of these.
    pub fn looks_plausible(&self) -> bool {
        if !(-1..BAG_SIZE as i32).contains(&self.equipped_index) {
            return false;
        }

        for (i, item) in self.items.iter().enumerate() {
            if item.id < 0 || item.id > 255 || item.count < 0 || item.count > 999 {
                return false;
            }

            // The filler only ever sits in the second half of a row.
            if item.id == SLOT_TWO_FILLER && i % 2 == 0 {
                return false;
            }

            // A two-slot item must start a row and be followed by the filler.
            if is_two_slot(item.id) {
                if i % 2 != 0 {
                    return false;
                }
                if self.items[i + 1].id != SLOT_TWO_FILLER {
                    return false;
                }
            }
        }

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against the game's own tables: `0x004DC820` for what takes two slots,
    /// and `0x00CC6E40` for the limit of one that makes 13 and 15 go when they
    /// are used.
    #[test]
    fn an_item_takes_the_slots_the_game_gives_it() {
        for id in 1..=0x18 {
            let pair = matches!(id, 5..=9 | 11 | 12 | 23);
            assert_eq!(Item { id, count: 1 }.width(), if pair { 2 } else { 1 }, "{id}");
            // An empty weapon is still a weapon. One that was thrown is not.
            let thrown = matches!(id, 13..=15);
            assert_eq!(Item { id, count: 0 }.is_used_up(), thrown, "{id}");
        }

        for id in 0x19..=179 {
            assert_eq!(Item { id, count: 1 }.width(), if id == 104 { 2 } else { 1 }, "{id}");
            assert_eq!(Item { id, count: 0 }.width(), 0, "{id}");
        }

        assert_eq!(Item::EMPTY.width(), 0);
        assert_eq!(Item::filler().width(), 0);
        assert_eq!(slots_taken(&[Item { id: 6, count: 0 }, Item::filler(), Item { id: 33, count: 9 }]), 3);
    }
}
