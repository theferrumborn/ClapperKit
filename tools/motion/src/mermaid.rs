//! Pure-Rust Mermaid (`flowchart` / `graph` / `sequenceDiagram`) parser and layered auto-layout
//! for `rve motion` `kind: "diagram"` elements.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

const MAX_NODES: usize = 20;
const MAX_EDGES: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Lr,
    Rl,
    Td,
    Bt,
}

#[derive(Clone, Debug)]
struct ParsedNode {
    id: String,
    label: String,
    sublabel: Option<String>,
}

#[derive(Clone, Debug)]
struct ParsedEdge {
    from: String,
    to: String,
    label: Option<String>,
}

/// Parse Mermaid `flowchart`, `graph`, or `sequenceDiagram` text into positioned `nodes` and
/// `edges` JSON arrays compatible with `tech_blocks::build_diagram`.
pub(crate) fn parse_mermaid_to_diagram(
    source: &str,
    width: f64,
    height: f64,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let lines: Vec<&str> = source
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("%%"))
        .collect();
    if lines.is_empty() {
        return Err("mermaid diagram source is empty".into());
    }

    let first_lower = lines[0].to_ascii_lowercase();
    if first_lower.starts_with("sequencediagram") {
        return parse_sequence_diagram(&lines[1..], width, height);
    }

    let mut direction = Direction::Lr;
    let mut start_idx = 0_usize;
    if first_lower.starts_with("flowchart") || first_lower.starts_with("graph") {
        let dir_tok = lines[0]
            .split_whitespace()
            .nth(1)
            .unwrap_or("LR")
            .trim_end_matches(';')
            .to_ascii_uppercase();
        direction = match dir_tok.as_str() {
            "TD" | "TB" => Direction::Td,
            "BT" => Direction::Bt,
            "RL" => Direction::Rl,
            _ => Direction::Lr,
        };
        start_idx = 1;
    }

    let mut nodes: Vec<ParsedNode> = Vec::new();
    let mut node_index: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<ParsedEdge> = Vec::new();
    let mut active_subgraph: Option<String> = None;

    for raw_line in &lines[start_idx..] {
        for stmt in raw_line.split(';') {
            let line = stmt.trim();
            if line.is_empty() || line.starts_with("%%") {
                continue;
            }
            let lower = line.to_ascii_lowercase();
            if lower.starts_with("style ")
                || lower.starts_with("classdef ")
                || lower.starts_with("class ")
                || lower.starts_with("linkstyle ")
                || lower.starts_with("click ")
                || lower.starts_with("direction ")
            {
                continue;
            }
            if lower.starts_with("subgraph") {
                let title = line[8..].trim();
                let title = if let Some((_, bracket)) = title.split_once('[') {
                    bracket.trim_end_matches(']').trim().trim_matches('"')
                } else {
                    title.trim_matches('"')
                };
                active_subgraph = (!title.is_empty()).then(|| title.to_owned());
                continue;
            }
            if lower == "end" {
                active_subgraph = None;
                continue;
            }

            let chain = split_edge_chain(line);
            if chain.len() == 1 {
                let (id, label, hint) = parse_node_token(chain[0].0.trim());
                if !id.is_empty() {
                    upsert_node(
                        &mut nodes,
                        &mut node_index,
                        id,
                        label,
                        active_subgraph.clone().or(hint),
                    )?;
                }
            } else {
                for pair in chain.windows(2) {
                    let (fid, flabel, fhint) = parse_node_token(pair[0].0.trim());
                    let (tid, tlabel, thint) = parse_node_token(pair[1].0.trim());
                    if fid.is_empty() || tid.is_empty() {
                        continue;
                    }
                    upsert_node(
                        &mut nodes,
                        &mut node_index,
                        fid.clone(),
                        flabel,
                        active_subgraph.clone().or(fhint),
                    )?;
                    upsert_node(
                        &mut nodes,
                        &mut node_index,
                        tid.clone(),
                        tlabel,
                        active_subgraph.clone().or(thint),
                    )?;
                    if edges.len() >= MAX_EDGES {
                        return Err(format!("mermaid diagram exceeds {MAX_EDGES} edges"));
                    }
                    edges.push(ParsedEdge {
                        from: fid,
                        to: tid,
                        label: pair[0].1.clone(),
                    });
                }
            }
        }
    }

    if nodes.is_empty() {
        return Err("mermaid diagram parsed zero nodes".into());
    }

    layout_flowchart(&nodes, &edges, direction, width, height)
}

