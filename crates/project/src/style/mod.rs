//! Declarative authoring compiles offline to ordinary scenes; rendering needs no recipe runtime.

mod caption_fit;
mod captions;
pub mod catalogue;
mod compile;
mod cutouts;
mod frozen_v1;
mod isometric;
mod line_chart;
mod managed_instances;
mod managed_recipe;
mod orbital;
mod source_envelope;
mod source_store;
mod storyboard;
mod storyboard_motion;
mod storyboard_slide;
mod types;
pub use caption_fit::{CaptionFitReport, PreparedCaptionFits, prepare_caption_fits};
pub use captions::{
    CaptionCueBinding, CaptionCuePlacement, CaptionCueScript, CaptionGraphemeReadingEstimate,
    CaptionReadingEstimate, CaptionSequenceLayout, CaptionWindow, PreparedCaptionCues,
    caption_layout_in_safe_area, inspect_caption_reading, inspect_caption_reading_with_graphemes,
    prepare_caption_cues, prepare_caption_cues_full_hold, prepare_caption_cues_preroll,
    prepare_caption_sequence, prepare_caption_srt,
};
pub use compile::{
    BoilRecomposeInput, FlexibleRecomposeInput, PreparedRecompose, RecipeError, RecomposeError,
    RecomposeInput, TimingSource, boil_overlay_schema, compile, compile_with_boil,
    compile_with_boil_and_timing, compile_with_combined_timing, compile_with_liquid_timing,
    compile_with_liquid_timing_v2, compile_with_timing, definition_schema,
    liquid_timing_overlay_schema, liquid_timing_overlay_v2_schema, parse_boil_overlay,
    parse_definition, parse_liquid_timing_input, parse_liquid_timing_overlay,
    parse_liquid_timing_overlay_v2, parse_request, parse_timing_overlay, prepare_boil_recompose,
    prepare_recompose, prepare_recompose_flexible, prepare_recompose_with_timing, request_schema,
    runtime_capabilities, supported_capabilities, timing_overlay_schema,
};
pub use cutouts::{CutoutLayout, CutoutPose, HeldCutout, prepare_cutout_recipe};
pub use isometric::{
    IsometricBlock, IsometricBlockV2, IsometricEntrance, IsometricFit, IsometricLabel,
    IsometricLabelFade, IsometricLayout, IsometricLayoutV2, IsometricLayoutV3, IsometricLayoutV4,
    prepare_isometric_recipe, prepare_isometric_recipe_v2, prepare_isometric_recipe_v3,
    prepare_isometric_recipe_v4,
};
pub use line_chart::{
    LineChartLayout, MultiLineChartLayout, MultiLineChartSeries, prepare_line_chart,
    prepare_multi_line_chart,
};
pub(crate) use managed_instances::verify_managed_instance_for_audio_edit;
pub use managed_instances::{
    ManagedInstanceError, PreparedInstanceTheme, attach_managed_instance, detach_managed_instance,
    migrate_managed_instances_to_current, migrate_managed_instances_to_scene19,
    migrate_managed_instances_to_scene21, migrate_managed_instances_to_scene22,
    migrate_managed_instances_to_scene23, migrate_managed_instances_to_scene28,
    prepare_instance_theme, recompose_managed_instance, verify_managed_instance,
};
pub use managed_recipe::{
    ManagedRecipeError, compile_managed_scene, detach_managed_scene,
    migrate_managed_scene_to_current, migrate_managed_scene_to_scene20,
    migrate_managed_scene_to_scene21, migrate_managed_scene_to_scene22,
    migrate_managed_scene_to_scene23, migrate_managed_scene_to_scene28, prepare_managed_recompose,
    verify_managed_scene,
};
pub use orbital::{OrbitalReadingError, prepare_orbital_readings};
pub use source_envelope::{
    RecipeBuild, RecipeSourceCompiler, RecipeSourceEnvelope, RecipeSourceVersion,
};
pub use source_store::{RECIPE_STORE_MAX_BYTES, RECIPE_STORE_MAX_ENTRIES, RecipeSourceStore};
pub use storyboard::{StoryboardLayout, StoryboardShot, prepare_storyboard};
pub use storyboard_motion::{
    PreparedStoryboardSources, StoryboardCrossfadeMotionLayout, StoryboardEasedMotionLayout,
    StoryboardMotionEasing, StoryboardMotionLayout, StoryboardMotionShot, StoryboardPose,
    StoryboardSourceSize, prepare_storyboard_crossfade_motion,
    prepare_storyboard_crossfade_motion_from_project, prepare_storyboard_eased_motion,
    prepare_storyboard_eased_motion_from_project, prepare_storyboard_motion,
    prepare_storyboard_motion_from_project,
};
pub use storyboard_slide::{
    StoryboardEasedSlideMotionLayout, StoryboardSlideDirection, StoryboardSlideMotionLayout,
    prepare_storyboard_eased_slide_motion, prepare_storyboard_eased_slide_motion_from_project,
    prepare_storyboard_slide_motion, prepare_storyboard_slide_motion_from_project,
};
pub use types::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod compatibility_tests;
