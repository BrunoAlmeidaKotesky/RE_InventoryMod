//! What the game remembers about the items of the story: which ones the
//! player picked up, which are still lying somewhere, which are riding in a
//! dumbwaiter.
//!
//! All of it is part of the save, so it answers for a game that was played
//! without this mod, or with an older version of it, just as well. Nothing
//! here writes; every read goes through the guarded path.
//!
//! # The table of objects
//!
//! `[0xDCC010]+0x28`: 1256 entries of `0x5C` bytes, everything that stands in
//! a room and has to be found the same way later. A new game fills it from
//! `arrange\loctbl0N00`, one table for each difficulty; an item the player
//! puts down gets an entry of its own after those.
//!
//! | Offset | |
//! |---|---|
//! | `+0x04` | the room, `-1` for an entry not in use |
//! | `+0x0C` | what it is: `0x71` an item lying there, `0x78` one a script hands over |
//! | `+0x10` | the item's id |
//! | `+0x14` | if not zero, the item is only there once story flag 786 + this is set |
//! | `+0x20` | how many |
//! | `+0x41` | 1 once a script's item was taken |
//!
//! Taking an item sets the kind of the entry to 0 and leaves the rest alone,
//! if it is one of the entries the game started with (`cmp esi, eax` against
//! the number of them, then `mov [eax+4], 0` at `0x004DE816`); an entry made
//! for a dropped item is given back instead (`0x00412060`). An item handed
//! over by a script gets its byte set (`mov [ebx+0x39], 1` at `0x005E6B2C`
//! and `0x005E6B60`). Both happen on the path of the item screen where the
//! player took the thing, and nowhere else. So the entries the game started
//! with are a record of what was ever picked up, and it is in every save.
//!
//! Some items have both: the thing lying in plain sight and an entry for the
//! script that hands it over (the Book of Good is entries 181 and 182 on
//! Normal). Taking it marks the one that was in sight, and the other says
//! "not taken" for the rest of the game.
//!
//! And one lies where nobody will ever find it: a second Dial in the cable
//! car's room, which the scene the player walks into there deletes
//! (`ObjDeleteType 113 118`). The way to that room is behind the door the
//! Dial opens.
//!
//! # The rest
//!
//! Story flags are bits from `[0xDCC014]+0x20`. The two dumbwaiters keep
//! what was sent in them there, as numbers: `ParamFlagMB n f1.32 16` in the
//! scripts of the train is sixteen flags from 288 on, the item's id, and the
//! laboratory's is at 432. Both are zero when nobody left anything.
//!
//! What is being played is at `[0xDCBE9C]+0x5C`: 0 is the story, 1 is Leech
//! Hunter, which has tables and a starting kit of its own. The game asks this
//! in some forty places (`cmp dword ptr [eax+0xC], 1` after `0x00A885B0`,
//! which answers `ecx+0x50`) and puts it back to 0 on the way to the title
//! screen (`0x0040534C`). It is the one thing here that is not in the save:
//! Leech Hunter has none.
//!
//! The train is rooms 0 to `0x11`. When it is wrecked, `0x0057D8B0` goes over
//! exactly those (`cmp edi, 0x11` at `0x0057DB6A`), keeps the ten best things
//! left lying in them, by the list at `0xCD76C8`, and frees the rest. Nothing
//! leads back there afterwards.

use std::sync::atomic::{AtomicUsize, Ordering};

use crate::debug::memory;
use crate::game::addresses::Addresses;
use crate::game::inventory::Item;
use crate::game::play::{self, pointer_at};

/// Where the entries start in the object that holds the table.
const OBJECTS: usize = 0x28;
const OBJECT_BYTES: usize = 0x5C;
const OBJECT_COUNT: usize = 0x4E8;
/// How many of them the game started with.
const PLACED: usize = 0x2_4FAC;

const LYING: i32 = 0x71;
const HANDED_OVER: i32 = 0x78;
const PICKED_UP: i32 = 0;

const FLAGS: usize = 0x20;
const FLAG_BYTES: usize = 0x11C;
/// The flag that makes an entry with event `n` appear is this plus `n`
/// (`add eax, 0x312` at `0x0057DA66`).
const FIRST_EVENT_FLAG: usize = 0x312;
/// The flags each dumbwaiter keeps its item's id from.
const DUMBWAITERS: [usize; 2] = [288, 432];