fn upsert_node(
    nodes: &mut Vec<ParsedNode>,
    index: &mut HashMap<String, usize>,
    id: String,
    label: Option<String>,
    sublabel: Option<String>,
) -> Result<(), String> {
    if let Some(&idx) = index.get(&id) {
        if let Some(lbl) = label
            && !lbl.is_empty()
        {
            nodes[idx].label = lbl;
        }
        if nodes[idx].sublabel.is_none() && sublabel.is_some() {
            nodes[idx].sublabel = sublabel;
        }
        return Ok(());
    }
    if nodes.len() >= MAX_NODES {
        return Err(format!("mermaid diagram exceeds {MAX_NODES} nodes"));
    }
    let idx = nodes.len();
    let final_label = label
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| id.clone());
    nodes.push(ParsedNode {
        id: id.clone(),
        label: final_label,
        sublabel,
    });
    index.insert(id, idx);
    Ok(())
}

/// Split a Mermaid line like `A[Client] -->|HTTP| B(API) -- auth --> C[(DB)]` into
/// `(node_token, outgoing_edge_label)` pairs.
fn split_edge_chain(line: &str) -> Vec<(&str, Option<String>)> {
    let bytes = line.as_bytes();
    let mut parts: Vec<(&str, Option<String>)> = Vec::new();
    let mut seg_start = 0_usize;
    let mut i = 0_usize;
    let mut bracket_depth = 0_i32;
    let mut in_quotes = false;

    while i < bytes.len() {
        let ch = bytes[i];
        if ch == b'"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if !in_quotes {
            match ch {
                b'[' | b'(' | b'{' => bracket_depth += 1,
                b']' | b')' | b'}' => bracket_depth = (bracket_depth - 1).max(0),
                _ => {}
            }
        }
        if !in_quotes
            && bracket_depth == 0
            && let Some((arrow_end, inline_label)) = match_arrow_at(line, i)
        {
            let node_part = line[seg_start..i].trim();
            let mut label = inline_label;
            let mut next_start = arrow_end;
            // Check for `|edge label|` immediately following the arrow.
            let rest = &line[next_start..];
            let trimmed_ws = rest.len() - rest.trim_start().len();
            let after_ws = &rest[trimmed_ws..];
            if let Some(after_pipe) = after_ws.strip_prefix('|')
                && let Some(close_pipe) = after_pipe.find('|')
            {
                let lbl = after_pipe[..close_pipe].trim().trim_matches('"');
                if !lbl.is_empty() {
                    label = Some(lbl.to_owned());
                }
                next_start += trimmed_ws + 1 + close_pipe + 1;
            }
            if !node_part.is_empty() {
                parts.push((node_part, label));
            }
            seg_start = next_start;
            i = next_start;
            continue;
        }
        i += 1;
    }
    let tail = line[seg_start..].trim();
    if !tail.is_empty() {
        parts.push((tail, None));
    }
    parts
}

fn match_arrow_at(line: &str, pos: usize) -> Option<(usize, Option<String>)> {
    let rest = &line[pos..];
    // Labeled inline arrow: `-- text -->`, `-. text .->`, `== text ==>`
    if let Some(after) = rest.strip_prefix("-- ")
        && let Some(end_rel) = after.find("-->")
    {
        let lbl = after[..end_rel].trim().trim_matches('"');
        let label = (!lbl.is_empty()).then(|| lbl.to_owned());
        return Some((pos + 3 + end_rel + 3, label));
    }
    if let Some(after) = rest.strip_prefix("-. ")
        && let Some(end_rel) = after.find(".->")
    {
        let lbl = after[..end_rel].trim().trim_matches('"');
        let label = (!lbl.is_empty()).then(|| lbl.to_owned());
        return Some((pos + 3 + end_rel + 3, label));
    }
    if let Some(after) = rest.strip_prefix("== ")
        && let Some(end_rel) = after.find("==>")
    {
        let lbl = after[..end_rel].trim().trim_matches('"');
        let label = (!lbl.is_empty()).then(|| lbl.to_owned());
        return Some((pos + 3 + end_rel + 3, label));
    }
    for tok in ["-.->", "===>", "==>", "--->", "-->", "<-->", "---"] {
        if rest.starts_with(tok) {
            return Some((pos + tok.len(), None));
        }
    }
    None
}

