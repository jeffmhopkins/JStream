//! Depth of field on a model's layer: the layer blurred by the depth of the
//! surface each pixel shows, in six fullscreen passes over the model's colour and view
//! depth, the gather of the wider blurs at half the layer's size.
//! [`crate::Compositor::draw_model`] runs it when the model's camera has depth of field;
//! otherwise the model draws with no pass.
//!
//! The passes: `tiles.wgsl` takes the largest circle of confusion in each 8 × 8 block,
//! `reach.wgsl` the largest of the tiles that reach each tile, and `pack.wgsl` puts each
//! pixel's `1 / w` beside its tile's reach `R`. The blur is then two layers. A pixel of
//! radius `r` spreads in the *wide* one by a share that is 0 under 0.75 px and 1 from
//! 2 px, and in the *narrow* one by the rest. `gather.wgsl` draws the wide layer at half
//! size from 48 taps on a turned golden-angle spiral over radius `R`; a tap adds its
//! colour where its own radius reaches the pixel, and a tap farther than the pixel reaches
//! no farther than the pixel's own radius, so a soft near part spreads over a sharp far
//! one and never the reverse. `smooth.wgsl` evens out the gather's grain, and
//! `resolve.wgsl` takes the wide layer back to full size and spreads the narrow layer
//! over the 3 × 3 pixels around. Where the model covers the whole disc, the result is
//! held up to the pixel's own opacity, so a bright backdrop can't speckle an opaque
//! out-of-focus surface. Colours are read through `finite`, so one NaN pixel isn't spread
//! into a disc. Where `R` is under half a pixel the pixel is copied, so a model in focus
//! draws exactly as without depth of field.
//!
//! The blur and its 64-pixel cap count in canvas pixels; on a layer with fewer pixels
//! than its extent both are scaled by the layer's width over the extent's. A scene's
//! shared models are blurred once, as one layer, rather than model by model.

use crate::error::RenderError;
use crate::filter::params::Uniforms;
use crate::filter::{Blend, Ctx, Draw, Pass, Shader, ViewDepth};
use crate::image::Image;

/// Pixels on a side of a reach tile: `TILE` in `focus/common.wgsl`.
const TILE: u32 = 8;

const TILES: Shader = Shader {
    label: "model-focus-tiles",
    source: concat!(
        include_str!("focus/common.wgsl"),
        include_str!("focus/tiles.wgsl")
    ),
    blend: Blend::Replace,
};

const REACH: Shader = Shader {
    label: "model-focus-reach",
    source: concat!(
        include_str!("focus/common.wgsl"),
        include_str!("focus/reach.wgsl")
    ),
    blend: Blend::Replace,
};

const PACK: Shader = Shader {
    label: "model-focus-pack",
    source: concat!(
        include_str!("focus/common.wgsl"),
        include_str!("focus/pack.wgsl")
    ),
    blend: Blend::Replace,
};

const SMOOTH: Shader = Shader {
    label: "model-focus-smooth",
    source: concat!(
        include_str!("focus/common.wgsl"),
        include_str!("focus/smooth.wgsl")
    ),
    blend: Blend::Replace,
};

const RESOLVE: Shader = Shader {
    label: "model-focus-resolve",
    source: include_str!("focus/resolve.wgsl"),
    blend: Blend::Replace,
};

const GATHER: Shader = Shader {
    label: "model-focus-gather",
    source: concat!(
        include_str!("focus/common.wgsl"),
        include_str!("focus/gather.wgsl")
    ),
    blend: Blend::Replace,
};

/// The largest blur radius, in canvas pixels: the camera's cap.
const MAX_BLUR_PX: f32 = 64.0;

/// The kind name the pass runs under; it is no filter kind a chain can hold.
pub(crate) const KIND: &str = "model_depth_of_field";

/// The passes: the model's layer in, blurred out, by the depth and camera
/// [`Pass::set_depth`] last handed it.
#[derive(Default)]
pub(crate) struct ModelFocus {
    depth: Option<ViewDepth>,
}

impl Pass for ModelFocus {
    fn update(&mut self, _settings: &jstream_protocol::Settings) {}

    fn set_depth(&mut self, depth: Option<ViewDepth>) {
        self.depth = depth;
    }

    fn encode(
        &mut self,
        ctx: &mut Ctx<'_>,
        input: &Image,
        output: &Image,
    ) -> Result<(), RenderError> {
        let (width, height) = (input.width(), input.height());
        let focused = self.depth.as_ref().and_then(|depth| {
            let focus = depth.view.as_ref()?.focus()?;
            let fits = (depth.image.width(), depth.image.height()) == (width, height);
            (fits && depth.focal_px.is_finite() && depth.focal_px > 0.0).then_some((depth, focus))
        });
        let Some((depth, focus)) = focused else {
            return Err(RenderError::Invalid {
                what: "model depth of field",
                detail: "no view depth of the layer's size, or no focus".into(),
            });
        };
        // The blur and its cap count in canvas pixels. A layer drawn with fewer pixels
        // than the canvas it stands for blurs over as much of the picture.
        let scale = match input.extent().0 {
            0 => 1.0,
            canvas => width as f32 / canvas as f32,
        };
        let params = Uniforms::new()
            .f32(focus.distance / depth.focal_px)
            .f32(focus.blur * scale)
            .f32(MAX_BLUR_PX * scale)
            .finish();
        let tiled = (width.div_ceil(TILE), height.div_ceil(TILE));
        let tiles = ctx.scratch(tiled.0, tiled.1)?;
        ctx.draw(&Draw {
            shader: TILES,
            input: depth.image.as_ref(),
            aux: None,
            params: &params,
            target: &tiles,
        })?;
        let reach = ctx.scratch(tiled.0, tiled.1)?;
        ctx.draw(&Draw {
            shader: REACH,
            input: &tiles,
            aux: None,
            params: &params,
            target: &reach,
        })?;
        let packed = ctx.scratch(width, height)?;
        ctx.draw(&Draw {
            shader: PACK,
            input: depth.image.as_ref(),
            aux: Some(&reach),
            params: &params,
            target: &packed,
        })?;
        let gathered = ctx.scratch(width.div_ceil(2), height.div_ceil(2))?;
        ctx.draw(&Draw {
            shader: GATHER,
            input,
            aux: Some(&packed),
            params: &params,
            target: &gathered,
        })?;
        let smoothed = ctx.scratch(gathered.width(), gathered.height())?;
        ctx.draw(&Draw {
            shader: SMOOTH,
            input: &gathered,
            aux: Some(&packed),
            params: &params,
            target: &smoothed,
        })?;
        let inputs = [input.clone(), packed.clone(), smoothed];
        let system = crate::filter::program_system(input, output, &inputs);
        ctx.draw_program(RESOLVE.into(), &inputs, &system, &params, output)
    }
}
