//! Video filters whose WGSL arrives at run time: effect packs, loaded and
//! validated by `jstream-effects`. The pack side implements [`ExternalFilter`]; this
//! side draws it with the same prelude, bindings and pipeline cache as the built-ins.

use std::sync::Arc;

use jstream_protocol::Settings;

use crate::error::RenderError;
use crate::filter::pass::{Blend, Ctx, Pass, ShaderRef};
use crate::image::Image;

/// A video filter kind defined outside this crate: one fullscreen pass of WGSL appended
/// to [`crate::FILTER_PRELUDE`], reading its parameters from a `Params` uniform at
/// group 0, binding 4.
pub trait ExternalFilter: Send + Sync {
    /// The pipeline cache key: unique per kind. When the WGSL behind a label changes (a
    /// reloaded pack), the next draw rebuilds the pipeline.
    fn label(&self) -> &str;

    /// WGSL defining `@fragment fn fs(in: VsOut) -> @location(0) vec4<f32>` and, when it
    /// has parameters, `p`.
    fn wgsl(&self) -> &str;

    /// The `Params` uniform's bytes for `settings`, complete as the graph stores them: a
    /// multiple of 16, at least 16.
    fn uniforms(&self, settings: &Settings) -> Vec<u8>;
}

/// The pass of an [`ExternalFilter`].
pub(crate) struct External {
    filter: Arc<dyn ExternalFilter>,
    params: Vec<u8>,
}

impl External {
    pub(crate) fn new(filter: Arc<dyn ExternalFilter>, settings: &Settings) -> Self {
        let params = filter.uniforms(settings);
        Self { filter, params }
    }
}

impl Pass for External {
    fn update(&mut self, settings: &Settings) {
        self.params = self.filter.uniforms(settings);
    }

    fn timed(&self) -> Option<&str> {
        Some(self.filter.label())
    }

