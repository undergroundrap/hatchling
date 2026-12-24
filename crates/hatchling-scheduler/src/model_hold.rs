//! What waits while the model's provider turns Hatchling away (#1444).
//!
//! A run on a model that can't be called makes one call, is refused, and
//! has done nothing: begun again and again, it only fills the log. So what
//! nobody waits for isn't begun until the broker says the model can be
//! called, or that it's time for one try to find out. Why it's turned away
//! is the broker's to know: here a refused key and a used-up day would hold
//! the same.

/// Whether what runs on its own may start on its model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ModelHold {
    /// It may: nothing is known against it.
    #[default]
    Off,
    /// Its provider turns Hatchling away: what nobody asked for waits.
    On,
    /// As [`Self::On`], but one that waits may start, to find out whether
    /// it still does.
    OneTry,
}
