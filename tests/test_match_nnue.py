"""Regression tests for NNUE match scheduling and scoring."""

from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
import sys
import unittest
from unittest.mock import MagicMock, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))

import match_nnue


class MatchNnueTests(unittest.TestCase):
    def test_score_follows_candidate_color(self):
        for result, a_white, expected in (
            ("1-0", True, 1.0),
            ("1-0", False, 0.0),
            ("0-1", True, 0.0),
            ("0-1", False, 1.0),
            ("1/2-1/2", False, 0.5),
            ("*", True, 0.5),
        ):
            with self.subTest(result=result, a_white=a_white):
                self.assertEqual(match_nnue.candidate_score(result, a_white), expected)

    def test_same_seed_pairs_openings_and_swaps_colors(self):
        argv = ["match_nnue.py", "--net-a", "a.nnue", "--net-b", "b.nnue",
                "--games", "6", "--seed", "17",
                "--opening", "e2e4 e7e5", "d2d4 d7d5"]
        a, b = MagicMock(), MagicMock()
        a.__enter__.return_value = a
        b.__enter__.return_value = b

        def run():
            output = StringIO()
            with (patch.object(sys, "argv", argv),
                  patch.object(match_nnue.chess.engine.SimpleEngine, "popen_uci", side_effect=[a, b]),
                  patch.object(match_nnue, "play_game", side_effect=["1-0", "0-1", "*", "*", "0-1", "1-0"]) as play,
                  redirect_stdout(output)):
                match_nnue.main()
            self.assertIn("Net A (a.nnue) score: 3.0/6", output.getvalue())
            self.assertIn("2 at ply cap", output.getvalue())
            calls = []
            for first, second in zip(play.call_args_list[::2], play.call_args_list[1::2]):
                first_board, first_white, first_black, *_ = first.args
                second_board, second_white, second_black, *_ = second.args
                self.assertEqual(first_board.fen(), second_board.fen())
                self.assertIsNot(first_board, second_board)
                self.assertEqual(first_white, second_black)
                self.assertEqual(first_black, second_white)
                self.assertEqual(first_board.ply(), 2)
                calls.append(first_board.fen())
            return calls

        self.assertEqual(run(), run())
