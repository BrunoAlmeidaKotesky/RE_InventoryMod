//! The six-slot window the game sees.
//!
//! The game reads and writes a `Bag` and has no idea anything else exists. The
//! window copies six slots out of the store into that bag before the game looks,
//! and copies whatever the game left there back afterwards.
//!
//! The window position is always even. The inventory is drawn and navigated as
//! rows of two, so an odd position would put the two halves of every row in
//! different rows, and would let a two-slot item straddle the window edge in a
//! way the game cannot draw.

use crate::game::inventory::{is_two_slot, Bag, Item, BAG_SIZE, SLOT_TWO_FILLER};
use crate::store::slots::Slots;

/// What the game stores in the equipped index when nothing is equipped.
const NOTHING_EQUIPPED: i32 = -1;

/// Rows in the window. Two slots each.
pub const ROWS: usize = BAG_SIZE / 2;

/// A visible row held on one store row while the other rows keep sliding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pin {
    visible_row: usize,
    store_row: usize,
}

pub struct Window {
    store: Slots,
    /// First store index the game can see. Always even.
    ///
    /// While a row is pinned, this counts through the store's rows with the
    /// pinned one left out, so the two free rows show consecutive rows of
    /// everything else; the bounds are unchanged either way.
    position: usize,
    /// Store index of the equipped item, if anything is equipped.
    ///
    /// The game keeps this as a slot number between 0 and 5, which only means
    /// anything relative to what the window is showing. Scrolling the contents
    /// underneath it without translating leaves the game holding a slot number
    /// that now points at a different item, or at nothing.
    equipped: Option<usize>,
    pin: Option<Pin>,
}

impl Window {
    pub fn new(capacity: usize) -> Window {
        Window {
            store: Slots::new(capacity),
            position: 0,
            equipped: None,
            pin: None,
        }
    }

    /// A window over the given items, at the given position.
    ///
    /// The capacity grows to fit the items rather than truncating them. The
    /// items come from a file recording what the player owned; a configuration
    /// that shrank since then is not a licence to delete things, and a larger
    /// window is the only answer that keeps everything.
    ///
    /// What it fits is the items, not the record's length. A record is the
    /// whole store, empties included, so measuring the length would make a
    /// smaller `Slots` setting do nothing for every save made before it:
    /// twelve slots with three herbs in them would come back as twelve
    /// forever. Trailing empties are dropped; anything occupied is kept, and
    /// so is the page the recorded position shows, because the six there are
    /// what the game's own bag holds right now.
    pub fn with_items(capacity: usize, items: &[Item], position: usize) -> Window {
        let occupied = items
            .iter()
            .rposition(|item| !item.is_empty())
            .map_or(0, |last| last + 1);

        let shown = if items.len() > BAG_SIZE {
            (position + BAG_SIZE).min(items.len())
        } else {
            0
        };

        let needed = occupied.max(shown).next_multiple_of(2);
        let mut window = Window::new(capacity.max(needed));

        for (index, item) in items.iter().enumerate().take(window.store.capacity()) {
            window.store.set(index, *item);
        }

        window.set_position(position);
        window
    }

    /// Store index of the equipped item.
    pub fn equipped(&self) -> Option<usize> {
        self.equipped
    }

