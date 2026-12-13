//! `docs/COMPOSE_REFERENCE.md` must name every public item of `rve-compose`.

use rve_compose::prelude::*;

const REFERENCE: &str = include_str!("../../../docs/COMPOSE_REFERENCE.md");
const SOURCES: [&str; 17] = [
    include_str!("../src/studio.rs"),
    include_str!("../src/fluid.rs"),
    include_str!("../src/design.rs"),
    include_str!("../src/surfaces.rs"),
    include_str!("../src/world.rs"),
    include_str!("../src/anatomy.rs"),
    include_str!("../src/library.rs"),
    include_str!("../src/dynamics.rs"),
    include_str!("../src/routing.rs"),
    include_str!("../src/lib.rs"),
    include_str!("../src/cues.rs"),
    include_str!("../src/interpolate.rs"),
    include_str!("../src/interpolate_strings.rs"),
    include_str!("../src/schedule.rs"),
    include_str!("../src/spring.rs"),
    include_str!("../src/storyboard.rs"),
    include_str!("../src/timecode.rs"),
];

#[test]
fn source_list_covers_source_directory() {
    // A new source file requires an explicit inclusion before the guard can pass.
    let source_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let actual: std::collections::BTreeSet<_> = std::fs::read_dir(source_dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| {
            entry.path().is_dir() || entry.path().extension().is_some_and(|ext| ext == "rs")
        })
        .map(|entry| entry.file_name().into_string().unwrap())
        .collect();
    let expected: std::collections::BTreeSet<String> = [
        "lib.rs",
        "studio.rs",
        "fluid.rs",
        "design.rs",
        "surfaces.rs",
        "world.rs",
        "anatomy.rs",
        "library.rs",
        "dynamics.rs",
        "routing.rs",
        "cues.rs",
        "interpolate.rs",
        "interpolate_strings.rs",
        "schedule.rs",
        "spring.rs",
        "storyboard.rs",
        "timecode.rs",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(actual, expected, "update the source list for the API guard");
}

// Parse Rust syntax rather than relying on formatting or line positions.
fn public_names(sources: &[&str]) -> Vec<String> {
    let files: Vec<_> = sources
        .iter()
        .map(|source| syn::parse_file(source).expect("valid compose source"))
        .collect();
    let public_types: std::collections::BTreeSet<String> = files
        .iter()
        .flat_map(|file| &file.items)
        .filter_map(|item| match item {
            syn::Item::Struct(item) if matches!(item.vis, syn::Visibility::Public(_)) => {
                Some(item.ident.to_string())
            }
            syn::Item::Enum(item) if matches!(item.vis, syn::Visibility::Public(_)) => {
                Some(item.ident.to_string())
            }
            _ => None,
        })
        .collect();
    let mut names = Vec::new();
    for item in files.iter().flat_map(|file| &file.items) {
        match item {
            syn::Item::Struct(item) if matches!(item.vis, syn::Visibility::Public(_)) => {
                names.push(item.ident.to_string());
            }
            syn::Item::Enum(item) if matches!(item.vis, syn::Visibility::Public(_)) => {
                names.push(item.ident.to_string());
                names.extend(
                    item.variants
                        .iter()
                        .map(|variant| format!("{}::{}", item.ident, variant.ident)),
                );
            }
            syn::Item::Fn(item) if matches!(item.vis, syn::Visibility::Public(_)) => {
                names.push(item.sig.ident.to_string());
            }
            // Expansion can introduce public items invisible to the syntax tree.
            syn::Item::Macro(item) => {
                panic!(
                    "audit top-level macro {} in the API guard",
                    item.mac.path.segments.last().unwrap().ident
                );
            }
            syn::Item::Impl(item) if item.trait_.is_none() => {
                let syn::Type::Path(owner) = item.self_ty.as_ref() else {
                    continue;
                };
                let Some(owner) = owner.path.segments.last() else {
                    continue;
                };
                let owner = owner.ident.to_string();
                if !public_types.contains(&owner) {
                    continue;
                }
                for member in &item.items {
                    if let syn::ImplItem::Fn(method) = member
                        && matches!(method.vis, syn::Visibility::Public(_))
                    {
                        names.push(format!("{}::{}", owner, method.sig.ident));
                    }
                }
            }
            _ => {}
        }
    }
    names.sort();
    names.dedup();
    names
}

fn missing_names(reference: &str, names: &[String]) -> Vec<String> {
    // Inline code spans delimit names so that similarly prefixed names do not match.
    let spans: Vec<&str> = reference.split('`').skip(1).step_by(2).collect();
    names
        .iter()
        .filter(|name| {
            !spans.iter().any(|span| {
                span.strip_prefix(name.as_str()).is_some_and(|rest| {
                    !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                })
            })
        })
        .cloned()
        .collect()
}

#[test]
fn reference_names_every_public_item() {
    let names = public_names(&SOURCES);
    assert!(
        names.len() > 150,
        "parser found only {} public names",
        names.len()
    );
    assert!(
        names.iter().any(|name| name == "Layer::rect")
            && names.iter().any(|name| name == "Curve::OutBounce")
    );
    let missing = missing_names(REFERENCE, &names);
    assert!(
        missing.is_empty(),
        "docs/COMPOSE_REFERENCE.md does not mention {} of {} public names: {}",
        missing.len(),
        names.len(),
        missing.join(", ")
    );
}

#[test]
fn parser_handles_multiline_items_and_excludes_private_types() {
    let sources = [r#"
        pub
        struct Visible;
        struct Private;
        impl Visible {
            pub
            const fn method(&self) {}
        }
        impl Private { pub fn hidden(&self) {} }
        pub enum Choice { First, Second { value: i32 } }
        #[cfg(test)] mod tests { pub struct TestOnly; }
    "#];
    let names = public_names(&sources);
    assert_eq!(
        names,
        [
            "Choice",
            "Choice::First",
            "Choice::Second",
            "Visible",
            "Visible::method"
        ]
    );
}

#[test]
fn every_reference_item_is_required() {
    let names = public_names(&SOURCES);
    for name in &names {
        // Remove every occurrence, including grouped table cells and examples.
        let mutated = REFERENCE.replace(name, "__removed_public_item__");
        assert!(
            missing_names(&mutated, std::slice::from_ref(name)).contains(name),
            "removing {name} from the reference did not fail"
        );
    }
}

/// The page's minimal example, kept compiling and valid.
#[test]
fn minimal_example_compiles_to_a_valid_scene() {
    let film = Film::new(1280, 720, 30, 60)
        .name("minimal")
        .background(Color::hex("#101418"))
        .add(
            Layer::circle("dot", 640.0, 360.0, 80.0, Color::hex("#ff6a1a"))
                .animate(Animation::linear("opacity", [(0, 0.0), (20, 1.0)])),
        );
    assert!(
        REFERENCE.contains(r##"Layer::circle("dot", 640.0, 360.0, 80.0, Color::hex("#ff6a1a"))"##)
    );
    let bytes = serde_json::to_vec(&film.compile().unwrap()).unwrap();
    rve_scene::parse_scene_bytes(&bytes).unwrap();
}
