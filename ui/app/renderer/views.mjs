import { viewRegistry } from './view-registry.mjs';
import { outputsFromScene } from './outputs.mjs';
import { surfaceInlets } from './surface.mjs';
import prompt from './view-prompt.mjs';
import agent from './view-agent.mjs';
import terminal from './view-terminal.mjs';
import tools from './view-tools.mjs';
import transcript from './view-transcript.mjs';
import notebook from './view-notebook.mjs';
import boundary from './view-boundary.mjs';
import basic from './view-basic.mjs';
import task from './view-task.mjs';
import number from './view-number.mjs';
import trend from './view-trend.mjs';
import timing from './view-timing.mjs';
import routing from './view-routing.mjs';
import alerting from './view-alerting.mjs';
import table from './view-table.mjs';
import response from './view-response.mjs';
import output from './view-output.mjs';
import value from './view-value.mjs';
import markdown from './view-markdown.mjs';
import feed from './view-feed.mjs';
import notification from './view-notification.mjs';
import peer from './view-peer.mjs';
import assembly from './view-assembly.mjs';
import instances from './view-instances.mjs';
import scope from './view-scope.mjs';
import form from './view-form.mjs';

const registry = viewRegistry([prompt, agent, terminal, tools, transcript, notebook, boundary, basic, task, number,
  trend, timing, routing, alerting, table, response, output, value, markdown, feed, notification, peer, assembly,
  instances, scope, form], (graph, page, registry) => outputsFromScene(graph, id => id).surfaces
    .flatMap(surface => surfaceInlets(surface, page, registry)));

export const views = Object.freeze({
  ...registry,
  streamContext(surface) {
    const { session, live, code, inject, ensureMount, look } = surface;
    return { session, live, code, inject, ensureMount, look, historical: surface.historical,
      approvals: live ? surface.approvalCount : undefined,
      approvalCode: live ? surface.approvalCode : undefined };
  },
});
