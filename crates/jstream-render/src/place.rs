//! Item placement: a legacy 0.3 transform through [`jstream_protocol::legacy_quad`], or
//! an item geometry through [`ItemGeometry::content`] and [`ItemGeometry::place`],
//! and with 3D through [`ItemGeometry::drawn_polygon`].
//!
//! Canvas coordinates: x right, y down, origin at the top left. Every quad comes from the
//! protocol's shared formulas, so what the compositor draws and what a UI overlay
//! computes cannot disagree. The canvas then maps to clip space as
//! `x_ndc = x / w · 2 − 1`, `y_ndc = 1 − y / h · 2`.
//!
//! **Geometry.** `ItemGeometry::content` gives the cropped image's rectangle in the box's
//! local frame and its UVs: the whole box for `stretch`, the largest centred rectangle of
//! the crop's aspect for `fit`, the smallest covering one for `fill`. `flip_h` and `flip_v`
//! swap a UV pair, mirroring the image about the box centre. This module intersects that
//! rectangle with the box (which only changes `fill`) and cuts the UVs in proportion, so
//! clipping needs no scissor and is exact for any in-plane rotation. With neutral 3D the
//! map to the canvas is affine.
//!
//! **3D.** With non-neutral 3D, the drawn polygon is the content clipped to the box and the
//! near plane: three to five vertices with a canvas point, UV and `w`. Its edge lines go to
//! the shader for antialiased coverage, and each vertex is pushed out a pixel (at most 4
//! from a sharp corner) and mapped back into the plane, so its `w` and UV stay exact. An
//! item seen edge-on or wholly behind the viewer draws nothing. An item with a camera
//! takes the `_seen` forms, which place the box by its pose in the scene; one the camera
//! can't place draws nothing rather than failing the frame.
//!
//! **Depth of field on cards.** Through a camera with a focus and blur, each fragment
//! blurs by its own distance: `r = blur · |w − focus| / w`, capped at the shape's largest
//! blur and 64 px, averaged over 16 taps on a golden-angle spiral at the mip level of the
//! taps' spacing, in linear light. Every vertex is pushed out by the larger of a pixel and
//! the largest blur radius at the shape's corners, so the soft edge falls off whole; one
//! that blur pushes past the horizon is pushed by a pixel instead.
//!
//! **Legacy.** `legacy_quad` crops in source pixels, scales by `scale`, puts the top-left
//! at `position` and rotates clockwise about that corner. Where finite fields overflow
//! `f32` (a scale like `1e35`, which the graph may store), the item draws nothing rather
//! than failing the frame. Opacity outside `[0, MAX_OPACITY]` and any non-finite field is
//! `RenderError::Invalid`, not a clamped draw.

use jstream_protocol::{
    CameraView, CanvasPoint, ContentRect, Crop as ProtocolCrop, DrawnVertex, Finite32,
    GeometryError, ItemGeometry, ItemTransform, Placed, Vec2, legacy_quad,
};

use crate::error::RenderError;
use crate::mips::Region;
use crate::scene::{Crop, LegacyTransform, Placement};

/// The most vertices a [`Shape`] has: a rectangle cut by the near plane.
pub(crate) const MAX_VERTICES: usize = 5;

/// An edge line no pixel is outside of: an item drawn without edge coverage has only
/// these.
pub(crate) const NO_EDGE: [f32; 3] = [0.0, 0.0, 1.0e9];

/// Texture-coordinate bounds that never clamp: a 2D item has no pushed-out fringe.
pub(crate) const NO_UV_BOUNDS: [f32; 4] = [-1.0e9, -1.0e9, 1.0e9, 1.0e9];

/// How far, in canvas pixels, a 3D item's polygon is pushed out so the pixels its edges
/// partly cover are drawn.
const PUSH_OUT: f32 = 1.0;

/// One drawn vertex: a canvas point (pixels, y down), its texture coordinate, and `w`,
/// which is 1 for a 2D item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Vertex {
    pub canvas: [f32; 2],
    pub uv: [f32; 2],
    pub w: f32,
}

/// What one item draws: a convex polygon of three to five vertices, and the edge lines
/// its coverage is measured from.
///
/// A 2D item is the four corners top-left, top-right, bottom-right, bottom-left, and has
/// only [`NO_EDGE`]s. A 3D item is its drawn polygon pushed out by a pixel, and
/// its edges are the polygon's own, before the push: `[nx, ny, c]`, where
/// `nx · x + ny · y + c` is the signed distance in canvas pixels, positive inside.
pub(crate) struct Shape {
    vertices: [Vertex; MAX_VERTICES],
    len: usize,
    pub edges: [[f32; 3]; MAX_VERTICES],
    /// `[u_min, v_min, u_max, v_max]` of the polygon before the push: the shader clamps
    /// to it, so a fringe pixel samples the content's edge, not the crop or what `fill`
    /// clips away. [`NO_UV_BOUNDS`] for a 2D item.
    pub uv_bounds: [f32; 4],
    /// The crop's texels, in whole source pixels: what a mip chain is built from, for a
    /// 3D item or a strongly minified 2D one. Carried as integers from the item's crop,
    /// never recovered from its texture coordinates, which don't round-trip through
    /// `f32`. `None` for a layer, which is drawn at its own size.
    pub crop: Option<Region>,
    /// The camera's depth of field in the shader's terms: the focus distance
    /// as a `w` (`focus / f`), the far blur in canvas pixels, and the largest blur any
    /// fragment of the shape takes, the radius its vertices were pushed out by. `[0, 0,
    /// 0]`, no blur, without one.
    pub dof: [f32; 3],
}

impl Shape {
    /// The vertices, in order around the polygon.
    pub(crate) fn vertices(&self) -> &[Vertex] {
        &self.vertices[..self.len]
    }

    /// Moves a flat shape by `by` canvas pixels: a layer that holds a part of its canvas
    /// placed where that part is ([`crate::image::Window`]).
    pub(crate) fn shift(&mut self, by: [f32; 2]) {
        for vertex in &mut self.vertices[..self.len] {
            vertex.canvas = [vertex.canvas[0] + by[0], vertex.canvas[1] + by[1]];
        }
    }

    /// Whether this is a 3D item's shape, which has edge lines and samples mips.
    pub(crate) fn is_3d(&self) -> bool {
        self.edges[0] != NO_EDGE
    }

    /// Maps the texture coordinates, the vertices' and the clamp bounds, from the
    /// source's into a chain's whose `[0, 1]` spans `[u, v, width, height]` of it.
    pub(crate) fn remap_uv(&mut self, onto: [f32; 4]) {
        let map = |value: f32, start: f32, span: f32| (value - start) / span;
        for vertex in &mut self.vertices[..self.len] {
            vertex.uv = [
                map(vertex.uv[0], onto[0], onto[2]),
                map(vertex.uv[1], onto[1], onto[3]),
            ];
        }
        if self.uv_bounds != NO_UV_BOUNDS {
            self.uv_bounds = [
                map(self.uv_bounds[0], onto[0], onto[2]),
                map(self.uv_bounds[1], onto[1], onto[3]),
                map(self.uv_bounds[2], onto[0], onto[2]),
                map(self.uv_bounds[3], onto[1], onto[3]),
            ];
        }
    }

