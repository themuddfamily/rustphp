//! Target-aware Xdebug command planning shared by native launchers and tests.
//! No probes run while constructing a command. SSH forwarding lives in the
//! same owned SSH/Vagrant process as PHP, so cancellation retires both.
use anyhow::{ensure, Context, Result};
pub use rustphp_project::php::model::DebuggerKind;
use rustphp_project::php::{
    remote::{map_to_remote, CommandLine},
    PhpInterpreter, PhpTarget,
};
use std::{collections::BTreeMap, path::Path};

pub fn client_host_for(target: &PhpTarget) -> &'static str {
    match target {
        PhpTarget::Docker(_) | PhpTarget::ContainerExec(_) | PhpTarget::Compose(_) => {
            "host.docker.internal"
        }
        _ => "127.0.0.1",
    }
}

pub fn environment(
    host: &str,
    port: u16,
    key: &str,
    coverage: bool,
) -> Result<Vec<(String, String)>> {
    environment_with_kind(DebuggerKind::Xdebug3, host, port, key, coverage)
}

pub fn environment_with_kind(
    kind: DebuggerKind,
    host: &str,
    port: u16,
    key: &str,
    coverage: bool,
) -> Result<Vec<(String, String)>> {
    ensure!(port != 0, "A listening Xdebug port is required");
    ensure!(
        !key.is_empty()
            && key.len() <= 256
            && key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.:".contains(&c)),
        "Invalid Xdebug IDE key"
    );
    ensure!(
        !host.is_empty()
            && host.len() <= 256
            && host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c)),
        "Invalid Xdebug client host"
    );
    ensure!(
        !(kind == DebuggerKind::ZendDebugger && coverage),
        "Zend debugging cannot provide Xdebug coverage"
    );
    let mut env = match kind {
        DebuggerKind::Xdebug3 => vec![("XDEBUG_MODE".into(), if coverage { "debug,coverage" } else { "debug" }.into()), ("XDEBUG_CONFIG".into(), format!("client_host={host} client_port={port} idekey={key}")), ("XDEBUG_SESSION".into(),key.into()), ("XDEBUG_TRIGGER".into(),key.into())],
        DebuggerKind::Xdebug2 => vec![("XDEBUG_CONFIG".into(),format!("remote_enable=1 remote_autostart=1 remote_connect_back=0 remote_host={host} remote_port={port} idekey={key}"))],
        DebuggerKind::ZendDebugger => vec![("XDEBUG_MODE".into(),"off".into()),("QUERY_STRING".into(),format!("start_debug=1&debug_host={host}&debug_port={port}&debug_stop=1"))],
    };
    env.push(("COMPOSER_ALLOW_XDEBUG".into(), "1".into()));
    Ok(env)
}

pub fn directives(
    kind: DebuggerKind,
    host: &str,
    port: u16,
    key: &str,
    coverage: bool,
) -> Result<Vec<String>> {
    environment_with_kind(kind, host, port, key, coverage)?;
    Ok(match kind {
        DebuggerKind::Xdebug3 => vec![
            format!(
                "-dxdebug.mode={}",
                if coverage { "debug,coverage" } else { "debug" }
            ),
            "-dxdebug.start_with_request=yes".into(),
            format!("-dxdebug.client_host={host}"),
            format!("-dxdebug.client_port={port}"),
            format!("-dxdebug.idekey={key}"),
        ],
        DebuggerKind::Xdebug2 => vec![
            "-dxdebug.remote_enable=1".into(),
            "-dxdebug.remote_autostart=1".into(),
            "-dxdebug.remote_connect_back=0".into(),
            format!("-dxdebug.remote_host={host}"),
            format!("-dxdebug.remote_port={port}"),
            format!("-dxdebug.idekey={key}"),
        ],
        DebuggerKind::ZendDebugger => vec![
            "-dxdebug.mode=off".into(),
            "-dxdebug.remote_enable=0".into(),
            format!("-dzend_debugger.allow_hosts={}", zend_allow_hosts(host)),
            "-dzend_debugger.expose_remotely=always".into(),
        ],
    })
}

