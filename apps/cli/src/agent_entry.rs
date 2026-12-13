use clap::Subcommand;
use serde_json::{Value, json};
use std::{error::Error, fs, io::Write, path::PathBuf};

const FILES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/guides.rs"));

#[derive(Subcommand)]
pub(crate) enum Guide {
    /// List the embedded specialist workflows. Effect: reports only.
    List,
    /// Select workflows for an English or Turkish brief. Effect: reports only.
    Route {
        /// Quoted production brief.
        brief: String,
    },
    /// Read an embedded specialist without installing it. Effect: reports only.
    Show {
        /// Exact workflow name from skills list.
        name: String,
    },
    /// Install the entry skill and supporting references. Effect: creates a new skill directory.
    Install {
        /// New destination directory. Existing files and directories are refused.
        #[arg(long, default_value = ".agents/skills/rustvideo")]
        dir: PathBuf,
    },
}
fn names() -> Vec<&'static str> {
    FILES
        .iter()
        .filter_map(|(p, _)| {
            p.strip_prefix("references/skills/")?
                .strip_suffix("/guide.md")
        })
        .filter(|n| !n.contains('/'))
        .collect()
}

pub(crate) fn run(action: Guide) -> Result<Value, Box<dyn Error>> {
    match action {
        Guide::List => Ok(json!({"skills":names()})),
        Guide::Route { brief } => {
            if brief.trim().is_empty() {
                return Err("provide a nonempty brief".into());
            }
            Ok(json!({"skills":rve_compose::routing::production_skills(&brief)}))
        }
        Guide::Show { name } => {
            let key = format!("references/skills/{name}/guide.md");
            let (_, body) = FILES
                .iter()
                .find(|(path, _)| *path == key)
                .ok_or("unknown workflow, see rve skills list")?;
            Ok(json!({"name":name,"markdown":body.replace("/SKILL.md","/guide.md")}))
        }
        Guide::Install { dir } => {
            // Claim a new root exclusively, then publish the entry point last.
            if let Some(parent) = dir.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::create_dir(&dir)?;
            for (file, text) in FILES.iter().rev() {
                let path = dir.join(file);
                fs::create_dir_all(path.parent().unwrap())?;
                // Specialist guides must not register as independent auto-discovered skills.
                let linked = text.replace("/SKILL.md", "/guide.md");
                fs::File::create_new(path)?.write_all(linked.as_bytes())?;
            }
            Ok(json!({"entry":dir.join("SKILL.md"),"files":FILES.len(),"skills":names()}))
        }
    }
}

pub(crate) fn review(scene: PathBuf, plan: bool) -> Result<Value, Box<dyn Error>> {
    // Use the same thresholds as qa-check. Never modify artwork on a heuristic.
    let project = rve_project::Project::open(&scene)?;
    let mut report = crate::qa_check::run_qa_on_project_with_snapshots(
        &project,
        8,
        3,
        crate::BackendChoice::Auto.engine()?,
        None,
        &[],
    )?;
    if plan {
        let steps=report["issues"].as_array().ok_or("invalid QA report")?.iter().map(|issue|{
            let action=match issue["code"].as_str().unwrap_or_default(){
                "content_overlap"=>"Separate the reported bounds or explicitly review the intentional overlap.",
                "canvas_overflow"=>"Move the affected layer inside the canvas and recheck its animated extrema.",
                "text_below_floor"=>"Increase font size and reflow the line inside its safe area.",
                "audio_clipping"=>"Reduce mix gain and check the new peak.",
                "audio_cut_end"|"audio_click"=>"Inspect the waveform and add a short fade at the discontinuity.",
                "dead_stretch"=>"Inspect the hold and trim unintended still frames.",
                "blank_or_black_frame"|"seam_blank_dip"=>"Check layer coverage and shot boundaries at the flagged time.",
                "determinism_mismatch"=>"Reproduce the frame on CPU and GPU before changing the scene.",
                _=>"Inspect the flagged frames and compare a revised copy before rendering.",
            };
            json!({"finding":issue,"suggestion":action})
        }).collect::<Vec<_>>();
        report["suggestions"] = json!(steps);
        report["dry_run"] = json!(true);
    }
    Ok(report)
}
