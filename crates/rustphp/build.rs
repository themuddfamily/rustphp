use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let icon = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../packaging/windows/rustphp.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    println!("cargo:rerun-if-env-changed=RUSTPHP_RC");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let rc = out.join("rustphp.rc");
    let path = icon
        .canonicalize()
        .expect("RustPHP Windows icon is missing");
    // Windows canonicalize() uses a verbatim \\?\ prefix, which rc.exe does not
    // accept as an ICON filename. Return it to an ordinary drive or UNC path.
    let path = path.to_string_lossy();
    let regular = if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        path.into_owned()
    };
    let escaped = regular.replace('\\', "\\\\");
    // Version information: what Explorer's Properties > Details, Task Manager and the
    // "Open with" list show for rustphp.exe (without it they fall back to the file name).
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let mut numbers = version
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.parse::<u16>().unwrap_or(0))
        .chain(std::iter::repeat(0));
    let numeric = format!(
        "{},{},{},0",
        numbers.next().unwrap(),
        numbers.next().unwrap(),
        numbers.next().unwrap()
    );
    let script = format!(
        "1 ICON \"{escaped}\"\n\
         1 VERSIONINFO\n\
         FILEVERSION {numeric}\n\
         PRODUCTVERSION {numeric}\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x1L\n\
         BEGIN\n\
         BLOCK \"StringFileInfo\"\n\
         BEGIN\n\
         BLOCK \"040904B0\"\n\
         BEGIN\n\
         VALUE \"CompanyName\", \"RustPHP contributors\\0\"\n\
         VALUE \"FileDescription\", \"RustPHP\\0\"\n\
         VALUE \"FileVersion\", \"{version}\\0\"\n\
         VALUE \"InternalName\", \"rustphp\\0\"\n\
         VALUE \"OriginalFilename\", \"rustphp.exe\\0\"\n\
         VALUE \"ProductName\", \"RustPHP\\0\"\n\
         VALUE \"ProductVersion\", \"{version}\\0\"\n\
         END\n\
         END\n\
         BLOCK \"VarFileInfo\"\n\
         BEGIN\n\
         VALUE \"Translation\", 0x409, 1200\n\
         END\n\
         END\n"
    );
    fs::write(&rc, script).expect("cannot write RustPHP resource script");

    let target = env::var("TARGET").unwrap();
    let resource = if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let res = out.join("rustphp.res");
        let compiler = msvc_resource_compiler();
        compile(
            &compiler,
            &["/nologo", &format!("/fo{}", res.display())],
            &rc,
        );
        res
    } else {
        let object = out.join("rustphp-res.o");
        let compiler = format!(
            "{}-windres",
            target.replace("-pc-windows-gnu", "-w64-mingw32")
        );
        let status = Command::new(&compiler)
            .args([
                "--input",
                rc.to_str().unwrap(),
                "--output",
                object.to_str().unwrap(),
            ])
            .status()
            .unwrap_or_else(|e| panic!("cannot run {compiler} for RustPHP icon: {e}"));
        assert!(
            status.success(),
            "{compiler} failed to compile the RustPHP icon"
        );
        object
    };
    println!("cargo:rustc-link-arg-bin=rustphp={}", resource.display());
}

fn msvc_resource_compiler() -> PathBuf {
    if let Some(override_path) = env::var_os("RUSTPHP_RC") {
        return override_path.into();
    }
    if !cfg!(windows) {
        return "llvm-rc".into();
    }
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return "rc.exe".into();
    }
    if let Some(program_files) =
        env::var_os("ProgramFiles(x86)").or_else(|| env::var_os("ProgramFiles"))
    {
        let sdk = PathBuf::from(program_files).join("Windows Kits/10/bin");
        let mut versions: Vec<PathBuf> = fs::read_dir(&sdk)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        versions.sort();
        versions.reverse();
        let host = env::var("PROCESSOR_ARCHITECTURE").unwrap_or_default();
        let archs = if host.eq_ignore_ascii_case("ARM64") {
            ["arm64", "x64", "x86"]
        } else {
            ["x64", "arm64", "x86"]
        };
        for version in versions.into_iter().chain(std::iter::once(sdk)) {
            for arch in archs {
                let candidate = version.join(arch).join("rc.exe");
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    panic!("Windows SDK resource compiler not found; install the Windows SDK or set RUSTPHP_RC");
}

fn compile(compiler: &Path, args: &[&str], script: &Path) {
    let status = Command::new(compiler)
        .args(args)
        .arg(script)
        .status()
        .unwrap_or_else(|e| panic!("cannot run {} for RustPHP icon: {e}", compiler.display()));
    assert!(
        status.success(),
        "{} failed to compile the RustPHP icon",
        compiler.display()
    );
}
