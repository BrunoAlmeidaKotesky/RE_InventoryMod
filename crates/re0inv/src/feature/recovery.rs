//! Giving back an item of the story that a bug took.
//!
//! # What this is for
//!
//! Up to 1.5.0 the mod could lose an item for good. A load could drop
//! everything outside the six slots the game saves, and leaving one item
//! somewhere could put down another. Both are fixed, but a save made after
//! such a loss is still without the item, and without the hookshot, or a key
//! whose door is still locked, the story cannot be finished.
//!
//! # How it knows
//!
//! The save remembers every item the story ever handed out (`game::world`),
//! and in its flags what each of them was used for. One that was picked up,
//! has not done its job, and is in neither character's hands, not in the box,
//! on no floor and in no dumbwaiter was not used or left somewhere: it was
//! lost.
//!
//! That only holds for items the list below was checked for, against the
//! scripts of every room, the tables behind Combine and Examine, and the
//! routines that take something out of a bag:
//!
//! - the story has one of it;
//! - it only ever becomes something else in ways the list names;
//! - whatever takes it from the player for good turns on the flag the list
//!   has for it, in the same script and before the player can move again.
//!
//! A key that opens several doors is only taken once the last one is open:
//! the script asks the game whether every door on the key's own list is
//! (`key_check`, `0x00579610`) before it offers to throw the key away. So
//! those are its flags. An item that is put into something and can be taken
//! back, like the statues on the scales, has a flag that goes off again when
//! it is.
//!
//! # What is not in the list
//!
//! What there is more than one of (ammunition, herbs, the chemicals from the
//! machines), what each of the two always has on them, the knife, and what
//! only a finished game unlocks.
//!
//! # The train
//!
//! The wreck keeps the ten best items left lying on the train and destroys
//! the rest. The hookshot is first in that order (the list is at `0xCD76C8`)
//! and there are not ten things on the train that come before any of the guns
//! that can be there, except the hunting gun on the easiest difficulty, for a
//! player who leaves nearly everything on the floor. So they survive by being
//! somewhere, and are left there. The keys of the train are of no use after
//! it, and are only looked for while the player is on it.
//!
//! # When
//!
//! While the player is walking around with no screen up and no script holding
//! them, on the game's own thread and before anything of the frame has run
//! (`hook::frame`). An item has to be nowhere several looks in a row, seconds
//! apart, so that nothing caught halfway between two places is mistaken for
//! lost. Each item comes back at most once for each time the game is loaded:
//! if whatever took it takes it again, handing out one after another would
//! only bury the reason.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use crate::core::logging::{log_info, log_warn};
use crate::feature::item_box;
use crate::game::addresses::Addresses;
use crate::game::inventory::{Bag, Item};
use crate::game::play;
use crate::game::world::{self, World};
use crate::hook::{accessor, panel};
use crate::store::registry;
use crate::win32::GetModuleHandleA;

use Flag::{Off, On};

/// How it is known that the player has had an item.
enum Had {
    /// The story puts it in the world, and the world remembers who took it.
    PickedUp,
    /// One of the two carries it when the story begins, loaded with this many
    /// (`0x004DDA30` fills both bags in every new game).
    FromTheStart(i32),
}

/// A story flag, and what it has to be.
#[derive(Clone, Copy, Debug)]
enum Flag {
    On(usize),
    Off(usize),
}

/// An item the player cannot be without, once they have had it and until it
/// has done its job.
struct Keepsake {
    /// For the log.
    name: &'static str,
    /// The id the game hands it out with.
    id: i32,
    /// Every id it may have by now, that one included.
    now: &'static [i32],
    had: Had,
    /// The story is done with it when every flag of any one of these holds.
    done: &'static [&'static [Flag]],
    /// Nothing after the wreck of the train asks for it.
    only_on_the_train: bool,
}

impl Keepsake {
    /// One the player keeps for the rest of the story.
    const fn kept(name: &'static str, id: i32, now: &'static [i32]) -> Keepsake {
        Keepsake { name, id, now, had: Had::PickedUp, done: &[], only_on_the_train: false }
    }

    /// One of the two starts the story with it, and keeps it.
    const fn from_the_start(name: &'static str, id: i32, now: &'static [i32], count: i32) -> Keepsake {
        Keepsake { had: Had::FromTheStart(count), ..Keepsake::kept(name, id, now) }
    }

