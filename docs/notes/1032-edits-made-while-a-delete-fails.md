# §1032. Edits made while a delete fails (2026-12-23)

*2026-12-23*

While a delete runs on its thread (§190), the frames it was handed take
no sidecar: one written then would land beside a frame just trashed. The
change stayed in memory, on the thought that the frame is going. When the
trash refused it, or the delete's thread failed, the frame stayed, showing
the change, and nothing wrote it: not the landing, nor the retries when
the folder or the window is left. The frame's next change did, if one
came. Found by reading and noted as not reproduced; a rating given during
a delete that fails reproduces it.

The delete now keeps what a move keeps (`move_frames::PendingSave`): a
copy of the sidecar at each change it holds back. When it lands, a frame
that is still on disk is saved, from the list where it is listed, else
from the copy. A frame that went, by the delete or by another hand, gets
nothing. Every save that is held back goes through `sidecars::mark_held`,
for a move and a delete alike.

**Left out.**
- **A folder left and opened again before the delete lands.** The frame
  is then listed as it was read again, without the change, and that is
  what is saved. A move has the same gap.
- **Quitting while a delete runs.** Nothing lands, as before (§190), and
  a change held then is lost.
