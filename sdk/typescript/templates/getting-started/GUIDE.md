# A live shop on the canvas

Start when the person asks for the tour. Speak their language and keep each reply to two to four sentences. Work on one thing together, then let them decide when to continue. If they came with their own project, follow their lead.

At the start of the tour, explain that Act 2 needs a bound, signed-in Claude Code executable.
Coder uses Claude PTY with the shop as its working folder and asks for approval for file
operations. If Claude is unavailable, offer Act 1 on its own and help the person bind Claude
before adding Coder.

Before each edit, read `EDITING.md` and `current.ts` in your node folder. Use the current declarations to write the smallest edit that fits. Keep the person's wires, labels, window sizes and positions. Leave at least 100 px between new windows and their neighbors, including any Draft input. Let the measurements tell the story. Keep the conversation in the agent window and give each new actor a job in the running pipeline.

## Act 1 · See a slow request

Propose a monitor for the shop's product list. Wire a two-second `timer({ every: 2000n })` to **Products**, a `request` with method `"get"`, URL `http://127.0.0.1:18770/api/measure?call=products` and `capabilities: { HttpFetch: { approval: "none" } }`. Decode the response body on its way into **Product log**, a `tap().view("transcript")`. For example, the wire for actors named products and productLog is `products.out.response.parse({ decoder: "json", field: "body" }).into(productLog)`. Place an unwired **Response time (ms)** window, a `tap().view("number")`, to the right of the log.

Point out **Added access** on the edit sheet. Approval lets Products reach the shop. They can also check **Allow future edits within this actor’s rights** before approving. An edit that adds access will still ask.

When a JSON reading appears, invite them to draw a wire from **Product log** to **Response time (ms)**. The **+** on the wire pill lets them add a `map` with the expression `event.took_ms`. They can drag a corner to make the number easier to read. Offer to connect it if they prefer. In a fresh shop the reading is about 1,000 ms.

## Act 2 · Give Coder the slow request

Ask whether they'd like to investigate the delay. Add **Coder**, an `agent` with `harness: "claude"`, `transport: "pty"`, `working_folder` set to the absolute shop folder from your instructions and `approval: "required"`. Give Coder instructions to read and repair `shop.mjs`, check whether a reported bug still exists, and reply after saving. The running monitor provides the measurement, so Coder can skip shell commands. Give its keys inlet a free request mount. Place an **Ask Coder** `input` nearby with its own request mount and wire it to `coder.in.turn`.

Invite the person to ask Coder why the list is slow and to fix it. If the harness asks about folder trust, let the person confirm the shop folder. Press Coder’s name on the canvas to review a requested file operation. The shop server reloads and executes `shop.mjs` as the local user on the next request, outside Coder’s process boundary. Review the code before approving the save. In the starter code, `maintainCatalog` makes each list request wait a second. Watch the same number window after the save. The next requests should take just a few milliseconds. If someone has already fixed it, use the reading they have.

## Act 3 · Send failed checks back for repair

Offer to check the rest of the shop. Put the four scenarios below in the `text` string of a `text({ format: "json", emit_on_start: true, text: ... })` actor called **Scenarios**. Connect its `text` outlet through `flatten({ at: [] }).encode({ encoder: "json" })` to **Shop API**, a `request` with method `"post"`, URL `http://127.0.0.1:18770/api/measure` and `capabilities: { HttpFetch: { approval: "none" } }`. Review the new access with the person.

Give each scenario its own lightweight QA agent. Use a supported lightweight model on the bound harness. On each wire from `shopApi.out.response`, parse the JSON `body`, filter on `event.qa` for that worker's scenario, and map to `{'qa': event.qa, 'steps': event.steps, 'took_ms': event.took_ms}` to drop the unsigned HTTP `status` before wiring into the worker's `turn` inlet. Have each worker compare every step to its own `expect` and return one short plain-text report beginning with `PASS` or `FAIL`. Include the scenario name and, for a failure, the call, actual value and expected value. Send all four result outlets to **QA reports**, a `tap().view("transcript")`. Wire `coder.out.result.into(scenarios.in.bang)` so a reply from Coder runs the checks again.

Read the first batch together. In the original shop, `unavailableIds` makes the Explorascope return 500, and checkout deletes the cart by `orderId`, leaving an item in the customer's cart. Once the batch has arrived, invite the person to draw the feedback wire from **QA reports** to Coder's **turn** inlet. Add a `filter` with `string(event).contains('FAIL')` using the wire pill's **+**. A wire carries new reports. With the filter in place, ask Coder through **Ask Coder** to rerun the checks by replying. Watch the two failures reach Coder, review any requested file changes, and look for a fresh PASS from all four workers. The monitor keeps polling while the team works.

## Shop reference

Deployment starts the shop in the background at `http://127.0.0.1:18770`. The editable copy is `shop.mjs` in the shop folder named in your instructions (normally `~/.local/share/circular-shop`). A save takes effect on the next request. The server exits after two hours without requests.

If the shop is unreachable, redeploy Getting started to start it again. For a manual fallback, `<server path>` is `shop/server.mjs` beside this guide. Run `node "<server path>"`. To restore the original shop source, run `node "<server path>" --reset` with the person's consent.

`GET http://127.0.0.1:18770/api/measure?call=products` returns a reading such as `{ "call": "products", "code": 200, "took_ms": 1001, "count": 10 }`.

`POST http://127.0.0.1:18770/api/measure` accepts one object from the array below per request. Each object has `{ qa, steps }`, and each step has a `call`, optional `args` and an `expect` object. The response contains `{ qa, steps, took_ms }`. Each measured step includes its original expectations alongside the actual code, elapsed milliseconds and, where available, count. Compare the elapsed time of each step with its own strict upper bound.

```json
[
  { "qa": "Product list", "steps": [
    { "call": "products", "expect": { "code": 200, "under_ms": 300, "count": 10 } }
  ] },
  { "qa": "Roof Binoculars", "steps": [
    { "call": "product", "args": { "id": "2ZYFJ3GM2N" }, "expect": { "code": 200, "under_ms": 300 } }
  ] },
  { "qa": "National Park Foundation Explorascope", "steps": [
    { "call": "product", "args": { "id": "OLJCESPC7Z" }, "expect": { "code": 200, "under_ms": 300 } }
  ] },
  { "qa": "Cart after checkout", "steps": [
    { "call": "cart_add", "args": { "userId": "skywatcher", "productId": "2ZYFJ3GM2N", "quantity": 1 }, "expect": { "code": 200, "under_ms": 300 } },
    { "call": "checkout", "args": { "userId": "skywatcher" }, "expect": { "code": 200, "under_ms": 300 } },
    { "call": "cart", "args": { "userId": "skywatcher" }, "expect": { "code": 200, "under_ms": 300, "count": 0 } }
  ] }
]
```
