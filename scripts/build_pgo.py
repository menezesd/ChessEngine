#!/usr/bin/env python3
"""Build an optional profile-guided release engine for the current host."""

import argparse
import os
from pathlib import Path
from random import Random
import shlex
import shutil
import subprocess
from tempfile import TemporaryDirectory

import chess
import chess.engine

ROOT = Path(__file__).resolve().parents[1]
SUITES = ("wac_all", "sts_all", "endgame", "tactics_xinyangz_sample")


def training_positions():
    rng = Random(913333)
    boards = []
    for name in SUITES:
        rows = (ROOT / "tests" / "data" / f"{name}.epd").read_text().splitlines()
        rng.shuffle(rows)
        sample = []
        for row in rows:
            try:
                board, _ = chess.Board.from_epd(row)
            except ValueError:
                continue
            if board.is_valid() and not board.is_game_over():
                sample.append(board)
            if len(sample) == 75:
                break
        if not sample:
            raise ValueError(f"No valid training positions in {name}")
        boards.extend(sample)
    rng.shuffle(boards)
    return boards


def collect_profile(binary, raw_profile):
    env = dict(os.environ, LLVM_PROFILE_FILE=str(raw_profile))
    env.pop("SEARCH_STYLE", None)
    with chess.engine.SimpleEngine.popen_uci(binary, env=env) as engine:
        engine.configure({"Hash": 16, "Threads": 1})
        for index, board in enumerate(training_positions()):
            game = object()
            result = engine.play(board, chess.engine.Limit(nodes=120_000), game=game)
            if result.move is None or result.move not in board.legal_moves:
                raise ValueError(f"Invalid profiling move in {board.fen()}")
            if index % 3 == 0:
                board.push(result.move)
                if not board.is_game_over():
                    reply = engine.play(board, chess.engine.Limit(nodes=90_000), game=game)
                    if reply.move is None or reply.move not in board.legal_moves:
                        raise ValueError(f"Invalid profiling reply in {board.fen()}")
        # LLVM flushes the counters on normal exit.
        engine.quit()


def build(target, build_dir, flag):
    env = dict(os.environ, CARGO_TARGET_DIR=str(build_dir))
    if "CARGO_ENCODED_RUSTFLAGS" in env:
        flags = [value for value in env["CARGO_ENCODED_RUSTFLAGS"].split("\x1f") if value]
    else:
        flags = shlex.split(env.get("RUSTFLAGS", ""))
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([*flags, flag])
    subprocess.run(
        ["cargo", "build", "--release", "--target", target, "--bin", "chess_engine"],
        cwd=ROOT,
        env=env,
        check=True,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output-dir", type=Path, default=ROOT / "target" / "pgo")
    args = parser.parse_args()

    version = subprocess.check_output(["rustc", "-vV"], text=True, cwd=ROOT)
    host = next(
        line.removeprefix("host: ")
        for line in version.splitlines()
        if line.startswith("host: ")
    )
    sysroot = Path(
        subprocess.check_output(["rustc", "--print", "sysroot"], text=True, cwd=ROOT).strip()
    )
    suffix = ".exe" if os.name == "nt" else ""
    profdata = sysroot / "lib" / "rustlib" / host / "bin" / f"llvm-profdata{suffix}"
    if not profdata.is_file():
        parser.error("llvm-profdata is missing from the active toolchain. Install llvm-tools-preview.")

    output = args.output_dir.resolve()
    output.mkdir(parents=True, exist_ok=True)
    name = f"chess_engine{suffix}"
    with TemporaryDirectory(prefix="build-", dir=output) as temporary:
        work = Path(temporary)
        raw = work / "engine.profraw"
        profile = work / "engine.profdata"
        build_dir = work / "cargo"
        binary = build_dir / host / "release" / name

        build(host, build_dir, f"-Cprofile-generate={work}")
        collect_profile(binary, raw)
        if not raw.is_file() or raw.stat().st_size == 0:
            raise RuntimeError("The engine did not produce a profiling file")
        subprocess.run([profdata, "merge", "-o", profile, raw], check=True)
        summary = subprocess.check_output([profdata, "show", profile], text=True)
        if "Instrumentation level: IR" not in summary or "Total functions: 0" in summary:
            raise RuntimeError("LLVM did not produce a usable IR profile")

        build(host, build_dir, f"-Cprofile-use={profile}")
        staged = work / name
        shutil.copy2(binary, staged)
        staged.replace(output / name)
    print(output / name)


if __name__ == "__main__":
    main()
