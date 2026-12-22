//! Pack labelled positions into the 32-byte records read by
//! `scripts/train_nnue_buckets.py`. Reads stdin and writes stdout.
//!
//! ```sh
//! zstd -dc lichess_db_eval.jsonl.zst | cargo run --release --example pack_positions -- lichess 3000 > li.bin
//! cargo run --release --example pack_positions -- text 3000 < positions.txt > text.bin
//! ```
//!
//! `lichess` takes JSON lines from the Lichess evaluation database and keeps the
//! first line of the deepest evaluation. `rows` does the same for the Parquet copy
//! on Hugging Face (Lichess/chess-position-evaluations), given as tab-separated
//! `fen, line, depth, cp, mate` with each position's rows together. `text` takes `FEN | cp | result`. All
//! score from White's view. The number is the largest absolute score kept.
//! Positions in check, and those whose best move is known to capture or promote,
//! are dropped: the network scores quiet positions.
//!
//! Record: occupancy (u64 LE), piece nibbles in square order (16 bytes, each
//! `color * 8 + type`), score for the side to move (i16 LE), Black to move, White and Black
//! king squares, piece count, whether the best move was checked, and depth.

use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::sync::mpsc::sync_channel;

fn field<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let i = s.find(key)? + key.len();
    Some(&s[i..])
}
fn int(s: &str) -> Option<i64> {
    let end = s
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && c == '-')))
        .map_or(s.len(), |(i, _)| i);
    s[..end].parse().ok()
}

fn attacked(b: &[u8; 64], sq: usize, by: u8) -> bool {
    let (r, f) = ((sq / 8) as i32, (sq % 8) as i32);
    let at = |r: i32, f: i32| -> u8 {
        if (0..8).contains(&r) && (0..8).contains(&f) {
            b[(r * 8 + f) as usize]
        } else {
            255
        }
    };
    let p = |t: u8| by * 8 + t;
    let pr = if by == 0 { r - 1 } else { r + 1 };
    if at(pr, f - 1) == p(0) || at(pr, f + 1) == p(0) {
        return true;
    }
    for (dr, df) in [
        (1, 2),
        (2, 1),
        (-1, 2),
        (-2, 1),
        (1, -2),
        (2, -1),
        (-1, -2),
        (-2, -1),
    ] {
        if at(r + dr, f + df) == p(1) {
            return true;
        }
    }
    for (i, (dr, df)) in [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (1, -1),
        (-1, 1),
        (-1, -1),
    ]
    .into_iter()
    .enumerate()
    {
        let slider = if i < 4 { p(3) } else { p(2) };
        let (mut nr, mut nf, mut d) = (r + dr, f + df, 1);
        loop {
            let x = at(nr, nf);
            if x == 255 {
                break;
            }
            if x != 254 {
                if x == slider || x == p(4) || (d == 1 && x == p(5)) {
                    return true;
                }
                break;
            }
            nr += dr;
            nf += df;
            d += 1;
        }
    }
    false
}

fn pack(fen: &str, white_cp: i64, best: Option<&str>, depth: i64, out: &mut Vec<u8>) -> Option<()> {
    let mut it = fen.split_ascii_whitespace();
    let (board, stm) = (it.next()?, it.next()?);
    let stm = u8::from(stm == "b");
    let mut b = [254u8; 64];
    let (mut r, mut f) = (7usize, 0usize);
    let mut kings = [255u8; 2];
    let mut n = 0;
    for c in board.bytes() {
        match c {
            b'/' => {
                r = r.checked_sub(1)?;
                f = 0;
            }
            b'1'..=b'8' => f += (c - b'0') as usize,
            _ => {
                let t = match c | 32 {
                    b'p' => 0,
                    b'n' => 1,
                    b'b' => 2,
                    b'r' => 3,
                    b'q' => 4,
                    b'k' => 5,
                    _ => return None,
                };
                if f > 7 {
                    return None;
                }
                let col = u8::from(c & 32 != 0);
                let sq = r * 8 + f;
                b[sq] = col * 8 + t;
                if t == 5 {
                    if kings[col as usize] != 255 {
                        return None;
                    }
                    kings[col as usize] = sq as u8;
                }
                n += 1;
                f += 1;
            }
        }
    }
    if !(4..=32).contains(&n) || kings.contains(&255) {
        return None;
    }
    if attacked(&b, kings[stm as usize] as usize, 1 - stm) {
        return None;
    }
    if let Some(m) = best {
        let m = m.as_bytes();
        if m.len() != 4 {
            return None;
        } // promotions
        let sq = |a: u8, c: u8| ((c - b'1') as usize) * 8 + (a - b'a') as usize;
        let (from, to) = (sq(m[0], m[1]), sq(m[2], m[3]));
        // Castling is written king-takes-rook in some sources; keep those.
        if b[to] != 254 && b[to] >> 3 != stm {
            return None;
        }
        if b[from] & 7 == 0 && from % 8 != to % 8 {
            return None;
        }
    }
    let cp = (if stm == 1 { -white_cp } else { white_cp }).clamp(-30000, 30000) as i16;
    let mut occ = 0u64;
    let mut nib = [0u8; 16];
    let mut k = 0;
    for (sq, &p) in b.iter().enumerate() {
        if p != 254 {
            occ |= 1 << sq;
            nib[k / 2] |= p << (4 * (k % 2));
            k += 1;
        }
    }
    out.extend_from_slice(&occ.to_le_bytes());
    out.extend_from_slice(&nib);
    out.extend_from_slice(&cp.to_le_bytes());
    out.extend_from_slice(&[
        stm,
        kings[0],
        kings[1],
        n,
        u8::from(best.is_some()),
        depth.clamp(0, 255) as u8,
    ]);
    Some(())
}

