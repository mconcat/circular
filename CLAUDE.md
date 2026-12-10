# Circular

**[AGENTS.md](AGENTS.md) explains how to author a Circular pipeline. Read it.**

Before writing code, learn the execution model in [AGENTS.md](AGENTS.md). Active actors run as
tasks, pipelines have no built-in end, branches use fan-out and filters, transforms belong to
the destination inlet, cycles are allowed, and the journal defines the current state. The guide
also covers connections, harness binding, two worked authoring examples, deployment,
observation, pause and replay, operating limits, and assumptions from workflow engines that do
not apply here.

For help setting up the machine, the user can consult [README.md](README.md) and
[QUICKSTART.md](QUICKSTART.md).
