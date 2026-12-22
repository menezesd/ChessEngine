#!/usr/bin/env python3
"""Train a (768 x king buckets -> H)x2 -> output buckets NNUE on packed positions.

Inputs are oriented to each side: ranks flip for Black, and files flip when that
side's king stands on files e-h, so king buckets cover files a-d only. Positions
are the 32-byte records written by examples/pack_positions.rs. The whole dataset
stays in device memory and batches are assembled there, so an epoch over tens of
millions of positions takes about a minute on Apple Silicon.
"""
import argparse
import math
import struct
import time
from pathlib import Path

import numpy as np
import torch

QA, QB, SCALE = 255, 64, 400
MAGIC, VERSION = b"RNQNNUE\0", 2
PAD = 768
WEIGHT_LIMIT = 127 / QB  # keeps activation * weight inside i16 at inference

# Positions per device tensor, well below 2**32 elements at 32 features each.
SHARD = 1 << 25

# King bucket for ranks 1-8 (rows) and files a-d, from the king's own side.
KING_MAPS = {
    1: [0] * 32,
    4: [0, 0, 1, 1, 2, 2, 2, 2] + [3] * 24,
    6: [0, 0, 1, 1, 2, 2, 3, 3] + [4] * 8 + [5] * 16,
}


def load(path, limit=None, start=0):
    """Decode records to (features int16[N,32], score, black to move, kings, count)."""
    raw = np.memmap(path, np.uint8, "r").reshape(-1, 32)[start:limit]
    n = len(raw)
    feats = np.full((n, 32), PAD, np.int16)
    for start in range(0, n, 1 << 20):
        part = np.asarray(raw[start : start + (1 << 20)])
        occupied = np.unpackbits(part[:, :8], axis=1, bitorder="little")
        rows, squares = np.nonzero(occupied)
        first = np.concatenate([[0], np.cumsum(part[:, 29].astype(np.int64))[:-1]])
        slots = np.arange(len(rows)) - first[rows]
        nibbles = np.stack([part[:, 8:24] & 15, part[:, 8:24] >> 4], 2).reshape(-1, 32)
        pieces = nibbles[rows, slots].astype(np.int64)
        feats[start + rows, slots] = (pieces >> 3) * 384 + (pieces & 7) * 64 + squares
    score = np.ascontiguousarray(raw[:, 24:26]).view("<i2")[:, 0].astype(np.float32)
    return feats, score, np.array(raw[:, 26]), np.array(raw[:, 27:29]), np.array(raw[:, 29])


def orientation_table():
    """Feature index by perspective * 2 + mirrored."""
    table = np.full((4, PAD + 1), PAD, np.int64)
    base = np.arange(768)
    color, piece, square = base // 384, base // 64 % 6, base % 64
    for view in range(4):
        black, mirrored = view >> 1, view & 1
        sq = square ^ (56 * black) ^ (7 * mirrored)
        table[view, :768] = (color ^ black) * 384 + piece * 64 + sq
    return table


