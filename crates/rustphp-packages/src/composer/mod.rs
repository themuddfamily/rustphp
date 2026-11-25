//! Composer integration (reference-ide's Composer support): the `composer.json`
//! / `composer.lock` model ([`manifest`], [`lock`]), version constraints
//! ([`constraint`]), running Composer locally, as `composer.phar` or through
//! a PHP interpreter's environment ([`executable`]), Packagist lookups with
//! an offline cache ([`packagist`]), `composer.json` completion and
//! validation ([`editing`]), the vulnerability check against OSV and
//! `composer audit` ([`audit`]) and project settings, IDE synchronization,
//! banners and `composer outdated` ([`project`]).
//!
//! Everything that runs Composer or talks to the network blocks; call it
//! from a worker thread in the UI.

pub mod audit;
pub mod constraint;
pub mod editing;
pub mod executable;
pub mod lock;
pub mod manifest;
pub mod packagist;
pub mod project;

pub use audit::{check_project, AuditReport, ComposerAdvisory, VulnerablePackage};
pub use constraint::{ComposerVersion, Constraint, Stability};
pub use executable::{
    detect, download_phar, ComposerAction, ComposerExecutable, LocalPhp, PhpLauncher,
    PreparedPhpCommand,
};
pub use lock::{project_packages, Dependency, LockedPackage, ProjectPackage};
pub use manifest::{ComposerJson, Psr4Root, Script, Section};
pub use packagist::{Freshness, Packagist, PackagistBranchAlias, PackagistHit, PackagistPackage};
pub use project::{
    banner, ide_sync, parse_outdated, ComposerBanner, ComposerChoice, ComposerSettings, IdeSync,
    OutdatedPackage,
};
