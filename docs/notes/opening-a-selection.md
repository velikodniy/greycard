# Finding the raws of a selection

When the desktop hands the window a selection (§148), a camera JPEG
opens its raw. Looking for that raw used to list the folder once per
JPEG. Each raw, whether named or found, then cost another listing for
its companions. The window discarded those companions and gathered
them again for the whole selection on its listing thread.

`files::list_paths` now groups the JPEGs named by the selection by
folder, after following sidecars. One listing per group finds the
candidates for all its stems. `pairs::pairs_in` makes the same choice
as for a single JPEG, including leaving an export on its own (§972).
A folder opened as part of the selection already has its pairs, so
none of its frames needs that lookup.

Each raw takes the JPEG's place before duplicates are dropped, so the
first mention of a frame still decides where it appears. A selection
of raws alone needs no folder listing until the window gathers their
companions.
