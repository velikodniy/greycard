# §1031. A develop is never written over its source (2026-12-23)

*2026-12-23*

`greycard develop photo.dng --dng photo.dng --on-exists overwrite` wrote
the linear DNG over the raw it was made from, warned only that a file was
there, and exited 0. A TIFF with `--output` and a picture with
`--preview` went the same way. Found by reading and noted as not
reproduced; the first command, on a synthetic DNG, reproduces it.

The names are settled before anything is decoded, and there an output
that would replace the source is now an error, as a merge refuses to
write over its frames. The whole run stops, with nothing written, rather
than leaving that one output out. The two are compared by their canonical
paths, so another spelling or a symbolic link is caught too. `increment`
and `skip` never replace a file, and do as before.

**Left out.**
- **A hard link to the source.** Its canonical path is its own, so it is
  not seen as the same file. The merge's check has the same gap.
- **Two outputs given one name.** With `overwrite` the later one still
  replaces the earlier.
