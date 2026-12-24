# §1027. The card's memory asked before each of a removal's loads (2026-12-22)

*2026-12-22*

The editor crashed inside ONNX Runtime during a generative removal. The
check before it had passed, 7.7 GiB free for a need of 7.1. Another
program then took memory of the card before a later graph was loaded,
the allocation failed, and the runtime did not survive it.

## What we check now

A removal loads three graphs in turn: the encoder, the UNet, and the
decoder. Right before each load we read the card's free memory again,
the same figure the removal's own check reads, against what that graph
needs. A graph held open already is not asked for.

- **The need** comes from the figures we had (§578). The UNet sets a
  removal's peak, so it asks the whole of it. The encoder and the
  decoder have no figure of their own, and ask at most what a removal
  takes over a UNet held open. The decoder whole at 1024, which only the
  environment chooses, asks the whole peak. The half GiB the first check
  keeps over the peak is not asked again: a card that passed by little
  would be refused a removal it can run.
- **What the removal took itself is not a shortage.** Beside another
  model's session, ONNX Runtime keeps what the encoder let go. We take
  what this process has gained since the removal began off the need, so
  with nothing else running the check before each load passes where the
  first one did. We do not ask what keeps the context: an export's other
  models and a merge's denoiser are out of the removal's sight, and with
  the context gone the gain falls back by itself.
- **A UNet held open is in use.** The first of a queue at 512 loads the
  UNet and holds it, so its 4.7 GiB of weights are no gain the decoder
  can take up. Beside it the decoder asks about 0.8 GiB. Short of that,
  the UNet is let go, and the next in the queue loads it again.
- **Short, we make room as the first check does:** the kept models go,
  then the engine's working sets, then the window lends its pictures,
  and an export waits its tries. The models lent for the round go too,
  since one session left keeps the whole context.
- **A decoder is not refused where the UNet cannot be let go**, beside
  a merge or with another user of it. The UNet has run by then, and may
  have worked in buffers the merge's denoiser left, which our figures do
  not see. It is loaded as it always was, and the debug log says the ask
  was short. The crash stays possible there.
- **Otherwise, short still, the graph is not loaded.** The removal ends
  as one refused before it began, in the same words and by the whole
  removal's need, and is asked for again once the card is given back. On its last
  ask at 1024 it runs at 512 if there is room, what it left at 1024
  counted as its own. A window past four times the remove's side is
  LaMa's. It never falls to the processor, which takes minutes.

So the first check admits a removal, and each later ask does this:

| Removal | First check asks | Encoder | UNet | Decoder |
| --- | --- | --- | --- | --- |
| 1024, cold | 7.1 GiB | 5.2 | 6.6 | 1.9 in tiles, 6.6 whole |
| 512, cold | 6.3 | 1.9 | 5.8 | 1.9 |
| 1024, UNet held | 5.7 | 5.2 | open, not asked | 1.9 in tiles, 6.6 whole |
| 512, UNet held | 2.4 | 1.9 | open, not asked | 1.9 |

Each later ask is less what the removal has taken so far, the weights of
a UNet still open left out. Short, the encoder and the UNet are refused
once nothing more can be given back, beside a merge too; the decoder
only where the UNet is let go and the card is short all the same. The
whole decoder beside a UNet held can ask more than the first check did:
the UNet goes for it, or it is loaded as above.

Where the free memory is not known, as on unified memory, nothing
changes. A debug line of the log gives the free and used memory, the
ask, and the outcome before each load.

## Measured, and assumed

Measured, on one card: the peaks of a whole removal, and those with the
UNet held (§578). Assumed: that the next graph takes up the buffers the
last one left. The provider keeps them by size, so it may make some anew
beside them. A denoiser run beside a removal's cached buffers made 2.9
GiB more (§578), and what the UNet makes beside the encoder's, or the
decoder beside the UNet's, we have not measured. The first check rests
on the same assumption.

## What we chose not to do

- **No room kept beyond the need**, at the first check or before a load.
  It would shut out 8 GB cards that run the removal well.
- **No process of its own for the runtime.** It would survive any failed
  allocation, at the price of a second program to ship and talk to.

## What is left

- Where the gain covers a graph's whole peak, it asks nothing. With the
  card then full to the last byte, a buffer the provider makes anew can
  still fail.
- The gap between the read and the allocation is narrower, not closed. A
  program that takes the memory within a load, or while a graph runs,
  still brings the crash, and a failed allocation inside the runtime is
  still not survived.
- Anything else in this process that takes the card during a removal, a
  window's texture or a merge's denoiser, counts as the removal's, and
  can hide a shortage of its size.
- An export's removal gives back its own models alone before it is
  refused. The window's go after, between its tries. Beside a merge
  no model is given back.
- A UNet opened ahead of its removal is checked once, for its weights
  alone. On a card that happens only where the environment keeps the
  UNet open. Should that open fail, the removal asks before its own.
- LaMa's load is not checked against the card, as before. The learned
  masks ask before their own model's load, once a model.
- Tested with a stand-in for the graphs and the free figure; not run on
  a card short of memory.
