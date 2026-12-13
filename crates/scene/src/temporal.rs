//! Exact root shutter samples; exposure changes work, never output video cadence.
use crate::{FrameSample, Scene, ValidationError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShutterFraction {
    #[schemars(range(min = 0, max = 1024))]
    /// Numerator of the shutter width in fractions of a frame.
    pub numerator: u32,
    #[schemars(range(min = 1, max = 1024))]
    /// Positive denominator of the shutter width in fractions of a frame.
    pub denominator: u32,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TemporalBoundary {
    #[default]
    Clamp,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TemporalOutput {
    MotionBlur {
        #[schemars(range(min = 2, max = 16))]
        /// Number of temporal exposure samples.
        samples: u8,
        /// Exposure width as a rational fraction of a frame.
        shutter: ShutterFraction,
        #[serde(default)]
        /// Handling of exposure samples outside the scene.
        boundary: TemporalBoundary,
    },
}
impl TemporalOutput {
    pub fn validate(&self) -> Result<(), String> {
        let Self::MotionBlur {
            samples, shutter, ..
        } = self;
        if !(2..=16).contains(samples) {
            return Err("temporal samples must be in 2..=16".into());
        }
        if !(1..=1024).contains(&shutter.denominator) || shutter.numerator > shutter.denominator {
            return Err("shutter requires denominator1..=1024 and width in [0,1] frames".into());
        }
        Ok(())
    }
    pub fn effective_samples(&self) -> usize {
        match self {
            Self::MotionBlur {
                samples, shutter, ..
            } if shutter.numerator > 0 => usize::from(*samples),
            _ => 1,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposurePlan {
    pub frame: u64,
    pub samples: Vec<FrameSample>,
    pub enabled: bool,
}
impl Scene {
    pub(crate) fn temporal_multiplier(&self) -> u128 {
        self.output
            .as_ref()
            .and_then(|output| output.temporal.as_ref())
            .map_or(1, |temporal| temporal.effective_samples() as u128)
    }
    pub fn exposure_plan(&self, frame: u64) -> Result<ExposurePlan, Vec<ValidationError>> {
        self.validate()?;
        self.exposure_plan_validated(frame)
    }
    pub(crate) fn exposure_plan_validated(
        &self,
        frame: u64,
    ) -> Result<ExposurePlan, Vec<ValidationError>> {
        let fail = |message: &str| {
            vec![ValidationError {
                path: "output.temporal".into(),
                message: message.into(),
            }]
        };
        if frame >= self.duration_frames {
            return Err(fail("frame is outside scene duration"));
        }
        let temporal = self
            .output
            .as_ref()
            .and_then(|output| output.temporal.as_ref());
        if temporal.is_none_or(|temporal| temporal.effective_samples() == 1) {
            return Ok(ExposurePlan {
                frame,
                samples: vec![FrameSample::integer(frame)],
                enabled: false,
            });
        }
        let TemporalOutput::MotionBlur {
            samples, shutter, ..
        } = temporal.unwrap();
        let grid = 2_u32 * u32::from(*samples) * shutter.denominator;
        let center = i128::from(frame) * i128::from(grid);
        let last = i128::from(self.duration_frames - 1) * i128::from(grid);
        let mut times = Vec::with_capacity(usize::from(*samples));
        for i in 0..*samples {
            // The signed offset avoids wrapping the first exposure into a huge u64 clock.
            let offset =
                i128::from(shutter.numerator) * (2 * i128::from(i) + 1 - i128::from(*samples));
            let position = (center + offset).clamp(0, last);
            let whole = u64::try_from(position / i128::from(grid))
                .map_err(|_| fail("shutter whole-frame overflow"))?;
            let remainder = u32::try_from(position % i128::from(grid))
                .map_err(|_| fail("shutter fraction overflow"))?;
            times.push(
                FrameSample::new(whole, remainder, grid)
                    .map_err(|_| fail("shutter sample overflow"))?,
            );
        }
        Ok(ExposurePlan {
            frame,
            samples: times,
            enabled: true,
        })
    }
}
