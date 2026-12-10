# Getting Started

The opening note sits to the left of the agent. Tell the agent what you want to build, or say **Start the tutorial** for a tour of a small online shop. With Codex or pi, setup opens the interactive terminal on the agent card. The tour needs a bound agent with instructions and Edit access; pi accepts Edit on its terminal, while its starting declaration omits `instructions`.

First, the agent proposes a live monitor. Review **Added access** for the shop and approve the edit. A product list reading arrives every two seconds. Draw a wire from **Product log** to **Response time (ms)** and use the wire’s **+** to map each reading to `event.took_ms`.

Next, ask **Coder** to find and fix the slow list. The number changes as soon as the shop serves the next request. Then bring in four QA agents to check the list, two products and a checkout. A feedback wire sends failed reports to Coder. Each reply from Coder runs the checks again.

Deployment starts the shop at `http://127.0.0.1:18770` and preserves edits in `~/.local/share/circular-shop/shop.mjs`. The server exits after two idle hours. The [guide](GUIDE.md#shop-reference) includes the measurement API, recovery command and source reset.

Desktop setup deploys both templates. To set up a fresh pipeline from the CLI, use the same order.

```sh
circular template deploy terminal-agent --state <dir> --pipeline <hex>
circular template deploy getting-started --state <dir> --pipeline <hex>
```

On the floating canvas, **Help → Getting Started** brings the opening note back into view.
