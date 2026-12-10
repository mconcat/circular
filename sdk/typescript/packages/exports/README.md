# `@circular/exports`

There is no standalone `mount()` export in this package. The old three-argument function is retired.
`handle.mount()` is available only through an authoring host implementing export declarations.
If the host is missing or lacks export declarations, `handle.mount()` rejects with `CIRCULAR_EXPORT_MOUNT_HOST_MISSING`. The message explains that the host does not implement export mounting. Importing the package
does not install the host. Declare mounts through the installed SDK code execution host.

Handles bind roles with `.mount(name, role?)`.
`surface(name, defineExport({ roles, params?, operations?, surfaces }))` attaches a screen to that name.
The old unspecified-wire error was retired with the three-argument mount.

The fixed roles are request, progress, result, and error. The request role binds a writable ingress boundary. The other roles observe ports. A surface declares exactly the roles bound under its name.

The installed prepass reads structural AST without executing authored callbacks. It accepts all thirteen
export builders, their existing cell/placeholder modifiers, and symbolic role/parameter references.
Arbitrary JavaScript is rejected. `prompt` keeps its existing textInput/placeholder normalization.
The printer emits a surface line after its handle mount lines and preserves the core Value bytes.

The third member `Export.surface` is an optional core Value. The declaration and the
compacted snapshot use the same field.
Absence removes the screen; explicit null is preserved by the wire codec. A builder program uses
`defineExport` and the existing symbolic tokens. If the generator cannot print a foreign Value, it reports a diagnostic.

A form export mode combines textInput, button, toggle, select, prompt and composer with a
messages view. Save the form in `proposal.ts` in a `circular edit` session. On approval,
its input boundary binds request and its tap binds result to a name such as
`team-form`. A form's harness choices are submitted data: they do not grant or bind a harness.