class Net(torch.nn.Module):
    def __init__(self, hidden, king_buckets, output_buckets):
        super().__init__()
        self.hidden, self.kb, self.ob = hidden, king_buckets, output_buckets
        self.base = torch.nn.Parameter(torch.empty(768, hidden).uniform_(-0.05, 0.05))
        self.delta = torch.nn.Parameter(torch.zeros(king_buckets, 768, hidden))
        self.bias = torch.nn.Parameter(torch.full((hidden,), 0.1))
        self.out = torch.nn.Parameter(
            torch.empty(1, 2 * hidden).normal_(0, 1 / math.sqrt(hidden)).repeat(output_buckets, 1))
        self.out_bias = torch.nn.Parameter(torch.zeros(output_buckets))

    def weights(self):
        if self.kb == 1:
            return self.base
        return (self.base + self.delta).reshape(-1, self.hidden)

    def forward(self, us, them, bucket):
        weights = self.weights()
        a = (us @ weights + self.bias).clamp(0, 1).square()
        b = (them @ weights + self.bias).clamp(0, 1).square()
        return (torch.cat([a, b], 1) * self.out[bucket]).sum(1) + self.out_bias[bucket]

    @torch.no_grad()
    def clip(self):
        self.out.clamp_(-WEIGHT_LIMIT, WEIGHT_LIMIT)
        self.base.clamp_(-0.99, 0.99)
        self.delta.clamp_(-0.99, 0.99)

    @torch.no_grad()
    def export(self, path, king_map):
        def quantize(x, scale, kind):
            value = np.rint(x.detach().cpu().numpy().astype(np.float64) * scale)
            assert np.isfinite(value).all() and np.abs(value).max() <= np.iinfo(kind).max
            return value.astype(kind)

        weights = quantize(self.weights(), QA, "<i2")
        bias = quantize(self.bias, QA, "<i2")
        # Each square holds at most one piece, which bounds every accumulator.
        per_square = weights.reshape(self.kb, 12, 64, self.hidden).astype(np.int64)
        high = np.maximum(per_square.max(1), 0).sum(1) + bias
        low = np.minimum(per_square.min(1), 0).sum(1) + bias
        assert high.max() <= 32767 and low.min() >= -32768, "accumulator may overflow i16"
        temporary = Path(f"{path}.tmp")
        with temporary.open("wb") as f:
            f.write(MAGIC + struct.pack("<4I", VERSION, self.hidden, self.kb, self.ob))
            f.write(bytes(king_map))
            f.write(weights.tobytes() + bias.tobytes())
            f.write(quantize(self.out, QB, "<i2").tobytes())
            f.write(quantize(self.out_bias, QA * QB, "<i4").tobytes())
        temporary.replace(path)


