#!/usr/bin/env python3
"""Compare Typologue's local sentence providers on the same offline inputs."""

import argparse
from contextlib import contextmanager
from hashlib import file_digest
import json
import os
from pathlib import Path
import shlex
import socket
import subprocess
from tempfile import TemporaryDirectory
import time


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "resources/scripts/ctranslate2_sentence.py"
FIXTURES = ROOT / "resources/language-packs/definitions/shared/fixtures/sentence-translation.json"
PROVENANCE = {"opus": "dedicatedModel", "qwen-0.5b": "localModel", "qwen-1.5b": "localModel"}


def file_identity(path):
    with path.open("rb") as file:
        return {"bytes": path.stat().st_size, "sha256": file_digest(file, "sha256").hexdigest()}


@contextmanager
def engine(args, profile, variables):
    environment = {key: value for key, value in os.environ.items() if not key.startswith("TYPOLOGUE_")}
    process = subprocess.Popen(
        [args.daemon, "--pack", args.pack, "--data-dir", profile],
        env={**environment, **variables}, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
        encoding="utf-8",
    )
    next_id = 0

    def call(operation, payload=None):
        nonlocal next_id
        next_id += 1
        request = {"version": 1, "id": str(next_id), "request": {"operation": operation, "payload": payload}}
        process.stdin.write(json.dumps(request) + "\n")
        process.stdin.flush()
        response = json.loads(process.stdout.readline())
        if response.get("id") != request["id"] or "result" not in response:
            raise RuntimeError(f"{operation}: {response}")
        return response["result"]

    try:
        yield call
    finally:
        process.stdin.close()
        try:
            process.wait(timeout=20)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        process.stdout.close()
        if process.returncode != 0:
            raise RuntimeError(f"daemon exited with {process.returncode}")


def provider_setup(args, profile, provider):
    measures = profile / "runner-metrics"
    launcher = profile / "timed-runner"
    if provider == "opus":
        command = shlex.quote(str(args.python))
        version_argument = "3"
        variables = {"TYPOLOGUE_TRANSLATION_DIR": str(args.models), "TYPOLOGUE_TRANSLATION_RUNNER": str(launcher),
                     "TYPOLOGUE_TRANSLATION_SCRIPT": str(SCRIPT)}
    else:
        model = args.qwen_small if provider == "qwen-0.5b" else args.qwen_large
        command = shlex.quote(str(args.llama))
        version_argument = "1"
        variables = {"TYPOLOGUE_MODEL": str(model), "TYPOLOGUE_LLAMA_COMPLETION": str(launcher),
                     "TYPOLOGUE_INFERENCE_THREADS": "2"}
    launcher.write_text(
        f'#!/bin/sh\nif [ "${{{version_argument}:-}}" = "--version" ]; then exec ' + command + ' "$@"; fi\n'
        + "exec /usr/bin/time -f '%e %M' -a -o " + shlex.quote(str(measures)) + " " + command + ' "$@"\n',
        encoding="utf-8",
    )
    launcher.chmod(0o700)
    measures.touch()
    return variables, measures


def metrics(path):
    result = []
    for line in path.read_text(encoding="utf-8").splitlines():
        fields = line.split()
        if len(fields) == 2:
            result.append({"seconds": float(fields[0]), "peakRssKiB": int(fields[1])})
    return result


def translate(call, request, provider):
    started = time.monotonic()
    while True:
        rows = call("sentenceTranslations", request)
        if all(row["state"] != "pending" for row in rows):
            break
        if time.monotonic() - started > 90:
            raise TimeoutError(request)
        time.sleep(0.025)
    for row in rows:
        if row["state"] == "ready" and row["provenance"]["kind"] != PROVENANCE[provider]:
            raise RuntimeError(f"unexpected provider for {request}: {row}")
    return rows, round(time.monotonic() - started, 4)


def run_provider(args, fixtures, provider):
    with TemporaryDirectory(prefix="typologue-translation-eval-") as directory:
        profile = Path(directory)
        variables, measures = provider_setup(args, profile, provider)
        records = []
        with engine(args, profile, variables) as call:
            if call("library")["canAnalyze"] != (provider != "opus"):
                raise RuntimeError(f"wrong runtime configuration for {provider}")
            for direction, examples in fixtures.items():
                source, target = direction.split("-", 1)
                for example in examples:
                    identity = direction + ":" + example["id"]
                    imported = call("importArticle", {"requestId": direction + "-" + example["id"], "language": source,
                                    "source": {"kind": "text", "text": example["text"]}})
                    selection = {**imported["selection"], "trackId": direction}
                    sentences = call("open", selection)["lesson"]["sentences"]
                    request = {"source": {"kind": "study", "selection": selection}, "reference": target,
                               "indexes": list(range(len(sentences)))}
                    previous = len(metrics(measures))
                    rows, seconds = translate(call, request, provider)
                    runs = metrics(measures)[previous:]
                    if len(rows) != len(sentences) or len(runs) < sum(row["state"] == "ready" for row in rows):
                        raise RuntimeError(f"missing cold inference for {provider}, {identity}")
                    records.append({"id": identity, "sentences": [row["text"] for row in sentences],
                                    "request": request, "output": rows, "seconds": seconds, "runs": runs})
                    print(provider, identity, seconds, [row["state"] for row in rows], flush=True)
        previous = metrics(measures)
        with engine(args, profile, variables) as call:
            call("library")
            for record in records:
                if all(row["state"] == "ready" for row in record["output"]):
                    rows, seconds = translate(call, record["request"], provider)
                    if rows != record["output"]:
                        raise RuntimeError(f"cache changed after restart: {record['id']}")
                    record["reopenedSeconds"] = seconds
                del record["request"]
        if metrics(measures) != previous:
            raise RuntimeError(f"reopening {provider} reran a completed translation")
        return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("daemon", "pack", "llama", "qwen-small", "qwen-large", "python", "models", "output"):
        parser.add_argument(f"--{option}", type=Path, required=True)
    parser.add_argument("--fixtures", type=Path, default=FIXTURES)
    parser.add_argument("--rounds", type=int, choices=(1, 2), default=2)
    args = parser.parse_args()
    for key, value in vars(args).items():
        if isinstance(value, Path):
            setattr(args, key, value.absolute())
    if {name for _, name in socket.if_nameindex()} != {"lo"}:
        parser.error("run in an offline Linux network namespace, for example with unshare -Urn")
    fixtures = json.loads(args.fixtures.read_text(encoding="utf-8"))
    report = {
        "fixtures": fixtures,
        "artifacts": {"daemon": file_identity(args.daemon), "llama": file_identity(args.llama),
                      "qwen-0.5b": file_identity(args.qwen_small), "qwen-1.5b": file_identity(args.qwen_large),
                      "opus": {direction: {file.name: file_identity(file) for file in
                                           sorted((args.models / direction).iterdir())
                                           if file.name != "LICENSE" and file.suffix in (".bin", ".json", ".spm")}
                               for direction in fixtures}},
        "opusVersion": subprocess.check_output([args.python, "-I", SCRIPT, "--version"], text=True).strip(),
        "rounds": [],
    }
    providers = list(PROVENANCE)
    for run in range(args.rounds):
        order = providers if run % 2 == 0 else list(reversed(providers))
        report["rounds"].append({provider: run_provider(args, fixtures, provider) for provider in order})
        args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
