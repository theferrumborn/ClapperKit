// Explicit developer commands generate candidate imagery; normal tests only read approved baselines.
#[path = "../tests/visual.rs"]
mod visual;

fn main() {
    let command = std::env::args().nth(1).unwrap_or_default();
    let result = match command.as_str() {
        "--fixture-png" => visual::write_original_png(),
        "--candidates" => visual::write_candidates(),
        "--gpu-comparison" => visual::write_gpu_comparisons(),
        "--approve-reviewed" => visual::approve_candidates(),
        _ => Err("usage: update_goldens --fixture-png | --candidates | --gpu-comparison | --approve-reviewed".into()),
    };
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