    /// One the story takes back when it has been used.
    const fn until(
        name: &'static str,
        id: i32,
        now: &'static [i32],
        done: &'static [&'static [Flag]],
    ) -> Keepsake {
        Keepsake { done, ..Keepsake::kept(name, id, now) }
    }

    /// The same, for the ones that belong to the train.
    const fn on_the_train(
        name: &'static str,
        id: i32,
        now: &'static [i32],
        done: &'static [&'static [Flag]],
    ) -> Keepsake {
        Keepsake { only_on_the_train: true, ..Keepsake::until(name, id, now, done) }
    }
}

/// What an item turns into comes from the table behind Examine
/// (`0x005DADD0`) and the ones behind Combine (`0xCC7688`, `0xCC7758`).
const KEEPSAKES: [Keepsake; 51] = [
    Keepsake::kept("Hookshot", 104, &[104]),
    Keepsake::kept("Hunting Gun", 5, &[5]),
    Keepsake::kept("Shotgun", 6, &[6]),
    // The id follows the rounds it is loaded with.
    Keepsake::kept("Grenade Launcher", 7, &[7, 8, 9]),
    Keepsake::kept("Magnum", 10, &[10]),
    Keepsake::kept("Magnum Revolver", 22, &[22]),
    // Either handgun can become a custom one, with the parts from the case.
    Keepsake::from_the_start("Billy's Handgun", 3, &[3, 17], 15),
    Keepsake::from_the_start("Rebecca's Handgun", 4, &[4, 19], 15),
    Keepsake::kept("Duralumin Case", 119, &[119, 26, 17, 19]),
    // It fills Billy's lighter.
    Keepsake::kept("Lighter Fluid", 63, &[63, 106]),
    // The train. The two rings open the briefcase, whichever goes in first,
    // and the blue keycard is inside.
    Keepsake::on_the_train("Conductor's Key", 65, &[65, 107], &[&[On(1)]]),
    Keepsake::on_the_train("Dining Car Key", 103, &[103, 113], &[&[On(2)]]),
    Keepsake::on_the_train("Ice Pick", 125, &[125], &[&[On(6)]]),
    Keepsake::on_the_train("Panel Opener", 82, &[82], &[&[On(8)]]),
    Keepsake::on_the_train("Gold Ring", 57, &[57, 60, 62, 75], &[&[On(0)]]),
    Keepsake::on_the_train("Jewelry Box", 122, &[122, 58, 61, 62, 75], &[&[On(0)]]),
    Keepsake::on_the_train("Briefcase", 59, &[59, 60, 61, 62, 75], &[&[On(0)]]),
    Keepsake::on_the_train("Magnetic Card", 77, &[77], &[&[On(112)]]),
    // The training facility. The battery stands in the lift while flag 155 is
    // off, and a statue on the scales while its own is on.
    Keepsake::until("Fire Key", 68, &[68, 108], &[&[On(27), On(37)]]),
    Keepsake::until("Water Key", 70, &[70, 110], &[&[On(35)]]),
    Keepsake::until("Unity Tablet", 79, &[79], &[&[On(136)]]),
    Keepsake::until("Obedience Tablet", 80, &[80], &[&[On(137)]]),
    Keepsake::until("Discipline Tablet", 81, &[81], &[&[On(138)]]),
    Keepsake::until("Battery", 94, &[94], &[&[On(140)], &[Off(155)]]),
    Keepsake::until("Crank Handle", 86, &[86], &[&[On(145)]]),
    Keepsake::until("Vise Handle", 83, &[83], &[&[On(153)]]),
    Keepsake::until("MO Disk", 124, &[124], &[&[On(163)]]),
    Keepsake::until("Iron Needle", 126, &[126], &[&[On(180)]]),
    Keepsake::until("Microfilm A", 99, &[99], &[&[On(181)]]),
    Keepsake::until("Microfilm B", 100, &[100], &[&[On(189)]]),
    Keepsake::until("White Statue", 132, &[132, 121], &[&[On(182)], &[On(143)]]),
    Keepsake::until("Black Statue", 133, &[133, 120], &[&[On(183)], &[On(142)]]),
    Keepsake::until("Book of Good", 88, &[88, 130, 121], &[&[On(143)]]),
    Keepsake::until("Book of Evil", 89, &[89, 131, 120], &[&[On(142)]]),
    // The laboratory. Flag 224 goes off again when the output coil has to be
    // fetched a second time.
    Keepsake::until("Locker Key", 78, &[78], &[&[On(202)]]),
    Keepsake::until("Breeding Room Key", 66, &[66], &[&[On(19)]]),
    Keepsake::until("Dial", 118, &[118], &[&[On(220)]]),
    Keepsake::until("Leech Capsule", 117, &[117, 71], &[&[On(17)]]),
    Keepsake::until("Green Leech Charm", 72, &[72], &[&[On(20)]]),
    Keepsake::until("Sterilizing Agent", 96, &[96], &[&[On(221)]]),
    Keepsake::until("Input Coil", 92, &[92], &[&[On(223)]]),
    Keepsake::until("Output Coil", 93, &[93], &[&[On(224)]]),
    // The factory and the treatment plant.
    Keepsake::until("Elevator Key", 67, &[67], &[&[On(243)]]),
    Keepsake::until("Factory Key", 73, &[73, 111], &[&[On(248)]]),
    Keepsake::until("Motherboard", 97, &[97], &[&[On(253)]]),
    Keepsake::until("Keycard", 76, &[76], &[&[On(287)]]),
    Keepsake::until("Handle", 87, &[87], &[&[On(40)]]),
    Keepsake::until("Industrial Water", 128, &[128, 140, 95], &[&[On(254)]]),
    Keepsake::until("Empty Battery", 129, &[129, 95], &[&[On(254)]]),
    Keepsake::until("Shaft Key", 102, &[102], &[&[On(44)]]),
    Keepsake::until("Other Shaft Key", 127, &[127], &[&[On(44)]]),
];

