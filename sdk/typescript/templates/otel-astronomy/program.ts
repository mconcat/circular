/**
 * On-call for the OpenTelemetry Astronomy Shop: a demo pipeline with one cell per failing service.
 *
 * prepare.mjs fills in six values before the common host runs this program:
 *   $PROMETHEUS     the demo's Prometheus, for example http://127.0.0.1:9090
 *   $DEMO           the demo's web address, for its feature flag editor
 *   $DEMO_EGRESS    the host:port of $DEMO, the destination the action tools list in egress
 *   $TEMPLATE       this template's directory, where the action programs live
 *   $FAULT_FLAGS    the fault table: which demo feature flag breaks which service (FAULT_FLAGS in prepare.mjs)
 *   $SIGNALS_QUERY  the Prometheus question below, URL encoded (SIGNALS_QUERY in prepare.mjs)
 *
 * The question returns two signals for every service that had a failed request in the last five
 * minutes: its failed requests per minute, and the p95 latency of its requests in milliseconds.
 * A request is a span the service recorded as a server; the calls it makes itself are not counted.
 * A service with no recent failed request is not in the answer, so it gets no cell.
 */
import { agent, alert, debounce, match, notify, projectInput, projectOutput, replicator, request, text, timer, toolExecutor } from "@circular/core";

/**
 * The cell: everything below runs once per failing service, and each cell holds its own alert
 * state, its own timers, its own investigator conversation and its own pending approval.
 */
function $INCIDENT() {
  /** This service's samples, every 15 seconds: { service, flag, signal, value }. */
  let sample = projectInput({ topic: "sample" });

  /** Alert: failed calls for 30 seconds fire it; 60 quiet seconds return it to ok. */
  let failing = alert("event.value > 0.5", { firing_delay: 30000n, recovery_delay: 60000n });
  sample.filter("event.signal == 'failed_per_minute'").into(failing);

  /**
   * The latest failed-calls sample, read when the alert fires. The alert's transition carries
   * only its two states; this sample names the cell's service and its fault flag.
   */
  let opened = text({ format: "json", text: "{}" });
  sample.filter("event.signal == 'failed_per_minute'").into(opened.in.set);
  failing.out.transition.filter("event.from == 'Ok' && event.to == 'Firing'").into(opened.in.bang);

  /**
   * Investigator: one agent for the life of this cell, so every turn continues the same
   * conversation. The opening turn is the alert; the turns after it are evidence.
   */
  let investigator = agent({ harness: "claude" });
  opened.out.text
    .filter("size(event) > 0")
    .map("'You are investigating ' + event.service + ' in the Astronomy Shop, the OpenTelemetry demo store. Its alert just fired at ' + string(int(event.value)) + ' failed calls per minute. The demo injects faults through feature flags; turning ' + event.flag + ' off requires human approval. In at most three short lines, tell the on-call engineer what to check first. Do not use tools.'")
    .into(investigator.in.turn);

  /**
   * Evidence: newest failed calls per minute and newest p95 latency samples, keeping only the
   * latest sample while the investigator is busy; older ones are dropped and recorded as dropped.
   */
  sample.filter("event.signal == 'failed_per_minute'")
    .map("'Latest failed server requests per minute: ' + string(int(event.value)) + ' (rounded down). If you have not been told about an alert in this conversation, or this does not change your assessment, reply with exactly: no change. Otherwise reply in at most two short lines. Do not use tools.'")
    .into(investigator.in.turn, { delay: 60000n, policy: { delivery: { mode: "BestEffort", onFull: "DropOldest" }, capacity: 1n } });
  sample.filter("event.signal == 'p95_ms'")
    .map("'Evidence: latest p95 latency is ' + string(int(event.value)) + ' ms. If you have not been told about an alert in this conversation, or this does not change your assessment, reply with exactly: no change. Otherwise reply in at most two short lines. Do not use tools.'")
    .into(investigator.in.turn, { delay: 60000n, policy: { delivery: { mode: "BestEffort", onFull: "DropOldest" }, capacity: 1n } });

  /** Notes leave the cell only when the investigator's assessment changed. */
  let note = projectOutput({ topic: "notification" });
  investigator.out.result
    .filter("!(string(event).startsWith('no change') || string(event).startsWith('No change'))")
    .map("{'title': 'Astronomy Shop: investigator note', 'body': string(event)}")
    .into(note);

  /**
   * Actions: turn this service's fault flag off, which waits for your approval, or page the
   * on-call engineer. The call id is the service, so every result says which service it was for.
   */
  let act = toolExecutor({
    capabilities: { ProcessSpawn: { approval: "none", egress: ["$DEMO_EGRESS"] } },
    tools: {
      page: { effect: "spawn", program: "$TEMPLATE/bin/page", arguments: [] },
      flag_off: { effect: "spawn", program: "$TEMPLATE/bin/flag-off", arguments: ["$DEMO", "-"], approval: "required" },
    },
  });
  opened.out.text
    .filter("size(event) > 0")
    .map("{'id': bytes(event.service), 'tool': 'flag_off', 'arguments': bytes(event.flag)}")
    .into(act.in.call);

  /**
   * An action counts when it ran and its program exited 0. Any other result is not a step toward
   * recovery: a denied request, an action the executor could not run, or a program that exited
   * non-zero (`exit_nonzero`). An Err names the effect failure kind, such as `approval_denied`
   * for a denied request, or the reason code for another rejection on the on-call channel.
   * Neither failure path schedules a re-check.
   */
  let action_result = match(act.out.result);
  action_result.out.err
    .map("{'title': 'Astronomy Shop: ' + string(event.body.call) + ' action not taken', 'body': 'The action did not run: ' + (event.code == 'processing' && event.detail[0] == 'effect_failed' ? string(event.detail[1][0]) : event.code) + '. No recovery check scheduled.', 'code': event.code == 'processing' && event.detail[0] == 'effect_failed' ? string(event.detail[1][0]) : event.code}")
    .into(note);
  action_result.out.ok
    .filter("event.value.exit != 0")
    .map("{'title': 'Astronomy Shop: ' + string(event.call) + ' action not taken', 'body': 'The action program exited ' + string(event.value.exit) + '. No recovery check scheduled.', 'code': 'exit_nonzero'}")
    .into(note);

  /**
   * Verification: once the actions that ran have been quiet for 90 seconds, read the
   * failed-requests sample this service reported after the last of them. Each action that ran
   * puts the re-check back to "no sample yet", the service's name with no value, and each sample
   * that arrives after it replaces that.
   */
  let settle = debounce({ quiet_window: 90000n });
  action_result.out.ok.filter("event.value.exit == 0").into(settle);
  let recheck = text({ format: "json", text: "{}" });
  action_result.out.ok.filter("event.value.exit == 0").map("{'service': string(event.call)}").into(recheck.in.set);
  sample.filter("event.signal == 'failed_per_minute'").into(recheck.in.set);
  settle.out.event.into(recheck.in.bang);

  /**
   * The verdict is one of three words. `recovered`: the sample after the action is at or below the
   * alert's threshold. `failing`: it is above it. `no_sample`: no sample arrived after the action.
   * A service missing from Prometheus's answer is not a service with 0 failed requests, so the
   * cell cannot tell whether it recovered. `reading` is what the re-check read.
   */
  let verdict = recheck.out.text
    .filter("size(event) > 0")
    .map("{'service': event.service, 'verdict': has(event.value) ? (event.value <= 0.5 ? 'recovered' : 'failing') : 'no_sample', 'reading': event}")
    .tap();

  /** Recovered: say so on the on-call channel. */
  verdict.out.event
    .filter("event.verdict == 'recovered'")
    .map("{'title': 'Astronomy Shop: ' + event.service + ' recovered', 'body': 'The re-check found ' + string(int(event.reading.value)) + ' failed calls per minute.', 'code': 'recovered'}")
    .into(note);

  /**
   * No sample: tell the on-call channel that the cell cannot tell, and stop there. Asking again
   * would wait on the same missing answer, and a person can look at the service directly. This is
   * the second wire from the verdict to the notes, so it takes ordinal 1.
   */
  verdict.out.event
    .filter("event.verdict == 'no_sample'")
    .map("{'title': 'Astronomy Shop: ' + event.service + ' not verified', 'body': 'No failure-rate sample arrived after the action. Recovery is unconfirmed.', 'code': 'no_sample'}")
    .into(note, { ordinal: 1 });

  /**
   * Still failing: page. A page that ran settles like any action that ran, so the same re-check
   * runs again on a sample that arrives after the page. This is the loop's back edge.
   */
  verdict.out.event
    .filter("event.verdict == 'failing'")
    .map("{'id': bytes(event.service), 'tool': 'page', 'arguments': bytes(event.service + ' still failing after the action: ' + string(int(event.reading.value)) + ' failed calls per minute')}")
    .into(act.in.call);
}