fn parse_node_token(raw: &str) -> (String, Option<String>, Option<String>) {
    let trimmed = raw.trim().split(":::").next().unwrap_or("").trim();
    if trimmed.is_empty() {
        return (String::new(), None, None);
    }
    let delim_pos = trimmed.find(['[', '(', '{']);
    let Some(pos) = delim_pos else {
        return (sanitize_node_id(trimmed), None, None);
    };
    let id = sanitize_node_id(trimmed[..pos].trim());
    let shape = trimmed[pos..].trim();
    let (inner, hint) = if let Some(s) = shape.strip_prefix("[(").and_then(|s| s.strip_suffix(")]"))
    {
        (s, Some("DB".to_owned()))
    } else if let Some(s) = shape.strip_prefix("([").and_then(|s| s.strip_suffix("])")) {
        (s, None)
    } else if let Some(s) = shape.strip_prefix("((").and_then(|s| s.strip_suffix("))")) {
        (s, None)
    } else if let Some(s) = shape.strip_prefix("{{").and_then(|s| s.strip_suffix("}}")) {
        (s, None)
    } else if let Some(s) = shape.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        (s, None)
    } else if let Some(s) = shape.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        (s, None)
    } else if let Some(s) = shape.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        (s, Some("Decision".to_owned()))
    } else {
        (shape, None)
    };
    let clean = inner
        .trim()
        .trim_matches('"')
        .replace("<br/>", " ")
        .replace("<br>", " ");
    (id, (!clean.is_empty()).then_some(clean), hint)
}

fn sanitize_node_id(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(48)
        .collect()
}

