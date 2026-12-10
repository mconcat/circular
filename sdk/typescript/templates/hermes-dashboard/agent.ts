export const activity_$AGENT = tap();
export const quiet_$AGENT = debounce({ quiet_window: $QUIET });
by_agent.out.route_$AGENT.into(activity_$AGENT);
activity_$AGENT.out.event.map("{'agent': '$AGENT', 'last_at': event.at, 'last_logger': event.logger, 'stalled': false}").into(fleet_activity);
by_agent.out.route_$AGENT.into(quiet_$AGENT);
quiet_$AGENT.out.event.map("{'agent': '$AGENT', 'quiet_ms': $QUIET_MS, 'last_at': event.at, 'last_logger': event.logger, 'last_message': event.message}").into(stalls);
