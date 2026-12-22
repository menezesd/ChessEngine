"""Packing, orientation and export checks for the bucketed trainer."""

import struct
import sys
import tempfile
import unittest
from pathlib import Path

import chess
import numpy as np
import torch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import train_nnue_buckets as trainer


def record(board, score):
    """Independent encoder for the documented 32-byte record."""
    pieces = sorted(board.piece_map().items())
    nibbles = bytearray(16)
    for slot, (_, piece) in enumerate(pieces):
        code = (0 if piece.color else 8) + piece.piece_type - 1
        nibbles[slot // 2] |= code << (4 * (slot % 2))
    return struct.pack(
        "<Q16sh6B", sum(1 << square for square, _ in pieces), bytes(nibbles), score,
        int(not board.turn), board.king(True), board.king(False), len(pieces), 0, 0)


class BucketedTrainerTests(unittest.TestCase):
    FENS = [
        "r4k2/1pp2p2/3b4/8/2P5/1N3Q2/PP3P2/2K4R w - - 0 1",
        "2k4r/pp3p2/1n3q2/2p5/8/3B4/1PP2P2/R4K2 b - - 0 1",
        "2k4r/2p2pp1/4b3/8/5P2/2Q3N1/2P3PP/R4K2 w - - 0 1",
    ]

    def dataset(self, king_buckets):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "p.bin"
            path.write_bytes(b"".join(record(chess.Board(f), 25) for f in self.FENS))
            arrays = trainer.load(path)
        return trainer.Data(arrays, torch.device("cpu"), trainer.KING_MAPS[king_buckets])

    def test_mirrored_positions_share_features(self):
        for buckets in trainer.KING_MAPS:
            net = trainer.Net(64, buckets, 8)
            us, them, output = self.dataset(buckets).batch(torch.arange(3), net)
            self.assertEqual(us.sum(1).tolist(), [14.0] * 3)
            for other in (1, 2):
                self.assertTrue(torch.equal(us[0], us[other]))
                self.assertTrue(torch.equal(them[0], them[other]))
            self.assertEqual(output.unique().numel(), 1)

    def test_export_preserves_scores(self):
        torch.manual_seed(5)
        net = trainer.Net(64, 4, 8)
        with torch.no_grad():
            net.delta.uniform_(-0.05, 0.05)
            net.out_bias.uniform_(-0.1, 0.1)
        net.clip()
        us, them, bucket = self.dataset(4).batch(torch.arange(3), net)
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "n.nnue"
            net.export(path, trainer.KING_MAPS[4])
            data = path.read_bytes()
        self.assertEqual(data[:8], trainer.MAGIC)
        self.assertEqual(struct.unpack_from("<4I", data, 8), (2, 64, 4, 8))
        values = np.frombuffer(data, "<i2", (4 * 768 + 1 + 16) * 64, 56).astype(np.int64)
        weights = values[: 4 * 768 * 64].reshape(-1, 64)
        bias = values[4 * 768 * 64 :][:64]
        out = values[(4 * 768 + 1) * 64 :].reshape(8, 128)
        out_bias = np.frombuffer(data, "<i4", 8, len(data) - 32)
        sides = [np.clip(x.numpy().astype(np.int64) @ weights + bias, 0, 255) ** 2 for x in (us, them)]
        raw = (np.hstack(sides) * out[bucket]).sum(1) + out_bias[bucket] * 255
        exported = raw * trainer.SCALE / (trainer.QA**2 * trainer.QB)
        expected = net(us, them, bucket).detach().numpy() * trainer.SCALE
        np.testing.assert_allclose(exported, expected, atol=8)


if __name__ == "__main__":
    unittest.main()