fn layout_flowchart(
    nodes: &[ParsedNode],
    edges: &[ParsedEdge],
    direction: Direction,
    width: f64,
    height: f64,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let n = nodes.len();
    let id_to_idx: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id.as_str(), i))
        .collect();

    let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indegree: Vec<usize> = vec![0; n];
    for edge in edges {
        if let (Some(&u), Some(&v)) = (
            id_to_idx.get(edge.from.as_str()),
            id_to_idx.get(edge.to.as_str()),
        ) && u != v
        {
            outgoing[u].push(v);
            indegree[v] += 1;
        }
    }

    // Longest-path rank assignment with explicit cycle protection.
    let mut rank = vec![0_usize; n];
    let mut queue: Vec<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
    if queue.is_empty() {
        queue.push(0);
    }
    let mut relaxed = 0_usize;
    let max_relax = n * n * 2 + 16;
    let mut head = 0_usize;
    while head < queue.len() && relaxed < max_relax {
        let u = queue[head];
        head += 1;
        for &v in &outgoing[u] {
            if rank[v] < rank[u] + 1 && rank[u] + 1 < n {
                rank[v] = rank[u] + 1;
                queue.push(v);
                relaxed += 1;
            }
        }
    }

    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_rank + 1];
    for (idx, &r) in rank.iter().enumerate() {
        layers[r].push(idx);
    }
    if matches!(direction, Direction::Rl | Direction::Bt) {
        layers.reverse();
    }

    let horizontal = matches!(direction, Direction::Lr | Direction::Rl);
    let pad_x = (width * 0.04).clamp(16.0, 48.0);
    let pad_y = (height * 0.06).clamp(16.0, 48.0);
    let avail_w = (width - pad_x * 2.0).max(64.0);
    let avail_h = (height - pad_y * 2.0).max(48.0);
    let num_layers = layers.len().max(1);
    let max_per_layer = layers.iter().map(Vec::len).max().unwrap_or(1).max(1);

    let has_edge_labels = edges.iter().any(|e| e.label.is_some());
    let (node_w, node_h, gap_x, gap_y) = if horizontal {
        let gx = if num_layers > 1 {
            if has_edge_labels {
                let desired = (avail_w * 0.095).clamp(52.0, 118.0);
                let max_for_readable_nodes =
                    ((avail_w - num_layers as f64 * 160.0) / (num_layers - 1) as f64).max(48.0);
                desired.min(max_for_readable_nodes)
            } else {
                (avail_w * 0.09).clamp(28.0, 76.0)
            }
        } else {
            0.0
        };
        let nw = ((avail_w - gx * (num_layers - 1) as f64) / num_layers as f64).clamp(72.0, 240.0);
        let gy = if max_per_layer > 1 {
            (avail_h * 0.08).clamp(16.0, 40.0)
        } else {
            0.0
        };
        let nh =
            ((avail_h - gy * (max_per_layer - 1) as f64) / max_per_layer as f64).clamp(48.0, 108.0);
        (nw, nh, gx, gy)
    } else {
        let gx = if max_per_layer > 1 {
            (avail_w * 0.06).clamp(20.0, 56.0)
        } else {
            0.0
        };
        let nw =
            ((avail_w - gx * (max_per_layer - 1) as f64) / max_per_layer as f64).clamp(72.0, 240.0);
        let gy = if num_layers > 1 {
            (avail_h * 0.12).clamp(28.0, 68.0)
        } else {
            0.0
        };
        let nh = ((avail_h - gy * (num_layers - 1) as f64) / num_layers as f64).clamp(44.0, 96.0);
        (nw, nh, gx, gy)
    };

    let mut positions: Vec<(f64, f64)> = vec![(pad_x, pad_y); n];
    if horizontal {
        let total_w = num_layers as f64 * node_w + (num_layers - 1) as f64 * gap_x;
        let x0 = pad_x + (avail_w - total_w).max(0.0) * 0.5;
        for (li, layer) in layers.iter().enumerate() {
            let x = x0 + li as f64 * (node_w + gap_x);
            let k = layer.len().max(1);
            let col_h = k as f64 * node_h + (k - 1) as f64 * gap_y;
            let y0 = pad_y + (avail_h - col_h).max(0.0) * 0.5;
            for (slot, &node_idx) in layer.iter().enumerate() {
                positions[node_idx] = (x, y0 + slot as f64 * (node_h + gap_y));
            }
        }
    } else {
        let total_h = num_layers as f64 * node_h + (num_layers - 1) as f64 * gap_y;
        let y0 = pad_y + (avail_h - total_h).max(0.0) * 0.5;
        for (li, layer) in layers.iter().enumerate() {
            let y = y0 + li as f64 * (node_h + gap_y);
            let k = layer.len().max(1);
            let row_w = k as f64 * node_w + (k - 1) as f64 * gap_x;
            let x0 = pad_x + (avail_w - row_w).max(0.0) * 0.5;
            for (slot, &node_idx) in layer.iter().enumerate() {
                positions[node_idx] = (x0 + slot as f64 * (node_w + gap_x), y);
            }
        }
    }

    let nodes_json: Vec<Value> = nodes
        .iter()
        .enumerate()
        .map(|(idx, node)| {
            let (x, y) = positions[idx];
            let mut obj = json!({
                "id": node.id,
                "label": node.label,
                "x": (x * 10.0).round() / 10.0,
                "y": (y * 10.0).round() / 10.0,
                "width": (node_w * 10.0).round() / 10.0,
                "height": (node_h * 10.0).round() / 10.0,
            });
            if let Some(sub) = &node.sublabel
                && let Some(m) = obj.as_object_mut()
            {
                m.insert("sublabel".into(), json!(sub));
            }
            obj
        })
        .collect();

    let edges_json: Vec<Value> = edges
        .iter()
        .map(|edge| {
            let mut obj = json!({
                "from": edge.from,
                "to": edge.to,
            });
            if let Some(lbl) = &edge.label
                && let Some(m) = obj.as_object_mut()
            {
                m.insert("label".into(), json!(lbl));
            }
            obj
        })
        .collect();

    Ok((nodes_json, edges_json))
}

