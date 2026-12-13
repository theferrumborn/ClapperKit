//! Review declared handoff states in the selected shot order.
use clap::Args;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    path::PathBuf,
};

#[derive(Args)]
pub struct ContinuityCheck {
    /// A validated short plan, with shots in playback order.
    pub plan: PathBuf,
    /// Version-1 state ledger, keyed by shot ID.
    pub ledger: PathBuf,
    /// Include the final authored states when the selected cut passes review.
    #[arg(long)]
    pub handoff: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u32,
    shots: BTreeMap<String, Shot>,
    #[serde(default)]
    transitions: Vec<Transition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shot {
    incoming: BTreeMap<String, String>,
    outgoing: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transition {
    from_shot: String,
    to_shot: String,
    key: String,
    from: String,
    to: String,
    reason: String,
}

fn nonempty(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
}

pub fn run(args: ContinuityCheck) -> Result<Value, Box<dyn Error>> {
    let (plan, _) = crate::short_plan::checked_sequence(&args.plan)?;
    let ledger: Ledger =
        serde_json::from_slice(&crate::read_bounded_file(&args.ledger, 1024 * 1024)?)?;
    let order: Vec<&str> = plan["shots"]
        .as_array()
        .ok_or("validated plan has no shots")?
        .iter()
        .map(|shot| shot["id"].as_str().expect("validated shot ID"))
        .collect();
    if ledger.version != 1 || ledger.shots.len() != order.len() || ledger.transitions.len() > 4096 {
        return Err("ledger needs version 1, exactly one entry per selected shot and at most 4096 transitions".into());
    }
    let shot_ids: BTreeSet<&str> = order.iter().copied().collect();
    if ledger
        .shots
        .keys()
        .any(|id| !shot_ids.contains(id.as_str()))
    {
        return Err("ledger has a shot outside the selected plan".into());
    }
    let mut keys_total = 0usize;
    for id in &order {
        let shot = ledger
            .shots
            .get(*id)
            .ok_or_else(|| format!("missing ledger shot {id}"))?;
        keys_total += shot.incoming.len() + shot.outgoing.len();
        for (key, value) in shot.incoming.iter().chain(&shot.outgoing) {
            if !nonempty(key) || !nonempty(value) {
                return Err(format!(
                    "shot {id} has an empty, oversized or control-containing state"
                )
                .into());
            }
        }
    }
    if keys_total > 16384 {
        return Err("ledger exceeds the total state field limit".into());
    }
    let mut reasons = BTreeMap::new();
    for transition in &ledger.transitions {
        if !nonempty(&transition.key)
            || !nonempty(&transition.from)
            || !nonempty(&transition.to)
            || !nonempty(&transition.reason)
        {
            return Err("transition requires a bounded key, values and an explanation".into());
        }
        let adjacent = order
            .windows(2)
            .any(|pair| pair[0] == transition.from_shot && pair[1] == transition.to_shot);
        if !adjacent {
            return Err(format!(
                "transition {} → {} is not a selected boundary",
                transition.from_shot, transition.to_shot
            )
            .into());
        }
        let outgoing = &ledger.shots[&transition.from_shot].outgoing;
        let incoming = &ledger.shots[&transition.to_shot].incoming;
        if outgoing.get(&transition.key) != Some(&transition.from)
            || incoming.get(&transition.key) != Some(&transition.to)
            || transition.from == transition.to
        {
            return Err(format!(
                "transition for {} does not match the declared changed states",
                transition.key
            )
            .into());
        }
        let key = (
            transition.from_shot.as_str(),
            transition.to_shot.as_str(),
            transition.key.as_str(),
        );
        if reasons.insert(key, &transition.reason).is_some() {
            return Err("duplicate transition for the same boundary and key".into());
        }
    }
    let mut mismatches = Vec::new();
    let mut uncovered = Vec::new();
    let mut explained = Vec::new();
    let mut checked = 0usize;
    for pair in order.windows(2) {
        let from = pair[0];
        let to = pair[1];
        let outgoing = &ledger.shots[from].outgoing;
        let incoming = &ledger.shots[to].incoming;
        // Report absent fields separately so an incomplete ledger cannot pass silently.
        let keys: BTreeSet<&String> = outgoing.keys().chain(incoming.keys()).collect();
        if keys.is_empty() {
            uncovered.push(json!({"from_shot":from,"to_shot":to,"key":null,"missing":"both"}));
        }
        for key in keys {
            match (outgoing.get(key), incoming.get(key)) {
                (Some(left), Some(right)) => {
                    checked += 1;
                    if left != right {
                        if let Some(reason) = reasons.get(&(from, to, key.as_str())) {
                            explained.push(json!({"from_shot":from,"to_shot":to,"key":key,"from":left,"to":right,"reason":reason}));
                        } else {
                            mismatches.push(json!({"from_shot":from,"to_shot":to,"key":key,"outgoing":left,"incoming":right}));
                        }
                    }
                }
                (Some(_), None) => uncovered
                    .push(json!({"from_shot":from,"to_shot":to,"key":key,"missing":"incoming"})),
                (None, Some(_)) => uncovered
                    .push(json!({"from_shot":from,"to_shot":to,"key":key,"missing":"outgoing"})),
                (None, None) => unreachable!(),
            }
        }
    }
    let ok = mismatches.is_empty() && uncovered.is_empty();
    let mut report = json!({
        "version":1, "shot_order":order, "boundaries":order.len().saturating_sub(1),
        "compared_fields":checked, "ok":ok,
        "mismatches":mismatches, "uncovered":uncovered, "explained":explained,
        "scope":"Compares authored ledger fields at consecutive selected shots; visible pixels, acting and unlisted state require separate review."
    });
    if args.handoff {
        // A failed boundary or an empty final ledger supplies no usable handoff.
        report["handoff"] = order
            .last()
            .filter(|_| ok)
            .and_then(|id| {
                let outgoing = &ledger.shots[*id].outgoing;
                (!outgoing.is_empty()).then(|| json!({"shot":id,"outgoing":outgoing}))
            })
            .unwrap_or(Value::Null);
    }
    Ok(report)
}
