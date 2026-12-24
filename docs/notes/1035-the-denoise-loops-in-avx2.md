# §1035. The profiled denoise's loops in AVX2 (2026-12-23)

*2026-12-23*

On an x86-64 processor with AVX2, `develop::denoise`'s `tap` now runs a
copy of itself compiled for AVX2, picked at run time as the means'
`accumulate` picks its own (§999). The wavelets take 27 to 30% less
time. The means' own copy also runs all of its loops in AVX2 now, where
three of them had stayed at the base target, and takes 4 to 8.5% less.
The output of both is the same to the bit.

§128 and §164 declined an AVX2 path as the engine's first x86
assumption, §999 took one for the means, and it named these taps as the
other place a copy might pay. This is that measurement.

## The wavelets

The harness in `develop/timing.rs`, with an op added for
`denoise_profiled` with its wavelets method, on a Ryzen 9 5900X under
Windows, a release build. Seven rounds, with the order of the builds
rotated and one run a round. Each figure is the median, in milliseconds.

| Frame | Threads | Before | With the copy | |
|---|---|---|---|---|
| Sony A7 III, 24 MP | 4 | 2391 | 1683 | -30% |
| | 6 | 1685 | 1222 | -27% |
| | 12 | 1582 | 1123 | -29% |
| Nikon D850, 45 MP | 4 | 4572 | 3273 | -28% |
| | 6 | 3253 | 2386 | -27% |
| | 12 | 3039 | 2188 | -28% |

Four and six threads ran one to a core, twelve on six cores. The copy
was the faster one in every round. The digest of the output was the same
with it and without it on both frames. No other processor was measured.

## The means

`accumulate`'s AVX2 copy called three closures of `pass`: the row of
differences, the slide of the window onto the next one, and the sum of
the weights. The compiler left them out of line. A closure left so is
compiled once, for the base target, so the AVX2 copy ran those loops
four floats a step.
They are functions inlined into `pass` now, and so into each copy, with
the same operations in the same order. Nothing here is `unsafe`.

The same harness and rounds, the `nlm` op. The inlined build also held
AVX2 copies of loops in other ops, which this op does not run:

| Frame | Threads | Before | Inlined | |
|---|---|---|---|---|
| Sony A7 III, 24 MP | 4 | 1813 | 1730 | -5% |
| | 6 | 1280 | 1200 | -6% |
| | 12 | 1286 | 1176 | -9% |
| Nikon D850, 45 MP | 4 | 3452 | 3310 | -4% |
| | 6 | 2412 | 2313 | -4% |
| | 12 | 2404 | 2222 | -8% |

It was the faster one in 41 of the 42 rounds.

## Why the bits hold

A copy is the same body, inlined into a function that carries
`#[target_feature(enable = "avx2")]`. Rust never fuses a multiply and an
add on its own, so each lane does the same operations in the same order,
eight lanes a step for four. FMA stays off, since it rounds differently
and a frame would then depend on the processor. A test runs both copies
of `tap` in one process and compares the sums and the weights to the
bit.

A processor without AVX2, and every ARM Mac, runs the taps as before.
Its means are inlined the same way, and that copy's speed was not
measured.

## What did not pay

The rest of `blur_row` compiled for AVX2 beside the taps took at most
another 1.5 points off, and the taps are where the time is. It stays at
the base target.
