//! Real-Vagrant acceptance environment shared by the PHP consumers' tests.
//!
//! Opt in with `RUSTPHP_VAGRANT_ACCEPTANCE=1`. Each test brings up a
//! disposable machine with Vagrant's **docker provider** in its project
//! directory (the Vagrantfile directory, synced to `/vagrant`) and destroys
//! it on drop. The provider runs the box image `rustphp-vagrant-php:8.3`
//! (`RUSTPHP_VAGRANT_IMAGE`): `php:8.3-cli` with Xdebug, `sshd`, `sudo` and a
//! `vagrant` user authorized with Vagrant's well-known insecure public keys,
//! so `has_ssh = true` works and Vagrant replaces the key on first boot.
//! [`VagrantAcceptance::ensure_image`] builds it from [`box_dockerfile`] when
//! it is missing (`docker build -t rustphp-vagrant-php:8.3 - < Dockerfile`).
//!
//! Requirements: `vagrant` (2.4) and a Docker daemon that can bind-mount the
//! project directory (a snap Docker cannot mount `/tmp`; the UI tests use
//! `RUSTPHP_DOCKER_SCRATCH`, default `~/.local/share/rustphp-tools/docker-scratch`).
//!
//! Under WSL 2 with a native Linux Docker daemon, Vagrant detects WSL from
//! `/proc/version` and assumes Docker Desktop / VirtualBox on Windows (it
//! rewrites volume paths to Windows paths and refuses to start). The tests
//! then skip unless run in a private mount namespace that hides the WSL
//! marker, e.g.:
//!
//! ```sh
//! sed 's/[Mm]icrosoft/generic/g' /proc/version > "$TMPDIR/proc-version"
//! unshare -m sh -c 'mount --bind "$TMPDIR/proc-version" /proc/version && exec cargo test …'
//! ```
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{PhpInterpreter, PhpTarget, VagrantTarget};

/// Default box image for the docker provider.
pub const DEFAULT_IMAGE: &str = "rustphp-vagrant-php:8.3";

/// Vagrant's published insecure public keys (`keys/vagrant.pub.*` in the
/// Vagrant distribution); Vagrant swaps them for a generated key on `up`.
const INSECURE_KEYS: [&str; 2] = [
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIN1YdxBpNlzxDqfJyw/QKow1F+wvG9hXGoqiysfJOn5Y vagrant insecure public key",
    "ssh-rsa AAAAB3NzaC1yc2EAAAABIwAAAQEA6NF8iallvQVp22WDkTkyrtvp9eWW6A8YVr+kz4TjGYe7gHzIw+niNltGEFHzD8+v1I2YJ6oXevct1YeS0o9HZyN1Q9qgCgzUFtdOKLv6IedplqoPkcmF0aYet2PkEDo3MlTBckFXPITAMzF8dJSIFo9D8HfdOV0IAdx4O7PtixWKn5y2hMNG0zQPyUecp4pzC6kivAIhyfHilFR61RGL+GPXQ2MWZWFYbAGjyiYJnAmCP3NOTd0jMZEnDkbUvxhMmBYSdETk1rRgm+R4LOzFUGaHqHDLKLX+FIPKcF96hrucXzcWyLbIbEgE98OHlnVYCzRdK8jlqm8tehUc9c9WhQ== vagrant insecure public key",
];

/// The box image: PHP 8.3 CLI with Xdebug, sshd and a `vagrant` user.
pub fn box_dockerfile() -> String {
    format!(
        "FROM php:8.3-cli\n\
         RUN pecl install xdebug && docker-php-ext-enable xdebug \\\n \
         && apt-get update && apt-get install -y --no-install-recommends openssh-server sudo \\\n \
         && rm -rf /var/lib/apt/lists/* && mkdir -p /run/sshd && ssh-keygen -A \\\n \
         && useradd -m -s /bin/bash vagrant && echo 'vagrant ALL=(ALL) NOPASSWD:ALL' > /etc/sudoers.d/vagrant \\\n \
         && mkdir -p /home/vagrant/.ssh && printf '%s\\n%s\\n' '{}' '{}' > /home/vagrant/.ssh/authorized_keys \\\n \
         && chown -R vagrant:vagrant /home/vagrant/.ssh && chmod 700 /home/vagrant/.ssh && chmod 600 /home/vagrant/.ssh/authorized_keys\n\
         EXPOSE 22\n\
         CMD [\"/usr/sbin/sshd\", \"-D\", \"-e\"]\n",
        INSECURE_KEYS[0], INSECURE_KEYS[1]
    )
}

