//! Resolve audience choices against a validated short plan without changing its source shots.
use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    path::{Path, PathBuf},
};

#[derive(Args)]
pub struct StoryRoute {
    /// The editable short plan containing all available shots.
    pub plan: PathBuf,
    /// Version-1 choice graph keyed by shot ID.
    pub graph: PathBuf,
    /// Choice ID at the next branching shot, in playback order.
    #[arg(long)]
    pub pick: Vec<String>,
    /// Include the chosen actions and the ending shot for the next episode's author.
    #[arg(long)]
    pub handoff: bool,
    /// Return the entire validated choice graph as JSON Canvas.
    #[arg(long, conflicts_with_all = ["pick", "handoff", "output"])]
    pub canvas: bool,
    /// Publish a complete resolved plan next to its source.
    #[arg(long)]
    pub output: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    version: u32,
    entry: String,
    links: BTreeMap<String, Vec<Choice>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    id: String,
    action: String,
    to: String,
}

impl Route {
    fn validate(&self, shots: &BTreeSet<&str>) -> Result<(), Box<dyn Error>> {
        if self.version != 1 || !shots.contains(self.entry.as_str()) {
            return Err("route needs version 1 and a known entry shot".into());
        }
        for (from, choices) in &self.links {
            if !shots.contains(from.as_str()) {
                return Err(format!("unknown source shot {from}").into());
            }
            let mut ids = BTreeSet::new();
            let mut targets = BTreeSet::new();
            for choice in choices {
                if choice.id.trim().is_empty()
                    || choice.action.trim().is_empty()
                    || !ids.insert(&choice.id)
                    || !targets.insert(&choice.to)
                    || !shots.contains(choice.to.as_str())
                {
                    return Err(format!("invalid choice {:?} at shot {from}", choice.id).into());
                }
            }
        }
        // Check every alternative before handing any route to the renderer.
        fn visit<'a>(
            route: &'a Route,
            id: &'a str,
            open: &mut BTreeSet<&'a str>,
            done: &mut BTreeSet<&'a str>,
        ) -> Result<(), Box<dyn Error>> {
            if done.contains(id) {
                return Ok(());
            }
            if !open.insert(id) {
                return Err(format!("route loops back to shot {id}").into());
            }
            for choice in route.links.get(id).into_iter().flatten() {
                visit(route, &choice.to, open, done)?;
            }
            open.remove(id);
            done.insert(id);
            Ok(())
        }
        let mut reached = BTreeSet::new();
        visit(self, &self.entry, &mut BTreeSet::new(), &mut reached)?;
        if let Some(id) = shots.difference(&reached).next() {
            return Err(format!("unreachable shot {id}").into());
        }
        Ok(())
    }
}

