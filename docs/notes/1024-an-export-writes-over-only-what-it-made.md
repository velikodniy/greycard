# §1024. An export writes over only what it made (2026-12-22)

A read of the export code found two ways for an export to write over
a file that was not ours. **Overwrite if changed** asked about a file
it could not prove it made only in the Export menu; the queue and the
command line went ahead and replaced it. And within one set, a frame
could take a name already planned for another frame of the set.

We now hold one rule everywhere: under every policy but plain
**Overwrite**, an export writes over a file only when the frame's own
export record proves we made it, by its size and its hash. A record
made in another folder counts, so a renamed export folder does not
bring the question back.

- **Names in a set.** The set plans every name before the first frame
  develops, and a name planned for one frame, or held by a source
  file, is never given to another.
- **Overwrite if changed, where nothing asks.** The queue and the
  command line write beside a file they cannot prove. So that each
  run does not add another copy, they look at the frame's numbered
  copies first: one that is current is passed over, one of ours that
  is out of date is replaced.
- **Keep both** always takes the next free name. It never replaces an
  earlier copy, ours or not.
- **At landing.** The name is chosen before the frame develops and the
  file lands seconds later. A file bound for a free name now lands
  with a rename that refuses to replace (the import's, moved to
  `greycard-core`), and a copy of ours about to be replaced is hashed
  again first. Where another program got there in between, the policy
  is asked again: a new name, or nothing under **Skip**.

Plain **Overwrite** is left as it was: it replaces what is at the
name, which is what it says.

What we chose not to do: refuse **Overwrite if changed** on the
command line for runs that keep no record (`--no-sidecars`, or a
setting given in place of the frame's edit). Those runs cannot prove
a file, so each adds a copy and destroys nothing; the guide says so.
A refusal needs words we have not agreed.

What remains is in the backlog: narrow gaps on Windows while a held
file is retried and through a link that appears at the last moment,
the last-resort rename on volumes with neither no-replace method, and
none of it run on Windows or macOS yet.
