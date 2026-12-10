#!/usr/bin/env python3
"""Package a pinned GGUF model and a native llama-completion executable."""

import argparse
from dataclasses import dataclass
import hashlib
import io
import os
from pathlib import Path
import stat
import struct
import subprocess
import tarfile
import tempfile


APP = Path(__file__).resolve().parents[1]
LLAMA_COMMIT = "1579b02545274244eb159d204218d8dfab37baf0"
TARGETS = ("windows-x86_64", "windows-aarch64", "macos-x86_64", "macos-aarch64")
MAX_ARCHIVE = 8 * 1024**3
MAX_RUNNER = 64 * 1024**2
MAX_LICENSE = 128 * 1024


@dataclass(frozen=True)
class Model:
    directory: str
    filename: str
    title: str
    source: str
    revision: str
    checksum: str


MODELS = {
    "0.5b": Model(
        "qwen2.5-0.5b", "qwen2.5-0.5b-instruct-q4_k_m.gguf", "Qwen2.5-0.5B",
        "Qwen/Qwen2.5-0.5B-Instruct-GGUF", "9217f5db79a29953eb74d5343926648285ec7e67",
        "74a4da8c9fdbcd15bd1f6d01d621410d31c6fc00986f5eb687824e7b93d7a9db",
    ),
    "1.5b": Model(
        "qwen2.5-1.5b", "qwen2.5-1.5b-instruct-q4_k_m.gguf", "Qwen2.5-1.5B",
        "Qwen/Qwen2.5-1.5B-Instruct-GGUF", "91cad51170dc346986eccefdc2dd33a9da36ead9",
        "6a1a2eb6d15622bf3c96857206351ba97e1af16c30d7a74ee38970e434e9407e",
    ),
    "4b": Model(
        "qwen3-4b-instruct-2507", "Qwen_Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
        "Qwen3-4B-Instruct-2507",
        "bartowski/Qwen_Qwen3-4B-Instruct-2507-GGUF", "ae44f08e1392f39c0e474af10c3ff8355c8b6688",
        "2fde00ce69dd4899c70d020845e2638353015bba0fdf161b3eb965f2bca4464e",
    ),
}


class HashingReader:
    def __init__(self, source):
        self.source = source
        self.digest = hashlib.sha256()

    def read(self, size):
        chunk = self.source.read(size)
        self.digest.update(chunk)
        return chunk


def member(name, size=0, *, directory=False, executable=False):
    path = f"inference/{name}" if name else "inference"
    item = tarfile.TarInfo(path)
    item.size = size
    item.mode = 0o755 if directory or executable else 0o644
    if directory:
        item.type = tarfile.DIRTYPE
    return item


def require_pinned_source(source):
    def git(*arguments):
        return subprocess.check_output(
            ["git", "-C", str(source), *arguments], stderr=subprocess.STDOUT, text=True,
        ).strip()

    if git("rev-parse", "HEAD") != LLAMA_COMMIT or git("status", "--porcelain"):
        raise ValueError(f"Use a clean llama.cpp v1.1.1 checkout at {LLAMA_COMMIT}")


def verify_runner(file, length, platform, architecture):
    header = file.read(64)
    valid = False
    if platform == "windows" and len(header) == 64 and header[:2] == b"MZ":
        offset = struct.unpack_from("<I", header, 60)[0]
        if 64 <= offset <= length - 26:
            file.seek(offset)
            pe = file.read(26)
            if len(pe) == 26 and pe[:4] == b"PE\0\0":
                machine = struct.unpack_from("<H", pe, 4)[0]
                optional_size, flags, magic = struct.unpack_from("<HHH", pe, 20)
                valid = (
                    machine == {"x86_64": 0x8664, "aarch64": 0xAA64}[architecture]
                    and flags & 0x3002 == 2
                    and magic == 0x20B
                    and 112 <= optional_size <= length - offset - 24
                )
    elif platform == "macos" and len(header) >= 32:
        magic, cpu, subtype, kind = struct.unpack_from("<IIII", header)
        expected_cpu = {"x86_64": (0x01000007, 3), "aarch64": (0x0100000C, 0)}[architecture]
        valid = (
            magic == 0xFEEDFACF
            and (cpu, subtype & 0x00FFFFFF) == expected_cpu
            and kind == 2
        )
    if not valid:
        raise ValueError(f"Use a native {platform}-{architecture} llama-completion executable")
    file.seek(0)


