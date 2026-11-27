//! Real-Vagrant acceptance environment shared by the PHP consumers' tests.
//!
//! Opt in with `RUSTPHP_VAGRANT_ACCEPTANCE=1`. Each test brings up a
//! disposable machine in its project directory (the Vagrantfile directory,
//! synced to `/vagrant`) and destroys it on drop.
//!
//! `RUSTPHP_VAGRANT_PROVIDER` picks the provider: `docker` (default, below) or
//! `libvirt` — a real KVM virtual machine from the box `RUSTPHP_VAGRANT_BOX`
//! (default `cloud-image/ubuntu-24.04`, `vagrant box add … --provider libvirt`)
//! with the project shared over 9p and PHP CLI, Xdebug and Composer installed by
//! a shell provisioner (Ubuntu packages). libvirt's QEMU runs as an unprivileged
//! user, so the project directory is made world-writable for the guest's writes.
//!
//! Docker provider: The provider runs the box image `rustphp-vagrant-php:8.3`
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

/// Default box for the libvirt provider.
pub const DEFAULT_LIBVIRT_BOX: &str = "cloud-image/ubuntu-24.04";

/// The Vagrant provider of the acceptance machines (`RUSTPHP_VAGRANT_PROVIDER`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Docker,
    Libvirt,
}

impl Provider {
    pub fn from_env() -> Self {
        match std::env::var("RUSTPHP_VAGRANT_PROVIDER").as_deref() {
            Ok("libvirt") => Provider::Libvirt,
            _ => Provider::Docker,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Docker => "docker",
            Provider::Libvirt => "libvirt",
        }
    }
}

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
    /// The docker image or the libvirt box.
    pub image: String,
    pub provider: Provider,
}

/// `vagrant <args>` in `dir`.
fn vagrant(dir: &Path, provider: Provider, args: &[&str]) -> std::process::Output {
    Command::new("vagrant")
        .args(args)
        .current_dir(dir)
        .env("VAGRANT_DEFAULT_PROVIDER", provider.name())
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
                "SKIP: Vagrant treats WSL as a Windows host (Docker Desktop paths, DrvFs-only \
                 shared folders); run in a mount namespace with a /proc/version without the \
                 WSL marker (see vagrant_acceptance docs)"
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
        if Provider::from_env() == Provider::Libvirt {
            return Some(Self::up_libvirt(dir));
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
            provider: Provider::Docker,
        };
        let out = vagrant(dir, Provider::Docker, &["up", "--provider=docker"]);
        assert!(
            out.status.success(),
            "vagrant up: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        Some(machine)
    }

    /// A libvirt (KVM) machine from [`DEFAULT_LIBVIRT_BOX`] or `RUSTPHP_VAGRANT_BOX`, the
    /// project shared at `/vagrant` over 9p, PHP CLI + Xdebug + Composer provisioned.
    fn up_libvirt(dir: &Path) -> Self {
        let image =
            std::env::var("RUSTPHP_VAGRANT_BOX").unwrap_or_else(|_| DEFAULT_LIBVIRT_BOX.into());
        // QEMU (libvirt-qemu) serves the 9p share: it needs to read and write the project.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o777))
                .expect("project permissions");
        }
        std::fs::write(dir.join("Vagrantfile"), libvirt_vagrantfile(&image)).expect("Vagrantfile");
        let machine = Self {
            dir: dir.to_path_buf(),
            image,
            provider: Provider::Libvirt,
        };
        let out = vagrant(dir, Provider::Libvirt, &["up", "--provider=libvirt"]);
        assert!(
            out.status.success(),
            "vagrant up: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        machine
    }

    /// PHP's additional ini directory in the machine.
    pub fn ini_scan_dir(&self) -> &'static str {
        match self.provider {
            Provider::Docker => "/usr/local/etc/php/conf.d",
            Provider::Libvirt => "/etc/php/8.3/cli/conf.d",
        }
    }

    /// The scanned ini file that loads Xdebug in the machine.
    pub fn xdebug_ini(&self) -> &'static str {
        match self.provider {
            Provider::Docker => "docker-php-ext-xdebug.ini",
            Provider::Libvirt => "20-xdebug.ini",
        }
    }

    pub fn target(&self) -> VagrantTarget {
        VagrantTarget {
            vagrantfile_dir: self.dir.clone(),
            machine: None,
            provider: Some(self.provider.name().into()),
        }
    }

    /// An interpreter running `php` in the machine.
    pub fn interpreter(&self, name: &str) -> PhpInterpreter {
        PhpInterpreter::remote(name, PhpTarget::Vagrant(self.target()), "php")
    }
}

impl Drop for VagrantAcceptance {
    fn drop(&mut self) {
        let out = vagrant(&self.dir, self.provider, &["destroy", "-f"]);
        if !out.status.success() {
            eprintln!("vagrant destroy: {}", String::from_utf8_lossy(&out.stderr));
        }
    }
}

/// The Vagrantfile of a libvirt acceptance machine.
pub fn libvirt_vagrantfile(box_name: &str) -> String {
    format!(
        "Vagrant.configure(\"2\") do |config|\n  \
         config.vm.box = \"{box_name}\"\n  \
         config.vm.synced_folder \".\", \"/vagrant\", type: \"9p\", accessmode: \"mapped\"\n  \
         config.vm.provider :libvirt do |lv|\n    lv.memory = 2048\n    lv.cpus = 2\n  end\n  \
         config.vm.provision \"shell\", inline: \"export DEBIAN_FRONTEND=noninteractive; \
         apt-get update -q && apt-get install -yq php-cli php-xdebug php-xml php-mbstring composer unzip\"\n\
         end\n"
    )
}
