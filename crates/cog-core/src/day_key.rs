//! The date form a day goes into a name with. Formatting belongs to the crate
//! that owns the dated name; the form itself is shared contract data.

/// The date form a day is written in when it becomes part of a name.
pub const DAY_KEY_FORMAT: &str = "%Y-%m-%d";