fn parse_sequence_diagram(
    lines: &[&str],
    width: f64,
    height: f64,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let mut participants: Vec<ParsedNode> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut edges: Vec<ParsedEdge> = Vec::new();

    let mut ensure_actor = |id: &str, label: Option<String>| -> Result<(), String> {
        let clean_id = sanitize_node_id(id);
        if clean_id.is_empty() {
            return Ok(());
        }
        if seen.insert(clean_id.clone()) {
            if participants.len() >= MAX_NODES {
                return Err(format!(
                    "mermaid sequenceDiagram exceeds {MAX_NODES} participants"
                ));
            }
            participants.push(ParsedNode {
                id: clean_id.clone(),
                label: label.unwrap_or(clean_id),
                sublabel: Some("Actor".into()),
            });
        } else if let Some(lbl) = label
            && let Some(existing) = participants.iter_mut().find(|p| p.id == clean_id)
        {
            existing.label = lbl;
        }
        Ok(())
    };

    for &line in lines {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("participant ") || lower.starts_with("actor ") {
            let rest = line.split_once(' ').map_or("", |(_, r)| r).trim();
            if let Some((id_part, label_part)) = rest.split_once(" as ") {
                ensure_actor(id_part.trim(), Some(label_part.trim().to_owned()))?;
            } else {
                ensure_actor(rest, None)?;
            }
            continue;
        }
        // Message syntax: `A->>B: Text` / `A-->>B: Text` / `A->B: Text` / `A-->B: Text`
        for arrow in ["-->>", "->>", "-->", "->"] {
            if let Some((left, right)) = line.split_once(arrow) {
                let from = left.trim().trim_end_matches(['+', '-']);
                let (to_raw, msg) = match right.split_once(':') {
                    Some((t, m)) => (
                        t.trim().trim_start_matches(['+', '-']),
                        Some(m.trim().to_owned()),
                    ),
                    None => (right.trim().trim_start_matches(['+', '-']), None),
                };
                let fid = sanitize_node_id(from);
                let tid = sanitize_node_id(to_raw);
                if !fid.is_empty() && !tid.is_empty() {
                    ensure_actor(&fid, None)?;
                    ensure_actor(&tid, None)?;
                    if edges.len() >= MAX_EDGES {
                        return Err(format!(
                            "mermaid sequenceDiagram exceeds {MAX_EDGES} messages"
                        ));
                    }
                    edges.push(ParsedEdge {
                        from: fid,
                        to: tid,
                        label: msg.filter(|m| !m.is_empty()),
                    });
                }
                break;
            }
        }
    }

    if participants.is_empty() {
        return Err("mermaid sequenceDiagram parsed zero participants".into());
    }

    let pad_x = (width * 0.05).clamp(16.0, 48.0);
    let avail_w = (width - pad_x * 2.0).max(64.0);
    let k = participants.len();
    let gap = if k > 1 {
        (avail_w * 0.08).clamp(24.0, 64.0)
    } else {
        0.0
    };
    let nw = ((avail_w - gap * (k - 1) as f64) / k as f64).clamp(80.0, 220.0);
    let nh = (height * 0.24).clamp(56.0, 96.0);
    let total_w = k as f64 * nw + (k - 1) as f64 * gap;
    let x0 = pad_x + (avail_w - total_w).max(0.0) * 0.5;
    let y = (height - nh) * 0.5;

    let nodes_json: Vec<Value> = participants
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            json!({
                "id": p.id,
                "label": p.label,
                "sublabel": p.sublabel,
                "x": ((x0 + idx as f64 * (nw + gap)) * 10.0).round() / 10.0,
                "y": (y * 10.0).round() / 10.0,
                "width": (nw * 10.0).round() / 10.0,
                "height": (nh * 10.0).round() / 10.0,
            })
        })
        .collect();

    let edges_json: Vec<Value> = edges
        .iter()
        .map(|e| {
            let mut obj = json!({"from": e.from, "to": e.to});
            if let Some(lbl) = &e.label
                && let Some(m) = obj.as_object_mut()
            {
                m.insert("label".into(), json!(lbl));
            }
            obj
        })
        .collect();

    Ok((nodes_json, edges_json))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flowchart_and_sequence_diagram_with_non_overlapping_layout() {
        let flow = r#"
            flowchart LR
                A[Client App] -->|HTTPS| B(API Gateway)
                B -->|SQL| C[(Postgres)]
                B -->|Cache| D{Redis}
        "#;
        let (nodes, edges) = parse_mermaid_to_diagram(flow, 960.0, 420.0).unwrap();
        assert_eq!(nodes.len(), 4);
        assert_eq!(edges.len(), 3);
        assert_eq!(edges[0]["label"], "HTTPS");
        assert!(nodes[0]["x"].as_f64().unwrap() < nodes[1]["x"].as_f64().unwrap());
        assert!(nodes[1]["x"].as_f64().unwrap() < nodes[2]["x"].as_f64().unwrap());

        let seq = r#"
            sequenceDiagram
                participant U as User
                participant S as Server
                U->>S: Login
                S-->>U: Token
        "#;
        let (snodes, sedges) = parse_mermaid_to_diagram(seq, 800.0, 360.0).unwrap();
        assert_eq!(snodes.len(), 2);
        assert_eq!(sedges.len(), 2);
        assert_eq!(snodes[0]["label"], "User");
        assert_eq!(sedges[0]["label"], "Login");
    }
}
