//! Common adapter sources used in the target interpreter, never executed by the IDE.
//! Empty without the `python` feature (nothing Python is embedded then).
#[cfg(feature = "python")]
pub const TABLE_SOURCE: &str = include_str!("scientific_table.py");
#[cfg(feature = "python")]
pub const PLOT_SOURCE: &str = include_str!("scientific_plots.py");
#[cfg(not(feature = "python"))]
pub const TABLE_SOURCE: &str = "";
#[cfg(not(feature = "python"))]
pub const PLOT_SOURCE: &str = "";
