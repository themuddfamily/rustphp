//! Separate directory inventory and selectable file-pair view.
mod inventory;
mod job;
mod view;
mod synchronize;
pub(super) use job::DirectoryJob;
pub(super) use view::DirectoryDiff;
#[cfg(test)]
mod app_lifecycle_tests;
#[cfg(test)]
mod connected_tests;
#[cfg(test)]
mod rendered_picker_tests;
