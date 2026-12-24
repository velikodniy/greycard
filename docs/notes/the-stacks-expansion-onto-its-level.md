# The stack's expansion onto its level

A focus stack builds a Laplacian pyramid of each frame and collapses
the merged one at the end. Both steps expanded a level into a plane of
its own, and a second pass took that plane from the level below or
added it to the band. At a 45 MP base the plane is 537 MB of three
channels: made, written, read once, and let go, for every frame.

`expand_onto` puts the expansion straight onto the plane it is meant
for, each expanded sample handed to the subtraction or the addition as
it is made. `laplacian_pyramid` and `Blend::finish` use it. `expand`
keeps its shape and is `expand_onto` into a zeroed plane, for the
blends of `merge` and for the stack's in-memory reference, which are
not changed here. The sums are the same lines.

Timers put in for the measurement and taken out again had this step,
the expansion and the subtraction, at 2.0 to 2.2 s of ten 45 MP frames
at 8, 12, and 24 threads alike. A test beside them showed why. Writing
over a 537 MB buffer already in hand took 29 to 32 ms at any of those
thread counts: the pass is held by the memory, not by the cores. A new
buffer of that size took 12 to 22 ms more, with one page fault for
each 4 KB page of it.

The ignored `timing_of_a_stack_at_twenty_four_megapixels` stacks 10
synthetic frames of 8192x5464. On a Ryzen 9 5900X under Windows 11,
rustc 1.100.1, with the process held to a set of cores, the median of 5
runs each, the two builds alternating:

| Cores / threads | Before | After |
| --- | --- | --- |
| 4 / 8 | 47.49 s | 45.85 s |
| 6 / 12 | 38.68 s | 37.05 s |
| 12 / 24 | 32.82 s | 31.23 s |

Ten frames of 6000x4000 took 0.5 to 0.6 s less. The saving is the same
at every thread count, as a pass held by the memory would give.

The output's bits do not change. The pyramid and its collapse were
compared bit for bit with the old `expand` and its separate pass: four
sizes from 97x61 to 2048x1366, one and three channels. A digest of
three whole stacks was the same before and after, at 8 and at 24
threads. Neither was kept as a test.
