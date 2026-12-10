//! Fork switches for interface parts this build leaves out (fork addition, kept in its own file so
//! upstream rebases stay clean). Each switch is read at a hook marked `Fork hook` in the upstream
//! file that draws the part.

/// The community parts: the app bar's Discord button, the Home screen's Community links and the
/// About dialog's "Join our Discord". The Help menu's Join Our Discord item stays.
pub const SHOW_COMMUNITY: bool = false;

/// The status bar's render time, UI time and frame rate readouts.
pub const SHOW_PERF_STATS: bool = false;
