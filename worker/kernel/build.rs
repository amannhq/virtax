use std::path::{Path, PathBuf};
use std::process::Command;

const MODULE: &str = "virtax_host";
const SOURCES: [&str; 3] = ["Kbuild", "c", "zig"];
const HEADERS: &str = "VIRTAX_KERNEL_HEADERS";
/// Set to 1 by the module's test rigs only: the module is built with the
/// parameters its tests drive (`fail_writebacks`, `hold_writebacks`). Unset,
/// it has neither; a release never sets it.
const TEST_HOOKS: &str = "VIRTAX_MODULE_TEST_HOOKS";
/// The largest stack frame any function of the module may have, in bytes:
/// the kernels' own CONFIG_FRAME_WARN. A fault may run the module deep in a
/// system call's own stack, and its Zig part is compiled where no
/// -Wframe-larger-than reaches, so every build reads the frames from the
/// module it made and fails on a larger one.
const MOST_FRAME: u64 = 1024;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo::rerun-if-env-changed={HEADERS}");
    println!("cargo::rerun-if-env-changed={TEST_HOOKS}");
    let hooks = match std::env::var_os(TEST_HOOKS) {
        None => false,
        Some(set) if set == "1" => true,
        Some(other) => {
            return Err(format!("{TEST_HOOKS} is 1 or unset, not {}", other.display()).into());
        }
    };
    let out = PathBuf::from(std::env::var("OUT_DIR")?).join("module");
    std::fs::create_dir_all(&out)?;
    for source in SOURCES {
        println!("cargo::rerun-if-changed={source}");
        copy(Path::new(source), &out.join(source))?;
    }
    for stale in [
        "host.o",
        ".host.o.cmd",
        "host.o.zig.bc",
        "host.o.ll",
        "host.o.attributed.ll",
    ] {
        match std::fs::remove_file(out.join(stale)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    let started = std::time::SystemTime::now();
    let headers = headers()?;
    for built in ["include/config/kernel.release", "Module.symvers"] {
        println!("cargo::rerun-if-changed={}", headers.join(built).display());
    }
    let clang = clang_version()?;
    let status = Command::new("make")
        .arg("-C")
        .arg(&headers)
        .arg(format!("M={}", out.display()))
        .arg(format!("LLVM=-{}", clang.major))
        .args([
            "CONFIG_CC_IS_GCC=",
            "CONFIG_CC_IS_CLANG=y",
            "CONFIG_GCC_VERSION=0",
            "CONFIG_UBSAN_BOUNDS_STRICT=",
            "CONFIG_FTRACE_MCOUNT_USE_CC=",
            "CONFIG_CC_IMPLICIT_FALLTHROUGH=-Wimplicit-fallthrough",
            "delay-objtool=y",
        ])
        .arg(format!("CONFIG_CLANG_VERSION={}", clang.number()))
        // Always on the command line, so that the builder's environment
        // cannot set it: empty unless the rig asked for the test hooks.
        .arg(format!(
            "VIRTAX_TEST_HOOKS={}",
            if hooks { "y" } else { "" }
        ))
        .arg("modules")
        .status()?;
    if !status.success() {
        return Err(format!(
            "building {MODULE} against {} failed: {status}",
            headers.display()
        )
        .into());
    }
    let zig = out.join("host.o");
    let compiled = std::fs::metadata(&zig)
        .and_then(|zig| zig.modified())
        .map_err(|error| {
            format!(
                "the Zig part of {MODULE} was not compiled ({}): {error}",
                zig.display()
            )
        })?;
    if compiled < started {
        return Err(format!(
            "the Zig part of {MODULE} ({}) is older than this build",
            zig.display()
        )
        .into());
    }
    let module = out.join(format!("{MODULE}.ko"));
    if !module.exists() {
        return Err(format!("{} was not built", module.display()).into());
    }
    let larger = larger_frames(&module, clang.major)?;
    if !larger.is_empty() {
        return Err(format!(
            "{} has functions whose stack frame is larger than {MOST_FRAME} bytes: {}",
            module.display(),
            larger
                .iter()
                .map(|(name, bytes)| format!("{name} {bytes}"))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .into());
    }
    Ok(())
}

/// Each function of `module` whose frame, the stack its prologue takes with
/// `sub $N,%rsp` before any call, jump or return, is larger than
/// [`MOST_FRAME`], with its size.
fn larger_frames(
    module: &Path,
    llvm: u32,
) -> Result<Vec<(String, u64)>, Box<dyn std::error::Error>> {
    let disassembled = [
        format!("llvm-objdump-{llvm}"),
        "llvm-objdump".to_owned(),
        "objdump".to_owned(),
    ]
    .iter()
    .find_map(|tool| {
        Command::new(tool)
            .args(["-d", "--no-show-raw-insn"])
            .arg(module)
            .output()
            .ok()
            .filter(|output| output.status.success())
    })
    .ok_or("no objdump here reads the module's frames (llvm-objdump or objdump)")?;
    let text = String::from_utf8(disassembled.stdout)?;
    let mut larger = Vec::new();
    let mut read = 0;
    let mut function: Option<&str> = None;
    for line in text.lines() {
        if let Some(name) = line
            .strip_suffix(">:")
            .and_then(|head| head.split_once(" <"))
            .map(|(_, name)| name)
        {
            function = Some(name);
            continue;
        }
        let Some(name) = function else { continue };
        // objdump says `sub $0x20,%rsp`, llvm-objdump `subq $0x20, %rsp`.
        let instruction: String = line
            .split_once(':')
            .map_or("", |(_, rest)| rest)
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        if let Some(bytes) = instruction
            .strip_prefix("subq")
            .or_else(|| instruction.strip_prefix("sub"))
            .and_then(|rest| rest.strip_prefix("$0x"))
            .and_then(|rest| rest.strip_suffix(",%rsp"))
            .and_then(|hex| u64::from_str_radix(hex, 16).ok())
        {
            read += 1;
            if bytes > MOST_FRAME {
                larger.push((name.to_owned(), bytes));
            }
            function = None;
        } else if ["call", "jmp", "ret", "j"]
            .iter()
            .any(|ends| instruction.starts_with(ends))
        {
            function = None;
        }
    }
    if read == 0 {
        return Err(format!(
            "no stack frame was read from {}: the disassembly is not in a form this build knows",
            module.display()
        )
        .into());
    }
    Ok(larger)
}

fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return std::fs::copy(from, to).map(drop);
    }
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        copy(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

fn headers() -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(chosen) = std::env::var_os(HEADERS) {
        return Ok(PathBuf::from(chosen));
    }
    let running = std::fs::read_to_string("/proc/sys/kernel/osrelease")?;
    let modules = Path::new("/lib/modules");
    let own = modules.join(running.trim()).join("build");
    if own.exists() {
        return Ok(own);
    }
    let mut installed: Vec<PathBuf> = std::fs::read_dir(modules)?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("build"))
        .filter(|build| build.exists())
        .collect();
    installed.sort();
    installed.pop().ok_or_else(|| {
        format!(
            "no kernel headers under {}; set {HEADERS}",
            modules.display()
        )
        .into()
    })
}

struct Clang {
    major: u32,
    minor: u32,
    patch: u32,
}

impl Clang {
    fn number(&self) -> u32 {
        self.major * 10000 + self.minor * 100 + self.patch
    }
}

fn clang_version() -> Result<Clang, Box<dyn std::error::Error>> {
    let output = Command::new("zig").args(["cc", "--version"]).output()?;
    let text = String::from_utf8(output.stdout)?;
    let version = text
        .split_whitespace()
        .skip_while(|word| *word != "version")
        .nth(1)
        .ok_or("zig cc does not say its clang version")?;
    let mut parts = version.split('.').map(str::parse::<u32>);
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch))) => Ok(Clang {
            major,
            minor,
            patch,
        }),
        _ => Err(format!("cannot read the clang version {version}").into()),
    }
}