def add_file(archive, name, path, limit, *, runner_target=None):
    with path.open("rb") as file:
        metadata = os.fstat(file.fileno())
        if not stat.S_ISREG(metadata.st_mode) or not 0 < metadata.st_size <= limit:
            raise ValueError(f"Invalid input file size or type: {path}")
        if runner_target:
            verify_runner(file, metadata.st_size, *runner_target)
        reader = HashingReader(file)
        archive.addfile(member(name, metadata.st_size, executable=bool(runner_target)), reader)
        return reader.digest.hexdigest()


def add_bytes(archive, name, data):
    archive.addfile(member(name, len(data)), io.BytesIO(data))
    return hashlib.sha256(data).hexdigest()


def package(source, runner, target, model, model_root, output_directory):
    require_pinned_source(source)
    platform, architecture = target.split("-")
    platform_title = {"windows": "Windows", "macos": "macOS"}[platform]
    runner_name = "llama-completion.exe" if platform == "windows" else "llama-completion"
    notice = (
        f"Typologue offline inference companion for {platform_title} {architecture}\n"
        f"Engine from https://github.com/ggml-org/llama.cpp/tree/{LLAMA_COMMIT}\n"
        f"Model from https://huggingface.co/{model.source}/tree/{model.revision}\n"
        f"Weights file {model.filename}\n"
    ).encode("ascii")
    weights = model_root / model.directory / model.filename
    licenses = {
        "licenses/Qwen.txt": weights.with_name("LICENSE"),
        "licenses/cpp-httplib.txt": source / "vendor/cpp-httplib/LICENSE",
        "licenses/llama.cpp.txt": source / "LICENSE",
        "licenses/nlohmann-json.txt": source / "licenses/LICENSE-jsonhpp",
    }
    output_directory.mkdir(parents=True, exist_ok=True)
    destination = output_directory / f"Typologue_Inference_{model.title}_{target}.tar"
    with tempfile.TemporaryDirectory(prefix=".typologue-inference-", dir=output_directory) as stage:
        output = Path(stage) / "release.tar"
        with tarfile.open(output, "w", format=tarfile.USTAR_FORMAT) as archive:
            archive.addfile(member("", directory=True))
            archive.addfile(member("licenses", directory=True))
            checksums = {"NOTICE.txt": add_bytes(archive, "NOTICE.txt", notice)}
            checksums[runner_name] = add_file(
                archive, runner_name, runner, MAX_RUNNER, runner_target=(platform, architecture),
            )
            for name, path in licenses.items():
                checksums[name] = add_file(archive, name, path, MAX_LICENSE)
            model_digest = add_file(archive, "model.gguf", weights, MAX_ARCHIVE - 1)
            if model_digest != model.checksum:
                raise ValueError(f"SHA-256 mismatch for {weights}")
            checksums["model.gguf"] = model_digest
            sums = "".join(f"{digest}  {name}\n" for name, digest in sorted(checksums.items()))
            add_bytes(archive, "SHA256SUMS", sums.encode("ascii"))
        if output.stat().st_size > MAX_ARCHIVE:
            raise ValueError("The archive exceeds Typologue's 8 GiB resource limit")
        os.replace(output, destination)
    return destination


def default_models_directory():
    override = os.environ.get("TYPOLOGUE_MODELS_DIR")
    if override:
        return Path(override)
    sibling = APP.parent / "resources/language-models"
    if sibling.is_dir():
        return sibling
    return APP.parent / "typologue-resources/language-models"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path, help="Pinned llama.cpp source checkout")
    parser.add_argument("--runner", required=True, type=Path, help="Built native llama-completion executable")
    parser.add_argument("--target", required=True, choices=TARGETS)
    parser.add_argument("--tier", choices=MODELS, default="1.5b")
    parser.add_argument("--models-directory", type=Path, default=default_models_directory())
    parser.add_argument("--output-directory", type=Path, default=APP / "artifacts/desktop-inference")
    args = parser.parse_args()
    try:
        archive = package(
            args.source, args.runner, args.target, MODELS[args.tier], args.models_directory,
            args.output_directory,
        )
    except subprocess.CalledProcessError as error:
        parser.exit(2, f"{error.output.strip()}\n")
    except (OSError, ValueError) as error:
        parser.exit(2, f"{error}\n")
    print(f"Desktop inference companion: {archive}")


if __name__ == "__main__":
    main()
