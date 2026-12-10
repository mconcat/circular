import { webhook, match, route, alert, toolExecutor, notify as notifyActor, tap } from '@circular/core';

export const incident_input = webhook({
  listen: $LISTEN,
  path: $PATH,$BEARER_SECRET_FIELD
});
export const input_match = match();
export const input_route = route({ at: ['tool'], cases: { remediate: 'remediate' } });
export const invalid_incident = alert('true', { firing_delay: 1n, recovery_delay: 1n });
export const remediate = toolExecutor({
  capabilities: { ProcessSpawn: { approval: 'none' } },
  tools: { remediate: { effect: 'spawn', program: $REMEDIATOR, arguments: [] } },
});
export const notify = notifyActor({
  capabilities: { UserNotify: { approval: 'none' } },
  $NOTIFY_SINK_FIELD, minimum_interval: 0n, during_interval: 'suppress',
});
export const verify = toolExecutor({
  capabilities: { ProcessSpawn: { approval: 'none' } },
  tools: { verify: { effect: 'spawn', program: $VERIFIER, arguments: [] } },
});
export const resolved = tap();

incident_input.parse({ decoder: 'json', field: 'body', arguments: {} })
  .map("'alerts' in event ? {'id': string(event.alerts[0].fingerprint), 'tool': 'remediate', 'arguments': string(event.alerts[0].labels.fault_flag) + ' ' + string(event.status) + ' ' + string(event.alerts[0].labels.alertname)} : {'id': 'invalid-incident', 'tool': 'unmatched', 'arguments': ''}")
  .into(input_match);
input_match.out.ok.into(input_route);
input_match.out.err.map("{'id': 'invalid-incident', 'tool': 'preprocess', 'arguments': event.code}").into(invalid_incident);
input_route.out.route_remediate.into(remediate.in.call);
input_route.out.unmatched.into(invalid_incident);
export const remediate_match = match(remediate.out.result);
remediate_match.out.err.map("{'id': 'invalid-incident', 'tool': 'remediate', 'arguments': event.code == 'processing' && event.detail[0] == 'effect_failed' ? string(event.detail[1][0]) : event.code}").into(invalid_incident);
remediate_match.out.ok.filter('event.value.exit != 0')
  .map("{'title': 'Incident remediation failed', 'body': 'remediator exited ' + string(event.value.exit)}").into(notify);
remediate_match.out.ok.filter('event.value.exit == 0')
  .map("{'id': 'verify-call', 'tool': 'verify', 'arguments': ''}").into(verify.in.call);
export const verify_match = match(verify.out.result);
verify_match.out.err
  .map("{'title': 'Incident verification failed', 'body': 'verifier failed: ' + (event.code == 'processing' && event.detail[0] == 'effect_failed' ? string(event.detail[1][0]) : event.code)}").into(notify);
verify_match.out.ok.filter('event.value.exit == 0').into(resolved);
resolved.out.event.map("{'title': 'Incident resolved', 'body': 'verifier confirmed the remediation: ' + string(event.value.stdout)}").into(notify);
verify_match.out.ok.filter('event.value.exit != 0')
  .map("{'title': 'Incident verification failed', 'body': 'verifier exited ' + string(event.value.exit)}").into(notify);

resolved.in.event.mount('resolved-door', 'result');
notify.in.notification.mount('escalation-door', 'result');
invalid_incident.in.event.mount('invalid-incident-door', 'result');
