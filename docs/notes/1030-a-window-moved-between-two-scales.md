# §1030. A window moved between two scales (2026-12-22)

*2026-12-22*

On Windows, with one monitor at 200% and one at 100%, Win+Shift+Arrow
left the window across both, a maximized window lost its maximize, and
the window doubled in size until its surface passed 16384 pixels and
the editor ended (issue 839).

**The cause of the doubling.** At `WM_DPICHANGED` winit 0.30.13 measures
the window, sends us the scale change, and then sets the measured size
times the new scale over the old. Inside that event we set the layout's
least at the new factor, and winit's `set_min_inner_size` on Windows
also sets the window's size again. That resize could carry the window's
center back over the monitors' edge. Windows then sent the opposite
change, which winit held back until ours was done, and winit's own
size, twice as large, landed on a window back at the old scale. Then it
began again. The reporter's log fits this to the pixel: 778x639, then
1556x1278, then 3112x2556, each read at one factor and then the other.

**The maximize.** A plausible cause, not a confirmed one: we read it from
the source, and no log shows it. winit keeps a maximized window's pixels
through a change, so no resize need follow, and Slint went on holding
the old logical size. It then asks winit for that many of the new
pixels, and a request winit does not find already met takes a window out
of its maximize. The least set inside the change can do the same.

**The fix, on Windows only.** Inside a scale change we resize nothing:
we give Slint the factor and then the window's present size at it. The
factor is winit's current one, not the event's, which may have been held
back past its time; one Slint already has does nothing. The least is
given to winit in winit's own logical pixels, which it turns into each
monitor's itself, so a change needs no call. Slint gives winit a least
in pixels whenever the layout's least, most, or preferred size changes,
and winit does not say which it holds, so we watch the same layout and
give ours again after each such change, and only then
(`window_fit/least.rs`). Giving
it sets the window's size again, so a maximized, full screen, or
minimized window waits for it until it is normal. At an interface scale
of 100% Slint's backend sets the factor, and we add the size and the
least. X11, Wayland, and the Mac are as they were.

**The surface.** Our copy of the renderer holds each side of the surface
to the device's largest texture, and the viewport's renderer holds the
Develop and Cull views' targets the same way, with Cull's tiles cut to
it. Every size within the
limit is as before, so §1018's fix stands. Past it the scene is cropped;
DX12 stretches that crop over the window, and Vulkan may draw nothing
until the window is back within the limit.

The tests replay the logged sizes through a model of the monitors: with
the least set inside the change the window doubles as logged. Without it
that model cannot bounce, so it proves only that the logical size is
kept. A second gives the window a place and applies winit's own last
resize after each change: from every place tried across the edge a move
is one change at most. Both are our reading of winit's source.

**Left.** None of it has run on Windows. A layout that changes while the
window is maximized leaves winit with Slint's least in pixels until the
window is normal; moved to a monitor of a lower scale meanwhile, that
least could be larger than the monitor. Slint's own textures for a layer
or a shadow are sized by the item, and one as large as such a window
would still be refused.

Landed untried on Windows: the tests are ours, on Linux. The hand test on
two monitors at different scales is still owed, in the backlog.
