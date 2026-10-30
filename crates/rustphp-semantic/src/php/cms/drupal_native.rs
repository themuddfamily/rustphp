//! Native Drupal hook parameter facts and structural YAML class references.
mod hooks;
#[cfg(test)]
mod tests;
mod yaml;
pub use hooks::DrupalContext;
pub use yaml::{candidates, declaration, yaml_context, Candidate, CandidateKind, YamlContext};
