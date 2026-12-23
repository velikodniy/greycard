# Photo recipes over MCP

A vision assistant needs to see a change, compare it with another,
and write the one it chose. A current photo and a sequence of slider
moves would make each result depend on which requests arrived first.
Instead, each call names one file and gives all its changes, in
absolute units. The preview returns the picture itself, not a path
that the model might not be able to open.

The starting point is the Original on disk at the time of the call.
That means a save in the editor between preview and export counts.
Nothing holds a decode, a history, or an old copy of the edit for the
next request. A preset goes first, so an explicit zero can undo one
of its settings. A crop takes fractions of the picture the assistant
can see, including any framing already in force.

Running the command-line export would record a history entry, and a
preset could write a step. Turning sidecars off would lose the saved
edit. The read-only sidecar reader gives us that edit without importing
a neighboring Lightroom develop. Only the in-memory copy changes.

The embedded preview predates the edit. A reduced develop can leave
out denoise and capture sharpening. Instead both calls take the CPU
export's whole walk and sRGB finish, then the same encoder that writes
an ordinary export. Size, sharpening after resize, and compression can
still change fine detail. Missing models are reported, not downloaded.
Only one develop runs at a time to bound the memory held by decodes.

The host is trusted with local paths and with the pixels it passes to
its model. No source metadata goes with them. Only export publishes a
file. It claims the name without replacing anything after the complete
file is written, since a name free before the develop may be taken by
the time it ends.

## What the assistant needs to know

The tool descriptions say what one call takes and returns. The
[server instructions](https://blog.modelcontextprotocol.io/posts/2025-11-03-using-server-instructions/)
say what crosses calls: inspect the starting picture, compare at the
same size, keep the arguments that made the chosen preview, and export
only on request. The returned controls are not that recipe: a preset
can change more than the sliders shown, and the crop is relative to
the picture before it. A host can omit the instructions. They do not
enforce file access.

[MCP prompts](https://modelcontextprotocol.io/specification/2025-11-25/server/prompts)
are the user's choice. Refining one edit and comparing two alternatives
ask different questions of the same tools. Neither calls for another
tool, a saved session, or file access when the host gets the prompt.
The path and goal travel as quoted data in a user message, not as
server instructions.

The aim is to judge the picture, not to force every scene into the
same tonal range. [darktable's workflow](https://docs.darktable.org/usermanual/5.8/en/overview/workflow/process/)
puts the subject and the intended light first. [Adobe's tone and color guide](https://helpx.adobe.com/lightroom-classic/desktop/process-and-develop-photos/image-tone-color.html)
distinguishes useful highlight detail from bright reflections and
calls for a known neutral when setting white balance. [Nikon's framing examples](https://www.nikonusa.com/learn-and-explore/c/tips-and-techniques/5-easy-composition-guidelines)
show why a subject may need room to move. A scaled JPEG is useful
for those judgments, not for claiming that the sensor clipped or
that the full-size export is sharp. [Sharpening after resize](https://rawpedia.pixls.us/sharpening/)
can change the very edges being judged.