/// A running Vagrant machine (docker provider) whose Vagrantfile directory is
/// the project; `vagrant destroy -f` on drop.
#[derive(Debug)]
pub struct VagrantAcceptance {
    pub dir: PathBuf,
    pub image: String,
}

/// `vagrant <args>` in `dir`.
fn vagrant(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("vagrant")
        .args(args)
        .current_dir(dir)
        .env("VAGRANT_DEFAULT_PROVIDER", "docker")
        .output()
        .expect("vagrant")
}

impl VagrantAcceptance {
    /// Whether the acceptance tests are enabled and runnable here; prints a
    /// skip reason otherwise.
    pub fn enabled() -> bool {
        if std::env::var_os("RUSTPHP_VAGRANT_ACCEPTANCE").is_none() {
            return false;
        }
        let version = std::fs::read_to_string("/proc/version").unwrap_or_default();
        if version.to_ascii_lowercase().contains("microsoft") {
            eprintln!(
                "SKIP: Vagrant treats WSL as Windows-hosted Docker; run in a mount namespace \
                 with a /proc/version without the WSL marker (see vagrant_acceptance docs)"
            );
            return false;
        }
        true
    }

    /// Builds the box image when it is missing.
    pub fn ensure_image() -> String {
        let image = std::env::var("RUSTPHP_VAGRANT_IMAGE").unwrap_or_else(|_| DEFAULT_IMAGE.into());
        let present = Command::new("docker")
            .args(["image", "inspect", &image])
            .output()
            .is_ok_and(|out| out.status.success());
        if !present {
            use std::io::Write;
            let mut child = Command::new("docker")
                .args(["build", "-q", "-t", &image, "-"])
                .stdin(std::process::Stdio::piped())
                .spawn()
                .expect("docker build");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(box_dockerfile().as_bytes())
                .unwrap();
            assert!(child.wait().unwrap().success(), "docker build {image}");
        }
        image
    }

    /// `None` unless [`Self::enabled`]. Writes a Vagrantfile into `dir` (the
    /// project) and runs `vagrant up --provider=docker`.
    pub fn up(dir: &Path) -> Option<Self> {
        if !Self::enabled() {
            return None;
        }
        let image = Self::ensure_image();
        std::fs::write(
            dir.join("Vagrantfile"),
            format!(
                "Vagrant.configure(\"2\") do |config|\n  config.vm.provider \"docker\" do |d|\n    d.image = \"{image}\"\n    d.has_ssh = true\n    d.remains_running = true\n  end\nend\n"
            ),
        )
        .expect("Vagrantfile");
        let machine = Self {
            dir: dir.to_path_buf(),
            image,
        };
        let out = vagrant(dir, &["up", "--provider=docker"]);
        assert!(
            out.status.success(),
            "vagrant up: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Some(machine)
    }

    pub fn target(&self) -> VagrantTarget {
        VagrantTarget {
            vagrantfile_dir: self.dir.clone(),
            machine: None,
            provider: Some("docker".into()),
        }
    }

    /// An interpreter running `php` in the machine.
    pub fn interpreter(&self, name: &str) -> PhpInterpreter {
        PhpInterpreter::remote(name, PhpTarget::Vagrant(self.target()), "php")
    }
}

impl Drop for VagrantAcceptance {
    fn drop(&mut self) {
        let out = vagrant(&self.dir, &["destroy", "-f"]);
        if !out.status.success() {
            eprintln!(
                "vagrant destroy: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
