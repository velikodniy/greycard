# §1034. The camera's style on the Info card (2026-12-23)

*2026-12-23*

Info's card said the camera, the lens, and the exposure, but not the
picture style or film simulation the camera was set to, though the
library's filter could find frames by it (issue 616). The card opened now
has a line for it under the camera and lens: "Classic Chrome".

The line is the library index's. The index reads the style with the EXIF
(`StyleTags`), an open does not, and a folder is indexed as it is opened,
so a develop would read the maker note again to say what the index has.
A frame shown before its row is read fills in when the pass reaches it,
in Develop as in the Loupe. The line is emptied wherever the camera's is,
an offline frame included, so it is never the last frame's.

The index's name is the camera match's group, "Fujifilm Classic Chrome".
The card drops the maker, which the line above has
(`StyleTags::style_name`). What has no group has no line: an adaptive
style such as Canon's Auto, a frame whose style a scene mode replaced, one
with a setting the reader does not know, and a maker with one rendering
and no name for it, Hasselblad. The settings laid over the style, a
Fujifilm's Color or Highlight Tone, are left for later.
