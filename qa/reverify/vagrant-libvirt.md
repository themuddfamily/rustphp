# Vagrant acceptance with a real VM provider (libvirt/KVM) — rows 487, 489, 577 — 2026-11-27

Host: WSL 2 kernel with KVM, QEMU/libvirt (`qemu:///system`), Vagrant 2.4.9, vagrant-libvirt 0.12.2.
Box: `cloud-image/ubuntu-24.04` v20260926.0.0, libvirt/amd64 (597 MB; `generic/ubuntu2404` is gone from
Vagrant Cloud (404), bento boxes have no libvirt variant). Guest: Ubuntu 24.04, PHP 8.3.6 CLI, Xdebug 3.2.0,
Composer 2.7.1 (Ubuntu packages, shell provisioner). Project shared at `/vagrant` over 9p (`accessmode: mapped`).
Every test VM ran with `-accel kvm` and `virtio-9p-pci` and was destroyed afterwards (libvirt domain logs).

## Harness changes (branch verify/vagrant-libvirt)

- `rustphp_project::php::vagrant_acceptance`: `RUSTPHP_VAGRANT_PROVIDER=libvirt` (default stays `docker`)
  brings up a KVM VM from `RUSTPHP_VAGRANT_BOX` (default `cloud-image/ubuntu-24.04`) with the project on 9p and
  PHP/Xdebug/Composer provisioned; `VagrantTarget.provider` follows the provider; probe expectations
  (`ini_scan_dir`, Xdebug ini) come from the machine instead of being Docker-image constants.
- New `rustphp-run` acceptance test: Composer through the Vagrant interpreter (`InterpreterLauncher`, the
  `PhpLauncher::command` path of the Composer tool window).

## Results (`RUSTPHP_VAGRANT_ACCEPTANCE=1 RUSTPHP_VAGRANT_PROVIDER=libvirt`)

| Row | Test | Result | Covers |
|---|---|---|---|
| 489, 487 | `rustphp-project` `php::probe::tests::real_vagrant_docker_probe_and_mapped_run` | 1/0, 50 s | probe through `vagrant ssh -c` (8.3.x, cli SAPI, `/etc/php/8.3/cli/conf.d`, `20-xdebug.ini`, Xdebug 3, `-d` options, phpinfo), `/vagrant` mapping from project and subdirectory, script args with quotes/`$HOME`, guest write visible on host, destroyed machine reported invalid |
| 489 | `rustphp-run` `php::composer_launcher::tests::real_vagrant_libvirt_composer_install_writes_the_project_autoloader` | 1/0, 58 s | `composer --version` / `composer install` in the VM through the interpreter launcher; `vendor/autoload.php` written into the project; generated autoloader loads a project class in the guest |
| 577 | `rustphp-ui` `app::php_debug_ui::acceptance_tests::vagrant_interpreter_debugs_a_script_and_a_phpunit_test_through_a_reverse_forward` | 1/0, 47 s | Debug PHP Script and Debug PHPUnit (PHPUnit 11 fixture) through the Vagrant interpreter: `vagrant ssh -c` owns the `-R` reverse forward (`ExitOnForwardFailure`), Xdebug in the guest connects back, breakpoints hit, `/vagrant` paths map to project files |
| 487 | `rustphp-deploy` `configured_vagrant_machine_lifecycle_ssh_and_interpreter_adapter` (ignored; `RUSTPHP_VAGRANT_*` env) | 1/0, 73 s | Vagrant target lifecycle through RustPHP's argument builder: Up, Status (machine-readable), `vagrant ssh-config` discovery (HostName, User vagrant), Boxes, interpreter probe + generated adapter, Halt, Up, Reload, Destroy |

Not rerun with libvirt: `rustphp-deploy` `configured_vagrant_machine_interpreter_probes_runs_mapped_script_and_manages_packages`
(builds a docker-provider Vagrantfile from a Docker image by design; passed earlier with the docker provider).

## Host notes

- Vagrant detects WSL from `/proc/version` and rejects Linux-path shared folders ("must be located on a file
  system with DrvFs type") for libvirt too. Runs use the harness's documented workaround: a private mount
  namespace whose `/proc/version` hides the marker (`unshare -m` + bind mount), as for the docker provider.
- `virtlogd.service` fails on this WSL systemd ("Failed to set up mount namespacing: /dev", status 226), so
  libvirt could not start any domain ("can't connect to virtlogd"). For the run, `virtlogd -d` was started by
  hand (no configuration changed) and stopped afterwards. A permanent fix is a host setting (a systemd drop-in
  relaxing the unit's sandboxing, or `stdio_handler = "file"` in qemu.conf) — left to the user.
- 9p `mapped` mode: files the guest creates are owned on the host by `libvirt-qemu` with mode 0600; root reads
  them, an unprivileged IDE user would not. vagrant-libvirt prints `[fog][WARNING] Unrecognized arguments:
  libvirt_ip_command` on stderr only; RustPHP's stdout parsing is unaffected.

## Tidy-up

Before: box 597 MB (`~/.vagrant.d/boxes`), libvirt pool 598 MB (`/var/lib/libvirt/images`: the uploaded box
volume), project dir 80 KB, no domains left (each test destroys its VM). Removed: the box volume (`virsh vol-delete`;
vagrant-libvirt's `box remove` leaves it in the pool), the `default` storage pool vagrant-libvirt had created (none
existed before), the box (`vagrant box remove`), the hand-started `virtlogd`, and the project dir. After: no boxes,
no domains, `/var/lib/libvirt/images` empty, only the pre-existing `default` network. The libvirt per-domain logs in
`/var/log/libvirt/qemu/` (≈7 KB each) were kept as evidence.

Regression (no acceptance env): `rustphp-project` `php::` 104/0, `rustphp-run` `composer_launcher` 2/0.
