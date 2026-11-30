#!/usr/bin/env python3
"""Play a reproducible, color-paired match between two NNUE files."""
from __future__ import annotations

import argparse
from contextlib import ExitStack
import random

import chess
import chess.engine


DEFAULT_OPENINGS = (
    "startpos",
    "e2e4 e7e5 g1f3 b8c6",
    "d2d4 d7d5 c2c4 e7e6",
    "c2c4 e7e5 b1c3 b8c6",
    "e2e4 c7c5 g1f3 d7d6",
    "g1f3 d7d5 c2c4 e7e6",
)


def opening_board(opening: str) -> chess.Board:
    board = chess.Board()
    if opening != "startpos":
        for move in opening.split():
            board.push_uci(move)
    return board


def candidate_score(result: str, a_white: bool) -> float:
    if result in ("1/2-1/2", "*"):
        return 0.5
    return float(result == ("1-0" if a_white else "0-1"))


def play_game(
    board: chess.Board,
    white: chess.engine.SimpleEngine,
    black: chess.engine.SimpleEngine,
    limit: chess.engine.Limit,
    plies: int,
) -> str:
    game = object()
    for _ in range(plies):
        if board.is_game_over(claim_draw=True):
            break
        engine = white if board.turn == chess.WHITE else black
        move = engine.play(board, limit, game=game).move
        if move is None:
            raise chess.engine.EngineError("engine returned no move in a live position")
        board.push(move)
    return board.result(claim_draw=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", default="target/release/chess_engine")
    parser.add_argument("--net-a", required=True)
    parser.add_argument("--net-b", required=True)
    parser.add_argument("--games", type=int, default=12, help="positive, even number of games")
    parser.add_argument("--movetime", type=int, default=100, help="milliseconds per move")
    parser.add_argument("--plies", type=int, default=60, help="maximum plies after the opening")
    parser.add_argument("--seed", type=int, default=1, help="seed for opening selection")
    parser.add_argument("--opening", nargs="+", metavar="MOVES",
                        help="opening lines as quoted UCI move sequences or startpos")
    args = parser.parse_args()
    if args.games <= 0 or args.games % 2:
        parser.error("--games must be positive and even")
    if args.movetime <= 0 or args.plies <= 0:
        parser.error("--movetime and --plies must be positive")
    openings = args.opening or DEFAULT_OPENINGS
    try:
        boards = [opening_board(line) for line in openings]
    except ValueError as exc:
        parser.error(str(exc))

    rng = random.Random(args.seed)
    limit = chess.engine.Limit(time=args.movetime / 1000.0)
    results = []
    score_a = 0.0
    capped = 0
    try:
        with ExitStack() as stack:
            engine_a = stack.enter_context(chess.engine.SimpleEngine.popen_uci(args.engine))
            engine_b = stack.enter_context(chess.engine.SimpleEngine.popen_uci(args.engine))
            engine_a.configure({"UseNNUE": True, "EvalFile": args.net_a})
            engine_b.configure({"UseNNUE": True, "EvalFile": args.net_b})
            for _ in range(args.games // 2):
                opening = rng.choice(boards)
                for a_white in (True, False):
                    white, black = (engine_a, engine_b) if a_white else (engine_b, engine_a)
                    result = play_game(opening.copy(), white, black, limit, args.plies)
                    capped += result == "*"
                    results.append(result)
                    score_a += candidate_score(result, a_white)
    except (chess.engine.EngineError, EOFError, OSError) as exc:
        parser.exit(1, f"Match aborted after {len(results)} games: {exc}\n")

    print(f"Games: {len(results)} ({capped} at ply cap, scored as draws)")
    print(f"Results: {' '.join(results)}")
    print(f"Net A ({args.net_a}) score: {score_a:.1f}/{len(results)}")
    print(f"Net B ({args.net_b}) score: {len(results) - score_a:.1f}/{len(results)}")


if __name__ == "__main__":
    main()
