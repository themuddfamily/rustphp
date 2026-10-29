//! Python inspections, quick fixes and intentions (roadmap §2.5–2.6).

pub mod file_analysis;
pub mod inspections;
#[cfg(feature = "python")]
pub mod intentions;
pub mod php;
pub mod php_structural;

#[cfg(all(test, feature = "python"))]
mod import_tests;
#[cfg(all(test, feature = "python"))]
mod insight_tests;
#[cfg(all(test, feature = "python"))]
mod narrow_tests;
