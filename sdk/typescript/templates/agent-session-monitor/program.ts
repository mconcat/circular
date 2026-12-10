import { webhook, match, route, tap } from '@circular/core';

export const input_logs = webhook({
  listen: $LOGS_LISTEN,
  path: '/logs',$BEARER_SECRET_FIELD
});
export const input_metrics = webhook({
  listen: $METRICS_LISTEN,
  path: '/metrics',$BEARER_SECRET_FIELD
});
export const classify_logs_match = match();
export const by_class_logs = route({ at: ['classification'], cases: { normal: 'normal', warning: 'warning', error: 'error', unclassified: 'unclassified' } });
export const by_class_metrics = route({ at: ['classification'], cases: { normal: 'normal', warning: 'warning', error: 'error', unclassified: 'unclassified' } });
export const observed_logs = tap();
export const observed_metrics = tap();
export const invalid_logs = tap();

input_logs.parse({ decoder: 'json', field: 'body', arguments: {} }).map($LOGS).map($CLASSIFY).into(classify_logs_match);
input_metrics.parse({ decoder: 'json', field: 'body', arguments: {} }).map($METRICS).map($CLASSIFY).into(by_class_metrics);
classify_logs_match.out.ok.into(by_class_logs);
classify_logs_match.out.err.map("{'classification': 'warning', 'code': event.code, 'detail': event.detail}").into(invalid_logs);
by_class_logs.out.route_normal.into(observed_logs);
by_class_logs.out.route_warning.into(observed_logs);
by_class_logs.out.route_error.into(observed_logs);
by_class_logs.out.route_unclassified.into(observed_logs);
by_class_logs.out.unmatched.into(observed_logs);
by_class_metrics.out.route_normal.into(observed_metrics);
by_class_metrics.out.route_warning.into(observed_metrics);
by_class_metrics.out.route_error.into(observed_metrics);
by_class_metrics.out.route_unclassified.into(observed_metrics);
by_class_metrics.out.unmatched.into(observed_metrics);

observed_logs.in.event.mount('agent-observed-logs', 'result');
observed_metrics.in.event.mount('agent-observed-metrics', 'result');
invalid_logs.in.event.mount('agent-invalid-logs', 'result');