/** Watch: every 15 seconds, ask Prometheus for the signals of every recently failing service. */
export let poll = timer({ every: 15000n });
export let signals = request({
  method: "get",
  url: "$PROMETHEUS/api/v1/query?query=$SIGNALS_QUERY",
  capabilities: { HttpFetch: { approval: "none" } },
});
poll.out.tick.into(signals);

/**
 * One cell per service in the fault table. A cell is minted by its service's first sample.
 * capacity 4: one cell for each service in the fault table, so no cell pushes another out.
 * ttl 15 minutes: each accepted sample restarts the cell's inactivity timer. While a service
 * is failing, the 15-second poll keeps its cell alive. After its failures leave the query's
 * five-minute window, samples stop and the cell retires 15 minutes after its last sample.
 * That quiet period keeps the cell's incident context through gaps in polling and leaves
 * time for the 90-second settle and re-check after samples stop.
 */
export let services = replicator({ template: $INCIDENT, in: ["sample"], out: ["notification"], at: ["service"], ttl: 900000n, capacity: 4n });

/**
 * Samples: one event per service and signal, { service, flag, signal, value }, for the services
 * in the fault table. The replicator sends each one to its service's cell.
 */
export let samples = signals.out.response
  .parse({ decoder: "json", field: "body" })
  .flatten({ at: ["data", "result"] })
  .filter("event.data.result.metric.service_name in $FAULT_FLAGS && event.data.result.value[1] != 'NaN'")
  .map("{'service': event.data.result.metric.service_name, 'flag': $FAULT_FLAGS[event.data.result.metric.service_name], 'signal': event.data.result.metric.signal, 'value': double(event.data.result.value[1])}")
  .tap();
samples.into(services);

/** The on-call channel: investigator notes and recoveries from every cell. */
export let oncall = notify({
  program: "$TEMPLATE/bin/page",
  minimum_interval: 0n,
  during_interval: "queue",
  capabilities: { UserNotify: { approval: "none" } },
});
services.out.notification.into(oncall.in.notification);
