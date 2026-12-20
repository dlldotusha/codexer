"""Build a Linux release from Ubuntu with rustup and ziglang==0.14.1."""

import argparse
import os
from pathlib import Path
import shlex
import subprocess
import tempfile

import ziglang


# Rust target name -> Zig architecture and baseline ISA for C objects in ring.
CPUS = {
    "x86_64": ("x86_64", "baseline"),
    "aarch64": ("aarch64", "baseline"),
    "riscv64gc": ("riscv64", "generic_rv64+m+a+f+d+c"),
    "i686": ("x86", "pentium4"),
    "armv7": ("arm", "generic+v7a+vfp3+d32"),
    "arm": ("arm", "arm1176jzf_s"),
    "loongarch64": ("loongarch64", "baseline"),
    "powerpc64": ("powerpc64", "baseline"),
    "powerpc64le": ("powerpc64le", "baseline"),
}
TARGETS = {
    f"{arch}-unknown-linux-{abi}": (arch, abi)
    for arch in CPUS
    for abi in (("musleabihf", "musleabi") if arch in ("arm", "armv7") else
                ("gnu", "musl") if arch in ("x86_64", "aarch64", "riscv64gc") else ("musl",))
}


def wrapper(path, command):
    # Rust requests a GNU ld workaround which Zig 0.14 does not parse.
    path.write_text(
        '#!/bin/bash\n'
        'args=()\n'
        'for arg; do\n'
        '  if [[ $arg != -Wl,--fix-cortex-a53-843419 ]]; then args+=("$arg"); fi\n'
        'done\n'
        f'exec {shlex.join(command)} "${{args[@]}}"\n'
    )
    path.chmod(0o755)
    return str(path)


def build(target, work):
    arch, abi = TARGETS[target]
    cpu, baseline = CPUS[arch]
    zig = str(Path(ziglang.__file__).parent / "zig")
    libc = "gnu.2.27" if abi == "gnu" else abi
    cc = wrapper(work / "cc", [zig, "cc", "-target", f"{cpu}-linux-{libc}", f"-mcpu={baseline}"])
    ar = wrapper(work / "ar", [zig, "ar"])
    key = target.replace("-", "_")
    prefix = f"CARGO_TARGET_{key.upper()}"
    env = os.environ.copy()
    # cc-rs would otherwise add a second, incompatible --target to Zig.
    env["CRATE_CC_NO_DEFAULTS"] = "1"
    env[f"CC_{key}"] = cc
    env[f"AR_{key}"] = ar
    env[f"CFLAGS_{key}"] = "-Os -fPIC -ffunction-sections -fdata-sections"
    if abi == "gnu":
        env[f"{prefix}_LINKER"] = cc
    else:
        # Use the target's own musl CRT and libc shipped by rustup.
        sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
        host = subprocess.check_output(["rustc", "-vV"], text=True).split("host: ")[1].splitlines()[0]
        linker = Path(sysroot) / "lib" / "rustlib" / host / "bin" / "rust-lld"
        env[f"{prefix}_LINKER"] = str(linker.resolve(strict=True))
        env[f"{prefix}_RUSTFLAGS"] = "-Ctarget-feature=+crt-static"
    command = ["cargo", "build", "--release", "--locked", "--target", target]
    subprocess.run(command + ["--bin", "codexer"], env=env, check=True)
    env["CODEXER_PAYLOAD"] = str(Path(env.get("CARGO_TARGET_DIR", "target")).resolve()
                                 / target / "release" / "codexer")
    subprocess.run(command + ["--bin", "codexer-setup", "--features", "installer"],
                   env=env, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TARGETS)
    with tempfile.TemporaryDirectory() as work:
        build(parser.parse_args().target, Path(work))