impl Keepsake {
    fn is_among(&self, items: &[Item]) -> bool {
        items.iter().any(|item| self.now.contains(&item.id))
    }

    fn has_done_its_job(&self, world: &World) -> bool {
        let holds = |flag: &Flag| match *flag {
            On(number) => world.flag(number),
            Off(number) => !world.flag(number),
        };
        self.done.iter().any(|flags| flags.iter().all(holds))
            || (self.only_on_the_train && !world.is_on_the_train())
    }

    fn whereabouts(&self, carried: &[Item], boxed: &[Item], world: &World) -> Whereabouts {
        if self.is_among(carried) {
            return Whereabouts::Carried;
        }
        if self.is_among(boxed) {
            return Whereabouts::InTheBox;
        }

        let had = match self.had {
            Had::PickedUp => world.picked_up(self.id),
            Had::FromTheStart(count) => Some(Item { id: self.id, count }),
        };
        let Some(had) = had else {
            return Whereabouts::NotHadYet;
        };

        if self.has_done_its_job(world) {
            return Whereabouts::DoneWith;
        }
        if self.now.iter().any(|&id| world.still_holds(id)) {
            return Whereabouts::OutThere;
        }

        // With a count of zero the game's own `organize` would clear some of
        // these away again.
        Whereabouts::Lost(Item { count: had.count.max(1), ..had })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Whereabouts {
    NotHadYet,
    Carried,
    InTheBox,
    /// The story has no more use for it.
    DoneWith,
    /// On a floor, in a dumbwaiter, or still where the story put it.
    OutThere,
    /// Had once and nowhere now. This is what would be given back.
    Lost(Item),
}

/// Frames of play between one look and the next: two seconds at sixty.
const FRAMES_BETWEEN_LOOKS: u32 = 120;
/// Looks in a row that must find an item lost before it is given back.
const LOOKS: u8 = 5;

/// What the looks since the last load have made of one item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Fine,
    /// Lost for this many looks in a row.
    Lost(u8),
    /// To be given back, once there is room for it somewhere.
    NoRoom,
    GivenBack,
}

struct Watch {
    /// Whether anything has been looked at since the last load.
    started: bool,
    verdicts: [Verdict; KEEPSAKES.len()],
}

const NOTHING_SEEN: Watch = Watch { started: false, verdicts: [Verdict::Fine; KEEPSAKES.len()] };

static WATCH: Mutex<Watch> = Mutex::new(NOTHING_SEEN);
static ENABLED: AtomicBool = AtomicBool::new(false);
static FRAMES: AtomicU32 = AtomicU32::new(0);

pub fn enable(addresses: &Addresses) {
    world::set_addresses(addresses);
    ENABLED.store(true, Ordering::Release);
    log_info!("Items of the story lost to a bug are given back.");
}

/// Starts over, for a game that was just loaded or begun.
pub fn forget() {
    // The next look is a full interval away, not on the first frame.
    FRAMES.store(1, Ordering::Relaxed);
    if let Ok(mut watch) = WATCH.lock() {
        *watch = NOTHING_SEEN;
    }
}

/// Counts a frame of play, and says whether it is one to look on.
pub fn is_due() -> bool {
    ENABLED.load(Ordering::Relaxed)
        && FRAMES.fetch_add(1, Ordering::Relaxed).is_multiple_of(FRAMES_BETWEEN_LOOKS)
}

/// Looks for the items above, and gives back what has been lost for long
/// enough.
///
/// Calls into the game and writes into its bags, so only from the game's own
/// thread, with none of its routines halfway through a bag.
pub fn look() {
    if panel::is_open() || play::at_rest().is_err() || play::is_held_still() {
        return;
    }

    let Some(owner) = accessor::current_owner().filter(|&owner| owner != 0) else {
        return;
    };

    // Asked for before anything is counted: this is what puts the slots
    // beyond the six back after a load.
    let Some(played) = accessor::view_of_played() else {
        return;
    };

    look_from(owner, played, accessor::view_of_partner, World::read);
}

/// The look itself, given what had to be asked of the game.
fn look_from(
    owner: usize,
    played: *const Bag,
    partner: impl Fn() -> Option<*mut Bag>,
    world: impl FnOnce() -> Option<World>,
) {
    let Some(world) = world().filter(World::is_the_story) else {
        return;
    };
    let Some(carried) = registry::carried(owner) else {
        return;
    };
    let boxed = boxed();

    let Ok(mut watch) = WATCH.lock() else {
        return;
    };

    let found = KEEPSAKES.map(|keepsake| keepsake.whereabouts(&carried, &boxed, &world));
    if !watch.started {
        watch.started = true;
        // The first thing to know when somebody reports that one is gone.
        log_info!("Items of the story. {}.", describe(&found));
    }

    for ((keepsake, whereabouts), verdict) in KEEPSAKES.iter().zip(found).zip(&mut watch.verdicts) {
        let Whereabouts::Lost(item) = whereabouts else {
            *verdict = after(*verdict, false);
            continue;
        };

        *verdict = after(*verdict, true);
        if !matches!(*verdict, Verdict::Lost(LOOKS..) | Verdict::NoRoom) {
            continue;
        }

        if another_box_is_loaded() {
            log_info!(
                "The {} is nowhere to be found, but re0box is loaded and it may be in there. \
                 It is left alone.",
                keepsake.name
            );
            *verdict = Verdict::GivenBack;
            continue;
        }

        match give_back(played, &partner, item) {
            Some(to) => {
                log_warn!(
                    "The {} (item {}) had been picked up and was nowhere: carried by nobody, not \
                     in the box, on no floor. Given back to {to}.",
                    keepsake.name,
                    item.id
                );
                *verdict = Verdict::GivenBack;
            }
            None => {
                if *verdict != Verdict::NoRoom {
                    log_warn!(
                        "The {} (item {}) had been picked up and is nowhere, and there is no room \
                         to give it back. It comes back as soon as there is.",
                        keepsake.name,
                        item.id
                    );
                }
                *verdict = Verdict::NoRoom;
            }
        }
    }
}

/// What one more look makes of an item, before anything is done about it.
fn after(verdict: Verdict, lost: bool) -> Verdict {
    match (verdict, lost) {
        (Verdict::GivenBack, _) => Verdict::GivenBack,
        (_, false) => Verdict::Fine,
        (Verdict::Fine, true) => Verdict::Lost(1),
        (Verdict::Lost(looks), true) => Verdict::Lost(looks.saturating_add(1)),
        (Verdict::NoRoom, true) => Verdict::NoRoom,
    }
}

/// Puts the item with whoever is being played, or else in the box, or else
/// with the partner. Answers where it went, for the log.
fn give_back(
    played: *const Bag,
    partner: impl Fn() -> Option<*mut Bag>,
    item: Item,
) -> Option<&'static str> {
    if registry::give(played, item) {
        return Some("the character being played");
    }
    if item_box::deposit(item) {
        return Some("the item box");
    }
    partner()
        .filter(|&view| registry::give(view, item))
        .map(|_| "the partner")
}