const KIND_OF_GAME: usize = 0x5C;
const THE_STORY: i32 = 0;

const TRAIN: std::ops::RangeInclusive<i32> = 0..=0x11;

/// The room and the id of the Dial that is deleted before it is seen.
const NEVER_SEEN: (i32, i32) = (134, 118);

static OBJECTS_HOLDER: AtomicUsize = AtomicUsize::new(0);
static FLAGS_HOLDER: AtomicUsize = AtomicUsize::new(0);
static GAME_HOLDER: AtomicUsize = AtomicUsize::new(0);

pub fn set_addresses(addresses: &Addresses) {
    OBJECTS_HOLDER.store(addresses.object_table_holder, Ordering::Relaxed);
    FLAGS_HOLDER.store(addresses.story_flags_holder, Ordering::Relaxed);
    GAME_HOLDER.store(addresses.game_data_holder, Ordering::Relaxed);
}

/// A copy of all three, taken at one moment.
pub struct World {
    objects: Vec<u8>,
    placed: usize,
    flags: Vec<u8>,
    kind_of_game: i32,
    room: i32,
}

/// One entry of the table.
#[derive(Clone, Copy)]
struct Object<'a>(&'a [u8; OBJECT_BYTES]);

impl Object<'_> {
    fn field(&self, at: usize) -> i32 {
        i32::from_le_bytes([self.0[at], self.0[at + 1], self.0[at + 2], self.0[at + 3]])
    }

    fn room(&self) -> i32 {
        self.field(0x04)
    }

    fn in_use(&self) -> bool {
        self.room() != -1
    }

    fn kind(&self) -> i32 {
        self.field(0x0C)
    }

    fn item(&self) -> Item {
        Item { id: self.field(0x10), count: self.field(0x20) }
    }

    /// A word, as the game reads it (`movzx eax, word ptr [esi+0xC]` at
    /// `0x0057DA5E`).
    fn event(&self) -> usize {
        usize::from(u16::from_le_bytes([self.0[0x14], self.0[0x15]]))
    }

    fn was_handed_over(&self) -> bool {
        self.0[0x41] != 0
    }
}

impl World {
    /// The world as it is now, or `None` while there is no game to ask about.
    pub fn read() -> Option<World> {
        let holder = |global: &AtomicUsize| pointer_at(global.load(Ordering::Relaxed));

        let table = holder(&OBJECTS_HOLDER)?;
        let mut objects = vec![0u8; OBJECT_COUNT * OBJECT_BYTES];
        if !memory::read(table + OBJECTS, &mut objects) {
            return None;
        }

        // Minus one until the first game of the session (`0x0040F434`).
        let placed = usize::try_from(memory::read_i32(table + PLACED)?).ok()?;
        if placed > OBJECT_COUNT {
            return None;
        }

        let mut flags = vec![0u8; FLAG_BYTES];
        if !memory::read(holder(&FLAGS_HOLDER)? + FLAGS, &mut flags) {
            return None;
        }

        let kind_of_game = memory::read_i32(holder(&GAME_HOLDER)? + KIND_OF_GAME)?;
        let room = play::current_room()?;

        Some(World { objects, placed, flags, kind_of_game, room })
    }

    /// Whether this is the story and not Leech Hunter.
    pub fn is_the_story(&self) -> bool {
        self.kind_of_game == THE_STORY
    }

    /// Whether the player is on the train, before it is wrecked.
    pub fn is_on_the_train(&self) -> bool {
        TRAIN.contains(&self.room)
    }

