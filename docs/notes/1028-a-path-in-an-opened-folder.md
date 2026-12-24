# §1028. A path in an opened folder is somebody else's word (2026-12-22)

A folder a user opens may come from somebody else: a client's delivery,
a preset pack, a share. Its files hold names and paths, and its entries
may be links. Reading the code, we found places where one of those
decided where we wrote, or whom Windows spoke to.

**Links at an export's name.** An export took a link to nothing for a
free name and wrote the file it named; under **Overwrite** it wrote over
a linked file. A link of any kind is now a file we did not make. Every
policy but plain **Overwrite** goes beside it or passes it over, and
**Overwrite** replaces the link itself. This turns round §1021, which
kept a link and wrote its target: exporting through a file link on
purpose no longer works, the link being replaced by the export and its
target left as it was. A name under `/dev`, which only a user types, is
still followed: `/dev/stdout` is a link on Linux.

**A carried set's hints.** A set beside the frames says where its other
frames were, and we write a copy of it there when that is under a root.
A hint with `..` in it began with a root and led anywhere. Such a hint
now names no folder. One in another of the user's roots works as before.

**Network paths.** On Windows, asking whether `\\server\share` is there
opens a connection and may offer the account's login hash, and a
collection's hint reached the disk so when its folder was opened.
`greycard_core::network` tells such a path by its text alone, and a hint
is asked about only under a root or a folder the index holds. One we do
not ask about counts as out of reach, so **Forget missing** keeps it.

**A set's size.** A set's file is read up to 64 MB, some 250,000 frames.
What a larger one holds we cannot say, so it is treated as a later
build's: passed over, logged once a run, and never written over or removed.

**Left open: a `.greycard` that is a link.** Sidecars and sets are
written, and old ones removed, wherever it leads. A sender can plant one,
but a user may as well have linked their own to another disk, and nothing
about a link says who made it. Refusing to write through it would lose
that user's edits, so what to do instead is still to be decided.

**Left open: the network paths in a Lightroom catalog.** A root, its
name, and where the catalog last was are asked about as before, so on
Windows a catalog from somebody else can name a server that is then
offered the login. Refusing those under no root would close that, but
the usual first import from a NAS is a catalog on this machine, its
photos on `\\nas\photos`, and no root there yet: every one of its folders
would be not found, with the reason only in the log. Importing is also
something the user sets out to do, where a hint is met by opening a
folder. Which matters more is still to be decided.

What else remains:

- An export folder that is itself a link is followed.
- A hint may still name any folder under the roots, one reached through a
  linked folder included.
- Listing an opened folder follows the links in it, one to a server too.
- The exception for `/dev` covers all of it: a link under `/dev/shm`,
  where anyone may make one, is followed.
- Our own write of a set is not held to the 64 MB: a collection past it
  leaves one carried copy that every machine then ignores.
- Once a root on a share is removed, and the index holds none of its
  folders, the hints there count as out of reach and cannot be forgotten.
- Many sets, each under the limit, are still all read.
- None of this has run on Windows; the paths are judged as text in tests
  on Linux.