/// What is in the box, or would be if this session had one.
fn boxed() -> Vec<Item> {
    if item_box::exists() {
        item_box::contents()
    } else {
        crate::save::box_set_aside().unwrap_or_default()
    }
}

/// re0box keeps what is in its box where nothing here can see it.
fn another_box_is_loaded() -> bool {
    [b"re0box.asi\0", b"re0box.dll\0"]
        .iter()
        // Safety: the names are null-terminated, and asking for a module that
        // is not loaded is answered with null.
        .any(|name| !unsafe { GetModuleHandleA(name.as_ptr()) }.is_null())
}

/// Where these items are, in one line, for the log.
fn describe(found: &[Whereabouts]) -> String {
    let place = |whereabouts: &Whereabouts| match whereabouts {
        Whereabouts::NotHadYet => "Not had yet",
        Whereabouts::Carried => "Carried",
        Whereabouts::InTheBox => "In the box",
        Whereabouts::DoneWith => "Done with",
        Whereabouts::OutThere => "Out there",
        Whereabouts::Lost(_) => "Nowhere",
    };

    ["Carried", "In the box", "Out there", "Done with", "Nowhere"]
        .iter()
        .map(|wanted| {
            let names: Vec<&str> = KEEPSAKES
                .iter()
                .zip(found)
                .filter(|(_, whereabouts)| place(whereabouts) == *wanted)
                .map(|(keepsake, _)| keepsake.name)
                .collect();
            let names = if names.is_empty() { "nothing".to_string() } else { names.join(", ") };
            format!("{wanted}: {names}")
        })
        .collect::<Vec<_>>()
        .join(". ")
}