    /// Every entry, in the order of the table.
    fn entries(&self) -> impl Iterator<Item = Object<'_>> {
        self.objects.as_chunks().0.iter().map(Object)
    }

    /// A story flag.
    pub fn flag(&self, number: usize) -> bool {
        self.flags.get(number / 8).is_some_and(|byte| (byte >> (number % 8)) & 1 != 0)
    }

    /// The item with this id that the story puts in the world, if the player
    /// has picked it up at some point.
    pub fn picked_up(&self, id: i32) -> Option<Item> {
        self.entries()
            .take(self.placed)
            .filter(Object::in_use)
            .find(|object| {
                object.item().id == id
                    && (object.kind() == PICKED_UP
                        || (object.kind() == HANDED_OVER && object.was_handed_over()))
            })
            .map(|object| object.item())
    }

    /// Whether one with this id is out there for the player to find: on some
    /// floor, about to be handed over, or left in a dumbwaiter.
    pub fn still_holds(&self, id: i32) -> bool {
        // A script that has it to give has nothing left once it was picked up
        // from where it lay.
        let taken = self.picked_up(id).is_some();

        let lies_somewhere = self.entries().enumerate().any(|(index, object)| {
            object.in_use()
                && object.item().id == id
                && self.has_appeared(&object)
                && match object.kind() {
                    LYING => index >= self.placed || (object.room(), id) != NEVER_SEEN,
                    HANDED_OVER => !taken,
                    _ => false,
                }
        });

        lies_somewhere || DUMBWAITERS.iter().any(|&first| self.number_at(first) == id)
    }

    fn has_appeared(&self, object: &Object<'_>) -> bool {
        match object.event() {
            0 => true,
            event => self.flag(FIRST_EVENT_FLAG + event),
        }
    }

    /// Sixteen flags read as a number, the lowest first.
    fn number_at(&self, first: usize) -> i32 {
        (0..16).filter(|bit| self.flag(first + bit)).map(|bit| 1 << bit).sum()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    impl World {
        /// An empty world of the story, for tests to put things in.
        pub(crate) fn empty() -> World {
            let mut objects = vec![0u8; OBJECT_COUNT * OBJECT_BYTES];
            for entry in objects.as_chunks_mut::<OBJECT_BYTES>().0 {
                entry[0x04..0x08].copy_from_slice(&(-1i32).to_le_bytes());
            }
            World {
                objects,
                placed: 100,
                flags: vec![0; FLAG_BYTES],
                kind_of_game: THE_STORY,
                room: 0x40,
            }
        }

        fn put(&mut self, index: usize, kind: i32, item: Item, event: i32) {
            for (at, value) in [(0x04, 14), (0x0C, kind), (0x10, item.id), (0x14, event), (0x20, item.count)] {
                self.write(index, at, value);
            }
        }

        fn write(&mut self, index: usize, at: usize, value: i32) {
            self.objects[index * OBJECT_BYTES + at..][..4].copy_from_slice(&value.to_le_bytes());
        }

        /// The story's own `item`, picked up off the floor.
        pub(crate) fn with_picked_up(mut self, index: usize, item: Item) -> World {
            self.put(index, PICKED_UP, item, 0);
            self
        }

        /// The story's own `item`, handed over by a script or about to be.
        pub(crate) fn with_script_item(mut self, index: usize, item: Item, taken: bool) -> World {
            self.put(index, HANDED_OVER, item, 0);
            self.objects[index * OBJECT_BYTES + 0x41] = u8::from(taken);
            self
        }

        /// An item lying on some floor: dropped there, or never picked up.
        pub(crate) fn with_lying(mut self, index: usize, item: Item, event: i32) -> World {
            self.put(index, LYING, item, event);
            self
        }

        pub(crate) fn with_flag(mut self, number: usize) -> World {
            self.flags[number / 8] |= 1 << (number % 8);
            self
        }

        pub(crate) fn without_flag(mut self, number: usize) -> World {
            self.flags[number / 8] &= !(1 << (number % 8));
            self
        }

        pub(crate) fn with_dumbwaiter(self, which: usize, id: i32) -> World {
            (0..16)
                .filter(|bit| (id >> bit) & 1 != 0)
                .fold(self, |world, bit| world.with_flag(DUMBWAITERS[which] + bit))
        }

        pub(crate) fn of_kind(mut self, kind: i32) -> World {
            self.kind_of_game = kind;
            self
        }

        pub(crate) fn in_room(mut self, room: i32) -> World {
            self.room = room;
            self
        }
    }

    const HOOKSHOT: Item = Item { id: 104, count: 1 };
    const SHOTGUN: Item = Item { id: 6, count: 7 };

    #[test]
    fn an_item_is_picked_up_once_its_entry_says_so() {
        assert_eq!(World::empty().picked_up(6), None);
        assert_eq!(World::empty().with_lying(41, SHOTGUN, 0).picked_up(6), None);
        assert_eq!(World::empty().with_picked_up(41, SHOTGUN).picked_up(6), Some(SHOTGUN));

        assert_eq!(World::empty().with_script_item(56, HOOKSHOT, false).picked_up(104), None);
        assert_eq!(World::empty().with_script_item(56, HOOKSHOT, true).picked_up(104), Some(HOOKSHOT));
    }

    /// Past the entries the game started with are the ones made for what the
    /// player drops, and one of those is no proof of anything.
    #[test]
    fn only_what_the_story_placed_says_what_was_picked_up() {
        assert_eq!(World::empty().with_picked_up(100, SHOTGUN).picked_up(6), None);
        assert_eq!(World::empty().with_picked_up(99, SHOTGUN).picked_up(6), Some(SHOTGUN));
    }

    #[test]
    fn an_item_is_out_there_on_a_floor_or_in_a_script() {
        assert!(!World::empty().with_picked_up(41, SHOTGUN).still_holds(6));
        assert!(World::empty().with_lying(41, SHOTGUN, 0).still_holds(6));
        assert!(World::empty().with_lying(1200, SHOTGUN, 0).still_holds(6));

        assert!(World::empty().with_script_item(56, HOOKSHOT, false).still_holds(104));
        assert!(!World::empty().with_script_item(56, HOOKSHOT, true).still_holds(104));
    }

    /// Some items have a second entry that appears only if the story needs
    /// it to. Until then nobody can find it.
    #[test]
    fn an_item_that_has_not_appeared_is_not_out_there() {
        let hidden = World::empty().with_lying(41, SHOTGUN, 69);
        assert!(!hidden.still_holds(6));
        assert!(hidden.with_flag(786 + 69).still_holds(6));
    }

    #[test]
    fn either_dumbwaiter_holds_an_item() {
        for which in [0, 1] {
            let world = World::empty().with_dumbwaiter(which, 104);
            assert!(world.still_holds(104));
            assert!(!world.still_holds(6));
        }
    }

    #[test]
    fn leech_hunter_is_not_the_story() {
        assert!(World::empty().is_the_story());
        assert!(!World::empty().of_kind(1).is_the_story());
        assert!(!World::empty().of_kind(2).is_the_story());
    }

    #[test]
    fn without_a_game_there_is_no_world() {
        // No addresses are set in a test process.
        assert!(World::read().is_none());
    }

    /// Entries 181 and 182 as a real save has them: the book taken from the
    /// altar, and the script that hands it over still saying it was not.
    #[test]
    fn an_item_with_two_entries_is_taken_once_either_is() {
        const BOOK: Item = Item { id: 88, count: 1 };

        let untouched = World::empty()
            .with_flag(786 + 88)
            .with_lying(81, BOOK, 88)
            .with_script_item(82, BOOK, false);
        assert_eq!(untouched.picked_up(88), None);
        assert!(untouched.still_holds(88));

        let taken = World::empty().with_picked_up(81, BOOK).with_script_item(82, BOOK, false);
        assert_eq!(taken.picked_up(88), Some(BOOK));
        assert!(!taken.still_holds(88));

        // Put down again somewhere, it is out there like anything else.
        assert!(taken.with_lying(700, BOOK, 0).still_holds(88));
    }

    #[test]
    fn the_train_is_its_first_eighteen_rooms() {
        for (room, on_it) in [(0, true), (4, true), (0x11, true), (0x12, false), (89, false), (-1, false)] {
            assert_eq!(World::empty().in_room(room).is_on_the_train(), on_it, "room {room}");
        }
    }

    #[test]
    fn the_dial_that_is_never_seen_is_not_out_there() {
        const DIAL: Item = Item { id: 118, count: 1 };
        let lying_in = |index: usize, room: i32, item: Item| {
            let mut world = World::empty().with_lying(index, item, 0);
            world.write(index, 0x04, room);
            world
        };

        assert!(!lying_in(42, 134, DIAL).still_holds(118));
        assert!(lying_in(39, 109, DIAL).still_holds(118));

        // One the player put down there, and anything else that room has.
        assert!(lying_in(700, 134, DIAL).still_holds(118));
        assert!(lying_in(42, 134, Item { id: 67, count: 1 }).still_holds(67));
    }
}