    fn encode(
        &mut self,
        ctx: &mut Ctx<'_>,
        input: &Image,
        output: &Image,
    ) -> Result<(), RenderError> {
        // A short or ragged buffer would fail wgpu's binding-size check at draw time,
        // outside any error scope, and panic.
        if self.params.len() < 16 || !self.params.len().is_multiple_of(16) {
            return Err(RenderError::Invalid {
                what: "filter uniforms",
                detail: format!(
                    "{}: {} bytes; the Params uniform is a multiple of 16, at least 16",
                    self.filter.label(),
                    self.params.len()
                ),
            });
        }
        let shader = ShaderRef {
            label: self.filter.label(),
            source: self.filter.wgsl(),
            blend: Blend::Replace,
            bounded: true,
        };
        ctx.draw_ref(shader, input, None, &self.params, output)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use jstream_protocol::Settings;

    use super::ExternalFilter;
    use crate::filter::testing::image;
    use crate::filter::{FilterClock, VideoFilter};
    use crate::tests::open;

    struct Fake {
        wgsl: &'static str,
        uniforms: usize,
    }

    impl ExternalFilter for Fake {
        fn label(&self) -> &str {
            "test/fake"
        }

        fn wgsl(&self) -> &str {
            self.wgsl
        }

        fn uniforms(&self, _: &Settings) -> Vec<u8> {
            vec![0; self.uniforms]
        }
    }

    fn apply(fake: Fake) -> Result<(), crate::RenderError> {
        let Some(mut opened) = open() else {
            return Ok(());
        };
        let input = image(&opened, 1, &[[255, 0, 0, 255]]);
        let mut filter = VideoFilter::external("test/fake", Arc::new(fake), &Settings::default());
        let clock = FilterClock::default();
        // Twice: the second draw meets the cached result.
        opened.compositor.apply_filter(&mut filter, &input, clock)?;
        opened
            .compositor
            .apply_filter(&mut filter, &input, clock)
            .map(drop)
    }

    #[test]
    fn a_refused_external_shader_is_an_error_not_a_panic() {
        let result = apply(Fake {
            wgsl: "@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> { return nope; }",
            uniforms: 16,
        });
        if open().is_some() {
            assert!(result.is_err(), "the shader was accepted");
        }
    }

    #[test]
    fn short_external_uniforms_are_an_error() {
        let result = apply(Fake {
            wgsl: "@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> { return src(in.uv); }",
            uniforms: 8,
        });
        if open().is_some() {
            assert!(result.is_err());
        }
    }

    #[test]
    fn a_valid_external_shader_draws() {
        let result = apply(Fake {
            wgsl: "@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> { return src(in.uv); }",
            uniforms: 16,
        });
        assert!(result.is_ok(), "{result:?}");
    }

    /// The colour of a pixel of `wgsl` drawn as a pack filter over one red pixel.
    fn drawn(wgsl: &'static str) -> Option<[u8; 4]> {
        let mut opened = open()?;
        let input = image(&opened, 1, &[[255, 0, 0, 255]]);
        let mut filter = VideoFilter::external(
            "test/fake",
            Arc::new(Fake { wgsl, uniforms: 16 }),
            &Settings::default(),
        );
        let output = opened
            .compositor
            .apply_filter(&mut filter, &input, FilterClock::default())
            .expect("drawn");
        let pixels = crate::filter::testing::read(&mut opened, &output);
        let rgba = pixels.rgba();
        Some([rgba[0], rgba[1], rgba[2], rgba[3]])
    }

    /// #2107: a pack's loop that would never end ends after `LOOP_LIMIT` iterations, so
    /// the shader can't hang the GPU; a loop within the limit runs to its end. Green
    /// means the count came out as expected.
    #[test]
    fn a_pack_shader_s_endless_loop_ends_at_the_limit() {
        const ENDLESS: &str = "@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
            var n = 0u;
            loop { n += 1u; }
            return select(vec4<f32>(1.0, 0.0, 0.0, 1.0), vec4<f32>(0.0, 1.0, 0.0, 1.0), n == 65536u);
        }";
        // Nested, in a helper: the outer loop's first iteration counts once, so the
        // inner one runs one fewer; then the outer one breaks.
        const NESTED: &str = "fn spin() -> u32 {
            var n = 0u;
            loop { loop { n += 1u; } }
            return n;
        }
        @fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
            return select(vec4<f32>(1.0, 0.0, 0.0, 1.0), vec4<f32>(0.0, 1.0, 0.0, 1.0), spin() == 65535u);
        }";
        const WITHIN: &str = "@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
            var n = 0u;
            for (var i = 0; i < 1000; i++) { n += 1u; }
            return select(vec4<f32>(1.0, 0.0, 0.0, 1.0), vec4<f32>(0.0, 1.0, 0.0, 1.0), n == 1000u);
        }";
        assert_eq!(
            crate::filter::bound::LOOP_LIMIT,
            65_536,
            "the shaders count to it"
        );
        for wgsl in [ENDLESS, NESTED, WITHIN] {
            let Some(pixel) = drawn(wgsl) else {
                return;
            };
            assert_eq!(pixel, [0, 255, 0, 255], "{wgsl}");
        }
    }

    /// An effect pack's filter is timed on the GPU, under its kind, where the
    /// device has timestamp queries; a built-in filter is not, but for the 3D extras,
    /// timed under their own kind.
    #[test]
    fn an_external_filter_s_gpu_time_comes_back_under_its_kind() {
        let Some(mut opened) = open() else {
            return;
        };
        // lavapipe, which CI's Linux jobs draw on, has timestamp queries.
        let lavapipe = opened.compositor.adapter_description().contains("llvmpipe");
        let timed = opened.compositor.time_passes();
        assert!(!lavapipe || timed);
        if !timed {
            return;
        }
        // Enough work per pixel that the time is well above zero.
        let wgsl = "@fragment fn fs(in: VsOut) -> @location(0) vec4<f32> {
            var c = src(in.uv);
            for (var i = 0; i < 2000; i++) { c = c * 0.999 + vec4<f32>(0.0001); }
            return c;
        }";
        let input = image(&opened, 64, &[[255, 0, 0, 255]; 64 * 64]);
        let mut filter = VideoFilter::external(
            "test/fake",
            Arc::new(Fake { wgsl, uniforms: 16 }),
            &Settings::default(),
        );
        let mut builtin = crate::filter::testing::filter("sharpen", serde_json::json!({}));
        // A built-in 3D extra is timed under its kind.
        let mut extra = crate::filter::testing::filter("volumetric_fog", serde_json::json!({}));
        let clock = FilterClock::default();
        opened
            .compositor
            .apply_filter(&mut filter, &input, clock)
            .expect("drawn");
        opened
            .compositor
            .apply_filter(&mut builtin, &input, clock)
            .expect("drawn");
        opened
            .compositor
            .apply_filter(&mut extra, &input, clock)
            .expect("drawn");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut times = Vec::new();
        while times.len() < 2 && std::time::Instant::now() < deadline {
            let _ = opened
                .compositor
                .device()
                .poll(wgpu::PollType::wait_indefinitely());
            opened
                .compositor
                .gpu_times(|kind, took| times.push((kind.to_owned(), took)));
        }
        times.sort();
        assert_eq!(times.len(), 2, "{times:?}");
        assert_eq!(times[0].0, "test/fake");
        assert!(times[0].1 > std::time::Duration::ZERO, "{times:?}");
        assert_eq!(times[1].0, "volumetric_fog");
        // Each time comes back once.
        opened
            .compositor
            .gpu_times(|kind, _| panic!("{kind} came back twice"));
    }
}
