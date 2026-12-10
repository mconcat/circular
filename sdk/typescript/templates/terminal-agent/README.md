# Terminal Agent — an agent and its Activity window on the root canvas

This template declares an `agent` and an `activity` tap in the root scope, with a
request mount named `agent` and byte results. Turns use the default approval setting, `none`.
When the harness supports instructions, the agent reads `EDITING.md` and `current.ts` in its node folder before editing. It consults the shop guide when the person asks for the tour. On the floating canvas, an edit
waiting for approval is listed under the agent's name with **Approve** and **Deny**.

The agent's top-left corner is (540, 0), and its size is 800 × 600 layout units.
The `activity` window is 480 × 480 layout units, with its top-left corner at (1400, 60), to the right of the agent.
It receives the agent's `record` output and shows it with the `transcript` view, headed **Activity**.
The opening note for `getting-started` sits to the agent's left.

`--harness <name>` selects the harness (default `claude`). A harness that lists `pty` uses a terminal with a `keys` request mount. Otherwise, the **Draft** input sends text to the agent’s `turn` inlet.
If the candidate’s `config_keys` lists `instructions`, the template includes the instructions.
If it lists `capabilities.Edit`, the template grants Edit with approval required.
Without that grant, the agent cannot edit the pipeline.
The selected harness needs a binding on
this machine; without it the agent shows **Waiting for binding**. On the floating
canvas, press the agent's name and hold **Bind** in its list to bind the program the
daemon found. From a terminal, use
`circular harness list --state <dir> --json` to inspect bindings and candidates,
and `circular harness bind <name> --program <absolute-path> --state <dir>` to bind
the program. Preparation does not find or run the harness.

In any project, opening a root with no authored commit shows setup on the floating canvas.
**Start** binds the programs found or chosen in setup, then deploys this template
with the selected harness. A saved binding is kept unless you choose a different program.

After binding, setup deploys `getting-started`. It starts the local demo shop in the background and adds a short note. Ask the agent to build your own pipeline, or say **Start the tutorial**. On the tour you approve a shop monitor, wire up its response time, then invite Coder and four QA agents to find and repair bugs while the shop runs.
If the agent shows **Waiting for binding**, bind its harness as described above.
On the floating canvas, **Help → Getting Started** redeploys the note in the selected pipeline
and shows it.
An already authored pipeline keeps its contents,
including a canvas from which the starting agent has been removed.

To deploy it explicitly:

```sh
circular template deploy terminal-agent --state <dir> --pipeline <hex>
```
