use crate::config::{Subscription, TokonomiConfig, UsageMapping};
use crate::model::{BillingMethod, UsageEvent};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Attribution<'a> {
    pub method: Option<BillingMethod>,
    pub subscription_id: Option<&'a str>,
}

impl UsageMapping {
    fn match_score(&self, machine_id: &str, event: &UsageEvent) -> Option<u8> {
        if self.tool.is_some_and(|t| t != event.tool)
            || self
                .machine_id
                .as_deref()
                .is_some_and(|id| id != machine_id)
            || self
                .provider
                .as_ref()
                .is_some_and(|p| Some(p) != event.provider.as_ref())
        {
            return None;
        }
        Some(
            u8::from(self.tool.is_some())
                + u8::from(self.machine_id.is_some())
                + u8::from(self.provider.is_some()),
        )
    }
}

pub fn attribution<'a>(
    config: &'a TokonomiConfig,
    machine_id: &str,
    event: &UsageEvent,
) -> Attribution<'a> {
    let method = event
        .billing_method
        .or_else(|| event.plan.as_ref().map(|_| BillingMethod::Subscription));
    let unresolved = Attribution {
        method,
        subscription_id: None,
    };
    if method == Some(BillingMethod::Api) {
        return unresolved;
    }
    let compatible = |s: &Subscription| {
        event.plan.as_ref().is_none_or(|p| p == &s.plan)
            && event.provider.as_ref().is_none_or(|p| p == &s.provider)
    };

    let mut highest = 0;
    let mut mapped = None;
    let mut conflict = false;
    for rule in &config.usage_mappings {
        let Some(score) = rule.match_score(machine_id, event) else {
            continue;
        };
        let id = rule.subscription_id.as_deref();
        if id.is_none() && method == Some(BillingMethod::Subscription) {
            continue;
        }
        if let Some(id) = id
            && !config
                .subscriptions
                .iter()
                .any(|s| s.id == id && compatible(s))
        {
            continue;
        }
        if score > highest {
            mapped = id;
            highest = score;
            conflict = false;
        } else if score == highest && id != mapped {
            conflict = true;
        }
    }
    if conflict {
        return unresolved;
    }
    if highest > 0 {
        return Attribution {
            method: Some(if mapped.is_some() {
                BillingMethod::Subscription
            } else {
                BillingMethod::Api
            }),
            subscription_id: mapped,
        };
    }
    if event.plan.is_none() {
        return unresolved;
    }
    let mut candidates = config.subscriptions.iter().filter(|s| compatible(s));
    match (candidates.next(), candidates.next()) {
        (Some(s), None) => Attribution {
            method,
            subscription_id: Some(&s.id),
        },
        _ => unresolved,
    }
}
