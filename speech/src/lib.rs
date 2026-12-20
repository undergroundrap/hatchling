//! Hatchling's speech program, as a library its tests can reach (WO-049).
//!
//! It's given sound and gives words back, or an answer and says it aloud. It
//! opens no network and writes no file: in Hatchling it runs in a cell with
//! neither.

pub mod listener;
pub mod pieces;
pub mod reading;
pub mod saying;
pub mod sound;
pub mod speaker;
pub mod wire;
