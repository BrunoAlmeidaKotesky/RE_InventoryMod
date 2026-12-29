//! Fitting a slot's record to the save it sits beside.
//!
//! The record is a character's whole inventory; the save has six slots of it.
//! Since the mod began handing the game the same six the record describes
//! (`registry::snapshot`), those six are in the record exactly, and finding
//! them is all there is to do.
//!
//! Versions up to 1.5.0 could write the two a step apart: the game saved the
//! six as they were the last time it had asked for them, and the record held
//! them as they had become since, a round fewer or tidied up. Those saves are
//! out there. The old answer to six that were not found was to throw the
//! record away, which cost the player every item outside the window. Here the
//! two are put together instead, and nothing either of them holds is lost.

use crate::game::inventory::{is_two_slot, Item, BAG_SIZE, SLOT_TWO_FILLER};
use crate::store::registry::matching_position;

/// What a record turned out to be to the save being loaded.
#[derive(Debug, PartialEq)]
pub enum Fit {
    /// The saved six are in it, starting at this slot.
    Exact(usize),
    /// Most of them are. This is the record with the saved six put in at
    /// `position`, and everything else either of the two holds around them.
    Mended { items: Vec<Item>, position: usize },
    /// Too little in common: it was written for some other save.
    Foreign,
}

/// Fits a record, whose window stood at `recorded`, to the six a save holds.
pub fn fit(record: &[Item], recorded: usize, saved: &[Item; BAG_SIZE]) -> Fit {
    if let Some(position) = matching_position(record, recorded, saved) {
        return Fit::Exact(position);
    }

    // Whole pages, so the six put in below cannot stick out past the end.
    let mut items = record.to_vec();
    items.resize(items.len().max(BAG_SIZE).next_multiple_of(2), Item::EMPTY);

    let in_save = heads(saved);
    let last = items.len() - BAG_SIZE;
    let recorded = (recorded & !1).min(last);

    let mut best = (recorded, 0);
    for position in std::iter::once(recorded).chain((0..=last).step_by(2)) {
        let common = in_common(&heads(&items[position..position + BAG_SIZE]), &in_save);
        if common > best.1 {
            best = (position, common);
        }
    }

    let (position, common) = best;
    let page = position..position + BAG_SIZE;
    let on_page = heads(&items[page.clone()]);

    // Half of the fuller of the two. The step the old versions were apart by
    // moves things around within the six and changes one or two of them.
    if common == 0 || common * 2 < on_page.len().max(in_save.len()) {
        return Fit::Foreign;
    }

    // What the record has on this page and the save does not, and the reverse.
    let only_in_record = without(&on_page, &in_save);
    let only_in_save = without(&in_save, &on_page);

    items[page.clone()].copy_from_slice(saved);

    // Something the save has here may sit on another page of the record,
    // moved there in between. It is one thing, not two.
    for item in only_in_save {
        take_out(&mut items, &page, item);
    }

    for item in only_in_record {
        put_in(&mut items, &page, item);
    }

    Fit::Mended { items, position }
}

/// The things in a stretch of slots: everything but empties and fillers.
fn heads(slots: &[Item]) -> Vec<Item> {
    slots
        .iter()
        .copied()
        .filter(|item| !item.is_empty() && item.id != SLOT_TWO_FILLER)
        .collect()
}

/// How many things of `a` are also in `b`, going by id. Counts are left out:
/// a pile that lost a round in between is still that pile.
fn in_common(a: &[Item], b: &[Item]) -> usize {
    a.len() - without(a, b).len()
}

/// What is left of `a` once each thing in `b` has cancelled one like it.
fn without(a: &[Item], b: &[Item]) -> Vec<Item> {
    let mut left = a.to_vec();
    for item in b {
        if let Some(index) = left.iter().position(|candidate| candidate.id == item.id) {
            left.remove(index);
        }
    }
    left
}

/// Clears one occurrence of `item` outside `page`, if there is one.
///
/// A pile counts as the same only with the same count. Two boxes of rounds
/// with different counts are two boxes, and keeping one too many is the
/// cheaper mistake.
fn take_out(items: &mut [Item], page: &std::ops::Range<usize>, item: Item) {
    let found = (0..items.len()).filter(|index| !page.contains(index)).find(|&index| items[index] == item);
    let Some(index) = found else { return };

    items[index] = Item::EMPTY;
    if is_two_slot(item.id) {
        if let Some(tail) = items.get_mut(index + 1).filter(|tail| tail.id == SLOT_TWO_FILLER) {
            *tail = Item::EMPTY;
        }
    }
}