    pub fn store(&self) -> &Slots {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Slots {
        &mut self.store
    }

    pub fn position(&self) -> usize {
        self.position
    }

    /// Highest position that still shows a full window.
    ///
    /// Scrolling past this would show empty space beyond the end of the store
    /// rather than more items.
    pub fn max_position(&self) -> usize {
        self.store.capacity().saturating_sub(BAG_SIZE)
    }

    /// Whether there is anything to scroll to at all.
    pub fn is_scrollable(&self) -> bool {
        self.store.capacity() > BAG_SIZE
    }

    /// Moves the window by `rows` rows of two, clamped to the store.
    ///
    /// Returns whether the position actually changed, which is what decides
    /// between playing the movement sound and the rejection sound.
    pub fn scroll_rows(&mut self, rows: i32) -> bool {
        let delta = rows.saturating_mul(2);
        let target = (self.position as i64) + i64::from(delta);
        let clamped = target.clamp(0, self.max_position() as i64) as usize;

        // Clamping cannot break the invariant as long as the bounds are even,
        // and they are: position starts at zero and max_position is capacity
        // minus six, both even.
        let changed = clamped != self.position;
        self.position = clamped;
        changed
    }

    /// Jumps so that `index` is visible, keeping the window even-aligned.
    pub fn reveal(&mut self, index: usize) {
        if self.pin.is_some() {
            if self.visible_slot(index).is_none() {
                if let Some(position) = self
                    .positions()
                    .find(|&position| self.visible_slot_at(position, index).is_some())
                {
                    self.position = position;
                }
            }
            return;
        }

        if index < self.position {
            self.position = index & !1;
            return;
        }

        if index >= self.position + BAG_SIZE {
            let first = index + 1 - BAG_SIZE;
            self.position = (first.next_multiple_of(2)).min(self.max_position());
        }
    }

    pub fn reset(&mut self) {
        self.position = 0;
    }

    /// Moves the window to `position`, clamped and forced even.
    ///
    /// Even alignment is not cosmetic. A two-slot item occupies an even index
    /// and the filler after it an odd one, so a window starting on an odd index
    /// shows the tail of an item without its head.
    pub fn set_position(&mut self, position: usize) -> bool {
        let target = (position & !1).min(self.max_position());
        let changed = target != self.position;
        self.position = target;
        changed
    }

    /// Every position the window can rest at, in order.
    pub fn positions(&self) -> impl Iterator<Item = usize> {
        (0..=self.max_position()).step_by(2)
    }

    /// Copies the visible slots into the bag the game reads.
    ///
    /// The personal item is left alone: it is a slot of its own, outside the
    /// array, and has nothing to do with the window.
    ///
    /// The equipped index is rewritten, because it is a slot number and the
    /// slots have just changed underneath it. When the equipped item is out of
    /// view the game is told nothing is equipped, which is the only honest
    /// answer available in six slots.
    pub fn write_into(&self, bag: &mut Bag) {
        for slot in 0..BAG_SIZE {
            bag.items[slot] = self
                .store_index(slot)
                .and_then(|index| self.store.get(index))
                .unwrap_or(Item::EMPTY);
        }

        bag.equipped_index = self
            .equipped
            .and_then(|index| self.visible_slot(index))
            .map_or(NOTHING_EQUIPPED, |slot| slot as i32);
    }

    /// Copies whatever the game left in the bag back into the store.
    pub fn read_from(&mut self, bag: &Bag) {
        for slot in 0..BAG_SIZE {
            if let Some(index) = self.store_index(slot) {
                self.store.set(index, bag.items[slot]);
            }
        }

        let slot = bag.equipped_index;

        if (0..BAG_SIZE as i32).contains(&slot) {
            self.equipped = self.store_index(slot as usize);
            return;
        }

        // The game says nothing is equipped. Believe it only when what we think
        // is equipped is in view: otherwise this is our own `write_into` being
        // read back, and clearing here would unequip the item for good.
        let equipped_is_visible = self
            .equipped
            .is_some_and(|index| self.visible_slot(index).is_some());

        if equipped_is_visible {
            self.equipped = None;
        }
    }

    /// First visible slot that is empty, if any.
    ///
    /// This is what a caller can safely be told to write into: the game can
    /// only address the six slots it has.
    pub fn first_visible_empty(&self) -> Option<usize> {
        (0..BAG_SIZE).find(|&slot| self.slot_is_empty_at(self.position, slot))
    }

    fn slot_is_empty_at(&self, position: usize, slot: usize) -> bool {
        self.store_index_at(position, slot)
            .and_then(|index| self.store.get(index))
            .is_none_or(|item| item.is_empty())
    }

    /// How many of the slots in view are empty.
    pub fn visible_empty_count(&self) -> usize {
        self.empty_in_view_at(self.position)
    }

    /// The position showing the most empty slots at once, and how many.
    ///
    /// The current position wins a tie, so the window does not jump when it
    /// already has the room; otherwise the earliest such position.
    ///
    /// This is the most room the game can ever be promised. The store may hold
    /// more empty slots in total, but the game writes into the six it can see,
    /// and its own code trusts what `count_empty` said to fit in them.
    pub fn roomiest_position(&self) -> (usize, usize) {
        let mut best = (self.position, self.visible_empty_count());

        for position in self.positions() {
            let count = self.empty_in_view_at(position);
            if count > best.1 {
                best = (position, count);
            }
        }

        best
    }

    fn empty_in_view_at(&self, position: usize) -> usize {
        (0..BAG_SIZE)
            .filter(|&slot| self.slot_is_empty_at(position, slot))
            .count()
    }

    /// Every occupied slot the game cannot see from where the window is.
    ///
    /// These are the items a reseed throws away: the game's bag holds the six
    /// in view and nothing else, so anything listed here exists only in the
    /// store.
    pub fn items_out_of_view(&self) -> Vec<Item> {
        self.store
            .as_slice()
            .iter()
            .enumerate()
            .filter(|(index, item)| !item.is_empty() && self.visible_slot(*index).is_none())
            .map(|(_, item)| *item)
            .collect()
    }

    /// Takes the equipped slot the game holds, as a slot of the current view.
    ///
    /// For a store just rebuilt from the side file: the file does not record
    /// what was equipped, the game's bag does, and it is a visible slot.
    pub fn adopt_equipped(&mut self, slot: i32) {
        self.equipped = usize::try_from(slot)
            .ok()
            .filter(|slot| *slot < BAG_SIZE)
            .and_then(|slot| self.store_index(slot));
    }

    /// Forgets what is equipped, for when the game is about to equip
    /// something else and must not be pulled back to the old weapon first.
    pub fn unequip(&mut self) {
        self.equipped = None;
    }

    /// Brings the equipped item back into view if the window left it.
    ///
    /// Returns whether the window moved. The game reads the equipped index
    /// off the six slots it can see, and an item outside them reads as
    /// nothing equipped: fine while the screen is up and the player is
    /// browsing, and a holstered weapon the moment it is not.
    pub fn keep_equipped_visible(&mut self) -> bool {
        let Some(index) = self.equipped else {
            return false;
        };

        if self.visible_slot(index).is_some() {
            return false;
        }

        self.reveal(index);
        true
    }

    /// Packs the store towards the front, keeping the equipped item equipped.
    ///
    /// The game's own `organize` does this to the six slots it can see after
    /// every change; nothing does it to the rest of the store, so a hole left
    /// on one page stays. Two holes on different pages are two free slots no
    /// window shows together, which refuses a two-slot item with room to
    /// spare. Packing is exactly what the game would have done to a six-slot
    /// bag.
    ///
    /// The equipped item is found again by identity afterwards. If the repair
    /// cannot fit everything — which a valid store of unchanged capacity never
    /// triggers — nothing is changed, rather than lose an item.
    pub fn compact(&mut self) {
        // Nothing holds a slot number across a pickup, and a held row would
        // point at whatever the packing moved there.
        self.pin = None;

        let before = self.store.clone();
        let equipped = self.equipped.and_then(|index| self.store.get(index));

        if !self.store.repair().is_empty() {
            self.store = before;
            return;
        }

        self.equipped = equipped.and_then(|item| {
            self.store
                .as_slice()
                .iter()
                .position(|candidate| *candidate == item)
        });
        self.position = self.position.min(self.max_position());
    }

    /// Puts `item` wherever the store has room for it, in view or not, and
    /// says whether it did.
    ///
    /// For something that arrives without the game having asked for a slot.
    /// Everything already there stays where it is, with one exception: a
    /// two-slot item needs a row to itself, and when the only free slots are
    /// in different rows, the item beside one of them moves into another.
    pub fn receive(&mut self, item: Item) -> bool {
        if !is_two_slot(item.id) {
            return self
                .store
                .first_empty()
                .is_some_and(|index| self.store.set(index, item));
        }

        self.free_row().is_some_and(|row| {
            self.store.set(row, item) && self.store.set(row + 1, Item::filler())
        })
    }

    /// The first slot of a row with nothing in it, made by moving one item if
    /// there is none and one move makes it.
    ///
    /// The item moved is never the equipped one, whose slot number the game
    /// holds, nor half of a pair.
    fn free_row(&mut self) -> Option<usize> {
        let free: Vec<usize> = (0..self.store.capacity())
            .filter(|&index| self.store.get(index).is_some_and(|item| item.is_empty()))
            .collect();

        if let Some(&row) = free.iter().find(|&&index| index.is_multiple_of(2) && free.contains(&(index + 1))) {
            return Some(row);
        }

        // Every free slot shares its row with something now.
        let beside = free.iter().map(|index| index ^ 1).find(|&index| {
            self.equipped != Some(index)
                && self
                    .store
                    .get(index)
                    .is_some_and(|item| !is_two_slot(item.id) && item.id != SLOT_TWO_FILLER)
        })?;
        let elsewhere = free.iter().copied().find(|&index| index != beside ^ 1)?;

        let moved = self.store.get(beside)?;
        self.store.set(elsewhere, moved);
        self.store.set(beside, Item::EMPTY);
        Some(beside & !1)
    }

    /// Empties one slot in view by moving what is in it to a free slot out of
    /// view, and says whether it could.
    ///
    /// Never the item in the visible slot `keep`, if there is one the game is
    /// about to reach for by its number, nor half of a pair, nor one with
    /// nothing left of it, which the game clears away only from the six. The
    /// last of the rest goes, to the first free slot of the other pages, so
    /// that what is seen changes the least.
    ///
    /// The equipped one only if it is all there is to move, next to two pairs
    /// say. It stays equipped, out of view, as when the list is scrolled away
    /// from it.
    pub fn free_a_slot_in_view(&mut self, keep: Option<usize>) -> bool {
        let to = (0..self.store.capacity()).find(|&index| {
            self.visible_slot(index).is_none() && self.store.get(index).is_some_and(|item| item.is_empty())
        });

        let mut singles = (0..BAG_SIZE)
            .rev()
            .filter(|&slot| Some(slot) != keep)
            .filter_map(|slot| self.store_index(slot))
            .filter(|&index| self.store.get(index).is_some_and(|item| item.width() == 1))
            .collect::<Vec<_>>();
        // Last of all, and the order of the rest as it was.
        singles.sort_by_key(|&index| self.equipped == Some(index));

        let (Some(to), Some(&from)) = (to, singles.first()) else {
            return false;
        };
        let Some(item) = self.store.get(from) else {
            return false;
        };

        if self.equipped == Some(from) {
            self.equipped = Some(to);
        }
        self.store.set(to, item) && self.store.set(from, Item::EMPTY)
    }

    /// The slots that what is in view takes up once the game has tidied it.
    pub fn slots_taken_in_view(&self) -> usize {
        (0..BAG_SIZE)
            .filter_map(|slot| self.store_index(slot))
            .filter_map(|index| self.store.get(index))
            .map(|item| item.width())
            .sum()
    }

    /// Moves the piles of an item ahead of the empty slots among the six in
    /// view, and says whether any moved.
    ///
    /// The game tops piles up by walking the six and pouring into the first
    /// slot that holds the item or holds nothing (`0x004DC070`). Its own bag
    /// is packed after every change, so there a pile always comes first. A
    /// page of the store can have an empty slot ahead of the pile, and that
    /// slot would take everything the pile had room for.
    ///
    /// Only an item that piles belongs here: those all take a single slot.
    pub fn piles_before_holes(&mut self, id: i32) -> bool {
        let mut moved = false;

        for slot in 0..BAG_SIZE {
            let Some(from) = self.store_index(slot) else {
                continue;
            };
            let Some(pile) = self.store.get(from).filter(|item| item.id == id && !item.is_empty()) else {
                continue;
            };
            let Some(to) = self
                .first_visible_empty()
                .filter(|&hole| hole < slot)
                .and_then(|hole| self.store_index(hole))
            else {
                continue;
            };

            self.store.set(to, pile);
            self.store.set(from, Item::EMPTY);
            // Molotov cocktails pile up and can be in hand.
            if self.equipped == Some(from) {
                self.equipped = Some(to);
            }
            moved = true;
        }

        moved
    }

    /// Store index currently shown in visible slot `slot`.
    pub fn store_index(&self, slot: usize) -> Option<usize> {
        self.store_index_at(self.position, slot)
    }

    /// Visible slot showing store index `index`, if it is in view.
    pub fn visible_slot(&self, index: usize) -> Option<usize> {
        self.visible_slot_at(self.position, index)
    }

    /// Store index that visible slot `slot` would show at `position`.
    ///
    /// Without a pin the window is six consecutive slots. With one, the pinned
    /// visible row always shows the pinned store row, and the other two show
    /// consecutive rows of the store with the pinned row left out, counted
    /// from `position`.
    fn store_index_at(&self, position: usize, slot: usize) -> Option<usize> {
        if slot >= BAG_SIZE {
            return None;
        }

        let (row, column) = (slot / 2, slot % 2);

        let Some(pin) = self.pin else {
            return Some(position + slot);
        };

        if row == pin.visible_row {
            return Some(pin.store_row * 2 + column);
        }

        let order = if row < pin.visible_row { row } else { row - 1 };
        let sequence_row = position / 2 + order;
        let store_row = if sequence_row < pin.store_row {
            sequence_row
        } else {
            sequence_row + 1
        };

        Some(store_row * 2 + column)
    }

    /// Visible slot that store index `index` would take at `position`.
    fn visible_slot_at(&self, position: usize, index: usize) -> Option<usize> {
        let Some(pin) = self.pin else {
            return index
                .checked_sub(position)
                .filter(|offset| *offset < BAG_SIZE);
        };

        let (row, column) = (index / 2, index % 2);

        if row == pin.store_row {
            return Some(pin.visible_row * 2 + column);
        }

        let sequence_row = if row < pin.store_row { row } else { row - 1 };
        let order = sequence_row.checked_sub(position / 2)?;
        if order >= ROWS - 1 {
            return None;
        }

        let visible_row = if order < pin.visible_row { order } else { order + 1 };
        Some(visible_row * 2 + column)
    }

    /// Holds visible row `visible_row` on the store row it shows now, while
    /// the other rows keep scrolling over the rest of the store.
    ///
    /// For the inventory's two-item actions. Confirming the first item saves
    /// its visible slot in the menu, and the action later reads both slots
    /// from the six the game can see. Scrolling to reach a second item
    /// anywhere else in the store would slide a different item under the
    /// saved slot — unless that slot's row stays where it is. So it does.
    ///
    /// The first unpinned row keeps showing what it shows now, so nothing
    /// visibly jumps at the moment of pinning.
    pub fn pin_row(&mut self, visible_row: usize) {
        if visible_row >= ROWS || self.pin.is_some() {
            return;
        }

        let store_row = self.position / 2 + visible_row;
        let first_other = usize::from(visible_row == 0);
        let shown = self.position / 2 + first_other;
        let sequence_row = if shown < store_row { shown } else { shown - 1 };

        self.pin = Some(Pin {
            visible_row,
            store_row,
        });
        self.position = (sequence_row * 2).min(self.max_position());
    }

    /// The store index each visible row starts at: all there is to say about
    /// which part of the store the six slots are showing.
    pub fn rows_shown(&self) -> [Option<usize>; ROWS] {
        std::array::from_fn(|row| self.store_index(row * 2))
    }

    pub fn is_pinned(&self) -> bool {
        self.pin.is_some()
    }

    /// Releases the held row.
    ///
    /// `keep` names a visible slot whose item should stay where it is on
    /// screen, if the plain window can show it there; otherwise the item is
    /// merely kept in view. The answer is the slot it is in now.
    pub fn unpin(&mut self, keep: Option<usize>) -> Option<usize> {
        if self.pin.is_none() {
            return keep;
        }

        let kept = keep.and_then(|slot| self.store_index(slot).map(|index| (slot, index)));
        self.pin = None;

        match kept {
            Some((slot, index)) => {
                let same_place = index
                    .checked_sub(slot)
                    .filter(|position| position.is_multiple_of(2) && *position <= self.max_position());

                match same_place {
                    Some(position) => self.position = position,
                    None => self.reveal(index),
                }
            }
            None => self.position = self.position.min(self.max_position()),
        }

        kept.and_then(|(_, index)| self.visible_slot(index))
    }

    /// Repairs the store, then moves the window back into range.
    ///
    /// Repair can shorten the used part of the store, which can leave the
    /// window pointing past everything.
    pub fn repair(&mut self) -> Vec<Item> {
        let overflow = self.store.repair();
        self.position = self.position.min(self.max_position());
        overflow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOTGUN: i32 = 6;
    const HERB: i32 = 30;

    fn item(id: i32) -> Item {
        Item { id, count: 1 }
    }

    fn empty_bag() -> Bag {
        Bag {
            unknown00: 0,
            items: [Item::EMPTY; BAG_SIZE],
            personal_item: Item::EMPTY,
            equipped_index: -1,
        }
    }

    fn filled_window(capacity: usize) -> Window {
        let mut window = Window::new(capacity);
        for i in 0..capacity {
            window.store_mut().set(i, item(HERB + i as i32));
        }
        window
    }

    #[test]
    fn items_out_of_view_are_the_ones_only_the_store_holds() {
        let mut window = Window::new(12);
        for (index, id) in [(0, HERB), (5, HERB + 1), (6, HERB + 2), (11, HERB + 3)] {
            window.store_mut().set(index, item(id));
        }

        let ids = |window: &Window| -> Vec<i32> {
            window.items_out_of_view().iter().map(|item| item.id).collect()
        };

        assert_eq!(ids(&window), [HERB + 2, HERB + 3]);

        window.set_position(6);
        assert_eq!(ids(&window), [HERB, HERB + 1]);
    }

    /// Holding a row leaves what is on screen as it is, and scrolling around
    /// it does not: that is what tells a panel that has to be drawn again.
    #[test]
    fn the_rows_shown_change_with_a_scroll_and_not_with_a_hold() {
        for position in [0, 2, 6] {
            for row in 0..ROWS {
                let mut window = filled_window(12);
                window.set_position(position);
                let before = window.rows_shown();
                assert_eq!(before, [0, 2, 4].map(|slot| Some(position + slot)));

                window.pin_row(row);
                assert_eq!(window.rows_shown(), before, "row {row} held at {position}");

                assert!(window.scroll_rows(if position == 6 { -1 } else { 1 }));
                assert_ne!(window.rows_shown(), before, "scrolled with row {row} held at {position}");

                window.unpin(Some(row * 2));
                assert_eq!(window.rows_shown(), before, "row {row} let go at {position}");
            }
        }
    }

    /// The position alone does not say it: let go with nothing to keep in
    /// place, the window stays where it was scrolled to and one row changes.
    #[test]
    fn letting_a_row_go_can_change_what_is_shown_without_moving_the_window() {
        let mut window = filled_window(12);
        window.pin_row(1);
        window.scroll_rows(2);
        assert_eq!(window.rows_shown(), [6, 2, 8].map(Some));

        let position = window.position();
        window.unpin(None);
        assert_eq!(window.position(), position);
        assert_eq!(window.rows_shown(), [4, 6, 8].map(Some));
    }

    /// A record is the whole store, empties included. Measuring its length
    /// would make a smaller setting do nothing for every earlier save.
    #[test]
    fn a_restored_record_shrinks_to_the_configured_size_when_its_items_fit() {
        let mut record = vec![Item::EMPTY; 12];
        record[0] = item(HERB);
        record[3] = item(HERB + 1);

        let window = Window::with_items(8, &record, 0);

        assert_eq!(window.store().capacity(), 8);
        assert_eq!(window.store().get(0), Some(item(HERB)));
        assert_eq!(window.store().get(3), Some(item(HERB + 1)));
    }

    #[test]
    fn a_restored_record_keeps_every_occupied_slot_and_its_recorded_page() {
        let mut record = vec![Item::EMPTY; 12];
        record[10] = item(HERB);

        let occupied = Window::with_items(8, &record, 0);
        assert_eq!(occupied.store().capacity(), 12);
        assert_eq!(occupied.store().get(10), Some(item(HERB)));

        // Nothing past slot 8, but the game's bag holds the six at 6..12.
        let empty = vec![Item::EMPTY; 12];
        let paged = Window::with_items(8, &empty, 6);
        assert_eq!(paged.store().capacity(), 12);
        assert_eq!(paged.position(), 6);

        // A larger setting than the record simply grows.
        let grown = Window::with_items(12, &record[..8], 0);
        assert_eq!(grown.store().capacity(), 12);
    }

    #[test]
    fn piles_go_ahead_of_the_empty_slots_in_view() {
        const PILE: i32 = 32;
        const HALF: i32 = SLOT_TWO_FILLER;

        for (before, after) in [
            // One pile, two empty slots ahead of it.
            ([1, 0, 0, PILE, 3, 0], [1, PILE, 0, 0, 3, 0]),
            // Past a pair, which stays where it is.
            ([0, 1, SHOTGUN, HALF, PILE, PILE], [PILE, 1, SHOTGUN, HALF, PILE, 0]),
            // The slot the first one leaves is the next one's.
            ([0, PILE, PILE, 1, PILE, 2], [PILE, PILE, PILE, 1, 0, 2]),
            // The first is already ahead and the second is not.
            ([PILE, 0, PILE, 1, 2, 3], [PILE, PILE, 0, 1, 2, 3]),
        ] {
            let mut window = window_of(&before);
            assert!(window.piles_before_holes(PILE), "{before:?}");
            assert_eq!(ids(&window), after, "{before:?}");
            assert!(!window.piles_before_holes(PILE), "{before:?} a second time");
        }
    }

    #[test]
    fn piles_ahead_of_every_empty_slot_stay_where_they_are() {
        for ids_before in [[1, 32, 0, 0, 0, 0], [1, 2, 3, 4, 5, 32], [1, 0, 2, 0, 3, 0], [0; 6]] {
            let mut window = window_of(&ids_before);
            assert!(!window.piles_before_holes(32));
            assert_eq!(ids(&window), ids_before);
        }
    }

    /// What is out of view is none of the merge's business: neither an empty
    /// slot there is used, nor a pile there moved.
    #[test]
    fn only_the_six_in_view_change_places() {
        let before = [0, 32, 1, 2, 0, 32, 3, 4, 5, 6, 0, 32];
        let mut window = window_of(&before);
        window.set_position(4);

        assert!(window.piles_before_holes(32));
        assert_eq!(ids(&window), [0, 32, 1, 2, 32, 0, 3, 4, 5, 6, 0, 32]);
    }

    /// The pile keeps its count, and stays in hand if it was: Molotov
    /// cocktails are a pile and a weapon.
    #[test]
    fn a_pile_in_hand_stays_in_hand_when_it_moves_up() {
        const MOLOTOV: i32 = 14;
        let mut window = window_of(&[1, 0, 2, 3, 0, 0]);
        window.store_mut().set(4, Item { id: MOLOTOV, count: 7 });
        window.adopt_equipped(4);

        assert!(window.piles_before_holes(MOLOTOV));
        assert_eq!(window.store().get(1), Some(Item { id: MOLOTOV, count: 7 }));
        assert_eq!(window.equipped(), Some(1));

        // Something else in hand is not touched by it.
        let mut window = window_of(&[1, 0, 2, MOLOTOV, 0, 0]);
        window.adopt_equipped(2);
        assert!(window.piles_before_holes(MOLOTOV));
        assert_eq!(window.equipped(), Some(2));
    }

    #[test]
    fn a_store_the_size_of_the_bag_cannot_scroll() {
        let mut window = Window::new(BAG_SIZE);

        assert!(!window.is_scrollable());
        assert_eq!(window.max_position(), 0);
        assert!(!window.scroll_rows(1));
    }

    #[test]
    fn scrolling_moves_by_rows_of_two() {
        let mut window = filled_window(12);

        assert!(window.scroll_rows(1));
        assert_eq!(window.position(), 2);

        assert!(window.scroll_rows(2));
        assert_eq!(window.position(), 6);

        assert!(window.scroll_rows(-1));
        assert_eq!(window.position(), 4);
    }

    #[test]
    fn scrolling_clamps_at_both_ends_and_reports_no_movement() {
        let mut window = filled_window(10);

        assert!(!window.scroll_rows(-1));
        assert_eq!(window.position(), 0);

        assert!(window.scroll_rows(99));
        assert_eq!(window.position(), window.max_position());
        assert_eq!(window.position(), 4);

        assert!(!window.scroll_rows(1));
    }

    #[test]
    fn the_position_stays_even_however_it_is_reached() {
        let mut window = filled_window(16);

        for rows in [3, -1, 7, -2, 100, -100] {
            window.scroll_rows(rows);
            assert!(
                window.position().is_multiple_of(2),
                "position {} is odd after scrolling {rows}",
                window.position()
            );
        }
    }

    #[test]
    fn revealing_an_index_already_in_view_does_not_move() {
        let mut window = filled_window(12);
        window.scroll_rows(2);
        let before = window.position();

        window.reveal(before + 3);
        assert_eq!(window.position(), before);
    }

    #[test]
    fn revealing_scrolls_the_shortest_way_and_stays_even() {
        let mut window = filled_window(16);

        window.reveal(11);
        assert!(window.position().is_multiple_of(2));
        assert!(window.visible_slot(11).is_some());

        window.reveal(1);
        assert_eq!(window.position(), 0);
        assert!(window.visible_slot(1).is_some());
    }

    #[test]
    fn the_bag_shows_the_slots_under_the_window() {
        let mut window = filled_window(12);
        let mut bag = empty_bag();

        window.scroll_rows(2);
        window.write_into(&mut bag);

        for slot in 0..BAG_SIZE {
            let expected = window.store().get(window.position() + slot).unwrap();
            assert_eq!(bag.items[slot], expected);
        }
    }

    #[test]
    fn writing_the_bag_back_only_touches_the_visible_slots() {
        let mut window = filled_window(12);
        window.scroll_rows(1);

        let outside_before = window.store().get(0).unwrap();

        let mut bag = empty_bag();
        window.write_into(&mut bag);
        bag.items[0] = item(SHOTGUN);
        window.read_from(&bag);

        assert_eq!(window.store().get(2).unwrap(), item(SHOTGUN));
        assert_eq!(window.store().get(0).unwrap(), outside_before);
    }

    #[test]
    fn the_personal_item_is_left_alone() {
        let window = filled_window(12);
        let mut bag = empty_bag();
        bag.personal_item = item(SHOTGUN);

        window.write_into(&mut bag);

        assert_eq!(bag.personal_item, item(SHOTGUN));
    }

    #[test]
    fn the_equipped_item_follows_the_window() {
        let mut window = filled_window(12);
        let mut bag = empty_bag();

        // The game equips what is in visible slot 2, which is store index 2.
        bag.equipped_index = 2;
        window.read_from(&bag);
        assert_eq!(window.equipped(), Some(2));

        // Scrolling one row leaves it in view, one slot earlier.
        window.scroll_rows(1);
        window.write_into(&mut bag);
        assert_eq!(bag.equipped_index, 0);

        // Scrolling past it reports nothing equipped, without forgetting it.
        window.scroll_rows(1);
        window.write_into(&mut bag);
        assert_eq!(bag.equipped_index, -1);
        assert_eq!(window.equipped(), Some(2));

        // Coming back brings it into view again.
        window.scroll_rows(-2);
        window.write_into(&mut bag);
        assert_eq!(bag.equipped_index, 2);
    }

    #[test]
    fn an_out_of_view_equipped_item_survives_a_read_back() {
        let mut window = filled_window(12);
        let mut bag = empty_bag();

        bag.equipped_index = 0;
        window.read_from(&bag);
        window.scroll_rows(2);
        window.write_into(&mut bag);

        // This is our own -1 coming back, not the game unequipping.
        window.read_from(&bag);
        assert_eq!(window.equipped(), Some(0));
    }

    #[test]
    fn the_game_unequipping_in_view_is_believed() {
        let mut window = filled_window(12);
        let mut bag = empty_bag();

        bag.equipped_index = 1;
        window.read_from(&bag);
        assert_eq!(window.equipped(), Some(1));

        bag.equipped_index = -1;
        window.read_from(&bag);
        assert_eq!(window.equipped(), None);
    }

    #[test]
    fn repair_pulls_the_window_back_into_range() {
        let mut window = Window::new(12);
        window.store_mut().set(10, item(HERB));
        window.scroll_rows(3);
        assert_eq!(window.position(), 6);

        window.repair();

        assert!(window.position() <= window.max_position());
        assert!(window.store().is_valid());
    }

    #[test]
    fn a_free_slot_in_view_is_reported_by_its_visible_position() {
        let mut window = Window::new(12);
        window.store_mut().set(0, item(HERB));
        window.store_mut().set(1, item(HERB));

        assert_eq!(window.first_visible_empty(), Some(2));
    }

    #[test]
    fn a_full_window_reports_nothing_visible_even_with_room_behind_it() {
        let mut window = Window::new(12);
        for i in 0..BAG_SIZE {
            window.store_mut().set(i, item(HERB));
        }

        assert_eq!(window.first_visible_empty(), None);
        assert_eq!(window.store().first_empty(), Some(BAG_SIZE));
    }

    /// The index these lookups produce is used by the game as a write target,
    /// so it has to name one of the six slots the bag actually has. Anything
    /// larger would write past the array and over the personal item.
    #[test]
    fn revealing_a_slot_behind_the_window_yields_a_writable_index() {
        let mut window = Window::new(12);
        for i in 0..BAG_SIZE {
            window.store_mut().set(i, item(HERB));
        }

        let index = window.store().first_empty().unwrap();
        window.reveal(index);

        let slot = window.visible_slot(index).expect("revealed but not visible");
        assert!(slot < BAG_SIZE, "slot {slot} is outside the bag");
        assert_eq!(window.store_index(slot), Some(index));
    }

    #[test]
    fn every_store_index_becomes_writable_once_revealed() {
        let capacity = 16;
        let mut window = Window::new(capacity);

        for index in 0..capacity {
            window.reveal(index);
            let slot = window
                .visible_slot(index)
                .unwrap_or_else(|| panic!("index {index} not visible after reveal"));
            assert!(slot < BAG_SIZE, "index {index} mapped to slot {slot}");
        }
    }

    #[test]
    fn slot_and_index_translate_both_ways() {
        let mut window = filled_window(12);
        window.scroll_rows(2);

        assert_eq!(window.store_index(0), Some(4));
        assert_eq!(window.store_index(5), Some(9));
        assert_eq!(window.store_index(BAG_SIZE), None);

        assert_eq!(window.visible_slot(4), Some(0));
        assert_eq!(window.visible_slot(9), Some(5));
        assert_eq!(window.visible_slot(3), None);
        assert_eq!(window.visible_slot(10), None);
    }

    /// Nine items in twelve slots, window on slots 4..10: one empty in view,
    /// three in the store. The state that once took the game down.
    fn nine_of_twelve() -> Window {
        let mut window = Window::new(12);
        for i in 0..9 {
            window.store_mut().set(i, item(HERB));
        }
        window.set_position(4);
        window
    }

    #[test]
    fn the_roomiest_position_is_where_the_empties_are() {
        let window = nine_of_twelve();

        assert_eq!(window.visible_empty_count(), 1);
        assert_eq!(window.roomiest_position(), (6, 3));
    }

    #[test]
    fn the_current_position_keeps_a_tie() {
        let mut window = Window::new(12);
        window.set_position(4);
        assert_eq!(window.roomiest_position(), (4, BAG_SIZE));

        let full = filled_window(12);
        assert_eq!(full.roomiest_position(), (0, 0));
    }

    #[test]
    fn compacting_closes_holes_and_keeps_the_equipped_item() {
        let mut window = Window::new(12);
        for i in [0, 1, 2, 3, 4, 6, 7, 8, 9, 10] {
            window.store_mut().set(i, item(HERB + i as i32));
        }
        window.set_position(6);

        let mut bag = empty_bag();
        window.write_into(&mut bag);
        bag.equipped_index = 2; // store index 8
        window.read_from(&bag);
        assert_eq!(window.equipped(), Some(8));

        window.compact();

        assert_eq!(window.store().count_empty(), 2);
        assert!(window.store().get(10).unwrap().is_empty());
        assert!(window.store().get(11).unwrap().is_empty());
        assert_eq!(window.equipped(), Some(7));
        assert_eq!(window.store().get(7).unwrap(), item(HERB + 8));
    }

    /// Twelve slots holding their own index as id, so a slot's origin is
    /// readable from its id.
    fn numbered(capacity: usize) -> Window {
        let mut window = Window::new(capacity);
        for i in 0..capacity {
            window.store_mut().set(i, item(i as i32));
        }
        window
    }

    fn shown(window: &Window) -> Vec<i32> {
        let mut bag = empty_bag();
        window.write_into(&mut bag);
        bag.items.iter().map(|item| item.id).collect()
    }

    #[test]
    fn pinning_keeps_the_row_while_the_rest_scrolls() {
        let mut window = numbered(12);
        window.pin_row(1);

        // Nothing jumps at the moment of pinning.
        assert_eq!(shown(&window), vec![0, 1, 2, 3, 4, 5]);

        assert!(window.scroll_rows(1));
        assert_eq!(shown(&window), vec![4, 5, 2, 3, 6, 7]);

        assert!(window.scroll_rows(99));
        assert_eq!(shown(&window), vec![8, 9, 2, 3, 10, 11]);
        assert_eq!(window.position(), window.max_position());

        // Both directions of the mapping agree everywhere.
        for slot in 0..BAG_SIZE {
            let index = window.store_index(slot).unwrap();
            assert_eq!(window.visible_slot(index), Some(slot));
        }
        assert_eq!(window.visible_slot(2), Some(2));
        assert_eq!(window.visible_slot(0), None);
    }

    #[test]
    fn a_pinned_window_reads_back_into_the_right_slots() {
        let mut window = numbered(12);
        window.pin_row(0);
        window.scroll_rows(2);
        assert_eq!(shown(&window), vec![0, 1, 6, 7, 8, 9]);

        let mut bag = empty_bag();
        window.write_into(&mut bag);
        bag.items[1] = item(SHOTGUN);
        bag.items[5] = item(HERB);
        window.read_from(&bag);

        assert_eq!(window.store().get(1).unwrap(), item(SHOTGUN));
        assert_eq!(window.store().get(9).unwrap(), item(HERB));
        assert_eq!(window.store().get(3).unwrap(), item(3));
    }

    #[test]
    fn unpinning_keeps_the_kept_slot_where_it_is() {
        let mut window = numbered(12);
        window.pin_row(1);
        window.scroll_rows(99);
        assert_eq!(shown(&window), vec![8, 9, 2, 3, 10, 11]);

        // Slot 4 shows store index 10; the plain window at position 6 too.
        assert_eq!(window.unpin(Some(4)), Some(4));
        assert!(!window.is_pinned());
        assert_eq!(window.position(), 6);
        assert_eq!(shown(&window), vec![6, 7, 8, 9, 10, 11]);

        let mut again = numbered(12);
        again.pin_row(2);
        again.scroll_rows(99);
        // Slot 4 is the pinned row: store index 4 cannot sit at slot 4 with an
        // even position past zero, so it is merely kept in view.
        assert_eq!(again.unpin(Some(4)), again.visible_slot(4));
        assert!(again.visible_slot(4).is_some());

        // Slot 0 shows store index 8, too near the end to be first in a plain
        // window: it is a row down, and that is the answer.
        let mut last = numbered(12);
        last.pin_row(1);
        last.scroll_rows(99);
        assert_eq!(last.unpin(Some(0)), Some(2));
        assert_eq!(shown(&last)[2], 8);

        // With no row held nothing moves.
        assert_eq!(last.unpin(Some(5)), Some(5));
        assert_eq!(last.unpin(None), None);
    }

    #[test]
    fn pinning_covers_every_row_of_a_six_slot_store() {
        let mut window = numbered(6);
        window.pin_row(2);
        assert_eq!(shown(&window), vec![0, 1, 2, 3, 4, 5]);
        assert!(!window.scroll_rows(1));
    }

    #[test]
    fn pinned_empties_and_reveal_use_the_same_mapping() {
        let mut window = numbered(12);
        // Id zero is the empty item; give slot 0 a real one.
        window.store_mut().set(0, item(HERB));
        window.store_mut().set(11, Item::EMPTY);
        window.pin_row(0);

        assert_eq!(window.first_visible_empty(), None);
        window.reveal(11);
        assert_eq!(window.visible_slot(11), Some(5));
        assert_eq!(window.first_visible_empty(), Some(5));
    }

    #[test]
    fn the_equipped_item_is_brought_back_into_view() {
        let mut window = filled_window(12);
        let mut bag = empty_bag();
        bag.equipped_index = 1;
        window.read_from(&bag);

        window.scroll_rows(3);
        assert_eq!(window.visible_slot(1), None);

        assert!(window.keep_equipped_visible());
        assert!(window.visible_slot(1).is_some());
        assert!(!window.keep_equipped_visible());
    }

    /// What a window holds, one id for each slot.
    fn ids(window: &Window) -> Vec<i32> {
        window.store().as_slice().iter().map(|item| item.id).collect()
    }

    fn window_of(ids: &[i32]) -> Window {
        let mut window = Window::new(ids.len());
        for (index, &id) in ids.iter().enumerate() {
            window.store_mut().set(index, if id == 0 { Item::EMPTY } else { item(id) });
        }
        window
    }

    #[test]
    fn a_pair_is_received_in_a_free_row_and_nothing_else_moves() {
        let mut window = window_of(&[31, 0, 32, 33, 34, 35, 0, 0]);

        assert!(window.receive(Item { id: SHOTGUN, count: 7 }));
        assert_eq!(ids(&window), [31, 0, 32, 33, 34, 35, SHOTGUN, SLOT_TWO_FILLER]);
        assert_eq!(window.store().get(6), Some(Item { id: SHOTGUN, count: 7 }));
        assert_eq!(window.store().get(7), Some(Item::filler()));
        assert_eq!(window.position(), 0);
        assert!(window.receive(item(HERB)));
        assert_eq!(ids(&window)[1], HERB);
        assert!(!window.receive(item(HERB)));
    }

    /// Two free slots in two rows are room for a pair once one item moves.
    #[test]
    fn a_pair_is_received_when_the_free_slots_are_apart() {
        let mut window = window_of(&[SHOTGUN, SLOT_TWO_FILLER, 31, 0, 32, 33, 0, 34]);

        assert!(window.receive(item(104)));
        assert_eq!(ids(&window), [SHOTGUN, SLOT_TWO_FILLER, 104, SLOT_TWO_FILLER, 32, 33, 31, 34]);
        assert!(window.store().is_aligned() && !window.store().is_broken());
    }

    /// The game holds the equipped weapon by its slot number.
    #[test]
    fn the_equipped_item_is_never_the_one_that_moves() {
        let mut window = window_of(&[31, 0, 32, 33, 0, 34]);
        window.adopt_equipped(0);

        assert!(window.receive(item(104)));
        assert_eq!(ids(&window), [31, 34, 32, 33, 104, SLOT_TWO_FILLER]);
        assert_eq!(window.equipped(), Some(0));
    }

    /// The game leaves a pair on an odd slot now and then, with a free slot
    /// on each side of it.
    #[test]
    fn half_of_a_pair_is_never_the_one_that_moves() {
        let mut window = window_of(&[0, SHOTGUN, SLOT_TWO_FILLER, 0, 31, 0]);

        assert!(window.receive(item(104)));
        assert_eq!(ids(&window), [31, SHOTGUN, SLOT_TWO_FILLER, 0, 104, SLOT_TWO_FILLER]);
    }

    /// With no slot to keep, the last single item with something left of it
    /// goes; the used up one stays, for the game to clear away.
    #[test]
    fn a_slot_in_view_is_freed_by_its_last_single_item() {
        let mut window = window_of(&[31, 32, SHOTGUN, SLOT_TWO_FILLER, 33, 34, 35, 0]);
        window.store_mut().set(5, Item { id: 34, count: 0 });
        assert_eq!(window.slots_taken_in_view(), 5);

        assert!(window.free_a_slot_in_view(None));
        assert_eq!(ids(&window), [31, 32, SHOTGUN, SLOT_TWO_FILLER, 0, 34, 35, 33]);
        assert_eq!(window.slots_taken_in_view(), 4);

        // No free slot out of view any more.
        assert!(!window.free_a_slot_in_view(None));
        assert_eq!(ids(&window), [31, 32, SHOTGUN, SLOT_TWO_FILLER, 0, 34, 35, 33]);

        // What the game reaches for stays.
        let mut window = window_of(&[31, 32, 33, 34, 35, 36, 0, 0]);
        assert!(window.free_a_slot_in_view(Some(5)));
        assert_eq!(ids(&window), [31, 32, 33, 34, 0, 36, 35, 0]);
    }

    /// The weapon in hand goes when there is nothing else, and is still the
    /// weapon in hand where it is now.
    #[test]
    fn the_equipped_item_goes_only_when_it_is_all_there_is() {
        const HANDGUN: i32 = 3;

        let mut window = window_of(&[31, 32, 33, 34, 35, HANDGUN, 0, 0]);
        window.adopt_equipped(5);
        assert!(window.free_a_slot_in_view(None));
        assert_eq!(ids(&window), [31, 32, 33, 34, 0, HANDGUN, 35, 0]);
        assert_eq!(window.equipped(), Some(5));

        let pairs = [SHOTGUN, SLOT_TWO_FILLER, 104, SLOT_TWO_FILLER, 31, HANDGUN, 0, 0];
        let mut window = window_of(&pairs);
        window.adopt_equipped(5);
        assert!(window.free_a_slot_in_view(Some(4)));
        assert_eq!(ids(&window), [SHOTGUN, SLOT_TWO_FILLER, 104, SLOT_TWO_FILLER, 31, 0, HANDGUN, 0]);
        assert_eq!(window.equipped(), Some(6));

        // Nor then if it is what the game reaches for.
        let mut window = window_of(&[SHOTGUN, SLOT_TWO_FILLER, 104, SLOT_TWO_FILLER, 0, HANDGUN, 0, 0]);
        window.adopt_equipped(5);
        assert!(!window.free_a_slot_in_view(Some(5)));
        assert_eq!(window.equipped(), Some(5));
    }

    #[test]
    fn a_pair_is_refused_without_two_free_slots() {
        for full in [vec![31, 32, 33, 34, 35, 36], vec![31, 32, 33, 0, 35, 36]] {
            let mut window = window_of(&full);
            assert!(!window.receive(item(SHOTGUN)));
            assert_eq!(ids(&window), full);
        }
    }

    /// Whatever the layout, a pair gets in exactly when two slots are free,
    /// and nothing that was there is gone afterwards.
    #[test]
    fn a_pair_fits_whenever_two_slots_are_free() {
        for layout in 0..3usize.pow(4) {
            // Four rows, each empty on the right, empty on both, or full.
            let mut before = Vec::new();
            let mut rest = layout;
            for row in 0..4 {
                let (left, right) = [(30 + row, 0), (0, 0), (30 + row, 40 + row)][rest % 3];
                before.extend([left, right]);
                rest /= 3;
            }

            let mut window = window_of(&before);
            let room = before.iter().filter(|&&id| id == 0).count() >= 2;
            assert_eq!(window.receive(item(SHOTGUN)), room, "{before:?}");

            let after = ids(&window);
            assert!(!window.store().is_broken() && window.store().is_aligned(), "{after:?}");
            for id in before.iter().filter(|&&id| id != 0) {
                assert_eq!(after.iter().filter(|&other| other == id).count(), 1, "{before:?} {after:?}");
            }
        }
    }
}
