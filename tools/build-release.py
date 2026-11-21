#!/usr/bin/env python3
"""Build the distributable binary with neutral compiler source paths."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys

project = Path(__file__).resolve().parent.parent
env = os.environ.copy()
if len(sys.argv) == 2:
    env["CARGO_TARGET_DIR"] = str(Path(sys.argv[1]).resolve())
elif len(sys.argv) != 1:
    sys.exit("Usage: build-release.py [target-directory]")

metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--locked"], cwd=project, env=env
))
paths = {
    Path.home(): "/build/home",
    Path(env.get("CARGO_HOME", Path.home() / ".cargo")).resolve(): "/cargo",
}
for package in metadata["packages"]:
    directory = Path(package["manifest_path"]).parent
    paths[directory] = f"/cargo/{package['name']}-{package['version']}"
paths[project] = "/src/undertow"
paths[Path(metadata["target_directory"])] = "/build/target"

# rustc and the C++ preprocessor apply the last matching prefix.
mappings = [f"{path}={paths[path]}" for path in sorted(paths, key=lambda p: len(p.parts))
            if path.is_absolute() and path != Path("/")]
encoded = env.get("CARGO_ENCODED_RUSTFLAGS")
rust_flags = encoded.split("\x1f") if encoded else env.get("RUSTFLAGS", "").split()
env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(
    rust_flags + [f"--remap-path-prefix={mapping}" for mapping in mappings]
)
env["CC_SHELL_ESCAPED_FLAGS"] = "1"
env["CXXFLAGS"] = " ".join(filter(None, [
    env.get("CXXFLAGS", ""),
    shlex.join([f"-ffile-prefix-map={mapping}" for mapping in mappings]),
]))
subprocess.run(["cargo", "build", "--locked", "--release"], cwd=project, env=env, check=True)
