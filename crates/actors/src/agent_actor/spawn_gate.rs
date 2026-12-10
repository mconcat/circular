//! A command gate is folded state of this one session, including its own timer correlations.
use super::spawn::{TurnState, out_of_domain};
use super::spawn_session::record;
use crate::{ProductPayload, ProductValue as Value};
use circular_core::{Millis, NonZeroMillis, RecordedInstant};
use circular_runtime::{
    ActorEffects, Effect, HarnessCommand, HarnessSessionEvent, ScheduleCorrelation, ScheduleSpec,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Gate {
    pub permissions: BTreeMap<u64, HarnessSessionEvent>,
    items: BTreeMap<String, Item>,
    pub next_timer: u64,
    pub notices: Vec<Value>,
}
#[derive(Default)]
struct Item {
    started: Option<RecordedInstant>,
    ended: bool,
    interrupted: bool,
    budgets: BTreeMap<u64, Budget>,
}
struct Budget {
    request: String,
    command: String,
    millis: u64,
    decided: RecordedInstant,
    timer: Option<u64>,
}
impl Gate {
    pub fn finish_turn(&mut self) {
        self.permissions.clear();
        self.items.clear();
    }
    pub fn prefix(&mut self, text: String) -> String {
        if self.notices.is_empty() {
            return text;
        }
        let mut prefix = String::new();
        for notice in self.notices.drain(..) {
            let fields = notice
                .as_object()
                .expect("an over_budget record is an object");
            prefix.push_str(
                &serde_json::json!({
                    "kind":"over_budget",
                    "request":fields.get("request").and_then(Value::as_str).unwrap(),
                    "item":fields.get("item").and_then(Value::as_str).unwrap(),
                    "command":fields.get("command").and_then(Value::as_str).unwrap(),
                    "budget_ms":fields.get("budget_ms").and_then(uint).unwrap(),
                })
                .to_string(),
            );
            prefix.push('\n');
        }
        prefix.push_str(&text);
        prefix
    }
}
fn uint(value: &Value) -> Option<u64> {
    match value {
        Value::UInt(v) => Some(*v),
        Value::Int(v) => (*v).try_into().ok(),
        _ => None,
    }
}
impl TurnState {
    pub(super) fn decide(
        &mut self,
        payload: &ProductPayload,
        at: Option<RecordedInstant>,
    ) -> ActorEffects<ProductPayload> {
        let Some(fields) = payload.value().as_object() else {
            return out_of_domain(payload);
        };
        let valid = fields.iter().all(|(key, _)| {
            ["op", "gate", "request", "allow", "reason", "budget_ms"].contains(&key)
        }) && fields.get("reason").is_none_or(|v| v.as_str().is_some())
            && fields.get("budget_ms").is_none_or(|v| uint(v).is_some());
        let (Some(identity), Some(request), Some(Value::Bool(allow))) = (
            fields.get("gate").and_then(uint),
            fields.get("request").and_then(Value::as_str),
            fields.get("allow"),
        ) else {
            return out_of_domain(payload);
        };
        if !valid {
            return out_of_domain(payload);
        }
        let gate = &mut self.live.as_mut().unwrap().gate;
        let Some(permission) = gate
            .permissions
            .get(&identity)
            .filter(|p| p.text("request") == Some(request))
        else {
            return out_of_domain(payload);
        };
        let budget = fields.get("budget_ms").and_then(uint).filter(|_| *allow);
        let item = permission.text("item").map(str::to_owned);
        if budget.is_some()
            && (item.is_none() || permission.text("action") != Some("command") || at.is_none())
        {
            return out_of_domain(payload);
        }
        let permission = gate.permissions.remove(&identity).unwrap();
        let mut reply = vec![
            ("request", Value::string(request)),
            ("allow", Value::Bool(*allow)),
            ("action", permission.field("action").unwrap().clone()),
            ("summary", permission.field("summary").unwrap().clone()),
            ("detail", permission.field("detail").unwrap().clone()),
        ];
        for key in ["reason", "budget_ms"] {
            if let Some(value) = fields.get(key) {
                reply.push((key, value.clone()));
            }
        }
        if let Some(millis) = budget {
            gate.items
                .entry(item.clone().unwrap())
                .or_default()
                .budgets
                .insert(
                    identity,
                    Budget {
                        request: request.to_owned(),
                        command: permission.text("summary").unwrap().to_owned(),
                        millis,
                        decided: at.unwrap(),
                        timer: None,
                    },
                );
        }
        let effects = self.send(HarnessCommand::new("permission", reply));
        if let (Some(item), Some(_)) = (item, budget) {
            effects.concat(self.arm_budget(&item, at.unwrap()))
        } else {
            effects
        }
    }

    pub(super) fn command_progress(
        &mut self,
        event: &HarnessSessionEvent,
        at: Option<RecordedInstant>,
    ) -> ActorEffects<ProductPayload> {
        if !self.controlled {
            return ActorEffects::empty();
        }
        let (Some(item), Some(phase)) = (event.text("item"), event.text("phase")) else {
            return ActorEffects::empty();
        };
        if event.text("part") != Some("command") {
            return ActorEffects::empty();
        }
        let state = self
            .live
            .as_mut()
            .unwrap()
            .gate
            .items
            .entry(item.to_owned())
            .or_default();
        if phase == "end" {
            state.ended = true;
            state.budgets.clear();
            return ActorEffects::empty();
        }
        let at = at.expect("a session progress arrives with its recorded instant");
        state.started.get_or_insert(at);
        self.arm_budget(item, at)
    }

    fn arm_budget(&mut self, item: &str, at: RecordedInstant) -> ActorEffects<ProductPayload> {
        let state = self
            .live
            .as_mut()
            .unwrap()
            .gate
            .items
            .get_mut(item)
            .unwrap();
        if state.ended || state.interrupted {
            state.budgets.clear();
            return ActorEffects::empty();
        }
        let Some(started) = state.started else {
            return ActorEffects::empty();
        };
        let pending: Vec<u64> = state
            .budgets
            .iter()
            .filter_map(|(identity, budget)| budget.timer.is_none().then_some(*identity))
            .collect();
        let mut effects = ActorEffects::empty();
        for identity in pending {
            let gate = &mut self.live.as_mut().unwrap().gate;
            let budget = gate
                .items
                .get_mut(item)
                .unwrap()
                .budgets
                .get_mut(&identity)
                .unwrap();
            let deadline = started
                .max(budget.decided)
                .saturating_add(Millis::new(budget.millis));
            let remaining = deadline.millis().saturating_sub(at.millis());
            let Ok(after) = NonZeroMillis::new(remaining) else {
                return effects.concat(self.over_budget(item, identity));
            };
            gate.next_timer = gate
                .next_timer
                .checked_add(1)
                .expect("session timer correlation exhausted");
            budget.timer = Some(gate.next_timer);
            effects = effects.concat(ActorEffects::external(Effect::schedule(ScheduleSpec::new(
                after,
                ScheduleCorrelation::new(gate.next_timer),
            ))));
        }
        effects
    }

    pub(super) fn budget_fire(&mut self, payload: &ProductPayload) -> ActorEffects<ProductPayload> {
        let Some(timer) = uint(payload.value()) else {
            return out_of_domain(payload);
        };
        let item = self
            .live
            .as_ref()
            .unwrap()
            .gate
            .items
            .iter()
            .find_map(|(item, state)| {
                state.budgets.iter().find_map(|(identity, budget)| {
                    (budget.timer == Some(timer)).then(|| (item.clone(), *identity))
                })
            });
        item.map_or_else(ActorEffects::empty, |(item, identity)| {
            self.over_budget(&item, identity)
        })
    }

    fn over_budget(&mut self, item: &str, identity: u64) -> ActorEffects<ProductPayload> {
        let gate = &mut self.live.as_mut().unwrap().gate;
        let state = gate.items.get_mut(item).unwrap();
        let Some(budget) = state.budgets.remove(&identity) else {
            return ActorEffects::empty();
        };
        if state.ended || state.interrupted {
            return ActorEffects::empty();
        }
        state.interrupted = true;
        state.budgets.clear();
        let notice = Value::object([
            ("kind", Value::string("over_budget")),
            ("request", Value::string(budget.request)),
            ("item", Value::string(item)),
            ("command", Value::string(budget.command)),
            ("budget_ms", Value::UInt(budget.millis)),
        ])
        .unwrap();
        gate.notices.push(notice.clone());
        record(notice).concat(self.send(HarnessCommand::new("interrupt", [])))
    }
}