fn lichess(line: &str, limit: i64, out: &mut Vec<u8>) -> Option<()> {
    let fen = field(line, "\"fen\":\"")?;
    let fen = &fen[..fen.find('"')?];
    // Evaluations look like {"pvs":[{"cp":69,"line":"..."},...],"knodes":N,"depth":D}
    let (mut best_depth, mut best) = (-1, None);
    for part in line.split("{\"pvs\":[").skip(1) {
        let depth = int(field(part, "\"depth\":")?)?;
        if depth > best_depth {
            best_depth = depth;
            best = Some(part);
        }
    }
    let part = best?;
    let first = &part[..part.find('}')?];
    let cp = int(field(first, "\"cp\":")?)?; // mates are skipped
    if cp.abs() > limit || best_depth < 12 {
        return None;
    }
    let pv = field(first, "\"line\":\"")?;
    let mv = pv.split([' ', '"']).next()?;
    pack(fen, cp, Some(mv), best_depth, out)
}

/// One `rows` line: FEN, line, depth, cp and mate, separated by tabs.
fn row(line: &str, limit: i64, out: &mut Vec<u8>) -> Option<()> {
    let mut p = line.split('\t');
    let (fen, pv, depth) = (p.next()?, p.next()?, p.next()?.parse().ok()?);
    let cp = int(p.next()?)?; // mates are skipped
    if cp.abs() > limit || depth < 12 {
        return None;
    }
    pack(fen, cp, Some(pv.split(' ').next()?), depth, out)
}

/// Keeps the first row of the deepest evaluation in each run of rows with one FEN.
fn deepest_rows(lines: impl Iterator<Item = String>) -> impl Iterator<Item = String> {
    fn key(line: &str) -> (&str, i64) {
        let mut p = line.split('\t');
        let fen = p.next().unwrap_or("");
        (fen, p.nth(1).and_then(int).unwrap_or(-1))
    }
    let mut lines = lines.peekable();
    std::iter::from_fn(move || {
        let mut best = lines.next()?;
        while let Some(next) = lines.next_if(|next| key(next).0 == key(&best).0) {
            if key(&next).1 > key(&best).1 {
                best = next;
            }
        }
        Some(best)
    })
}

fn text(line: &str, limit: i64, out: &mut Vec<u8>) -> Option<()> {
    let mut p = line.split('|');
    let (fen, cp) = (p.next()?, p.next()?.trim().parse::<f64>().ok()? as i64);
    if cp.abs() > limit {
        return None;
    }
    pack(fen, cp, None, 14, out)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 || !["lichess", "rows", "text"].contains(&args[1].as_str()) {
        eprintln!("usage: pack_positions lichess|rows|text MAX_ABS_CP < input > output");
        std::process::exit(2);
    }
    let f: fn(&str, i64, &mut Vec<u8>) -> Option<()> = match args[1].as_str() {
        "lichess" => lichess,
        "rows" => row,
        _ => text,
    };
    let limit: i64 = args[2].parse().expect("MAX_ABS_CP is an integer");
    const T: usize = 4;
    let (mut work, mut done) = (vec![], vec![]);
    for _ in 0..T {
        let (tx, rx) = sync_channel::<Vec<String>>(2);
        let (otx, orx) = sync_channel::<Vec<u8>>(2);
        std::thread::spawn(move || {
            for batch in rx {
                let mut out = Vec::with_capacity(batch.len() * 32);
                for l in &batch {
                    let start = out.len();
                    if f(l, limit, &mut out).is_none() {
                        out.truncate(start);
                    }
                }
                otx.send(out).unwrap();
            }
        });
        work.push(tx);
        done.push(orx);
    }
    let writer = std::thread::spawn(move || {
        let mut w = BufWriter::with_capacity(1 << 20, io::stdout().lock());
        let mut total = 0usize;
        'all: loop {
            for rx in &done {
                match rx.recv() {
                    Ok(b) => {
                        total += b.len() / 32;
                        w.write_all(&b).unwrap();
                    }
                    Err(_) => break 'all,
                }
            }
        }
        w.flush().unwrap();
        eprintln!("kept {total}");
    });
    let mut lines = 0usize;
    let mut batch = Vec::new();
    let mut i = 0;
    // Stop at the truncated final line of a prefix.
    let input = BufReader::with_capacity(1 << 20, io::stdin().lock())
        .lines()
        .map_while(Result::ok);
    let input: Box<dyn Iterator<Item = String>> = if args[1] == "rows" {
        Box::new(deepest_rows(input))
    } else {
        Box::new(input)
    };
    for l in input {
        lines += 1;
        batch.push(l);
        if batch.len() == 8192 {
            work[i % T].send(std::mem::take(&mut batch)).unwrap();
            i += 1;
        }
    }
    work[i % T].send(batch).unwrap();
    drop(work);
    writer.join().unwrap();
    eprintln!("read {lines}");
}
