//! Everything that describes the game itself: its module in memory, its build,
//! and its data structures.

pub mod addresses;
pub mod build;
pub mod call;
pub mod inventory;
pub mod module;
// Asked by the features that act in the middle of play; a build without any
// of them carries the question and nobody to ask it.
#[cfg_attr(not(feature = "saveanywhere"), allow(dead_code))]
pub mod play;
