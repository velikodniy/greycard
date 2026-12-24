# §1026. Show mask stays off once it is off (2026-12-22)

Show mask used to follow the chosen mask's edit both ways: a look
slider moved off its default turned the red off, and the last one put
back, the mask with no edit again, turned it on. We read the look at
every move, not at the release, so a slider dragged from negative to
positive was a mask with no edit for the moment it crossed zero, and
the red flashed over the picture being judged.

Now a look change only ever turns Show mask off (`mask::look_edited`),
the one that lands on neutral too. No way back to no edit turns it on:
a drag through zero or let go there, a zero typed, a double-click, an
undo, or a section's reset. What turns it on is the user's toggle or O,
a shape given to a mask with no edit, a drawing tool in hand, and a mask
with no edit made or chosen.

Three older paths broke the same promise:

- A learned mask turned Show mask on as its raster landed, over a slider
  moved or an O pressed while the model ran. Landing no longer touches
  it: a mask with no edit has its red up from the ask.
- A drawing tool put down over a mask with no edit left the red it had
  put up, drawn with or not. Now a tool that drew nothing gives the
  toggle back as it was; a shape drawn lets the kept value go
  (`mask::shape_drawn`).
- The chosen mask's own row clicked again took its brush up, and the
  red with it.

## Choices

- A reset stays off as a slider does. It could be told from a drag,
  but red that is off for one way to zero and on for another is a rule
  no one could guess.
- Leaving a mask and choosing it again, still with no edit, shows its
  red: the choice asks which mask this is, and no slider is in hand.
  We keep no memory of the off per mask.
- A click on the row of the mask already chosen is no choice. It
  leaves the toggle as it is, even where it takes a brush up again.
- A learned shape added to a mask that has an edit does not show its
  red when found: the toggle is as the user left it, as for any other
  shape added there.
- Waiting for the release to turn it on would have stopped the flash
  but not the red coming back over a picture the user had cleared.

This replaces the half of the rule that turned the red back on; the
rest of §277 stands.
