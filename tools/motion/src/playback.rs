//! Preserve owner animation clocks while offsetting a reusable child's local clock.
use crate::{Element, MotionComponent};
use serde_json::{Value, json};

pub(crate) struct PlaybackCompiler {
    count: usize,
}
impl PlaybackCompiler {
    pub(crate) fn new() -> Self {
        Self { count: 0 }
    }
    pub(crate) fn apply(
        &mut self,
        element: &Element,
        components: &[MotionComponent],
        layer: &mut Value,
    ) -> Result<Option<Value>, String> {
        let Some(offset) = element.playback_start_frame else {
            return Ok(None);
        };
        if element.kind != "component" {
            return Err(format!(
                "element `{}` playback_start_frame requires a component",
                element.id
            ));
        }
        if offset == 0 {
            return Ok(None);
        }
        let id = element
            .component
            .as_deref()
            .ok_or("component playback requires a component id")?;
        let component = components
            .iter()
            .find(|c| c.id == id)
            .ok_or("component playback references an unknown component")?;
        let start = layer["start_frame"]
            .as_u64()
            .ok_or("component playback needs start")?;
        let end = layer["end_frame"]
            .as_u64()
            .ok_or("component playback needs end")?;
        let duration = end
            .checked_sub(start)
            .filter(|n| *n > 0)
            .ok_or("invalid component playback window")?;
        // The extra interval prevents reverse-stage endpoint holding from clipping fractional samples.
        let first = duration
            .checked_add(1)
            .ok_or("component playback duration overflow")?;
        let second = first
            .checked_add(offset)
            .ok_or("component playback offset overflow")?;
        self.count = self
            .count
            .checked_add(1)
            .ok_or("component playback count overflow")?;
        if self.count > rve_scene::ResourceLimits::default().max_compositions {
            return Err("component playback exceeds scene composition limit".into());
        }
        let wrapper = format!("motion-playback-{}", self.count);
        let original = layer
            .get("content")
            .cloned()
            .ok_or("component playback missing content")?;
        let stage = |duration| {
            json!({"mapping":{"start_frame":0,"delay_frames":0,"stagger_frames":0,
            "duration_frames":duration,"iterations":1,"direction":"reverse"},"stagger_index":0})
        };
        // Two reversals yield offset + elapsed without changing the outer layer's transform clock.
        let mut child = json!({"id":wrapper,"width":component.width,"height":component.height,"duration_frames":duration,
            "background":[0,0,0,0],"layers":[{"id":"playback","content":original,"color":[1,1,1,1],
            "timeline":{"stages":[stage(first),stage(second)]}}]});
        layer["content"] = json!({"type":"composition","composition":wrapper});
        // The rig belongs to the component, so its override follows the layer that instances it.
        if let Some(playback) = layer.as_object_mut().and_then(|o| o.remove("rig_playback")) {
            child["layers"][0]["rig_playback"] = playback;
        }
        Ok(Some(child))
    }
}
