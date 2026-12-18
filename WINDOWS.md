# Build RustPHP for Windows from WSL

Build a native 64-bit Windows executable entirely inside WSL or Linux using
Rust and MinGW. The build uses Linux tools and does not require Visual Studio,
a Windows SDK, or a Windows build runner. The resulting executable runs on
Windows without WSL or Rust installed.

## Install the build tools

Run these commands inside an Ubuntu or Debian WSL terminal. Rust and Cargo
must already be installed through [rustup](https://rustup.rs/).

```bash
sudo apt-get update
sudo apt-get install -y mingw-w64 zip
rustup target add x86_64-pc-windows-gnu
```

MinGW provides a compiler, linker, and Windows libraries that run on Linux.
The Rust target supplies the Windows standard library. See the official
[Rust Windows GNU target documentation](https://doc.rust-lang.org/rustc/platform-support/windows-gnu.html)
and [MinGW setup instructions](https://www.mingw-w64.org/getting-started/debian/).

## Build and package the executable

From this repository in WSL:

```bash
cd /root/rustphp
./scripts/build-windows.sh
```

Adjust the repository path if your checkout is elsewhere. The first build
takes longer while Cargo downloads and compiles dependencies. Later builds
reuse the compiled dependencies.

The script builds the `rustphp` package in release mode for
`x86_64-pc-windows-gnu`, removes debug information from the packaged copy, and
creates these outputs:

| Path | Contents |
| --- | --- |
| `target/windows-portable/rustphp.exe` | Windows executable ready to copy |
| `target/rustphp-windows-x86_64.zip` | Portable distribution containing the executable and any required MinGW runtime DLLs |
| `target/x86_64-pc-windows-gnu/release/rustphp.exe` | Original release executable with debug information |

If `CARGO_TARGET_DIR` is set, the outputs go under that directory instead of
`target`. The script reports the output paths and imported DLLs when it finishes.
Run `./scripts/build-windows.sh --help` for setup and usage information.

## Run the program on Windows

Copy the ZIP to a Windows folder, extract it, and double-click `rustphp.exe`.
Windows release builds open the GUI without an accompanying console window.
Debug builds retain the console for development. Release logs are written to
`log/rustphp.log` under the configuration directory.
For example, copy it into your Windows Downloads folder from WSL:

```bash
cp target/rustphp-windows-x86_64.zip /mnt/c/Users/YOUR_NAME/Downloads/
```

Replace `YOUR_NAME` with your Windows account folder name. Keep any DLLs in
the ZIP beside the executable. Windows system DLLs are supplied by Windows
and are not included in the package.

For local PHP scripts, install PHP CLI on Windows and select `php.exe` in
Settings › PHP. Configure Composer under Settings › PHP › Composer. The ZIP
includes neither tool. Install Git on Windows if you use local Git integration.
For projects running in WSL, choose a WSL interpreter instead.

The executable can run without an installer, but settings and logs normally
live under the user's configuration directory. Set `RUSTPHP_CONFIG_DIR` to a
writable directory before launching if you need a different settings location.
The ZIP is a portable executable package; it does not create Start menu
shortcuts or an uninstaller.

## Starting without a working OpenGL driver

If the IDE cannot initialize OpenGL, it retries once using the Direct3D 12
CPU adapter (WARP). To select this path directly, run
`rustphp.exe --software-rendering` or enable **Use software rendering** under
Settings › Appearance and restart. This requires an available Direct3D 12
software adapter. If the retry fails, the IDE reports the error and stops.

The Windows packaging workflow checks both startup modes before adding Mesa.
On December 16, 2026, [Windows Server 2025 acceptance](https://github.com/themuddfamily/rustphp/actions/runs/49781435641)
captured both forced mode and an automatic retry after OpenGL initialization
failed. Both used the Microsoft Basic Render Driver (DX12 CPU). The same
packages passed 26 checks. Production Authenticode signing remains pending.
[Native Arm64 MSIX acceptance](https://github.com/themuddfamily/rustphp/actions/runs/49772820286)
also passed installation, identity, CLI launch and removal with a test certificate.

## Windows release packages

RustPHP is available for free on the [Microsoft Store](https://apps.microsoft.com/detail/9n1dzvsm34k6).
The Store handles updates for Store installations. Standalone builds use GitHub Releases.

The [Windows packaging guide](packaging/README.md#windows) covers the MSVC
builds for x64 and Arm64, including installers, portable ZIPs and Microsoft
Store packages. The [release workflow](.github/workflows/release.yml) describes
those builds. Its jobs are disabled and tags do not publish a release.
Use the MinGW script above for a local x64 ZIP.

The [standalone signing procedure](packaging/README.md#sign-standalone-windows-packages)
uses an installed Authenticode certificate and a timestamp service. The
[Arm64 workflow](.github/workflows/accept-windows-arm64-msix.yml) now covers
portable GUI startup, MSI and Inno installation and removal as well as MSIX.
[All four formats passed on Windows on Arm](https://github.com/themuddfamily/rustphp/actions/runs/50316762850)
on December 18, 2026. That run used a test certificate for MSIX.

## Check the build

These checks run entirely inside WSL:

```bash
file target/windows-portable/rustphp.exe
unzip -t target/rustphp-windows-x86_64.zip
x86_64-w64-mingw32-objdump -p target/windows-portable/rustphp.exe |
    awk '/DLL Name:/ {print $3}'
```

`file` should report a `PE32+` executable for Windows on x86-64. These checks
verify the file format, archive integrity, and DLL imports. They do not test
the Windows GUI, PHP execution, or other runtime behavior. Test those on
Windows before distributing a release; Wine can also provide an initial
runtime check inside Linux.

If the script reports a missing tool or Rust target, repeat the setup commands
above. A normal `cargo build --release` inside WSL builds the Linux version;
use the script to produce the Windows package.
