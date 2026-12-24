# §1025. Bounds on a stroke from a file (2026-12-22)

A sidecar or a preset can come from anyone. One brush point such as
`[1e9, 0]` in it froze the window for good, and an export with it. The
brush walks each line between two points by adding its spacing to an
`f32`; far enough out, adding it changes nothing, and the walk never
ends.

## Held as it is read

Where a stroke is deserialized, so for sidecars, presets, history, and
snapshots alike:

- **Points**, the mask brush's and the repairs': each coordinate to
  within 1e8 widths of the picture; one that is not a number is left
  out. The number is that large because the brush can go far. A
  drag past the horizon of a corrected perspective lands ten thousand
  times as far out as the pointer is, and at the smallest zoom the
  pointer can be hundreds of widths out. A tight margin would have
  moved real strokes.
- **Radius**: 0 to 100 widths. The panel gives half a width at most.
- **Feather, flow, and a repair's opacity**: 0 to 1, as the panel has
  them.

A number past an `f32` still refuses the edit, as before.

## Bounded as it is painted

The clamp alone would not do: 1e8 widths is still far past where the
walk stops, and a stroke drawn in the window is never read from a file.

- A line of up to 2^23 steps is walked as it always was, so a stroke
  paints what it did, to the bit. A longer one has its stamps numbered
  instead, and only those that reach the picture are made. The paint
  on the picture is the same, to within a level.
- One stroke may cost 2^34 texels looked at; past that the rest of it
  is not painted, and the log says so. That is over three hundred
  crossings of the frame in one press with a brush as wide as the
  picture, and far more with a small one. By a rough measure of the
  loop alone it takes about a minute.

Exports, the window, Refine edge, and the GPU all read the one raster
this paints. The Lightroom import brings no masks.

A repair's source is an offset in pixels, and one past an `i32` ran
over when it was added to a pixel's place. It stops at the end now, and
reads the picture's edge on that side.

## Left open

- **The time of many strokes.** The budget is each stroke's own. A file
  of many wide strokes, each within it, has no bound on its total.
- **A repair's region.** `measure_stroke` always ends, since it looks
  only at pixels of the picture, but it costs up to the segments times
  the picture's area and has no budget.
- **Counts.** Brush shapes, strokes, points, snapshots, and versions
  have no limit. Each brush shape is painted on a raster of its own:
  three planes, some 8 MB on a landscape 3:2 frame and 19 MB on an
  upright one, and two planes more once a stroke subtracts. A small
  file can so ask for a great deal of memory. A cap as the file is read
  would lose what is past it at the next save, someone's own work
  perhaps, so a limit needs a design that keeps what it does not use.