pub fn run(args: StoryRoute) -> Result<Value, Box<dyn Error>> {
    let mut document = crate::short_plan::checked_document(&args.plan)?;
    let graph: Route =
        serde_json::from_slice(&crate::read_bounded_file(&args.graph, 1024 * 1024)?)?;
    let shots = document["shots"]
        .as_array()
        .ok_or("expected validated shots")?;
    let by_id: BTreeMap<_, _> = shots
        .iter()
        .map(|s| (s["id"].as_str().expect("validated shot ID"), s))
        .collect();
    graph.validate(&by_id.keys().copied().collect())?;
    if args.canvas {
        // Layout by longest path so reconverging shots remain to the right of their inputs.
        let mut depths = BTreeMap::from([(graph.entry.as_str(), 0_usize)]);
        let mut incoming: BTreeMap<&str, usize> = by_id.keys().map(|id| (*id, 0)).collect();
        for choice in graph.links.values().flatten() {
            *incoming
                .get_mut(choice.to.as_str())
                .expect("validated target") += 1;
        }
        let mut queue = std::collections::VecDeque::from([graph.entry.as_str()]);
        while let Some(from) = queue.pop_front() {
            let next_depth = depths[from] + 1;
            for choice in graph.links.get(from).into_iter().flatten() {
                let depth = depths.entry(choice.to.as_str()).or_default();
                *depth = (*depth).max(next_depth);
                let remaining = incoming
                    .get_mut(choice.to.as_str())
                    .expect("validated target");
                *remaining -= 1;
                if *remaining == 0 {
                    queue.push_back(&choice.to);
                }
            }
        }
        let mut rows = BTreeMap::<usize, usize>::new();
        let nodes: Vec<_> = shots
            .iter()
            .map(|shot| {
                let id = shot["id"].as_str().expect("validated shot ID");
                let depth = depths[id];
                let row = rows.entry(depth).or_default();
                let node = json!({
                    "id":format!("shot:{id}"), "type":"text", "x":depth * 340, "y":*row * 200,
                    "width":300, "height":160,
                    "text":format!("{}\n\n{}", id, shot["action"].as_str().unwrap_or(""))
                });
                *row += 1;
                node
            })
            .collect();
        let edges: Vec<_> = graph
            .links
            .iter()
            .flat_map(|(from, choices)| {
                choices.iter().enumerate().map(move |(index, choice)| {
                    json!({
                        "id":format!("choice:{from}:{index}"),
                        "fromNode":format!("shot:{from}"), "fromSide":"right", "toNode":format!("shot:{}", choice.to),
                        "toSide":"left", "label":format!("{}: {}", choice.id, choice.action)
                    })
                })
            })
            .collect();
        return Ok(json!({"nodes":nodes,"edges":edges}));
    }
    let mut path = Vec::new();
    let mut decisions = Vec::new();
    let mut choices = args.pick.iter();
    let mut id = graph.entry.as_str();
    loop {
        path.push(id);
        let options = graph.links.get(id).map(Vec::as_slice).unwrap_or_default();
        match options {
            [] => break,
            [only] => id = &only.to,
            _ => {
                let Some(pick) = choices.next() else {
                    if args.output.is_some() || args.handoff {
                        return Err(
                            format!("shot {id} needs another --pick before publication").into()
                        );
                    }
                    return Ok(
                        json!({"complete":false,"path":path,"vote_at":id,"choices":options}),
                    );
                };
                let selected = options
                    .iter()
                    .find(|c| c.id == *pick)
                    .ok_or_else(|| format!("unknown choice {pick:?} at shot {id}"))?;
                if args.handoff {
                    decisions.push(json!({"at":id,"choice":selected}));
                }
                id = &selected.to;
            }
        }
    }
    if choices.next().is_some() {
        return Err("extra --pick after the ending".into());
    }
    document["shots"] = Value::Array(path.iter().map(|id| by_id[id].clone()).collect());
    crate::short_plan::validate_document(&document, &args.plan)?;
    let mut report = json!({"complete":true,"path":path});
    if args.handoff {
        // The next episode inherits the approved action and spoken lines at the actual ending.
        let ending = document["shots"]
            .as_array()
            .and_then(|shots| shots.last())
            .ok_or("selected route has no ending")?;
        report["handoff"] = json!({
            "version":1, "episode":document["title"], "decisions":decisions,
            "cast":document["cast"], "ending_shot":ending
        });
    }
    if let Some(output) = args.output {
        // Selected shots retain scene-relative asset paths, source in-points and local speech timing.
        let parent = |p: &Path| {
            p.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
                .canonicalize()
        };
        if parent(&output)? != parent(&args.plan)? {
            return Err("output must be beside the short plan".into());
        }
        rve_project::atomic_write_new(&output, &serde_json::to_vec_pretty(&document)?)?;
        report["output"] = json!(output);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_cycle_even_on_unselected_path() {
        let graph:Route=serde_json::from_value(json!({"version":1,"entry":"door","links":{
            "door":[{"id":"A","action":"Open","to":"hall"},{"id":"B","action":"Leave","to":"street"}],
            "street":[{"id":"again","action":"Return","to":"door"}]
        }})).unwrap();
        assert!(
            graph
                .validate(&BTreeSet::from(["door", "hall", "street"]))
                .unwrap_err()
                .to_string()
                .contains("loops")
        );
    }
}