    /// Cuts a 2D quad down to the part whose texture coordinates are inside `keep`,
    /// `[u0, v0, u1, v1]`, which samples the same texels where it is drawn.
    /// False when no part of it is. A 3D shape, a polygon that is not a quad, and a quad
    /// whose texture is not laid along its sides are kept whole.
    pub(crate) fn trim_to(&mut self, keep: [f32; 4]) -> bool {
        if self.is_3d() || self.len != 4 {
            return true;
        }
        let [a, b, c, d] = [0, 1, 2, 3].map(|i| self.vertices[i]);
        let (du, dv) = (b.uv[0] - a.uv[0], d.uv[1] - a.uv[1]);
        // `flat` lays u along a→b and v along a→d, on a parallelogram.
        let along = a.uv[1] == b.uv[1]
            && a.uv[0] == d.uv[0]
            && c.uv == [b.uv[0], d.uv[1]]
            && du != 0.0
            && dv != 0.0;
        let far = [
            b.canvas[0] + d.canvas[0] - a.canvas[0],
            b.canvas[1] + d.canvas[1] - a.canvas[1],
        ];
        let parallelogram = (0..2).all(|axis| (far[axis] - c.canvas[axis]).abs() <= 1e-3);
        if !along || !parallelogram {
            return true;
        }
        // The kept span as a fraction of the way along each side.
        let span = |start: f32, delta: f32, low: f32, high: f32| {
            let (p, q) = ((low - start) / delta, (high - start) / delta);
            (p.min(q).max(0.0), p.max(q).min(1.0))
        };
        let (s0, s1) = span(a.uv[0], du, keep[0], keep[2]);
        let (t0, t1) = span(a.uv[1], dv, keep[1], keep[3]);
        // Also false for a NaN, which can't be kept.
        if !(s0 < s1 && t0 < t1) {
            return false;
        }
        if (s0, s1, t0, t1) == (0.0, 1.0, 0.0, 1.0) {
            return true;
        }
        let at = |s: f32, t: f32| Vertex {
            canvas: [0, 1].map(|axis| {
                a.canvas[axis]
                    + s * (b.canvas[axis] - a.canvas[axis])
                    + t * (d.canvas[axis] - a.canvas[axis])
            }),
            uv: [a.uv[0] + s * du, a.uv[1] + t * dv],
            w: 1.0,
        };
        self.vertices[..4].copy_from_slice(&[at(s0, t0), at(s1, t0), at(s1, t1), at(s0, t1)]);
        true
    }

    /// How many texels of a `texels`-sized texture a 2D item's canvas pixel spans along
    /// its quad's two axes, the least and the most: its top and left edges against the
    /// texels their texture coordinates cross. 1 or less is drawn at or above its size.
    /// Only meaningful for a 2D shape, whose quad is affine.
    pub(crate) fn minification(&self, texels: (u32, u32)) -> (f32, f32) {
        let [a, b, _, d] = [0, 1, 2, 3].map(|i| self.vertices[i]);
        let (tw, th) = (texels.0 as f32, texels.1 as f32);
        let ratio = |from: Vertex, to: Vertex| {
            let du = (to.uv[0] - from.uv[0]) * tw;
            let dv = (to.uv[1] - from.uv[1]) * th;
            let dx = to.canvas[0] - from.canvas[0];
            let dy = to.canvas[1] - from.canvas[1];
            let pixels = (dx * dx + dy * dy).sqrt();
            if pixels > 0.0 {
                (du * du + dv * dv).sqrt() / pixels
            } else {
                f32::INFINITY
            }
        };
        let (across, down) = (ratio(a, b), ratio(a, d));
        // A NaN (a degenerate quad of no texels) counts as drawn at its size.
        let finite = |r: f32| if r.is_nan() { 1.0 } else { r };
        let (across, down) = (finite(across), finite(down));
        (across.min(down), across.max(down))
    }

    /// How many texels of a `texels`-sized texture a canvas pixel of the polygon spans
    /// where it is drawn largest: the least, over each edge and each of its two ends,
    /// of the edge's texels against its pixels, made local at that end by the ratio of
    /// the two ends' `w` (a projected line's speed at an end is its mean speed times
    /// the far end's `w` over the near end's). A plane's scale is largest at its
    /// nearest vertex, so this is where it is largest. 0 when it can't be measured: a
    /// degenerate polygon, or a `w` that is not positive. Meaningful for any shape; a
    /// 2D one's `w` is 1 everywhere.
    pub(crate) fn projected_minification(&self, texels: (u32, u32)) -> f32 {
        let vertices = self.vertices();
        let (tw, th) = (texels.0 as f32, texels.1 as f32);
        let mut least = f32::INFINITY;
        for (index, &from) in vertices.iter().enumerate() {
            let to = vertices[(index + 1) % vertices.len()];
            let du = (to.uv[0] - from.uv[0]) * tw;
            let dv = (to.uv[1] - from.uv[1]) * th;
            let dx = to.canvas[0] - from.canvas[0];
            let dy = to.canvas[1] - from.canvas[1];
            let pixels = (dx * dx + dy * dy).sqrt();
            let spanned = (du * du + dv * dv).sqrt();
            if !(pixels > 0.0 && spanned > 0.0) {
                continue;
            }
            if !(from.w > 0.0 && to.w > 0.0) {
                return 0.0;
            }
            let ratio = spanned / pixels;
            least = least.min(ratio * (from.w / to.w).min(to.w / from.w));
        }
        if least.is_finite() { least } else { 0.0 }
    }

    /// A 2D quad: `w = 1` and no edge coverage.
    fn flat(corners: [[f32; 2]; 4], uvs: [[f32; 2]; 4]) -> Self {
        let mut vertices = [UNUSED; MAX_VERTICES];
        for (vertex, (canvas, uv)) in vertices.iter_mut().zip(corners.into_iter().zip(uvs)) {
            *vertex = Vertex { canvas, uv, w: 1.0 };
        }
        Self {
            vertices,
            len: 4,
            edges: [NO_EDGE; MAX_VERTICES],
            uv_bounds: NO_UV_BOUNDS,
            crop: None,
            dof: [0.0, 0.0, 0.0],
        }
    }
}

const UNUSED: Vertex = Vertex {
    canvas: [0.0, 0.0],
    uv: [0.0, 0.0],
    w: 1.0,
};

/// [`shape_seen`] in a 2D scene.
#[cfg(test)]
pub(crate) fn shape(
    source_width: u32,
    source_height: u32,
    placement: Placement,
    crop: Crop,
) -> Result<Option<Shape>, RenderError> {
    shape_seen(source_width, source_height, placement, crop, None)
}

