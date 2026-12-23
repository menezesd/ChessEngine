# NNUE inference and export contract

The engine reads two layouts. The embedded network uses version 2; version 1
files still load through `EvalFile`.

## Version 2: king-mirrored and bucketed

After the magic come little-endian `u32` version, hidden size, king buckets and
output buckets, then 32 bytes giving the king bucket for files a-d of ranks 1-8.
The payload is:

1. `i16` feature weights by king bucket, input feature, then hidden unit.
2. `i16` hidden biases.
3. `i16` output weights by output bucket, with **us** before **them**.
4. `i32` output biases, one per output bucket.

Each side sees the board from its own king. Ranks flip for Black, and files flip
when that side's king is on files e-h. The oriented king square selects the king
bucket. The output bucket is `min((pieces - 2) * buckets / 31, buckets - 1)`.
Quantization and the score formula match version 1.

Two limits allow 16-bit inference, and the loader rejects files that break them:
output weights stay within +/-127, and no legal placement of one piece per
square can push an accumulator lane outside `i16`.

The embedded network is 512 wide with one king bucket and eight output buckets.
It was trained for 14 epochs on 258,369,369 packed records from two Lichess
evaluation datasets and a depth-14 dataset. The trainer reserved the last
100,000 records of each input file for validation. The default
`NnueHceBlend` remains 70.

To train the same architecture on a Lichess evaluation dump, run

```sh
zstd -dc lichess_db_eval.jsonl.zst | \
  cargo run --release --example pack_positions -- lichess 3000 > li.bin
python3 scripts/train_nnue_buckets.py li.bin --hidden 512 --king-buckets 1 --epochs 14 --out new.nnue
```

For multiple packed files, list them together before the options. The embedded
training run used `li.bin li2.bin d14.bin` in that order with the trainer's
default batch size of 16,384 and seed of 1.

After replacing the network, sweep `NnueHceBlend` again before judging it.

## Version 1

Version 1 networks have 256 hidden units. Raw files contain 768 piece-square
inputs. Headered files start with `RNQNNUE\0`, followed by little-endian
`u32` version, input count, and hidden count fields; the version is
1. The current tactical input layout contains 2818 features.

The payload contains little-endian signed 16-bit values in this order:

1. Feature weights, grouped by input feature, then hidden unit.
2. Hidden biases.
3. Output weights for the side-to-move accumulator.
4. Output weights for the opponent accumulator.
5. One output bias.

In memory, `NnueAccumulator.white` and `.black` contain 32-bit sums. Weights
remain 16-bit on disk and in memory. Intermediate sums must not saturate:
clipping before all features have been added makes the result depend on
feature order and prevents removals from reversing earlier additions.
Only the final SCReLU activation clamps values to `[0, QA]`.

The output blocks retain their historical `output_weights_white` and
`output_weights_black` names in checkpoints and Rust structs. Their roles
are always **us** and **them**. When Black moves, only the accumulators
swap; swapping the weights as well cancels the side-to-move selection.

Training outputs use units of 400 centipawns. Feature weights and hidden
biases use `QA = 255`, output weights use `QB = 64`, and the output bias is
quantized as `round(float_bias * QA * QB)`. Runtime evaluation computes:

```
(dot(clipped_us², us_weights) + dot(clipped_them², them_weights)
 + quantized_bias * QA) * 400 / (QA² * QB)
```

Dividing the bias by 400 during export loses its contribution. Loading a
quantized file into a trainer divides its stored bias by `QA * QB`, which
preserves the file's runtime meaning. To recover the intended bias from
an older training run that used the incorrect export scale, re-export its
original floating-point checkpoint with the corrected trainer.

The side-to-move fix changes Black-to-move predictions from existing
networks without changing their file layout or weights. Historical
training and playing-strength results should be measured again after
this correction.

Run the training contract tests with:

```sh
python3 -m unittest discover -s tests -p 'test_nnue_*.py'
```

These require the trainers' PyTorch and NumPy dependencies and check both
turns, exported scores, quantized reloads, label orientation, and the
packaged trainers' hidden size. Rust's network tests verify inference uses
the same accumulator roles.
