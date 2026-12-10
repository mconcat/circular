# @circular/specs

The daemon owns actor types, configuration admission, and ports. The SDK consumes
`actor.catalog`, `actor.create-inputs`, and `actor.create-admission` responses.
`createProviderBindingRegistry` maps SDK imports to constructor names; it does not
supply spec identity or validate the daemon's configuration rules.

The declaration generator uses captured catalog and create-inputs responses. Tests use the same pair as their expected result. It is not the connected daemon's current catalog or a spec_set.
The execution host consumes daemon admission before
sending an edit, including approval policy rejections.

For effect actors, the `capabilities` slot in `actor.create-inputs` carries a
`policies` object. Its keys name the capabilities declared by that actor; each
value is an array of input slots with full config paths. The `approval` slot
publishes the closed values `"none"` and `"required"`. Filesystem policies also
publish `roots` as an array of strings; admission requires absolute paths.
Supply these inputs for each required policy. The requirement on the `capabilities` slot determines which policies you must supply. When it is mandatory
(`request`, `notify`, `file`), every policy it lists is demanded, and
the draft's `missing` list names `capabilities`. When the slot is optional (`tool_executor`), supply policies only for the effects used by the declared tools. The policy metadata adds no defaults to the draft.
Supply explicit approval and roots for the demanded policies, then submit the
config to `actor.create-admission`.

For example, a request's metadata names `HttpFetch` and the path
`capabilities.HttpFetch.approval`. Author
`capabilities: { HttpFetch: { approval: "required" } }` to request approval for
that authority. Select `"none"` only when the intended policy requires no approval.

Configuration and port admission come from the connected daemon. Use the query responses
above when preparing declarations; local TypeScript types describe SDK input spellings
and do not replace daemon admission.

Conditional actor constructors (such as `agent` with `tools` and `file` with `mode`)
select ports from their configuration. `generated/config-ports.json` is a build-time projection
of the Rust registration's conditional port rule, produced at the repository root
with `cargo run --locked -p actors --example config_ports`. The generated SDK
declarations and actor surface are committed alongside the source. Runtime ports still come from
the connected daemon's admission answer.