class Data:
    def __init__(self, arrays, device, king_map):
        feats, score, stm, kings, count = arrays
        # Own-king square seen from each side, then bucket offset and mirror flag.
        own = np.stack([kings[:, 0], kings[:, 1] ^ 56], 1).astype(np.int64)
        mirrored = own % 8 > 3
        square = np.where(mirrored, own ^ 7, own)
        bucket = np.asarray(king_map)[square // 8 * 4 + square % 8]
        view = np.array([0, 2]) + mirrored
        # Order the two sides as (to move, waiting).
        flip = stm.astype(bool)
        view[flip], bucket[flip] = view[flip][:, ::-1], bucket[flip][:, ::-1]
        self.feats = torch.from_numpy(feats).to(device)
        self.view = torch.from_numpy(view.astype(np.uint8)).to(device)
        self.king = torch.from_numpy(bucket.astype(np.uint8)).to(device)
        self.count = torch.from_numpy(count).to(device)
        self.target = torch.sigmoid(torch.from_numpy(score) / SCALE).to(device)
        self.score = torch.from_numpy(score).to(device)
        self.table = torch.from_numpy(orientation_table()).to(device)

    def __len__(self):
        return len(self.target)

    def batch(self, index, net):
        feats = self.feats[index].long()
        size = 768 * net.kb
        sides = []
        for side in range(2):
            oriented = self.table[self.view[index, side].long().unsqueeze(1), feats]
            column = torch.where(feats == PAD, size, oriented + 768 * self.king[index, side].long().unsqueeze(1))
            dense = torch.zeros(len(index), size + 1, device=feats.device)
            sides.append(dense.scatter_(1, column, 1.0)[:, :size])
        bucket = ((self.count[index].long() - 2) * net.ob // 31).clamp(0, net.ob - 1)
        return *sides, bucket


@torch.no_grad()
def validate(net, data):
    loss = error = 0.0
    for start in range(0, len(data), 32768):
        index = torch.arange(start, min(start + 32768, len(data)), device=data.target.device)
        out = net(*data.batch(index, net))
        loss += (torch.sigmoid(out) - data.target[index]).square().sum().item()
        error += (out * SCALE - data.score[index]).abs().clamp(max=1000).sum().item()
    return loss / len(data), error / len(data)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("data", nargs="+", help="packed files, optionally FILE:MAX_POSITIONS")
    p.add_argument("--out", required=True)
    p.add_argument("--hidden", type=int, default=512)
    p.add_argument("--king-buckets", type=int, default=4, choices=sorted(KING_MAPS))
    p.add_argument("--output-buckets", type=int, default=8)
    p.add_argument("--batch", type=int, default=16384)
    p.add_argument("--epochs", type=float, default=20)
    p.add_argument("--lr", type=float, default=1e-3)
    p.add_argument("--holdout", type=int, default=100_000, help="validation positions per file")
    p.add_argument("--shard", type=int, default=SHARD, help="positions per device tensor")
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--max-seconds", type=float, default=0, help="stop early (speed tests)")
    args = p.parse_args()
    torch.manual_seed(args.seed)
    device = torch.device("mps" if torch.backends.mps.is_available() else "cuda" if torch.cuda.is_available() else "cpu")
    king_map = KING_MAPS[args.king_buckets]
    shards, held = [], {}
    for spec in args.data:
        path, _, limit = spec.partition(":")
        size = Path(path).stat().st_size // 32
        size = min(size, int(limit)) if limit else size
        cut = size - args.holdout
        held[Path(path).stem] = Data(load(path, size, cut), device, king_map)
        for start in range(0, cut, args.shard):
            shards.append(Data(load(path, min(start + args.shard, cut), start), device, king_map))
        print(f"{path}: {cut:,} training positions", flush=True)
    positions = sum(map(len, shards))
    net = Net(args.hidden, args.king_buckets, args.output_buckets).to(device)
    optimizer = torch.optim.AdamW(net.parameters(), lr=args.lr, betas=(0.9, 0.999), weight_decay=0.0)
    # Every batch comes from one shard; shards take turns in random order.
    turns = torch.cat([torch.full((len(d) // args.batch,), i) for i, d in enumerate(shards)])
    per_epoch = len(turns)
    steps = int(positions * args.epochs / args.batch)
    began = time.time()
    total = torch.zeros((), device=device)
    for step in range(steps):
        if step % per_epoch == 0:
            turns = turns[torch.randperm(per_epoch)]
            orders = [torch.randperm(len(d)).to(device) for d in shards]
            used = [0] * len(shards)
        progress = step / steps
        warm = min(1.0, (step + 1) / 500)
        for group in optimizer.param_groups:
            group["lr"] = args.lr * warm * (0.005 + 0.995 * 0.5 * (1 + math.cos(math.pi * progress)))
        turn = turns[step % per_epoch].item()
        data = shards[turn]
        index = orders[turn][used[turn] : used[turn] + args.batch]
        used[turn] += args.batch
        loss = (torch.sigmoid(net(*data.batch(index, net))) - data.target[index]).square().mean()
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        optimizer.step()
        net.clip()
        total += loss.detach()
        if (step + 1) % 500 == 0 or step + 1 == steps:
            rate = (step + 1) * args.batch / (time.time() - began)
            print(f"step {step + 1}/{steps} loss {total.item() / 500:.6f} {rate / 1e3:.0f}K pos/s", flush=True)
            total.zero_()
        if (step + 1) % per_epoch == 0 or step + 1 == steps:
            scores = {k: validate(net, v) for k, v in held.items()}
            print(f"epoch {(step + 1) / per_epoch:.1f} " + " ".join(
                f"{k}: mse {a:.6f} mae {b:.1f}cp" for k, (a, b) in scores.items()), flush=True)
            net.export(args.out, king_map)
        if args.max_seconds and time.time() - began > args.max_seconds:
            break


if __name__ == "__main__":
    main()