/// Puts `item` in free slots outside `page`, adding a row when there are none.
fn put_in(items: &mut Vec<Item>, page: &std::ops::Range<usize>, item: Item) {
    let free = |items: &[Item], index: usize| {
        !page.contains(&index) && items.get(index).is_some_and(|slot| slot.is_empty())
    };

    let place = if is_two_slot(item.id) {
        (0..items.len()).step_by(2).find(|&index| free(items, index) && free(items, index + 1))
    } else {
        (0..items.len()).find(|&index| free(items, index))
    };

    let index = place.unwrap_or_else(|| {
        items.extend([Item::EMPTY; 2]);
        items.len() - 2
    });

    items[index] = item;
    if is_two_slot(item.id) {
        items[index + 1] = Item::filler();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::slots::Slots;

    const HOOKSHOT: i32 = 104;
    const SHOTGUN: i32 = 6;
    const TAIL: i32 = SLOT_TWO_FILLER;

    fn item(id: i32) -> Item {
        match id {
            0 => Item::EMPTY,
            _ => Item { id, count: 1 },
        }
    }

    fn row(ids: &[i32]) -> Vec<Item> {
        ids.iter().map(|&id| item(id)).collect()
    }

    fn six(ids: [i32; BAG_SIZE]) -> [Item; BAG_SIZE] {
        ids.map(item)
    }

    /// The parts of a mended record every caller relies on.
    fn mended(record: &[Item], recorded: usize, saved: &[Item; BAG_SIZE]) -> Vec<Item> {
        let Fit::Mended { items, position } = fit(record, recorded, saved) else {
            panic!("not mended: {:?}", fit(record, recorded, saved));
        };

        assert_eq!(items[position..position + BAG_SIZE], saved[..], "the six are the save's");
        assert!(position.is_multiple_of(2) && items.len().is_multiple_of(2));
        items
    }

    fn how_many(items: &[Item], id: i32) -> usize {
        items.iter().filter(|item| item.id == id).count()
    }

    #[test]
    fn six_that_are_in_the_record_need_nothing() {
        let record = row(&[1, 2, 3, 4, 10, 13, 14, 15, 16, 17, 0, 0]);
        assert_eq!(fit(&record, 4, &six([10, 13, 14, 15, 16, 17])), Fit::Exact(4));
        assert_eq!(fit(&record, 0, &six([10, 13, 14, 15, 16, 17])), Fit::Exact(4));
    }

    /// What 1.5.0 left behind when the game had tidied the six up and saved on
    /// the spot: the same six in another order, the filler counted
    /// differently, and a page of items behind them.
    #[test]
    fn the_same_six_in_another_order_keep_everything_behind_them() {
        let record = row(&[HOOKSHOT, TAIL, 40, 41, 0, 0, 2, 3, 4, 10, 0, 0]);
        let mut saved = six([40, 0, HOOKSHOT, TAIL, 41, 0]);
        saved[3].count = 0;

        let items = mended(&record, 0, &saved);
        for id in [HOOKSHOT, 40, 41, 2, 3, 4, 10] {
            assert_eq!(how_many(&items, id), 1, "{id} in {items:?}");
        }
    }

    /// The hookshot was picked up after the game's copy was taken: only the
    /// record has it, and it has to come back as the pair it is.
    #[test]
    fn an_item_only_the_record_has_is_kept() {
        let record = row(&[HOOKSHOT, TAIL, 40, 41, 42, 43, 2, 0, 3, 0, 0, 0]);
        let items = mended(&record, 0, &six([40, 41, 42, 43, 0, 0]));

        let at = items.iter().position(|item| item.id == HOOKSHOT).expect("the hookshot is there");
        assert!(at.is_multiple_of(2));
        assert_eq!(items[at + 1], Item::filler());
        for id in [40, 41, 42, 43, 2, 3] {
            assert_eq!(how_many(&items, id), 1);
        }
    }

    /// With every slot behind the window taken, the record grows.
    #[test]
    fn an_item_with_no_slot_left_gets_a_new_row() {
        let record = row(&[HOOKSHOT, TAIL, 40, 41, 42, 43, 2, 3, 4, 10, 13, 14]);
        let items = mended(&record, 0, &six([40, 41, 42, 43, 44, 45]));

        assert_eq!(items.len(), 14);
        assert_eq!(items[12..], row(&[HOOKSHOT, TAIL])[..]);
    }

    /// Packing the store moves things between pages. What the save still
    /// shows here and the record has over there is one thing.
    #[test]
    fn an_item_that_moved_to_another_page_is_not_doubled() {
        let record = row(&[SHOTGUN, TAIL, 40, 41, 42, 0, HOOKSHOT, TAIL, 43, 0, 0, 0]);
        let items = mended(&record, 0, &six([HOOKSHOT, TAIL, 40, 41, 42, 43]));

        for id in [SHOTGUN, HOOKSHOT, 40, 41, 42, 43] {
            assert_eq!(how_many(&items, id), 1, "{id} in {items:?}");
        }
        assert_eq!(how_many(&items, TAIL), 2);
    }

    /// Two piles of the same rounds that are not the same pile are both kept.
    #[test]
    fn piles_with_different_counts_are_different_piles() {
        let mut record = row(&[40, 41, 42, 0, 0, 0, 33, 0, 0, 0, 0, 0]);
        record[6].count = 12;
        let mut saved = six([40, 41, 42, 33, 0, 0]);
        saved[3].count = 30;

        let items = mended(&record, 0, &saved);
        let mut counts: Vec<i32> = items.iter().filter(|item| item.id == 33).map(|item| item.count).collect();
        counts.sort_unstable();
        assert_eq!(counts, [12, 30]);
    }

    /// The record moved on to another page before it was written.
    #[test]
    fn the_page_with_the_most_in_common_is_the_one_that_was_saved() {
        let record = row(&[1, 2, 3, 4, 10, 13, 50, 51, 52, 53, 54, 0]);
        let items = mended(&record, 0, &six([51, 50, 52, 53, 54, 0]));

        for id in [1, 2, 3, 4, 10, 13, 50, 51, 52, 53, 54] {
            assert_eq!(how_many(&items, id), 1);
        }
    }

    #[test]
    fn a_record_of_another_save_is_not_mixed_in() {
        let record = row(&[1, 2, 3, 4, 10, 13, 14, 15, 16, 17, 18, 19]);
        assert_eq!(fit(&record, 0, &six([40, 41, 42, 43, 44, 45])), Fit::Foreign);
        // One thing in common is what any two saves have.
        assert_eq!(fit(&record, 0, &six([1, 41, 42, 43, 44, 45])), Fit::Foreign);
        // An empty page says nothing either way.
        assert_eq!(fit(&record, 0, &six([0; BAG_SIZE])), Fit::Foreign);
    }

    /// Whatever the game did to the six in between, and however the record is
    /// laid out: the six come out as saved, nothing in the record is lost,
    /// and the pairs are where the game can draw them.
    #[test]
    fn nothing_in_the_record_is_ever_lost() {
        let mut seed = 0x9E37_79B9u32;
        let mut next = move |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % below
        };

        let kinds = [HOOKSHOT, SHOTGUN, 5, 2, 4, 14, 33, 40, 43, 45, 65, 88];
        let mut tried = 0;

        for _ in 0..20_000 {
            let mut store = Slots::new(6 + 2 * next(6));
            for index in 0..store.capacity() {
                if next(3) > 0 {
                    store.set(index, Item { id: kinds[next(kinds.len())], count: 1 + next(3) as i32 });
                }
            }
            store.repair();
            let record = store.as_slice().to_vec();
            let recorded = 2 * next((record.len() - BAG_SIZE) / 2 + 1);

            // The six as they were a moment earlier: one thing more or less,
            // and in some other order that the game would accept.
            let mut six = Slots::new(BAG_SIZE);
            let mut things = heads(&record[recorded..recorded + BAG_SIZE]);
            if !things.is_empty() && next(2) == 0 {
                things.remove(next(things.len()));
            }
            if next(3) == 0 {
                things.push(Item { id: kinds[next(kinds.len())], count: 1 });
            }
            while !things.is_empty() {
                let thing = things.remove(next(things.len()));
                if let Some(at) = six.first_empty() {
                    six.set(at, thing);
                }
            }
            six.repair();
            let mut saved = [Item::EMPTY; BAG_SIZE];
            saved.copy_from_slice(six.as_slice());

            let (items, position) = match fit(&record, recorded, &saved) {
                Fit::Exact(position) => (record.clone(), position),
                Fit::Mended { items, position } => (items, position),
                Fit::Foreign => continue,
            };
            tried += 1;

            assert_eq!(items[position..position + BAG_SIZE], saved[..]);
            for &id in &kinds {
                assert!(
                    how_many(&items, id) >= how_many(&record, id),
                    "{id} lost: record {record:?} at {recorded}, saved {saved:?}, got {items:?}"
                );
            }

            let mut layout = Slots::new(items.len());
            for (index, item) in items.iter().enumerate() {
                layout.set(index, *item);
            }
            assert!(!layout.is_broken() && layout.is_aligned(), "{items:?}");
        }

        assert!(tried > 10_000, "only {tried} cases were a fit");
    }
}