/// `zend_debugger.allow_hosts` for an IDE at `client_host`. The engine accepts
/// only IP/CIDR lists (Zend Debugger 9.2 rejects a name: "Host '…' is not
/// allowed to open debug sessions"). An IP becomes `<ip>/32` (IPv6: `/128`); a
/// name such as `host.docker.internal` resolves only inside the container, so
/// loopback and the private ranges Docker, WSL and VM gateways use are allowed.
pub fn zend_allow_hosts(client_host: &str) -> String {
    match client_host
        .trim_matches(['[', ']'])
        .parse::<std::net::IpAddr>()
    {
        Ok(std::net::IpAddr::V4(ip)) => format!("{ip}/32"),
        Ok(std::net::IpAddr::V6(ip)) => format!("{ip}/128"),
        Err(_) => ZEND_PRIVATE_ALLOW_HOSTS.to_string(),
    }
}

/// Loopback and private IPv4 ranges (see [`zend_allow_hosts`]).
pub const ZEND_PRIVATE_ALLOW_HOSTS: &str = "127.0.0.1/32,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16";

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}
fn env_name(name: &str) -> bool {
    !name.is_empty()
        && !name.as_bytes()[0].is_ascii_digit()
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

// Resolve the host at launch time in the actual target network namespace.
// Microsoft's WSL networking guide specifies localhost for mirrored mode and
// the IPv4 default gateway for NAT: https://learn.microsoft.com/windows/wsl/networking
// Compose Exec cannot add a host alias to an existing container: prefer its
// existing host alias (Lando's `host.lando.internal`, which Lando's own Xdebug
// configuration uses, before `host.docker.internal`, which Lando points at the
// host's LAN address), otherwise use its IPv4 host bridge gateway.
const HOST_RESOLVER: &str = r#"$mode=isset($argv[1])?$argv[1]:'';if($mode==='container'){foreach(array('host.lando.internal','host.docker.internal') as $n){$h=gethostbyname($n);if($h!==$n&&filter_var($h,FILTER_VALIDATE_IP,FILTER_FLAG_IPV4)){echo $h;exit;}}}$best=null;$metric=PHP_INT_MAX;$rows=@file_get_contents('/proc/net/route',false,null,0,65536);foreach(explode("\n",$rows===false?'':$rows) as $row){$f=preg_split('/\s+/',trim($row));if(count($f)<8||$f[1]!=='00000000'||!preg_match('/^[a-fA-F0-9]{8}$/D',$f[2])||$f[2]==='00000000'||!(hexdec($f[3])&2)){continue;}$m=(int)$f[6];if($m<$metric){$metric=$m;$best=long2ip(unpack('V',hex2bin($f[2]))[1]);}}if($best!==null&&filter_var($best,FILTER_VALIDATE_IP,FILTER_FLAG_IPV4)){echo $best;exit;}fwrite(STDERR,'Cannot determine the IDE host for Xdebug');exit(2);"#;

/// Prepare a remote PHP command with authoritative debug environment, path
/// mappings and owned reverse forwarding. The supplied PHP arguments include
/// the runner and targets; ordinary test options are preserved.
#[allow(clippy::too_many_arguments)]
pub fn command(
    interpreter: &PhpInterpreter,
    root: &Path,
    cwd: &Path,
    args: &[String],
    base_env: &[(String, String)],
    requested_env: &[(String, String)],
    inherit_environment: bool,
    port: u16,
    key: &str,
    coverage: bool,
) -> Result<CommandLine> {
    command_with_kind(
        interpreter,
        root,
        cwd,
        args,
        base_env,
        requested_env,
        inherit_environment,
        port,
        key,
        coverage,
        DebuggerKind::Xdebug3,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn command_with_kind(
    interpreter: &PhpInterpreter,
    root: &Path,
    cwd: &Path,
    args: &[String],
    base_env: &[(String, String)],
    requested_env: &[(String, String)],
    inherit_environment: bool,
    port: u16,
    key: &str,
    coverage: bool,
    kind: DebuggerKind,
    php_directives: bool,
) -> Result<CommandLine> {
    command_impl(
        interpreter,
        root,
        cwd,
        args,
        base_env,
        requested_env,
        inherit_environment,
        port,
        key,
        coverage,
        kind,
        php_directives,
        false,
    )
}

/// Debug routing for a guardian supervisor. Debug settings are carried under
/// private environment names and restored only for the owned PHP server child.
#[allow(clippy::too_many_arguments)]
pub(super) fn supervisor_command(
    interpreter: &PhpInterpreter,
    root: &Path,
    cwd: &Path,
    args: &[String],
    env: &[(String, String)],
    port: u16,
    key: &str,
    kind: DebuggerKind,
) -> Result<CommandLine> {
    command_impl(
        interpreter,
        root,
        cwd,
        args,
        env,
        &[],
        true,
        port,
        key,
        false,
        kind,
        false,
        true,
    )
}
#[allow(clippy::too_many_arguments)]
fn command_impl(
    interpreter: &PhpInterpreter,
    root: &Path,
    cwd: &Path,
    args: &[String],
    base_env: &[(String, String)],
    requested_env: &[(String, String)],
    inherit_environment: bool,
    port: u16,
    key: &str,
    coverage: bool,
    kind: DebuggerKind,
    php_directives: bool,
    supervisor: bool,
) -> Result<CommandLine> {
    ensure!(
        interpreter.target.is_remote(),
        "Remote Xdebug planning requires a remote interpreter"
    );
    let mappings = interpreter.mappings(root);
    ensure!(
        map_to_remote(&mappings, cwd).is_some(),
        "The test working directory has no remote interpreter path mapping"
    );
    let host = client_host_for(&interpreter.target);
    let authoritative = environment_with_kind(kind, host, port, key, coverage)?;
    let mut env: BTreeMap<String, String> = base_env.iter().chain(requested_env).cloned().collect();
    env.extend(authoritative);
    if supervisor {
        for key in [
            "XDEBUG_MODE",
            "XDEBUG_CONFIG",
            "XDEBUG_SESSION",
            "XDEBUG_TRIGGER",
            "QUERY_STRING",
        ] {
            if let Some(value) = env.remove(key) {
                env.insert(format!("RUSTPHP_SERVER_{key}"), value);
            }
        }
        env.insert("XDEBUG_MODE".into(), "off".into());
    }
    ensure!(
        env.keys().all(|name| env_name(name)),
        "Invalid remote test environment variable"
    );
    let is_debug = |directive: &str| {
        directive.starts_with("xdebug.") || directive.starts_with("zend_debugger.")
    };
    let mut cleaned = Vec::new();
    let mut input = args.iter().peekable();
    while let Some(arg) = input.next() {
        if !supervisor && arg == "-d" && input.peek().is_some_and(|value| is_debug(value)) {
            input.next();
            continue;
        }
        if !supervisor && arg.strip_prefix("-d").is_some_and(is_debug) {
            continue;
        }
        cleaned.push(arg.clone());
    }
    let mut php_args: Vec<String> = cleaned
        .into_iter()
        .map(|arg| {
            if Path::new(&arg).is_absolute() {
                map_to_remote(&mappings, Path::new(&arg)).unwrap_or(arg)
            } else {
                arg
            }
        })
        .collect();
    if php_directives {
        php_args.splice(0..0, directives(kind, host, port, key, coverage)?);
    }
    let mut php = interpreter.php_prefix(php_directives);
    php.extend(php_args);
    let dynamic = match interpreter.target {
        PhpTarget::Wsl(_) => Some("wsl"),
        PhpTarget::Compose(_) | PhpTarget::ContainerExec(_) => Some("container"),
        _ => None,
    };
    let argv = if let Some(mode) = dynamic {
        let resolver = interpreter
            .php_prefix(false)
            .into_iter()
            .chain([
                "-dxdebug.mode=off".into(),
                "-r".into(),
                HOST_RESOLVER.into(),
                "--".into(),
                mode.into(),
            ])
            .map(|arg| quote(&arg))
            .collect::<Vec<_>>()
            .join(" ");
        let choose = if mode == "wsl" {
            format!(
                r#"if command -v wslinfo >/dev/null 2>&1 && [ "$(wslinfo --networking-mode 2>/dev/null)" = mirrored ]; then rustphp_xdebug_host=127.0.0.1; else rustphp_xdebug_host=$(env XDEBUG_MODE=off {resolver}) || exit $?; fi;"#
            )
        } else {
            format!("rustphp_xdebug_host=$(env XDEBUG_MODE=off {resolver}) || exit $?;")
        };
        let mut words = vec!["env".to_string()];
        if !inherit_environment {
            words.push("-i".into());
        }
        for (name, value) in &env {
            if name == "XDEBUG_CONFIG" || name == "RUSTPHP_SERVER_XDEBUG_CONFIG" {
                let value = if kind == DebuggerKind::Xdebug2 {
                    format!("remote_enable=1 remote_autostart=1 remote_connect_back=0 remote_host=$rustphp_xdebug_host remote_port={port} idekey={key}")
                } else {
                    format!("client_host=$rustphp_xdebug_host client_port={port} idekey={key}")
                };
                words.push(format!("\"{name}={value}\""));
            } else if (name == "QUERY_STRING" || name == "RUSTPHP_SERVER_QUERY_STRING")
                && kind == DebuggerKind::ZendDebugger
            {
                words.push(format!("\"{name}=start_debug=1&debug_host=$rustphp_xdebug_host&debug_port={port}&debug_stop=1\""));
            } else {
                words.push(quote(&format!("{name}={value}")));
            }
        }
        words.extend(php.iter().map(|arg| {
            if arg.starts_with("-dxdebug.client_host=")
                || arg.starts_with("-dxdebug.remote_host=")
                || arg.starts_with("-dzend_debugger.allow_hosts=")
            {
                format!(
                    "\"{}=$rustphp_xdebug_host\"",
                    arg.split_once('=').unwrap().0
                )
            } else {
                quote(arg)
            }
        }));
        vec![
            "sh".into(),
            "-c".into(),
            format!(
                r#"set -eu; {choose} test -n "$rustphp_xdebug_host" || exit 2; exec {}"#,
                words.join(" ")
            ),
        ]
    } else {
        let mut argv = vec!["env".into()];
        if !inherit_environment {
            argv.push("-i".into());
        }
        argv.extend(env.iter().map(|(name, value)| format!("{name}={value}")));
        argv.extend(php);
        argv
    };
    let mut command = interpreter
        .target
        .command_line_with_mappings(root, argv, cwd, &mappings)
        .map_err(anyhow::Error::msg)?;
    if matches!(
        interpreter.target,
        PhpTarget::Ssh(_) | PhpTarget::Vagrant(_)
    ) {
        let forwarding = vec![
            "-o".into(),
            "ExitOnForwardFailure=yes".into(),
            "-R".into(),
            format!("127.0.0.1:{port}:127.0.0.1:{port}"),
        ];
        if matches!(interpreter.target, PhpTarget::Ssh(_)) {
            let separator = command
                .args
                .iter()
                .position(|arg| arg == "--")
                .context("SSH command has no destination separator")?;
            command.args.splice(separator..separator, forwarding);
        } else {
            // Vagrant forwards arguments after `--` to its owned SSH client:
            // https://developer.hashicorp.com/vagrant/docs/cli/ssh
            command.args.extend(forwarding);
        }
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustphp_project::php::remote::{
        ComposeMode, ComposeTarget, DockerTarget, PathMapping, SshAuth, SshTarget, VagrantTarget,
        WslTarget,
    };
    fn planned(target: PhpTarget) -> CommandLine {
        let root: &Path = &crate::test_paths::abs("/project");
        let mut interpreter = PhpInterpreter::remote("test", target, "/usr/bin/php8.4");
        interpreter.path_mappings = vec![PathMapping::new(root, "/srv/app")];
        command(
            &interpreter,
            root,
            root,
            &[
                "-dxdebug.client_host=127.0.0.1".into(),
                "-dxdebug.mode=off".into(),
                crate::test_paths::abs_str("/project/vendor/bin/phpunit"),
                "--teamcity".into(),
                "--filter".into(),
                "Tests\\CartTest::testAdd".into(),
            ],
            &[],
            &[
                ("XDEBUG_MODE".into(), "off".into()),
                ("TOKEN".into(), "value with ' quotes;$HOME".into()),
            ],
            false,
            9007,
            "RUSTPHP-TEST-42",
            false,
        )
        .unwrap()
    }
    #[test]
    fn docker_plans_host_alias_and_target_environment_without_losing_tests() {
        let command = planned(PhpTarget::Docker(DockerTarget {
            image: "php:8.4-cli".into(),
            ..Default::default()
        }));
        assert!(
            command
                .args
                .contains(&"--add-host=host.docker.internal:host-gateway".into())
                || !cfg!(target_os = "linux")
        );
        assert!(command.args.contains(&"XDEBUG_MODE=debug".into()));
        assert!(!command.args.contains(&"XDEBUG_MODE=off".into()));
        assert!(command
            .args
            .contains(&"-dxdebug.client_host=host.docker.internal".into()));
        assert!(command.args.contains(&"/srv/app/vendor/bin/phpunit".into()));
        assert!(command.args.contains(&"Tests\\CartTest::testAdd".into()));
        assert!(command
            .args
            .contains(&"TOKEN=value with ' quotes;$HOME".into()));
        assert!(command.args.contains(&"-i".into()));
    }
    #[test]
    fn compose_exec_and_run_resolve_alias_or_bridge_in_the_target_namespace() {
        for mode in [ComposeMode::Exec, ComposeMode::Run] {
            let command = planned(PhpTarget::Compose(ComposeTarget {
                service: "php".into(),
                mode,
                ..Default::default()
            }));
            let source = command.args.last().unwrap();
            assert!(source.contains("/proc/net/route"));
            assert!(source.contains("host.docker.internal"));
            assert!(source.contains("$rustphp_xdebug_host"));
            assert!(source.contains("XDEBUG_MODE=debug"));
            assert!(source.contains("/srv/app/vendor/bin/phpunit"));
            assert!(source.contains("--teamcity"));
            assert!(!command.args.contains(&"-R".into()));
        }
    }
    #[test]
    fn ssh_retains_authentication_and_owns_strict_loopback_reverse_forward() {
        let command = planned(PhpTarget::Ssh(SshTarget {
            host: "example.test".into(),
            user: "developer".into(),
            auth: SshAuth::Password,
            ..Default::default()
        }));
        let separator = command.args.iter().position(|arg| arg == "--").unwrap();
        assert!(command.args[..separator].contains(&"ExitOnForwardFailure=yes".into()));
        assert!(command.args[..separator].contains(&"127.0.0.1:9007:127.0.0.1:9007".into()));
        assert!(command.password_key.is_some());
        assert_eq!(command.args[separator + 1], "developer@example.test");
        assert!(command.args.last().unwrap().contains(
            "XDEBUG_CONFIG=client_host=127.0.0.1 client_port=9007 idekey=RUSTPHP-TEST-42"
        ));
    }
    #[test]
    fn vagrant_uses_documented_extra_ssh_arguments_for_owned_forwarding() {
        let command = planned(PhpTarget::Vagrant(VagrantTarget {
            vagrantfile_dir: crate::test_paths::abs("/project"),
            machine: Some("app".into()),
            ..Default::default()
        }));
        let separator = command.args.iter().position(|arg| arg == "--").unwrap();
        assert!(command.args[separator + 1..].contains(&"-R".into()));
        assert!(command.args[separator + 1..].contains(&"ExitOnForwardFailure=yes".into()));
        assert!(command.args[separator + 1..].contains(&"127.0.0.1:9007:127.0.0.1:9007".into()));
    }
    #[test]
    fn wsl_preserves_distribution_user_and_selects_mirrored_or_nat_host() {
        let command = planned(PhpTarget::Wsl(WslTarget {
            distribution: "Ubuntu".into(),
            user: Some("developer".into()),
        }));
        assert!(command
            .args
            .windows(2)
            .any(|pair| pair == ["--distribution", "Ubuntu"]));
        assert!(command
            .args
            .windows(2)
            .any(|pair| pair == ["--user", "developer"]));
        let source = command.args.last().unwrap();
        assert!(source.contains("wslinfo --networking-mode"));
        assert!(source.contains("= mirrored"));
        assert!(source.contains("/proc/net/route"));
        assert!(!source.contains(r#"\"$rustphp_xdebug_host\""#));
        assert!(source.contains(r#"test -n "$rustphp_xdebug_host""#));
    }
    #[test]
    fn local_environment_stays_loopback_and_invalid_inputs_are_errors() {
        let env = environment("127.0.0.1", 9003, "RUSTPHP", true).unwrap();
        assert!(env.contains(&("XDEBUG_MODE".into(), "debug,coverage".into())));
        assert!(env.iter().any(
            |(name, value)| name == "XDEBUG_CONFIG" && value.contains("client_host=127.0.0.1")
        ));
        assert!(environment("127.0.0.1", 0, "RUSTPHP", false).is_err());
        assert!(environment("host;touch", 9003, "KEY", false).is_err());
        assert!(environment("127.0.0.1", 9003, "bad key", false).is_err());
    }
}

#[cfg(test)]
mod engine_planning_tests {
    use super::*;
    use rustphp_project::php::remote::{PathMapping, SshTarget, WslTarget};
    #[test]
    fn legacy_and_zend_commands_keep_transport_forwarding_and_dynamic_host_routing() {
        for kind in [DebuggerKind::Xdebug2, DebuggerKind::ZendDebugger] {
            let mut interpreter = PhpInterpreter::remote(
                "ssh",
                PhpTarget::Ssh(SshTarget {
                    host: "fixture.invalid".into(),
                    ..Default::default()
                }),
                "php",
            );
            interpreter.path_mappings = vec![PathMapping::new(
                crate::test_paths::abs("/project"),
                "/srv/app",
            )];
            let planned = command_with_kind(
                &interpreter,
                &crate::test_paths::abs("/project"),
                &crate::test_paths::abs("/project"),
                &[crate::test_paths::abs_str("/project/app.php")],
                &[],
                &[],
                false,
                9011,
                "RUSTPHP-1",
                false,
                kind,
                true,
            )
            .unwrap();
            assert!(planned
                .args
                .iter()
                .any(|arg| arg == "127.0.0.1:9011:127.0.0.1:9011"));
            let text = planned.args.join(" ");
            assert!(text.contains("/srv/app/app.php"));
            if kind == DebuggerKind::Xdebug2 {
                assert!(text.contains("xdebug.remote_autostart=1"));
                assert!(!text.contains("xdebug.start_with_request=yes"));
            } else {
                assert!(text
                    .contains("QUERY_STRING=start_debug=1&debug_host=127.0.0.1&debug_port=9011"));
            }
            interpreter.target = PhpTarget::Wsl(WslTarget::default());
            let planned = command_with_kind(
                &interpreter,
                &crate::test_paths::abs("/project"),
                &crate::test_paths::abs("/project"),
                &[crate::test_paths::abs_str("/project/app.php")],
                &[],
                &[],
                false,
                9011,
                "RUSTPHP-1",
                false,
                kind,
                true,
            )
            .unwrap();
            let text = planned.args.join(" ");
            assert!(text.contains("wslinfo --networking-mode"));
            assert!(text.contains("$rustphp_xdebug_host"));
            if kind == DebuggerKind::Xdebug2 {
                assert!(text.contains("remote_host=$rustphp_xdebug_host"));
            } else {
                assert!(text.contains("debug_host=$rustphp_xdebug_host"));
            }
        }
    }
    #[test]
    fn engine_selection_is_persisted_and_explicit_overrides_metadata() {
        use rustphp_project::php::probe::{PhpInfo, XdebugInfo, ZendDebuggerInfo};
        let info = PhpInfo {
            xdebug: Some(XdebugInfo {
                version: "2.9.8".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            DebuggerKind::select(None, Some(&info)),
            DebuggerKind::Xdebug2
        );
        assert_eq!(
            DebuggerKind::select(Some(DebuggerKind::ZendDebugger), Some(&info)),
            DebuggerKind::ZendDebugger
        );
        let info = PhpInfo {
            zend_debugger: Some(ZendDebuggerInfo::default()),
            ..Default::default()
        };
        assert_eq!(
            DebuggerKind::select(None, Some(&info)),
            DebuggerKind::ZendDebugger
        );
        let mut interpreter = PhpInterpreter::local("legacy", "/php");
        interpreter.debugger_kind = Some(DebuggerKind::Xdebug2);
        let roundtrip: PhpInterpreter =
            serde_json::from_str(&serde_json::to_string(&interpreter).unwrap()).unwrap();
        assert_eq!(roundtrip.debugger_kind, Some(DebuggerKind::Xdebug2));
        assert!(
            environment_with_kind(DebuggerKind::ZendDebugger, "127.0.0.1", 9011, "key", true)
                .is_err()
        );
    }
}

#[cfg(test)]
mod existing_container_planning_tests {
    use super::*;
    #[test]
    fn debug_planning_wraps_existing_container_with_dynamic_host_and_private_input_plan() {
        let target = rustphp_project::php::ContainerExecTarget {
            container_id: "a".repeat(64),
            context: "default".into(),
            daemon_host: "unix:///socket".into(),
            docker: None,
            user: Some("1000".into()),
            workspace_root: "/app".into(),
            workspace_local: crate::test_paths::abs("/project"),
            control_php: "php".into(),
            devcontainer_environment: None,
        };
        let interpreter =
            PhpInterpreter::remote("existing", PhpTarget::ContainerExec(target), "php");
        let command = command_with_kind(
            &interpreter,
            &crate::test_paths::abs("/project"),
            &crate::test_paths::abs("/project"),
            &[crate::test_paths::abs_str("/project/app.php")],
            &[],
            &[],
            false,
            9011,
            "RUSTPHP-test",
            false,
            DebuggerKind::Xdebug3,
            true,
        )
        .unwrap();
        assert_eq!(
            command.args,
            [rustphp_project::php::container_exec::HELPER_FLAG]
        );
        let payload = &command
            .env
            .iter()
            .find(|(name, _)| name == "RUSTPHP_CONTAINER_EXEC_SPEC")
            .unwrap()
            .1;
        assert!(payload.contains("/proc/net/route"));
        assert!(payload.contains("/app/app.php"));
        assert!(payload.contains("client_port=9011"));
        assert!(!command.display().contains("client_port"));
    }
}