/// The shape for one item, or `Ok(None)` when the crop, the scale or the 3D leaves
/// nothing to draw. `view` is the scene's camera, through which a geometry
/// item is placed in the scene's space; `None` in a 2D scene.
///
/// A non-finite component is [`RenderError::Invalid`]. A product of finite components
/// that overflows draws nothing instead: a geometry the graph stored draws or draws
/// nothing, so a neutral box too large for `f32` draws nothing, and so
/// does a legacy transform whose scale times the source's size overflows.
///
/// # Errors
/// [`RenderError::Invalid`] when a placement component is not finite or not drawable.
pub(crate) fn shape_seen(
    source_width: u32,
    source_height: u32,
    placement: Placement,
    crop: Crop,
    view: Option<&CameraView>,
) -> Result<Option<Shape>, RenderError> {
    let crop = ProtocolCrop {
        left: crop.left,
        top: crop.top,
        right: crop.right,
        bottom: crop.bottom,
    };
    match placement {
        Placement::Legacy(transform) => legacy(source_width, source_height, transform, crop),
        Placement::Geometry(geometry) => boxed(source_width, source_height, geometry, crop, view),
        Placement::Layer(_) => {
            let (w, h) = (source_width as f32, source_height as f32);
            Ok(Some(Shape::flat(
                [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
                [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            )))
        }
    }
}

/// How far in front of a scene camera an item is, along its axis: what a 3D scene sorts
/// by. A legacy placement isn't in the scene's space and sorts as
/// if at the canvas centre.
pub(crate) fn depth(view: &CameraView, placement: Placement) -> f64 {
    match placement {
        Placement::Geometry(geometry) | Placement::Layer(geometry) => view.depth_of(geometry),
        Placement::Legacy(_) => view.canvas_depth(),
    }
}

/// Corners and UVs from [`legacy_quad`], or `Ok(None)` when finite components overflow.
///
/// The graph stores any finite legacy transform, and every
/// write protocol 0.3 accepted is still accepted, so a scale like `1e35` can't be refused when it is written. It
/// is evaluated against the source's current size, and once that product or a corner
/// overflows `f32` the item draws nothing rather than failing the frame, as an
/// oversized neutral geometry does.
fn legacy(
    source_width: u32,
    source_height: u32,
    transform: LegacyTransform,
    crop: ProtocolCrop,
) -> Result<Option<Shape>, RenderError> {
    let transform = ItemTransform {
        position: finite_vec(transform.position)?,
        scale: finite_vec(transform.scale)?,
        rotation_deg: Finite32::new(transform.rotation_deg).ok_or_else(not_finite)?,
    };
    let placed = match legacy_quad(transform, crop, source_width, source_height) {
        Ok(placed) => placed,
        Err(GeometryError::NotFinite) => return Ok(None),
        Err(err) => return Err(placement_error(err)),
    };
    Ok(placed.map(|quad| Shape {
        crop: Some(crop_region(source_width, source_height, crop)),
        ..Shape::flat(quad.corners.map(|point| [point.x, point.y]), quad.uvs)
    }))
}

/// The content rectangle the shared formula fits into the box, clipped to the box (only
/// `fill` reaches past it), with its UVs cut to match, then placed corner by corner.
///
/// Clipping happens in the box's local frame, before rotation, so it is exact for any
/// in-plane rotation. With 3D neutral every corner is in front of the viewer and the
/// placement is affine, so linear UVs are correct. A flip arrives as the content's
/// swapped UV pair, so the same interpolation mirrors the clipped part. Any other 3D is
/// [`drawn`].
fn boxed(
    source_width: u32,
    source_height: u32,
    geometry: ItemGeometry,
    crop: ProtocolCrop,
    view: Option<&CameraView>,
) -> Result<Option<Shape>, RenderError> {
    let content = match geometry.content(source_width, source_height, crop) {
        Ok(content) => content,
        // Through a camera a stored geometry draws or draws nothing (see `drawn`).
        Err(_) if view.is_some() => return Ok(None),
        // A neutral box `check_drawable` accepts by its finite corners can still be so
        // large that its content overflows `f32`: it draws nothing rather than failing
        // the frame.
        Err(GeometryError::NotFinite) if geometry.is_neutral_3d() => return Ok(None),
        Err(err) => return Err(placement_error(err)),
    };
    let Some(content) = content else {
        return Ok(None);
    };
    // Every item of a 3D scene is drawn in 3D.
    if view.is_some() || !geometry.is_neutral_3d() {
        return drawn(
            geometry,
            view,
            &content,
            crop_region(source_width, source_height, crop),
        );
    }
    let half_w = geometry.size.width.get() * 0.5;
    let half_h = geometry.size.height.get() * 0.5;
    let left = content.left.max(-half_w);
    let top = content.top.max(-half_h);
    let right = (content.left + content.width).min(half_w);
    let bottom = (content.top + content.height).min(half_h);
    if left >= right || top >= bottom {
        return Ok(None);
    }
    // Where an edge falls along the content rectangle, as a texture coordinate.
    let u = |x: f32| content.u0 + (x - content.left) / content.width * (content.u1 - content.u0);
    let v = |y: f32| content.v0 + (y - content.top) / content.height * (content.v1 - content.v0);
    let local = [(left, top), (right, top), (right, bottom), (left, bottom)];
    let mut corners = [[0.0; 2]; 4];
    let mut uvs = [[0.0; 2]; 4];
    for (i, (x, y)) in local.into_iter().enumerate() {
        // A defence, not a path any test reaches: the corners are clipped to the box,
        // whose own corners `check_drawable` placed finitely, and each step of `place`
        // is monotonic in the corner, so a clipped corner can't overflow where the box's
        // didn't. Were it to, it would draw nothing, as the content above does.
        corners[i] = match geometry.place(x, y) {
            Ok(Placed::At(point)) if point.x.is_finite() && point.y.is_finite() => {
                [point.x, point.y]
            }
            Ok(_) | Err(GeometryError::NotFinite) => return Ok(None),
            Err(err) => return Err(placement_error(err)),
        };
        uvs[i] = [u(x), v(y)];
    }
    Ok(Some(Shape {
        crop: Some(crop_region(source_width, source_height, crop)),
        ..Shape::flat(corners, uvs)
    }))
}

/// The texels `crop` keeps of a `source_width` × `source_height` source, at least one
/// on each axis and never past the source. `ItemGeometry::content` has already returned
/// `None` for a crop that keeps nothing, so the clamps only guard the arithmetic.
fn crop_region(source_width: u32, source_height: u32, crop: ProtocolCrop) -> Region {
    let span = |start: u32, end: u32, size: u32| {
        let start = start.min(size.saturating_sub(1));
        let width = size.saturating_sub(start).saturating_sub(end).max(1);
        (start, width)
    };
    let (x, width) = span(crop.left, crop.right, source_width);
    let (y, height) = span(crop.top, crop.bottom, source_height);
    Region {
        x,
        y,
        width,
        height,
    }
}

/// A 3D item: the drawn polygon, clipped to the box and
/// the near plane, with its edge lines, and every vertex pushed out along both its edges
/// by [`PUSH_OUT`], or by the largest blur radius of the polygon's corners where the
/// camera's depth of field blurs it more; `Shape.dof` carries that
/// radius so the shader caps each fragment's blur at it. The pushed point is mapped back
/// into the plane, so its `w` and texture coordinate stay exact; where it can't be (past
/// the near plane), the vertex stays.
fn drawn(
    geometry: ItemGeometry,
    view: Option<&CameraView>,
    content: &ContentRect,
    crop: Region,
) -> Result<Option<Shape>, RenderError> {
    // Through a camera, a geometry the graph accepted draws or draws nothing, never
    // fails the frame: `check_drawable` bounds only a non-neutral item's
    // inputs, so a neutral one can be too large for a close camera to place finitely.
    let polygon = match geometry.drawn_polygon_seen(view, content) {
        Ok(polygon) => polygon,
        Err(_) if view.is_some() => return Ok(None),
        Err(err) => return Err(placement_error(err)),
    };
    let Some(polygon) = polygon else {
        return Ok(None);
    };
    let corners = polygon.vertices();
    let len = corners.len();
    let edges = edge_lines(corners);
    let mut uv_bounds = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for corner in corners {
        uv_bounds[0] = uv_bounds[0].min(corner.uv[0]);
        uv_bounds[1] = uv_bounds[1].min(corner.uv[1]);
        uv_bounds[2] = uv_bounds[2].max(corner.uv[0]);
        uv_bounds[3] = uv_bounds[3].max(corner.uv[1]);
    }
    // Every vertex is pushed out by the shape's largest blur, and the shader caps each
    // fragment's blur there. A plane's blur is largest at a corner, since
    // `|D - focus| / D` is monotonic in `D` on each side of the focus and `D` across the
    // polygon lies between its corners'. Past the polygon's edge, though, a fragment's
    // `w` runs on beyond the corners', so uncapped its blur would outgrow the push and
    // its soft edge would be cut where the pushed polygon ends.
    let by = view.map_or(PUSH_OUT, |view| {
        corners
            .iter()
            .map(|corner| view.blur_at(f64::from(corner.w) * f64::from(view.focal_px())))
            .fold(PUSH_OUT, f32::max)
    });
    let focus = view.and_then(CameraView::focus);
    let dof = match (focus, view) {
        (Some(focus), Some(view)) => [focus.distance / view.focal_px(), focus.blur, by],
        _ => [0.0, 0.0, 0.0],
    };
    let mut vertices = [UNUSED; MAX_VERTICES];
    for (i, corner) in corners.iter().enumerate() {
        let pushed_by = |by: f32| -> Result<Option<DrawnVertex>, RenderError> {
            let target = push_out(edges[(i + len - 1) % len], edges[i], corner, by);
            Ok(match geometry.unplace_seen(view, target) {
                Ok(Some(local)) => match geometry.drawn_vertex_seen(view, content, local) {
                    Ok(pushed) => pushed,
                    Err(_) if view.is_some() => None,
                    Err(err) => return Err(placement_error(err)),
                },
                Ok(None) => None,
                Err(_) if view.is_some() => None,
                Err(err) => return Err(placement_error(err)),
            })
        };
        // A point pushed by a large blur that can't be mapped back (past the horizon) is
        // pushed by a pixel instead, so it keeps its anti-aliasing band;
        // one that still can't (past the near plane) keeps the vertex.
        let mut pushed = pushed_by(by)?;
        if pushed.is_none() && by > PUSH_OUT {
            pushed = pushed_by(PUSH_OUT)?;
        }
        vertices[i] = vertex(&pushed.unwrap_or(*corner));
    }
    Ok(Some(Shape {
        vertices,
        len,
        edges,
        uv_bounds,
        crop: Some(crop),
        dof,
    }))
}

fn vertex(drawn: &DrawnVertex) -> Vertex {
    Vertex {
        canvas: [drawn.canvas.x, drawn.canvas.y],
        uv: drawn.uv,
        w: drawn.w,
    }
}

/// Each edge `i` (vertex `i` to `i + 1`) as a line with its normal pointing inside,
/// whichever way the polygon winds; [`NO_EDGE`] past the last.
fn edge_lines(corners: &[DrawnVertex]) -> [[f32; 3]; MAX_VERTICES] {
    let mut area = 0.0;
    for (i, a) in corners.iter().enumerate() {
        let b = corners[(i + 1) % corners.len()];
        area += a.canvas.x * b.canvas.y - b.canvas.x * a.canvas.y;
    }
    let sign = if area < 0.0 { -1.0 } else { 1.0 };
    let mut edges = [NO_EDGE; MAX_VERTICES];
    for (i, (edge, a)) in edges.iter_mut().zip(corners).enumerate() {
        let b = corners[(i + 1) % corners.len()];
        let (dx, dy) = (b.canvas.x - a.canvas.x, b.canvas.y - a.canvas.y);
        let len = (dx * dx + dy * dy).sqrt().max(1e-12);
        let (nx, ny) = (-dy * sign / len, dx * sign / len);
        *edge = [nx, ny, -(nx * a.canvas.x + ny * a.canvas.y)];
    }
    edges
}

/// Where the corner between edges `before` and `after` goes when both move out by `by`
/// pixels: the two moved lines' crossing, at most `4 · by` from the corner (a very sharp
/// corner's miter is long), or the corner itself when the edges are parallel.
fn push_out(before: [f32; 3], after: [f32; 3], corner: &DrawnVertex, by: f32) -> CanvasPoint {
    let at = corner.canvas;
    let (c0, c1) = (before[2] + by, after[2] + by);
    let det = before[0] * after[1] - before[1] * after[0];
    if det.abs() < 1e-6 {
        return at;
    }
    let x = (-c0 * after[1] + c1 * before[1]) / det;
    let y = (-before[0] * c1 + after[0] * c0) / det;
    let (dx, dy) = (x - at.x, y - at.y);
    let len = (dx * dx + dy * dy).sqrt();
    let cap = 4.0 * by;
    if len > cap {
        let s = cap / len;
        return CanvasPoint {
            x: at.x + dx * s,
            y: at.y + dy * s,
        };
    }
    CanvasPoint { x, y }
}

fn finite_vec(xy: [f32; 2]) -> Result<Vec2, RenderError> {
    Vec2::new(xy[0], xy[1]).ok_or_else(not_finite)
}

fn not_finite() -> RenderError {
    RenderError::Invalid {
        what: "placement",
        detail: "a component is not finite".into(),
    }
}

/// [`GeometryError::NotFinite`] keeps the long-standing non-finite message; any other
/// variant keeps its own.
fn placement_error(err: GeometryError) -> RenderError {
    match err {
        GeometryError::NotFinite => not_finite(),
        other => RenderError::Invalid {
            what: "placement",
            detail: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use jstream_protocol::GeometryError;

    use jstream_protocol::{Finite32, FitMode, ItemGeometry, Size, Vec2};

    use super::{NO_EDGE, NO_UV_BOUNDS, Shape, placement_error, shape};
    use crate::error::RenderError;
    use crate::mips::Region;
    use crate::scene::{Crop, LegacyTransform, Placement};

    fn near(got: [f32; 2], expected: [f32; 2]) {
        assert!(
            (got[0] - expected[0]).abs() < 1e-3,
            "{got:?} vs {expected:?}"
        );
        assert!(
            (got[1] - expected[1]).abs() < 1e-3,
            "{got:?} vs {expected:?}"
        );
    }

    #[test]
    fn identity_is_the_source_rectangle_at_the_top_left() {
        let q = shape(4, 2, Placement::IDENTITY, Crop::NONE)
            .expect("finite")
            .expect("draws");
        assert_eq!(q.corners()[0], [0.0, 0.0]);
        assert_eq!(q.corners()[1], [4.0, 0.0]);
        assert_eq!(q.corners()[2], [4.0, 2.0]);
        assert_eq!(q.corners()[3], [0.0, 2.0]);
        assert_eq!(q.uvs()[0], [0.0, 0.0]);
        assert_eq!(q.uvs()[2], [1.0, 1.0]);
    }

    #[test]
    fn crop_then_scale_then_top_left() {
        let placement = Placement::Legacy(LegacyTransform {
            position: [10.0, 4.0],
            scale: [2.0, 3.0],
            rotation_deg: 0.0,
        });
        let crop = Crop {
            left: 2,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let q = shape(4, 2, placement, crop)
            .expect("finite")
            .expect("draws");
        // Cropped size is 2x2, scaled to 4x6, top-left at (10, 4).
        assert_eq!(q.corners()[0], [10.0, 4.0]);
        assert_eq!(q.corners()[1], [14.0, 4.0]);
        assert_eq!(q.corners()[2], [14.0, 10.0]);
        assert_eq!(q.uvs()[0], [0.5, 0.0]);
        assert_eq!(q.uvs()[1], [1.0, 0.0]);
    }

    #[test]
    fn ninety_degrees_clockwise_about_the_top_left() {
        let placement = Placement::Legacy(LegacyTransform {
            position: [30.0, 30.0],
            scale: [1.0, 1.0],
            rotation_deg: 90.0,
        });
        let q = shape(20, 10, placement, Crop::NONE)
            .expect("finite")
            .expect("draws");
        near(q.corners()[0], [30.0, 30.0]);
        near(q.corners()[1], [30.0, 50.0]);
        near(q.corners()[2], [20.0, 50.0]);
        near(q.corners()[3], [20.0, 30.0]);
    }

    #[test]
    fn a_negative_scale_reflects_about_the_top_left() {
        let placement = Placement::Legacy(LegacyTransform {
            position: [8.0, 6.0],
            scale: [-1.0, 1.0],
            rotation_deg: 0.0,
        });
        let q = shape(4, 2, placement, Crop::NONE)
            .expect("finite")
            .expect("draws");
        assert_eq!(q.corners()[0], [8.0, 6.0]);
        assert_eq!(q.corners()[1], [4.0, 6.0]);
        assert_eq!(q.corners()[2], [4.0, 8.0]);
        assert_eq!(q.corners()[3], [8.0, 8.0]);
    }

    #[test]
    fn a_crop_or_scale_that_leaves_nothing_draws_nothing() {
        let full = Crop {
            left: 2,
            top: 0,
            right: 2,
            bottom: 0,
        };
        assert!(
            shape(4, 2, Placement::IDENTITY, full)
                .expect("finite")
                .is_none()
        );
        let over = Crop {
            left: 5,
            top: 0,
            right: 0,
            bottom: 0,
        };
        assert!(
            shape(4, 2, Placement::IDENTITY, over)
                .expect("finite")
                .is_none()
        );
        let flat = Placement::Legacy(LegacyTransform {
            scale: [0.0, 1.0],
            ..LegacyTransform::IDENTITY
        });
        assert!(shape(4, 2, flat, Crop::NONE).expect("finite").is_none());
        assert!(
            shape(0, 2, Placement::IDENTITY, Crop::NONE)
                .expect("finite")
                .is_none()
        );
    }

    #[test]
    fn non_finite_placement_is_an_error() {
        let placement = Placement::Legacy(LegacyTransform {
            position: [f32::INFINITY, 0.0],
            ..LegacyTransform::IDENTITY
        });
        assert!(shape(4, 2, placement, Crop::NONE).is_err());
    }

    /// Finite fields whose product with the source's size overflows `f32` draw
    /// nothing instead of failing the frame, whether the scale, the rotated offset or
    /// the position takes a corner past `f32::MAX`.
    #[test]
    fn a_legacy_transform_that_overflows_draws_nothing() {
        let cases = [
            LegacyTransform {
                scale: [1e35, 1.0],
                ..LegacyTransform::IDENTITY
            },
            // Each side is finite, but turned 45° the far corner sums past f32::MAX.
            LegacyTransform {
                scale: [8e34, -1.5e35],
                rotation_deg: 45.0,
                ..LegacyTransform::IDENTITY
            },
            LegacyTransform {
                position: [f32::MAX, 0.0],
                scale: [1e34, 1.0],
                ..LegacyTransform::IDENTITY
            },
        ];
        for transform in cases {
            assert!(
                matches!(
                    shape(4096, 2160, Placement::Legacy(transform), Crop::NONE),
                    Ok(None)
                ),
                "{transform:?}"
            );
        }
        // The same scale against a source small enough to stay finite still draws.
        let small = LegacyTransform {
            scale: [1e35, 1.0],
            ..LegacyTransform::IDENTITY
        };
        assert!(
            shape(1, 1, Placement::Legacy(small), Crop::NONE)
                .expect("finite")
                .is_some()
        );
    }

    #[test]
    fn a_geometry_error_other_than_not_finite_keeps_its_own_message() {
        let RenderError::Invalid { what, detail } = placement_error(GeometryError::NonPositiveSize)
        else {
            panic!("a geometry error maps to Invalid");
        };
        assert_eq!(what, "placement");
        assert_eq!(detail, GeometryError::NonPositiveSize.to_string());
        assert_ne!(detail, "a component is not finite");
    }

    #[test]
    fn not_finite_keeps_the_non_finite_message() {
        assert_eq!(
            placement_error(GeometryError::NotFinite),
            RenderError::Invalid {
                what: "placement",
                detail: "a component is not finite".into(),
            }
        );
    }

    fn boxed(width: f32, height: f32, fit_mode: FitMode, rotation_deg: f32) -> Placement {
        Placement::Geometry(ItemGeometry {
            fit_mode,
            rotation_deg: Finite32::new(rotation_deg).expect("finite"),
            ..ItemGeometry::try_new(
                Vec2::new(50.0, 40.0).expect("finite"),
                Size::try_new(width, height).expect("positive"),
            )
            .expect("positive")
        })
    }

    #[test]
    fn stretch_fills_the_box_with_the_whole_crop() {
        let q = shape(4, 2, boxed(20.0, 20.0, FitMode::Stretch, 0.0), Crop::NONE)
            .expect("finite")
            .expect("draws");
        assert_eq!(
            q.corners(),
            [[40.0, 30.0], [60.0, 30.0], [60.0, 50.0], [40.0, 50.0]]
        );
        assert_eq!(q.uvs(), [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    }

    #[test]
    fn fit_letterboxes_inside_the_box() {
        // A 4×2 source in a 20×20 box: 20×10, centred.
        let q = shape(4, 2, boxed(20.0, 20.0, FitMode::Fit, 0.0), Crop::NONE)
            .expect("finite")
            .expect("draws");
        assert_eq!(
            q.corners(),
            [[40.0, 35.0], [60.0, 35.0], [60.0, 45.0], [40.0, 45.0]]
        );
        assert_eq!(q.uvs()[2], [1.0, 1.0]);
    }

    #[test]
    fn fill_is_clipped_to_the_box_and_its_uvs_cut_to_match() {
        // A 4×2 source filling a 20×20 box is 40×20; the box keeps the middle half.
        let q = shape(4, 2, boxed(20.0, 20.0, FitMode::Fill, 0.0), Crop::NONE)
            .expect("finite")
            .expect("draws");
        assert_eq!(
            q.corners(),
            [[40.0, 30.0], [60.0, 30.0], [60.0, 50.0], [40.0, 50.0]]
        );
        assert_eq!(
            q.uvs(),
            [[0.25, 0.0], [0.75, 0.0], [0.75, 1.0], [0.25, 1.0]]
        );
    }

    #[test]
    fn a_flip_mirrors_the_clipped_uvs_and_keeps_the_corners() {
        let Placement::Geometry(geometry) = boxed(20.0, 20.0, FitMode::Fill, 0.0) else {
            unreachable!("boxed is a geometry");
        };
        let mirrored = Placement::Geometry(ItemGeometry {
            flip_h: true,
            flip_v: true,
            ..geometry
        });
        // The same middle half as the unflipped fill, sampled right to left and bottom
        // to top.
        let q = shape(4, 2, mirrored, Crop::NONE)
            .expect("finite")
            .expect("draws");
        assert_eq!(
            q.corners(),
            [[40.0, 30.0], [60.0, 30.0], [60.0, 50.0], [40.0, 50.0]]
        );
        assert_eq!(
            q.uvs(),
            [[0.75, 1.0], [0.25, 1.0], [0.25, 0.0], [0.75, 0.0]]
        );
    }

    #[test]
    fn a_geometry_rotates_about_its_centre_and_crops_first() {
        let crop = Crop {
            left: 2,
            ..Crop::NONE
        };
        // Cropped to 2×2, stretched to the 20×10 box, turned 90° clockwise about (50, 40).
        let q = shape(4, 2, boxed(20.0, 10.0, FitMode::Stretch, 90.0), crop)
            .expect("finite")
            .expect("draws");
        near(q.corners()[0], [55.0, 30.0]);
        near(q.corners()[1], [55.0, 50.0]);
        near(q.corners()[2], [45.0, 50.0]);
        near(q.corners()[3], [45.0, 30.0]);
        assert_eq!(q.uvs()[0], [0.5, 0.0]);
        assert_eq!(q.uvs()[2], [1.0, 1.0]);
    }

    #[test]
    fn a_geometry_crop_that_leaves_nothing_draws_nothing() {
        let crop = Crop {
            left: 4,
            ..Crop::NONE
        };
        assert!(
            shape(4, 2, boxed(20.0, 20.0, FitMode::Fit, 0.0), crop)
                .expect("finite")
                .is_none()
        );
    }

    impl Shape {
        fn corners(&self) -> Vec<[f32; 2]> {
            self.vertices().iter().map(|v| v.canvas).collect()
        }

        fn uvs(&self) -> Vec<[f32; 2]> {
            self.vertices().iter().map(|v| v.uv).collect()
        }
    }

    fn in_3d(tilt: f32, turn: f32, depth: f32, perspective: Option<f32>) -> ItemGeometry {
        let Placement::Geometry(geometry) = boxed(40.0, 30.0, FitMode::Stretch, 15.0) else {
            unreachable!("boxed is a geometry");
        };
        ItemGeometry {
            tilt_deg: Finite32::new(tilt).expect("finite"),
            turn_deg: Finite32::new(turn).expect("finite"),
            depth_px: Finite32::new(depth).expect("finite"),
            perspective_px: perspective.map(|p| Finite32::new(p).expect("finite")),
            ..geometry
        }
    }

    fn distance(edge: [f32; 3], at: [f32; 2]) -> f32 {
        edge[0] * at[0] + edge[1] * at[1] + edge[2]
    }

    #[test]
    fn a_2d_item_has_w_one_and_no_edge_coverage() {
        let q = shape(4, 2, boxed(20.0, 20.0, FitMode::Fit, 30.0), Crop::NONE)
            .expect("finite")
            .expect("draws");
        assert!(q.vertices().iter().all(|v| v.w == 1.0));
        assert_eq!(q.edges, [NO_EDGE; 5]);
        assert_eq!(q.uv_bounds, NO_UV_BOUNDS);
    }

    #[test]
    fn a_3d_item_is_its_drawn_polygon_pushed_out_a_pixel() {
        for geometry in [
            in_3d(0.0, 50.0, 0.0, Some(70.0)),
            in_3d(30.0, -20.0, 5.0, Some(120.0)),
            in_3d(60.0, 0.0, 0.0, None),
        ] {
            let content = geometry
                .content(4, 2, jstream_protocol::Crop::default())
                .expect("content")
                .expect("pixels");
            let polygon = geometry
                .drawn_polygon(&content)
                .expect("ok")
                .expect("drawn");
            let q = shape(4, 2, Placement::Geometry(geometry), Crop::NONE)
                .expect("finite")
                .expect("draws");
            let corners = polygon.vertices();
            let len = corners.len();
            assert_eq!(q.vertices().len(), len);
            // Stretched and uncropped, the content is the whole source.
            assert_eq!(q.uv_bounds, [0.0, 0.0, 1.0, 1.0]);
            assert_eq!(q.edges[len..], [NO_EDGE; 5][len..]);
            let centre = [geometry.center.x.get(), geometry.center.y.get()];
            for (i, (pushed, corner)) in q.vertices().iter().zip(corners).enumerate() {
                let at = [corner.canvas.x, corner.canvas.y];
                // The polygon's corners are on their two edges, and its centre inside.
                assert!(distance(q.edges[i], at).abs() < 1e-3);
                assert!(distance(q.edges[(i + len - 1) % len], at).abs() < 1e-3);
                assert!(distance(q.edges[i], centre) > 0.0);
                // The pushed vertex is a pixel outside both, and still in the plane: its
                // w and texture coordinate are those of the local point it shows.
                assert!((distance(q.edges[i], pushed.canvas) + 1.0).abs() < 1e-2);
                assert!((distance(q.edges[(i + len - 1) % len], pushed.canvas) + 1.0).abs() < 1e-2);
                let local = geometry
                    .unplace(jstream_protocol::CanvasPoint {
                        x: pushed.canvas[0],
                        y: pushed.canvas[1],
                    })
                    .expect("ok")
                    .expect("in front");
                let again = geometry
                    .drawn_vertex(&content, local)
                    .expect("ok")
                    .expect("in front");
                assert!((again.w - pushed.w).abs() < 1e-4, "{again:?} vs {pushed:?}");
                assert!((again.uv[0] - pushed.uv[0]).abs() < 1e-3);
                assert!((again.uv[1] - pushed.uv[1]).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn a_3d_item_reaching_behind_the_viewer_draws_its_front_part() {
        // Tilted toward the viewer with its top past the near plane.
        let geometry = in_3d(-70.0, 0.0, 10.0, Some(12.0));
        let q = shape(4, 2, Placement::Geometry(geometry), Crop::NONE)
            .expect("finite")
            .expect("draws");
        assert!((3..=5).contains(&q.vertices().len()));
        assert!(q.vertices().iter().all(|v| v.w >= jstream_protocol::NEAR_W));
    }

    #[test]
    fn a_3d_item_edge_on_or_behind_the_viewer_draws_nothing() {
        for geometry in [
            in_3d(0.0, 0.0, 500.0, Some(100.0)),
            in_3d(90.0, 0.0, 0.0, None),
        ] {
            assert!(
                shape(4, 2, Placement::Geometry(geometry), Crop::NONE)
                    .expect("finite")
                    .is_none()
            );
        }
    }

    /// Every geometry an edit may store draws: each 3D
    /// item `check_drawable` accepts, from a sweep of every input up to past
    /// `MAX_DRAWN_PX`, gives a shape for every source, thin ones included, and with and
    /// without a crop, not a placement error that would fail its whole frame.
    #[test]
    fn every_drawable_geometry_gives_a_shape() {
        let mut accepted = 0;
        let mut neutral = 0;
        // Each sweep geometry, and the same box with neutral 3D, which `check_drawable`
        // bounds only by finite corners.
        let sweep = crate::tests::extreme_geometries(40_000)
            .into_iter()
            .flat_map(|geometry| {
                let mut flat = geometry;
                flat.tilt_deg = Finite32::ZERO;
                flat.turn_deg = Finite32::ZERO;
                flat.depth_px = Finite32::ZERO;
                flat.perspective_px = None;
                [geometry, flat]
            });
        for geometry in sweep {
            if geometry.check_drawable().is_err() {
                continue;
            }
            accepted += 1;
            if geometry.is_neutral_3d() {
                neutral += 1;
            }
            for (width, height) in crate::tests::SOURCES {
                let crops = [
                    Crop::NONE,
                    Crop {
                        left: width / 3,
                        top: height / 3,
                        right: width / 4,
                        bottom: height / 4,
                    },
                ];
                for crop in crops {
                    shape(width, height, Placement::Geometry(geometry), crop).unwrap_or_else(
                        |err| panic!("{geometry:?} on {width}x{height} {crop:?}: {err}"),
                    );
                }
            }
        }
        assert!(
            accepted - neutral > 5_000,
            "{accepted} accepted, {neutral} neutral"
        );
        assert!(neutral > 5_000, "{neutral} neutral");
    }

    /// Pushed out by a large blur, a floor's far corners near the horizon
    /// can't be mapped back to the plane; they are pushed by a pixel instead, so they
    /// keep their anti-aliasing band rather than stay where the polygon ends.
    #[test]
    fn a_push_that_misses_the_plane_falls_back_to_a_pixel() {
        use jstream_protocol::{Canvas, SceneCamera, Vec3};
        let canvas = Canvas {
            width: 1920,
            height: 1080,
        };
        let at = |x: f32, y: f32, z: f32| Vec3::new(x, y, z).expect("finite");
        let camera = SceneCamera {
            position: at(960.0, 500.0, 600.0),
            target: at(960.0, 540.0, 0.0),
            focus_px: Finite32::new(100.0),
            blur_px: Finite32::new(64.0).expect("finite"),
            ..SceneCamera::framing(canvas)
        };
        let view = camera.view(canvas).expect("a valid camera");
        // A floor running from under the camera far toward the horizon.
        let mut floor = ItemGeometry::try_new(
            jstream_protocol::Vec2::new(960.0, 560.0).expect("finite"),
            jstream_protocol::Size::try_new(400.0, 60_000.0).expect("positive"),
        )
        .expect("geometry");
        floor.tilt_deg = Finite32::new(90.0).expect("finite");
        floor.depth_px = Finite32::new(-29_000.0).expect("finite");
        let shape = super::shape_seen(64, 64, Placement::Geometry(floor), Crop::NONE, Some(&view))
            .expect("a stored geometry never fails its frame")
            .expect("the floor is drawn");
        let len = shape.vertices().len();
        for (i, v) in shape.vertices().iter().enumerate() {
            let distance = |e: [f32; 3]| e[0] * v.canvas[0] + e[1] * v.canvas[1] + e[2];
            let outside = distance(shape.edges[(i + len - 1) % len]).min(distance(shape.edges[i]));
            assert!(
                outside < -0.5,
                "vertex {i} at {:?} isn't pushed out: {outside}",
                v.canvas
            );
        }
    }

    /// A box with neutral 3D so large that its content overflows `f32` draws
    /// nothing in a 2D scene, rather than failing the frame.
    #[test]
    fn a_huge_neutral_box_draws_nothing() {
        let finite = |v: f32| Finite32::new(v).expect("finite");
        let mut geometry = ItemGeometry::try_new(
            jstream_protocol::Vec2::new(-4.895_988e15, 0.420_832_04).expect("finite"),
            jstream_protocol::Size::try_new(1.635_186_1e24, 6.569_995e35).expect("positive"),
        )
        .expect("geometry");
        geometry.fit_mode = jstream_protocol::FitMode::Fill;
        geometry.rotation_deg = finite(88.057_34);
        geometry.flip_v = true;
        assert!(geometry.is_neutral_3d());
        assert_eq!(geometry.check_drawable(), Ok(()));
        let drawn = shape(8192, 1, Placement::Geometry(geometry), Crop::NONE)
            .expect("a placement the graph accepts never fails its frame");
        assert!(drawn.is_none());
    }

    /// Through any valid camera,
    /// close to the canvas plane, oblique or rolled, every geometry an edit may store,
    /// neutral ones of any size included, gives a shape or nothing, never an error that
    /// would fail its whole frame.
    #[test]
    fn every_drawable_geometry_gives_a_shape_through_a_camera() {
        use jstream_protocol::{Canvas, SceneCamera, Vec3};
        let canvas = Canvas {
            width: 1920,
            height: 1080,
        };
        let at = |x: f32, y: f32, z: f32| Vec3::new(x, y, z).expect("finite");
        let mut cameras = vec![SceneCamera::framing(canvas)];
        for (position, target, roll) in [
            (at(960.0, 540.0, 10.0), at(960.0, 540.0, 0.0), 0.0),
            (at(960.0, 540.0, 0.5), at(961.0, 540.0, 0.0), 0.0),
            (at(-4000.0, 2000.0, 900.0), at(960.0, 540.0, -300.0), 30.0),
            (at(960.0, -5000.0, 10.0), at(960.0, 540.0, 0.0), 0.0),
        ] {
            let mut camera = SceneCamera::framing(canvas);
            camera.position = position;
            camera.target = target;
            camera.roll_deg = Finite32::new(roll).expect("finite");
            cameras.push(camera);
        }
        let views: Vec<_> = cameras
            .iter()
            .map(|camera| camera.view(canvas).expect("a valid camera"))
            .collect();
        let mut accepted = 0;
        let mut neutral = 0;
        // Each sweep geometry, and the same box with neutral 3D, which `check_drawable`
        // bounds only by finite corners.
        let sweep = crate::tests::extreme_geometries(8_000)
            .into_iter()
            .flat_map(|geometry| {
                let mut flat = geometry;
                flat.tilt_deg = Finite32::ZERO;
                flat.turn_deg = Finite32::ZERO;
                flat.depth_px = Finite32::ZERO;
                flat.perspective_px = None;
                [geometry, flat]
            });
        for geometry in sweep {
            if geometry.check_drawable().is_err() {
                continue;
            }
            accepted += 1;
            if geometry.is_neutral_3d() {
                neutral += 1;
            }
            for view in &views {
                for (width, height) in crate::tests::SOURCES {
                    super::shape_seen(
                        width,
                        height,
                        Placement::Geometry(geometry),
                        Crop::NONE,
                        Some(view),
                    )
                    .unwrap_or_else(|err| panic!("{geometry:?} through {view:?}: {err}"));
                }
            }
        }
        assert!(
            accepted > 1_000 && neutral > 50,
            "{accepted} accepted, {neutral} neutral"
        );
        // The case round 1 found: a neutral box far wider than the drawable bound,
        // through a camera 10 px in front of the canvas.
        let wide = ItemGeometry::try_new(
            Vec2::new(960.0, 540.0).expect("finite"),
            Size::try_new(1e37, 100.0).expect("positive"),
        )
        .expect("geometry");
        assert!(wide.check_drawable().is_ok());
        for view in &views {
            assert!(
                super::shape_seen(64, 64, Placement::Geometry(wide), Crop::NONE, Some(view))
                    .is_ok()
            );
        }
    }

    /// A 3D item's mip region is its crop's texels exactly, at sizes where `k / W * W`
    /// isn't `k` in `f32`: 1920 × 1080 cropped to columns 63..241 and rows 7..69 is
    /// (63, 7, 178, 62), not a texel wider on each side. Every whole
    /// left and top edge at 1920 × 1080 comes out as itself. A 2D item has the same
    /// region, which its chain is built from when it is drawn small.
    #[test]
    fn an_items_region_is_its_crops_texels() {
        let geometry = Placement::Geometry(in_3d(30.0, 0.0, 0.0, None));
        let region = |crop: Crop| {
            shape(1920, 1080, geometry, crop)
                .expect("finite")
                .expect("draws")
                .crop
                .expect("a 3D item has a region")
        };
        let crop = Crop {
            left: 63,
            top: 7,
            right: 1920 - 241,
            bottom: 1080 - 69,
        };
        assert_eq!(
            region(crop),
            Region {
                x: 63,
                y: 7,
                width: 178,
                height: 62
            }
        );
        for edge in 0..1080 {
            let crop = Crop {
                left: edge,
                top: edge,
                right: 1,
                bottom: 0,
            };
            let got = region(crop);
            assert_eq!((got.x, got.y), (edge, edge));
            assert_eq!((got.width, got.height), (1919 - edge, 1080 - edge));
        }
        assert_eq!(region(Crop::NONE), Region::whole(1920, 1080));
        let flat = shape(1920, 1080, boxed(20.0, 20.0, FitMode::Fit, 0.0), crop)
            .expect("finite")
            .expect("draws");
        assert_eq!(
            flat.crop,
            Some(Region {
                x: 63,
                y: 7,
                width: 178,
                height: 62
            })
        );
        let legacy = Placement::Legacy(LegacyTransform {
            position: [0.0, 0.0],
            scale: [1.0, 1.0],
            rotation_deg: 0.0,
        });
        let legacy = shape(1920, 1080, legacy, crop)
            .expect("finite")
            .expect("draws");
        assert_eq!(legacy.crop, flat.crop);
    }

    /// A 2D item's minification is the texels a canvas pixel spans along its more
    /// minified axis, whatever its rotation; one drawn at its size is 1.
    #[test]
    fn a_2d_items_minification_is_texels_per_pixel() {
        let at = |w: f32, h: f32, rotation: f32| {
            shape(
                400,
                200,
                boxed(w, h, FitMode::Stretch, rotation),
                Crop::NONE,
            )
            .expect("finite")
            .expect("draws")
            .minification((400, 200))
        };
        let close = |got: (f32, f32), want: (f32, f32)| {
            assert!(
                (got.0 - want.0).abs() < 1e-3 && (got.1 - want.1).abs() < 1e-3,
                "{got:?} vs {want:?}"
            );
        };
        close(at(400.0, 200.0, 0.0), (1.0, 1.0));
        close(at(100.0, 100.0, 0.0), (2.0, 4.0));
        close(at(100.0, 100.0, 33.0), (2.0, 4.0));
        close(at(800.0, 50.0, 0.0), (0.5, 4.0));
        // A density of 2: twice the texels for the same extent.
        let dense = shape(
            400,
            200,
            boxed(400.0, 200.0, FitMode::Stretch, 0.0),
            Crop::NONE,
        )
        .expect("finite")
        .expect("draws");
        close(dense.minification((800, 400)), (2.0, 2.0));
    }

    /// A 2D quad's projected minification is its minification along its less minified
    /// axis. A tilted one in perspective is drawn largest at its near edge: fewer texels
    /// per pixel there than its mean over the quad, and fewer than the same quad flat
    /// would have.
    #[test]
    fn a_projected_minification_is_where_the_shape_is_largest() {
        let flat = shape(
            400,
            200,
            boxed(100.0, 100.0, FitMode::Stretch, 0.0),
            Crop::NONE,
        )
        .expect("finite")
        .expect("draws");
        assert!((flat.projected_minification((400, 200)) - 2.0).abs() < 1e-3);
        let tilted = |tilt: f32| {
            shape(
                40,
                30,
                Placement::Geometry(in_3d(tilt, 0.0, 0.0, Some(60.0))),
                Crop::NONE,
            )
            .expect("finite")
            .expect("draws")
            .projected_minification((40, 30))
        };
        let (level, steep) = (tilted(0.0), tilted(50.0));
        assert!(level > 0.0 && steep > 0.0, "{level} {steep}");
        assert!(steep < level, "nearer at its edge: {steep} vs {level}");
    }

    /// A rotated, scaled quad trimmed to a quarter of its texture keeps that quarter's
    /// corners where the whole quad drew them.
    #[test]
    fn a_trimmed_quad_keeps_its_texels_where_they_were() {
        let placement = Placement::Legacy(LegacyTransform {
            position: [10.0, 20.0],
            scale: [2.0, 3.0],
            rotation_deg: 30.0,
        });
        let whole = shape(8, 8, placement, Crop::NONE).unwrap().unwrap();
        // Where the whole quad draws a point of its texture.
        let seen = |uv: [f32; 2]| {
            let [a, b, _, d] = [0, 1, 2, 3].map(|i| whole.vertices()[i]);
            let (s, t) = (
                (uv[0] - a.uv[0]) / (b.uv[0] - a.uv[0]),
                (uv[1] - a.uv[1]) / (d.uv[1] - a.uv[1]),
            );
            [0, 1].map(|axis| {
                a.canvas[axis]
                    + s * (b.canvas[axis] - a.canvas[axis])
                    + t * (d.canvas[axis] - a.canvas[axis])
            })
        };
        let mut trimmed = shape(8, 8, placement, Crop::NONE).unwrap().unwrap();
        assert!(trimmed.trim_to([0.25, 0.5, 0.75, 1.0]));
        for vertex in trimmed.vertices() {
            near(vertex.canvas, seen(vertex.uv));
        }
        let uvs: Vec<_> = trimmed.vertices().iter().map(|vertex| vertex.uv).collect();
        assert_eq!(uvs, [[0.25, 0.5], [0.75, 0.5], [0.75, 1.0], [0.25, 1.0]]);

        // A flipped quad trims the same texels.
        let flipped = Placement::Legacy(LegacyTransform {
            scale: [-1.0, 1.0],
            ..LegacyTransform::IDENTITY
        });
        let mut mirror = shape(8, 8, flipped, Crop::NONE).unwrap().unwrap();
        assert!(mirror.trim_to([0.0, 0.0, 0.5, 1.0]));
        for vertex in mirror.vertices() {
            assert!((0.0..=0.5).contains(&vertex.uv[0]), "{:?}", vertex.uv);
        }
    }

    /// Keeping nothing of a quad says so, and keeping all of it changes nothing.
    #[test]
    fn trimming_to_nothing_or_everything() {
        let fresh = || {
            shape(4, 4, Placement::IDENTITY, Crop::NONE)
                .unwrap()
                .unwrap()
        };
        let whole = fresh();
        let mut none = fresh();
        assert!(!none.trim_to([0.0, 0.0, 0.0, 0.0]));
        let mut outside = fresh();
        assert!(!outside.trim_to([1.0, 0.0, 1.5, 1.0]));
        let mut all = fresh();
        assert!(all.trim_to([-1.0, -1.0, 2.0, 2.0]));
        assert_eq!(all.vertices(), whole.vertices());
    }
}
