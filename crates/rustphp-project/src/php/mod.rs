//! PHP CLI interpreters (roadmap §2.13): the model, local discovery, probing,
//! remote targets with path mappings, and the project language level.

pub mod blade;
pub mod composer_autoload;
pub mod container_exec;
pub mod credentials;
pub mod dev_environment_runtime;
pub mod dev_environments;
pub mod devcontainer_environment;
pub mod discovery;
pub mod framework_wizards;
pub mod language_level;
pub mod model;
pub mod new_class;
pub mod probe;
pub mod project_settings;
pub mod project_types;
pub mod remote;
pub mod ssh_acceptance;
pub mod trust;
pub mod twig;
pub mod vagrant_acceptance;
pub mod wordpress;
pub mod wordpress_config;
pub mod wsl_acceptance;

pub use discovery::{discover_local, discover_with, DiscoveredPhp, DiscoveryContext, HostOs};
pub use language_level::PhpLanguageLevel;
pub use model::{
    project_store_path, shared_store_path, IniDirective, InterpreterScope, PhpInterpreter,
    PhpInterpreterList, PhpInterpreters,
};
pub use probe::{probe, probe_state, InterpreterState, PhpDebugger, PhpInfo};
pub use project_settings::{PhpDebugSettings, PhpProjectSettings, PhpServer, PhpServerDebugger};
pub use remote::{
    CommandLine, ComposeMode, ComposeTarget, ContainerExecTarget, DockerTarget, PathMapping,
    PhpTarget, SshAuth, SshTarget, VagrantTarget, WslTarget,
};
