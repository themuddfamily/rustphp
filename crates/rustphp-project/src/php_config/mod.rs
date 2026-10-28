//! PHP configuration files: `php.ini` ([`ini`]), NEON and `phpstan.neon`
//! ([`neon`], [`phpstan`]) and the XML configurations of PHPUnit, Psalm and
//! PHP_CodeSniffer ([`xml`]). `composer.json` lives in
//! `rustphp_packages::composer`.

pub mod dotenv;
pub mod ini;
pub mod neon;
pub mod nette;
pub mod php_files;
pub mod phpstan;
pub mod xml;