/// Every lock taken in here, as the hang watchdog reports it.
pub fn lock_states() -> Vec<(&'static str, &'static str)> {
    vec![("lost items", crate::debug::hang::describe_lock(&WATCH))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::inventory::SLOT_TWO_FILLER;
    use crate::store::registry::tests::{fresh_owner, game_writes, serial, view_of, FIRST, SECOND};
    use crate::store::registry::Restore;

    const HOOKSHOT: Item = Item { id: 104, count: 1 };
    const SHOTGUN: Item = Item { id: 6, count: 7 };

    /// The two of them with the handguns they start with. The first one is
    /// being played. There is no box until a test asks for one.
    struct Party {
        owner: usize,
        partner_is_here: bool,
    }

    impl Party {
        fn new() -> Party {
            forget();
            item_box::switch_off();
            crate::save::set_box_aside(Vec::new());

            let party = Party { owner: fresh_owner(), partner_is_here: true };
            game_writes(party.owner, FIRST, &[4]);
            game_writes(party.owner, SECOND, &[3]);
            party
        }

        fn looks(&self, times: u8, world: impl Fn() -> World) {
            for _ in 0..times {
                look_from(
                    self.owner,
                    view_of(self.owner, FIRST),
                    || self.partner_is_here.then(|| view_of(self.owner, SECOND)),
                    || Some(world()),
                );
            }
        }

        fn carries(&self, offset: usize) -> Vec<i32> {
            registry::with_view(view_of(self.owner, offset), |window| {
                window.store().as_slice().iter().map(|item| item.id).collect()
            })
            .unwrap()
        }

        fn has(&self, offset: usize, id: i32) -> usize {
            self.carries(offset).iter().filter(|&&other| other == id).count()
        }

        fn put(&self, offset: usize, index: usize, item: Item) {
            registry::with_view(view_of(self.owner, offset), |window| {
                window.store_mut().set(index, item)
            });
        }

        /// Nothing free from `index` on.
        fn fill(&self, offset: usize, index: usize) {
            for index in index..12 {
                self.put(offset, index, Item { id: 40, count: 1 });
            }
        }
    }

    /// The hookshot was taken from the script that hands it over, and is
    /// nowhere now.
    fn hookshot_lost() -> World {
        World::empty().with_script_item(56, HOOKSHOT, true)
    }

    #[test]
    fn a_lost_hookshot_comes_back_to_whoever_is_being_played() {
        let _turn = serial();
        let party = Party::new();

        party.looks(LOOKS - 1, hookshot_lost);
        assert_eq!(party.has(FIRST, 104), 0);

        party.looks(1, hookshot_lost);
        let carried = party.carries(FIRST);
        let at = carried.iter().position(|&id| id == 104).expect("it did not come back");
        assert!(at.is_multiple_of(2));
        assert_eq!(carried[at + 1], SLOT_TWO_FILLER);
        assert_eq!(party.has(SECOND, 104), 0);

        party.looks(3 * LOOKS, hookshot_lost);
        assert_eq!(party.has(FIRST, 104), 1);
    }

    /// Everywhere an item can be without being lost.
    #[test]
    fn an_item_that_is_somewhere_is_left_there() {
        let _turn = serial();
        let nothing_changes = |place: &str, party: &Party, world: &dyn Fn() -> World| {
            let before = (party.carries(FIRST), party.carries(SECOND));
            party.looks(2 * LOOKS, world);
            assert_eq!((party.carries(FIRST), party.carries(SECOND)), before, "{place}");
        };

        let party = Party::new();
        nothing_changes("not had yet", &party, &|| {
            World::empty().with_script_item(56, HOOKSHOT, false)
        });
        nothing_changes("dropped", &party, &|| hookshot_lost().with_lying(700, HOOKSHOT, 0));
        nothing_changes("in the first dumbwaiter", &party, &|| hookshot_lost().with_dumbwaiter(0, 104));
        nothing_changes("in the second dumbwaiter", &party, &|| hookshot_lost().with_dumbwaiter(1, 104));

        for (offset, index) in [(FIRST, 2), (FIRST, 8), (SECOND, 2), (SECOND, 8)] {
            let party = Party::new();
            party.put(offset, index, HOOKSHOT);
            party.put(offset, index + 1, Item::filler());
            nothing_changes("carried", &party, &hookshot_lost);
        }
    }

    /// Nobody asks for the bag of a partner who is somewhere else, so there
    /// is no store for it. It is still their bag.
    #[test]
    fn what_a_partner_far_away_carries_is_not_lost() {
        let _turn = serial();

        let mut party = Party::new();
        party.partner_is_here = false;
        game_writes(party.owner, SECOND, &[104, SLOT_TWO_FILLER]);
        party.looks(2 * LOOKS, hookshot_lost);
        assert_eq!(party.has(FIRST, 104), 0, "in the six the game keeps");

        let mut party = Party::new();
        party.partner_is_here = false;
        let mut items = vec![Item::EMPTY; 12];
        items[0] = Item { id: 3, count: 1 };
        items[6] = HOOKSHOT;
        items[7] = Item::filler();
        registry::stage(vec![Restore { offset: SECOND, position: 0, items }]);
        party.looks(2 * LOOKS, hookshot_lost);
        assert_eq!(party.has(FIRST, 104), 0, "in the record waiting for them");
    }

    #[test]
    fn what_the_box_would_hold_if_it_were_on_is_not_lost() {
        let _turn = serial();
        let party = Party::new();
        crate::save::set_box_aside(vec![HOOKSHOT, Item::filler()]);

        party.looks(2 * LOOKS, hookshot_lost);

        assert_eq!(party.has(FIRST, 104), 0);
    }

    #[cfg(feature = "itembox")]
    #[test]
    fn what_is_in_the_box_is_not_lost() {
        let _turn = serial();
        let party = Party::new();
        item_box::enable(24);
        assert!(item_box::deposit(HOOKSHOT));

        party.looks(2 * LOOKS, hookshot_lost);

        assert_eq!(party.has(FIRST, 104), 0);
    }

    #[cfg(feature = "itembox")]
    #[test]
    fn with_full_hands_it_goes_to_the_box() {
        let _turn = serial();
        let party = Party::new();
        party.fill(FIRST, 1);
        item_box::enable(24);

        party.looks(LOOKS, hookshot_lost);

        assert_eq!((party.has(FIRST, 104), party.has(SECOND, 104)), (0, 0));
        assert_eq!(item_box::contents()[..2], [HOOKSHOT, Item::filler()]);
    }

    #[test]
    fn with_full_hands_and_no_box_the_partner_takes_it() {
        let _turn = serial();
        let party = Party::new();
        party.fill(FIRST, 1);

        party.looks(LOOKS, hookshot_lost);

        assert_eq!((party.has(FIRST, 104), party.has(SECOND, 104)), (0, 1));
    }

    #[test]
    fn with_no_room_anywhere_it_comes_back_once_there_is() {
        let _turn = serial();
        let party = Party::new();
        party.fill(FIRST, 1);
        party.fill(SECOND, 1);

        party.looks(2 * LOOKS, hookshot_lost);
        assert_eq!((party.has(FIRST, 104), party.has(SECOND, 104)), (0, 0));

        party.put(FIRST, 3, Item::EMPTY);
        party.put(FIRST, 8, Item::EMPTY);
        party.looks(1, hookshot_lost);
        assert_eq!(party.has(FIRST, 104), 1);
    }

    /// Something between two places for a moment, over and over.
    #[test]
    fn an_item_seen_now_and_then_is_not_lost() {
        let _turn = serial();
        let party = Party::new();

        for _ in 0..4 {
            party.looks(LOOKS - 1, hookshot_lost);
            party.looks(1, || hookshot_lost().with_lying(700, HOOKSHOT, 0));
        }

        assert_eq!(party.has(FIRST, 104), 0);
    }

    #[test]
    fn it_comes_back_once_for_each_time_the_game_is_loaded() {
        let _turn = serial();
        let party = Party::new();
        let taken_away = || {
            for index in 0..12 {
                party.put(FIRST, index, if index == 0 { Item { id: 4, count: 1 } } else { Item::EMPTY });
            }
        };

        party.looks(LOOKS, hookshot_lost);
        assert_eq!(party.has(FIRST, 104), 1);

        taken_away();
        party.looks(3 * LOOKS, hookshot_lost);
        assert_eq!(party.has(FIRST, 104), 0);

        forget();
        party.looks(LOOKS, hookshot_lost);
        assert_eq!(party.has(FIRST, 104), 1);
    }

    #[test]
    fn nothing_is_given_back_in_leech_hunter() {
        let _turn = serial();
        let party = Party::new();
        game_writes(party.owner, FIRST, &[32]);

        party.looks(2 * LOOKS, || hookshot_lost().of_kind(1));

        assert_eq!(party.carries(FIRST)[..2], [32, 0]);
    }

    /// Both start the story with one, so it needs no proof from the world.
    #[test]
    fn a_lost_handgun_comes_back_loaded() {
        let _turn = serial();
        let party = Party::new();
        game_writes(party.owner, FIRST, &[32]);

        party.looks(LOOKS, World::empty);

        let four = registry::with_view(view_of(party.owner, FIRST), |window| {
            window.store().find(4).and_then(|index| window.store().get(index))
        });
        assert_eq!(four, Some(Some(Item { id: 4, count: 15 })));
        assert_eq!(party.has(FIRST, 3), 0);
    }

    #[test]
    fn a_weapon_is_the_same_weapon_after_it_changes_its_id() {
        let _turn = serial();
        let launcher = || World::empty().with_picked_up(41, Item { id: 7, count: 6 });

        let party = Party::new();
        party.looks(LOOKS, launcher);
        assert_eq!(party.has(FIRST, 7), 1);

        for loaded_with in [8, 9] {
            let party = Party::new();
            party.put(FIRST, 8, Item { id: loaded_with, count: 1 });
            party.put(FIRST, 9, Item::filler());
            party.looks(LOOKS, launcher);
            assert_eq!(party.has(FIRST, 7), 0);
        }

        // The custom handguns.
        let party = Party::new();
        game_writes(party.owner, FIRST, &[19, 17]);
        game_writes(party.owner, SECOND, &[]);
        party.looks(LOOKS, World::empty);
        assert_eq!((party.has(FIRST, 4), party.has(FIRST, 3)), (0, 0));
    }

    #[test]
    fn several_lost_items_all_come_back() {
        let _turn = serial();
        let party = Party::new();

        party.looks(LOOKS, || hookshot_lost().with_picked_up(76, SHOTGUN));

        assert_eq!((party.has(FIRST, 104), party.has(FIRST, 6)), (1, 1));
        assert_eq!(party.has(FIRST, 4), 1);
    }

    /// The frame it is asked on counts, and nothing does while it is off.
    #[test]
    fn it_looks_once_every_couple_of_seconds() {
        let _turn = serial();
        let looks = |frames: u32| (0..frames).filter(|_| is_due()).count();

        ENABLED.store(false, Ordering::Relaxed);
        assert_eq!(looks(3 * FRAMES_BETWEEN_LOOKS), 0);

        ENABLED.store(true, Ordering::Relaxed);
        forget();
        assert_eq!(looks(FRAMES_BETWEEN_LOOKS - 1), 0);
        assert_eq!(looks(3 * FRAMES_BETWEEN_LOOKS), 3);
        ENABLED.store(false, Ordering::Relaxed);
    }

    /// The world after `keepsake` was picked up, with every flag it goes by
    /// the way it is while the story still wants the item.
    fn still_wanted(keepsake: &Keepsake) -> World {
        let room = if keepsake.only_on_the_train { 4 } else { 40 };
        let world = World::empty()
            .in_room(room)
            .with_picked_up(41, Item { id: keepsake.id, count: 1 });

        keepsake.done.iter().copied().flatten().fold(world, |world, flag| match *flag {
            On(_) => world,
            Off(number) => world.with_flag(number),
        })
    }

    fn picked_up_items() -> impl Iterator<Item = &'static Keepsake> {
        const LIST: &[Keepsake] = &KEEPSAKES;
        LIST.iter().filter(|keepsake| matches!(keepsake.had, Had::PickedUp))
    }

    #[test]
    fn the_list_holds_together() {
        for (index, keepsake) in KEEPSAKES.iter().enumerate() {
            let name = keepsake.name;
            assert!(keepsake.now.contains(&keepsake.id), "{name}");
            for other in &KEEPSAKES[..index] {
                assert!(other.id != keepsake.id && other.name != name, "{name}");
            }
            for flags in keepsake.done {
                assert!(!flags.is_empty(), "{name}: done from the first moment");
                for flag in *flags {
                    let (On(number) | Off(number)) = *flag;
                    assert!(number < 0x11C * 8, "{name}: there is no flag {number}");
                }
            }
        }
    }

    #[test]
    fn everything_in_the_list_comes_back_while_it_is_wanted() {
        let _turn = serial();
        for keepsake in picked_up_items() {
            let party = Party::new();
            party.looks(LOOKS, || still_wanted(keepsake));
            assert_eq!(party.has(FIRST, keepsake.id), 1, "{}", keepsake.name);
        }
    }

    #[test]
    fn nothing_the_story_is_done_with_comes_back() {
        let _turn = serial();
        for keepsake in picked_up_items() {
            for flags in keepsake.done {
                let done = || {
                    flags.iter().fold(still_wanted(keepsake), |world, flag| match *flag {
                        On(number) => world.with_flag(number),
                        Off(number) => world.without_flag(number),
                    })
                };

                let party = Party::new();
                party.looks(2 * LOOKS, done);
                assert_eq!(party.has(FIRST, keepsake.id), 0, "{} with {flags:?}", keepsake.name);
            }
        }
    }

    /// A key examined, a book turned into what was inside it, a gun loaded
    /// with something else.
    #[test]
    fn an_item_is_not_lost_when_it_has_become_another() {
        let _turn = serial();
        for keepsake in picked_up_items() {
            for &id in keepsake.now {
                let party = Party::new();
                party.put(FIRST, 8, Item { id, count: 1 });
                party.looks(2 * LOOKS, || still_wanted(keepsake));

                let there = usize::from(id == keepsake.id);
                assert_eq!(party.has(FIRST, keepsake.id), there, "{} as {id}", keepsake.name);

                let party = Party::new();
                party.looks(2 * LOOKS, || still_wanted(keepsake).with_lying(700, Item { id, count: 1 }, 0));
                assert_eq!(party.has(FIRST, keepsake.id), 0, "{} left somewhere as {id}", keepsake.name);
            }
        }
    }

    /// `key_check` lets the player throw it away once both are open.
    #[test]
    fn the_fire_key_is_wanted_until_both_of_its_doors_are_open() {
        let _turn = serial();
        let taken = || World::empty().with_picked_up(41, Item { id: 68, count: 1 });

        for one_door in [27, 37] {
            let party = Party::new();
            party.looks(LOOKS, || taken().with_flag(one_door));
            assert_eq!(party.has(FIRST, 68), 1, "only {one_door}");
        }

        let party = Party::new();
        party.looks(2 * LOOKS, || taken().with_flag(27).with_flag(37));
        assert_eq!(party.has(FIRST, 68), 0);
    }

    /// It stands in the lift until it is taken out, and can be put back.
    #[test]
    fn a_battery_in_the_lift_is_not_lost() {
        let _turn = serial();
        let taken = || World::empty().with_picked_up(41, Item { id: 94, count: 1 });

        let party = Party::new();
        party.looks(2 * LOOKS, taken);
        assert_eq!(party.has(FIRST, 94), 0);

        party.looks(LOOKS, || taken().with_flag(155));
        assert_eq!(party.has(FIRST, 94), 1);
    }

    /// The first time it is used it comes out again, in another room.
    #[test]
    fn the_output_coil_is_wanted_a_second_time() {
        let _turn = serial();
        const COIL: Item = Item { id: 93, count: 1 };
        let used_once = || World::empty().with_picked_up(41, COIL);

        let party = Party::new();
        party.looks(2 * LOOKS, || used_once().with_flag(224));
        party.looks(2 * LOOKS, || used_once().with_lying(42, COIL, 157).with_flag(786 + 157));
        assert_eq!(party.has(FIRST, 93), 0);

        party.looks(LOOKS, || used_once().with_picked_up(42, COIL));
        assert_eq!(party.has(FIRST, 93), 1);
    }

    #[test]
    fn the_keys_of_the_train_are_only_looked_for_on_it() {
        let _turn = serial();
        let taken = |room: i32| World::empty().in_room(room).with_picked_up(41, Item { id: 125, count: 1 });

        let party = Party::new();
        party.looks(2 * LOOKS, || taken(40));
        assert_eq!(party.has(FIRST, 125), 0);
        party.looks(LOOKS, || taken(0x11));
        assert_eq!(party.has(FIRST, 125), 1);
    }

    #[test]
    fn the_log_says_where_everything_is() {
        let mut found = [Whereabouts::NotHadYet; KEEPSAKES.len()];
        assert!(!describe(&found).contains("Hookshot"));

        found[0] = Whereabouts::Lost(HOOKSHOT);
        found[1] = Whereabouts::Carried;
        found[2] = Whereabouts::Carried;
        found[3] = Whereabouts::DoneWith;
        assert_eq!(
            describe(&found),
            "Carried: Hunting Gun, Shotgun. In the box: nothing. Out there: nothing. \
             Done with: Grenade Launcher. Nowhere: Hookshot"
        );
    }
}
