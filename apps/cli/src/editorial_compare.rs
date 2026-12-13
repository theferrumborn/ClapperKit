//! Compare two recorded editorial reviews of the same brief and rubric.
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    error::Error,
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct EditorialCompare {
    /// Review of the baseline cut.
    baseline: PathBuf,
    /// Review of the revised cut.
    candidate: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    version: u32,
    brief: String,
    variant: String,
    observations: Vec<Observation>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    shot: String,
    lens: String,
    question: String,
    verdict: Verdict,
    evidence: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Pass,
    Fail,
    Unreviewed,
}

type Key = (String, String, String);
// Index each reviewed shot by the same lens and question in both cuts.
type Observations = BTreeMap<Key, Observation>;

fn load(path: &Path) -> Result<(String, String, Observations), Box<dyn Error>> {
    let review: Review = serde_json::from_slice(&crate::read_bounded_file(path, 1024 * 1024)?)?;
    if review.version != 1
        || review.brief.trim().is_empty()
        || review.variant.trim().is_empty()
        || review.observations.is_empty()
    {
        return Err("expected a version 1 review with brief, variant and observations".into());
    }
    let mut rows = BTreeMap::new();
    for o in review.observations {
        if [&o.shot, &o.lens, &o.question, &o.evidence]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(
                "each observation needs a shot, lens, question and evidence or reason for deferral"
                    .into(),
            );
        }
        let key = (o.shot.clone(), o.lens.clone(), o.question.clone());
        if rows.insert(key, o).is_some() {
            return Err("duplicate shot, lens and question in one review".into());
        }
    }
    Ok((review.brief, review.variant, rows))
}

pub fn run(args: EditorialCompare) -> Result<Value, Box<dyn Error>> {
    let (brief, baseline, before) = load(&args.baseline)?;
    let (other_brief, candidate, after) = load(&args.candidate)?;
    if brief != other_brief || baseline == candidate || !before.keys().eq(after.keys()) {
        return Err(
            "use distinct variants of the same brief with identical shot, lens and question sets"
                .into(),
        );
    }
    // An unobserved criterion cannot supply evidence for either improvement or regression.
    let mut rows = Vec::new();
    let mut counts = BTreeMap::<&str, usize>::new();
    for (key, a) in &before {
        let b = &after[key];
        let change = match (a.verdict, b.verdict) {
            (Verdict::Unreviewed, _) | (_, Verdict::Unreviewed) => "uncompared",
            (Verdict::Fail, Verdict::Pass) => "improved",
            (Verdict::Pass, Verdict::Fail) => "regressed",
            (Verdict::Pass, Verdict::Pass) => "still_passing",
            (Verdict::Fail, Verdict::Fail) => "still_failing",
        };
        *counts.entry(change).or_default() += 1;
        rows.push(json!({"shot":a.shot,"lens":a.lens,"question":a.question,"change":change,
            "baseline":{"verdict":a.verdict,"evidence":a.evidence},"candidate":{"verdict":b.verdict,"evidence":b.evidence}}));
    }
    Ok(
        json!({"version":1,"brief":brief,"baseline":baseline,"candidate":candidate,"counts":counts,"observations":rows}),
    )
}
