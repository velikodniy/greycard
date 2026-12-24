# §1029. LaMa asks the card too (2026-12-23)

*2026-12-23*

§1027 left LaMa's load unchecked. Short of a buffer, ONNX Runtime's
WebGPU provider does not fail: it carries on and corrupts the heap, so
the CPU after it was never reached. On an RTX 5070 Ti held nearly full,
a Fast fill crashed in four runs of four at 1,000 MiB free and below.

We now ask the card right before LaMa's load and before each run.

- From nothing it asks 2.7 GiB: one fill's peak of 2.2 and the margin
  every model keeps. A window's tiles are all one size, so a fill is
  sized by itself and not by a queue of mixed sizes, which reached 2.8.
- A session held asks only what the next fill adds: 0.8 GiB where its
  tile is no larger than the last one run, 1.9 where it is. The provider
  keeps the last tile's buffers.
- Short once our own memory is given back, LaMa runs on the CPU, as a
  learned mask does, at 1.7 s a tile of 1024 to the card's 0.25. §1027's
  "takes minutes" is the generative remove's, not LaMa's. So a fill is
  never refused for the card's memory, nothing is said, and an export
  does not wait.
- On the CPU it stays there across the give-backs, since it holds none
  of the card, and goes back when a fill finds the room. A small mask
  finding its own room no longer drops it.

With the check, 36 runs from 6,000 down to 400 MiB free made every fill.

What it does not cover:

- A card that does not say what is free (RADV, Macs, integrated GPUs) is
  not asked, and LaMa loads there as before.
- Another program can still take the memory between the read and the
  allocation.
- With 2.2 to 2.7 GiB free LaMa ran on the card before and now takes the
  CPU: the margin.
- The figures are one card's and one driver's.
- The learned denoiser in the command line, the engine denoiser's load,
  and Depth's later runs still ask nothing; they are in the backlog.
