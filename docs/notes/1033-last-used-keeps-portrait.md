# §1033. Last used keeps the Portrait switch (2026-12-23)

*2026-12-23*

Issue 899. Under Last used, a 5:4 picked on a wide frame and stood up
with the Portrait switch opened wide again on the next wide frame: the
start kept the ratio (`crop_last`) and laid it the way each frame
stands (`Geometry::with_aspect`), so a tester cropping a shoot to 4:5
turned the switch on every frame.

**What is kept.** Only a switch turned against the frame is kept, as
`crop_last_portrait` in the settings file and on the develop state:
`Some(true)` for a tall crop on a wide frame, `Some(false)` for a wide
crop on a tall one, `None` for the frame's own way. A switch the
frame's own way is no choice, so keeping it would stand every later
ratio the way the first frame stood. Kept as "against the frame"
rather than as a plain flag, a 3:2 picked on a tall frame still opens
wide on a wide one, as it always did; only the hand's turn carries.

**When it is written.** After a ratio is picked (`geometry-changed`,
with `remember_last`) and when the switch is turned by hand, through a
new `portrait-flipped` callback that the switch raises before its
`geometry-changed`. Free, Original and a square read no switch, so
they leave what is kept alone. With no size yet to say which way the
frame stands, the switch is kept as the hand left it.

**When it is read.** `open_under_start`, under Last used, at a ratio
that is not a square: the switch is set to the kept way after the pick
lays the ratio the frame's way, and before the crop is fitted, so a
Taken start crops to the kept shape and a held one shows it. Original
and Free starts read nothing.

A settings file from before has no field and reads `None`: Last used
opens as it did.
