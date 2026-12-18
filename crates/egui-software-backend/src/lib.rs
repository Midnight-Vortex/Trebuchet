//! CPU software render backend for egui
//!
//! ## Basic example usage:
//! ```rust
//!use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
//!let buffer = &mut vec![[0u8; 4]; 512 * 512];
//!let mut buffer_ref = BufferMutRef::new(buffer, 512, 512);
//!let ctx = egui::Context::default();
//!let mut demo = egui_demo_lib::DemoWindows::default();
//!let mut sw_render = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
//!
//!let out = ctx.run_ui(egui::RawInput::default(), |ui| {
//!    demo.ui(ui);
//!});
//!
//!let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
//!
//!sw_render.render(
//!    &mut buffer_ref,
//!    &primitives,
//!    &out.textures_delta,
//!    out.pixels_per_point,
//!);
//!```
//!
//! ## Usage with optional winit backend:
//! ```rust
//!#[cfg(all(feature = "std", feature = "winit"))]
//!mod example {
//!    use egui::vec2;
//!    use egui_software_backend::{SoftwareBackend, SoftwareBackendAppConfiguration};
//!
//!    struct EguiApp {}
//!
//!    impl EguiApp {
//!        fn new(context: egui::Context) -> Self {
//!            egui_extras::install_image_loaders(&context);
//!            EguiApp {}
//!        }
//!    }
//!
//!    impl egui_software_backend::App for EguiApp {
//!        fn ui(&mut self, ui: &mut egui::Ui, _backend: &mut SoftwareBackend) {
//!            egui::CentralPanel::default().show_inside(ui, |ui| {
//!                ui.label("Hello World!");
//!            });
//!        }
//!    }
//!
//!    fn main() {
//!        let settings = SoftwareBackendAppConfiguration::new()
//!            .inner_size(Some(vec2(500.0, 300.0)))
//!            .title(Some("Simple example".to_string()));
//!
//!        egui_software_backend::run_app_with_software_backend(settings, EguiApp::new)
//!            //Can fail if winit fails to create the window
//!            .expect("Failed to run app")
//!    }
//!}
//!```
//!
//! Performance will be very poor without compiler optimizations. Run in release or use (Cargo.toml):
//!```toml
//!# Enable high optimizations for dependencies
//![profile.dev.package."*"]
//!opt-level = 3
//!```
//!

#![allow(clippy::needless_doctest_main)]
#![no_std]
extern crate alloc;

#[cfg(feature = "std")]
extern crate std;

use core::ops::Range;

use alloc::{borrow::Cow, vec, vec::Vec};

use ahash::HashMap;
use egui::{Color32, Mesh, Pos2, Vec2, vec2};

#[cfg(feature = "raster_stats")]
use crate::stats::RasterStats;
use crate::{
    color::{AvailableImpl, SelectedImpl, swizzle_rgba_bgra},
    egui_texture::EguiTexture,
    hash::MeshKey,
    render::{draw_egui_mesh, egui_orient2df},
};

pub(crate) mod color;
pub(crate) mod egui_texture;
pub(crate) mod hash;
pub(crate) mod math;
pub(crate) mod raster;
pub(crate) mod render;
#[cfg(feature = "raster_stats")]
pub mod stats;

#[cfg(feature = "winit")]
mod winit;

#[cfg(feature = "winit")]
pub use winit::{App, SoftwareBackend, SoftwareBackendAppConfiguration, run_app_with_software_backend};

#[inline(always)]
#[allow(dead_code)]
pub(crate) fn sse41() -> bool {
    #[cfg(all(target_arch = "x86_64", feature = "std"))]
    return std::arch::is_x86_feature_detected!("sse4.1");
    #[cfg(any(not(target_arch = "x86_64"), not(feature = "std")))]
    return false;
}

#[inline(always)]
#[allow(dead_code)]
pub(crate) fn neon() -> bool {
    #[cfg(all(target_arch = "aarch64", feature = "std"))]
    // This should always be true on aarch64
    return std::arch::is_aarch64_feature_detected!("neon");
    #[cfg(any(not(target_arch = "aarch64"), not(feature = "std")))]
    return false;
}

const TILE_SIZE: usize = 64;

#[cfg(feature = "rayon")]
fn parallel_jobs(jobs: &[(MeshKey<'_>, usize)], scale: f32) -> bool {
    // A few small quads cost less than dispatch. Keep large fills and complex meshes parallel.
    if jobs.len() <= 1 {
        return false;
    }
    let small = jobs.len() <= 4
        && jobs.iter().all(|(key, _)| {
            let mesh = key.mesh;
            mesh.indices.len() <= 24
                && mesh.vertices.len() <= 16
                && mesh.vertices.iter().all(|v| {
                    let d = (v.pos - mesh.vertices[0].pos).abs() * scale;
                    d.x <= 32.0 && d.y <= 32.0
                })
        });
    !small && rayon::current_num_threads() > 1
}

fn for_tile_rows(
    buffer: &mut BufferMutRef,
    masks: &[u8],
    active: u8,
    visit: impl Fn(usize, &[u8], &mut BufferMutRef) + Sync + Send,
) {
    let width = buffer.width;
    let columns = width.div_ceil(TILE_SIZE);
    let visit_row = |(y, pixels): (usize, &mut [[u8; 4]])| {
        let row = &masks[y * columns..(y + 1) * columns];
        if row.iter().any(|mask| mask & active != 0) {
            let height = pixels.len() / width;
            visit(y, row, &mut BufferMutRef::new(pixels, width, height));
        }
    };
    #[cfg(feature = "rayon")]
    if buffer.height > TILE_SIZE
        && masks.iter().filter(|&&m| m & active != 0).nth(4).is_some()
        && rayon::current_num_threads() > 1
    {
        use rayon::prelude::*;
        buffer.data.par_chunks_mut(width * TILE_SIZE).enumerate().for_each(visit_row);
        return;
    }
    buffer.data.chunks_mut(width * TILE_SIZE).enumerate().for_each(visit_row);
}

/// Used to define the color swizzle order. Some backends require Rgba and others require Bgra. The renderer swizzles
/// textures as they are loaded so they can later be rasterized directly onto the frame buffer.
#[derive(Copy, Clone, Default)]
pub enum ColorFieldOrder {
    #[default]
    Rgba,
    Bgra,
}

/// Software render backend for egui.
pub struct EguiSoftwareRender {
    textures: HashMap<egui::TextureId, EguiTexture>,
    cached_primitives: Vec<CachedPrimitive>,
    tiles_dim: [usize; 2],
    dirty_tiles: Vec<u8>,
    target_size: Vec2,
    output_field_order: ColorFieldOrder,
    canvas: Canvas,
    redraw_everything_this_frame: bool,
    convert_tris_to_rects: bool,
    allow_raster_opt: bool,
    cacheing_enabled: bool,
    simd_impl: AvailableImpl,
    #[cfg(feature = "raster_stats")]
    pub stats: RasterStats,
}

impl EguiSoftwareRender {
    /// # Arguments
    /// * `output_field_order` - egui textures and vertex colors will be swizzled before rendering to match the desired
    ///   output buffer order.
    pub fn new(output_field_order: ColorFieldOrder) -> Self {
        EguiSoftwareRender {
            textures: Default::default(),
            cached_primitives: Default::default(),
            tiles_dim: Default::default(),
            dirty_tiles: Default::default(),
            target_size: Default::default(),
            output_field_order,
            canvas: Default::default(),
            redraw_everything_this_frame: Default::default(),
            convert_tris_to_rects: true,
            allow_raster_opt: true,
            cacheing_enabled: true,
            simd_impl: Default::default(),
            #[cfg(feature = "raster_stats")]
            stats: Default::default(),
        }
    }

    /// If true: attempts to optimize by converting suitable triangle pairs into rectangles for faster rendering.
    ///   Things *should* look the same with this set to `true` while rendering faster.
    pub fn with_convert_tris_to_rects(mut self, set: bool) -> Self {
        if self.convert_tris_to_rects != set {
            self.invalidate_meshes(|_| true);
        }
        self.convert_tris_to_rects = set;
        self
    }

    /// If false: Rasterize everything with triangles, always calculate vertex colors, uvs, use bilinear
    ///   everywhere, etc... Things *should* look the same with this set to `true` while rendering faster.
    pub fn with_allow_raster_opt(mut self, set: bool) -> Self {
        if self.allow_raster_opt != set {
            self.invalidate_meshes(|_| true);
        }
        self.allow_raster_opt = set;
        self
    }

    /// If true: rasterized ClippedPrimitives are cached and rendered to an intermediate tiled canvas. That canvas is
    /// then rendered over the frame buffer. If false ClippedPrimitives are rendered directly to the frame buffer.
    /// Rendering without caching is much slower and primarily intended for testing.
    pub fn with_caching(mut self, set: bool) -> Self {
        self.cacheing_enabled = set;
        self
    }

    /// Renders the given paint jobs to buffer_ref. Alternatively, when using caching
    /// EguiSoftwareRender::render_to_canvas() and subsequently EguiSoftwareRender::blit_canvas_to_buffer() can be run
    /// separately so that the primary rendering in render_to_canvas() can happen without a lock on the frame buffer.
    ///
    ///
    /// # Arguments
    /// * `paint_jobs` - List of `egui::ClippedPrimitive` from egui to be rendered.
    /// * `textures_delta` - The change in egui textures since last frame
    /// * `pixels_per_point` - The number of physical pixels for each logical point.
    pub fn render(
        &mut self,
        buffer_ref: &mut BufferMutRef,
        paint_jobs: &[egui::ClippedPrimitive],
        textures_delta: &egui::TexturesDelta,
        pixels_per_point: f32,
    ) {
        if self.cacheing_enabled {
            self.render_to_canvas(buffer_ref.width, buffer_ref.height, paint_jobs, textures_delta, pixels_per_point);
            self.blit_canvas_to_buffer(buffer_ref);
        } else {
            self.render_direct(buffer_ref, paint_jobs, textures_delta, pixels_per_point);
        }
    }

    /// Renders the given paint jobs to an intermediate canvas.
    ///
    /// # Arguments
    /// * `width` - The width of the output in pixels. Must match final output buffer dimensions.
    /// * `height` - The height of the output in pixels. Must match final output buffer dimensions.
    /// * `paint_jobs` - List of `egui::ClippedPrimitive` from egui to be rendered.
    /// * `textures_delta` - The change in egui textures since last frame
    /// * `pixels_per_point` - The number of physical pixels for each logical point.
    pub fn render_to_canvas(
        &mut self,
        width: usize,
        height: usize,
        paint_jobs: &[egui::ClippedPrimitive],
        textures_delta: &egui::TexturesDelta,
        pixels_per_point: f32,
    ) {
        // TODO: need to deal with user textures. Either make the fields of EguiUserTextures pub or need to come up with a replacement.

        #[cfg(feature = "raster_stats")]
        self.stats.clear();

        assert!(width > 0);
        assert!(height > 0);
        assert!(pixels_per_point > 0.0);

        self.redraw_everything_this_frame = self.canvas.resize(width, height);

        if self.redraw_everything_this_frame {
            self.canvas.clear();
            self.cached_primitives.clear();
        }

        self.target_size = vec2(width as f32, height as f32);
        self.tiles_dim = [width.div_ceil(TILE_SIZE), height.div_ceil(TILE_SIZE)];

        self.set_textures(textures_delta);

        self.render_prims_to_cache(paint_jobs, pixels_per_point);

        self.update_dirty_tiles();
        self.clear_unused_cached_prims();

        if self.dirty_tiles.iter().any(|mask| mask & Self::DIRTY_TILE_MASK != 0) {
            self.update_canvas_from_cached();
        }

        self.free_textures(textures_delta);
    }

    /// Draw canvas alpha over given buffer.
    /// Only run after EguiSoftwareRender::render_to_canvas(), or use EguiSoftwareRender::render() to run both.
    /// Only writes tile regions that contain pixels that are not fully transparent.
    pub fn blit_canvas_to_buffer(&mut self, buffer: &mut BufferMutRef) {
        #[cfg(feature = "raster_stats")]
        let start = std::time::Instant::now();

        // Simple tile-less version
        // buffer.data.iter_mut().zip(self.canvas.iter()).for_each(|(pixel, src)| {
        //     *pixel = egui_blend_u8(*src, *pixel);
        // });

        if self.canvas.data.is_empty() {
            #[cfg(feature = "log")]
            log::error!(
                "Canvas not initialized, call EguiSoftwareRender::blit_canvas_to_buffer() only after EguiSoftwareRender::render_to_canvas()"
            );
            return;
        }

        let width = self.canvas.width;
        let height = self.canvas.height;
        assert_eq!(self.canvas.data.len(), width * height);
        assert_eq!(buffer.data.len(), width * height);

        for_tile_rows(buffer, &self.dirty_tiles, Self::OCCUPIED_TILE_MASK, |tile_y, masks, row| {
            for (tile_x, &mask) in masks.iter().enumerate() {
                if mask & Self::OCCUPIED_TILE_MASK != 0 {
                    let x = tile_x * TILE_SIZE;
                    let end = (x + TILE_SIZE).min(width);
                    dispatch_simd_impl!(self.simd_impl, |simd_impl| {
                        for y in 0..row.height {
                            let src = self.canvas.get_span(x, end, y + tile_y * TILE_SIZE);
                            simd_impl.egui_blend_u8_slice(src, row.get_mut_span(x, end, y));
                        }
                    });
                }
            }
        });

        #[cfg(feature = "raster_stats")]
        {
            self.stats.blit_canvas_to_buffer = start.elapsed().as_secs_f32();
        }
    }

    /// Trebuchet: primitives are cached (see [`Self::with_caching`]), so the tiles that changed are known.
    pub fn is_caching(&self) -> bool {
        self.cacheing_enabled
    }

    /// Trebuchet: the last [`Self::render_to_canvas`] drew everything anew (the first frame, another size).
    pub fn redrew_everything(&self) -> bool {
        self.redraw_everything_this_frame
    }

    /// Trebuchet: brings a buffer that still holds the frame before up to date, writing only the tiles that the
    /// last [`Self::render_to_canvas`] changed. Returns the areas written as `[x, y, width, height]` in pixels
    /// (tiles side by side and the same columns in rows below each other are one area); empty when the picture is
    /// the same as before.
    ///
    /// The buffer must hold what [`Self::blit_canvas_to_buffer`] or this function left in it for the frame before
    /// (the canvas over black), at the same size. After [`Self::redrew_everything`] use
    /// [`Self::blit_canvas_to_buffer`] on a cleared buffer instead.
    pub fn blit_changes_to_buffer(&mut self, buffer: &mut BufferMutRef) -> Vec<[usize; 4]> {
        let width = self.canvas.width;
        let height = self.canvas.height;
        let mut changed: Vec<[usize; 4]> = Vec::new();
        if self.canvas.data.is_empty() {
            return changed;
        }
        assert_eq!(self.canvas.data.len(), width * height);
        assert_eq!(buffer.data.len(), width * height);
        let [tiles_x, tiles_y] = self.tiles_dim;
        // The areas that end at the row of tiles above (their places in `changed`): only they can grow downwards.
        let mut above: Vec<usize> = Vec::new();
        let mut ending: Vec<usize> = Vec::new();
        for tile_y in 0..tiles_y {
            let y_start = tile_y * TILE_SIZE;
            let y_end = (y_start + TILE_SIZE).min(height);
            // The tiles of the run of changed tiles being walked: first and one past the last.
            let mut run: Option<(usize, usize)> = None;
            for tile_x in 0..=tiles_x {
                let mask = if tile_x < tiles_x { self.dirty_tiles[tile_x + tile_y * tiles_x] } else { 0 };
                if mask & Self::DIRTY_TILE_MASK != 0 {
                    run = Some((run.map_or(tile_x, |(first, _)| first), tile_x + 1));
                } else if let Some((first, end)) = run.take() {
                    let x = first * TILE_SIZE;
                    let w = (end * TILE_SIZE).min(width) - x;
                    // Blending over zero is a copy, including additive colors and newly empty tiles.
                    for y in y_start..y_end {
                        buffer.get_mut_span(x, x + w, y).copy_from_slice(self.canvas.get_span(x, x + w, y));
                    }
                    match above.iter().copied().find(|&at| changed[at][0] == x && changed[at][2] == w) {
                        Some(at) => {
                            changed[at][3] += y_end - y_start;
                            ending.push(at);
                        }
                        None => {
                            ending.push(changed.len());
                            changed.push([x, y_start, w, y_end - y_start]);
                        }
                    }
                }
            }
            core::mem::swap(&mut above, &mut ending);
            ending.clear();
        }
        changed
    }

    #[cfg(feature = "winit")]
    fn render_window(
        &mut self,
        buffer: &mut BufferMutRef,
        paint_jobs: &[egui::ClippedPrimitive],
        textures: &egui::TexturesDelta,
        scale: f32,
        whole: bool,
    ) -> Option<Vec<[usize; 4]>> {
        if !self.is_caching() {
            buffer.data.fill([0; 4]);
            self.render_direct(buffer, paint_jobs, textures, scale);
            return None;
        }
        self.render_to_canvas(buffer.width, buffer.height, paint_jobs, textures, scale);
        if whole || self.redrew_everything() {
            // The window has no underlying image. Even unchanged regions must replace stale pixels.
            buffer.data.copy_from_slice(&self.canvas.data);
            None
        } else {
            Some(self.blit_changes_to_buffer(buffer))
        }
    }

    /// Render directly into buffer without cache. This is much slower and mainly intended for testing.
    fn render_direct(
        &mut self,
        direct_draw_buffer: &mut BufferMutRef,
        paint_jobs: &[egui::ClippedPrimitive],
        textures_delta: &egui::TexturesDelta,
        pixels_per_point: f32,
    ) {
        #[cfg(feature = "raster_stats")]
        self.stats.clear();

        self.set_textures(textures_delta);

        self.target_size = vec2(direct_draw_buffer.width as f32, direct_draw_buffer.height as f32);

        #[cfg(feature = "raster_stats")]
        let start = std::time::Instant::now();

        for egui::ClippedPrimitive { clip_rect, primitive } in paint_jobs.iter() {
            let input_mesh = match primitive {
                egui::epaint::Primitive::Mesh(input_mesh) => input_mesh,
                egui::epaint::Primitive::Callback(_) => {
                    #[cfg(feature = "log")]
                    log::error!("egui::epaint::Primitive::Callback(PaintCallback) not supported");
                    continue;
                }
                // Trebuchet: `Shape::Clear` (egui 0.38) punches transparent holes for native content; the window
                // buffer is opaque and Trebuchet draws no such shape.
                egui::epaint::Primitive::Clear(_) => continue,
            };

            if input_mesh.vertices.is_empty() || input_mesh.indices.is_empty() {
                continue;
            }

            let clip_rect = egui::Rect { min: clip_rect.min * pixels_per_point, max: clip_rect.max * pixels_per_point };

            let mut mesh_min = egui::Vec2::splat(f32::MAX);
            let mut mesh_max = egui::Vec2::splat(-f32::MAX);

            let px_mesh = Self::prepare_px_mesh(
                self.output_field_order,
                pixels_per_point,
                input_mesh,
                &mut mesh_min,
                &mut mesh_max,
            );

            let mesh_size = mesh_max - mesh_min;
            if mesh_size.x > 8192.0 || mesh_size.y > 8192.0 {
                // TODO it occasionally tries to make giant buffers in the first couple frames initially for some reason.
                continue;
            }

            let render_in_low_precision = mesh_size.x > 4096.0 || mesh_size.y > 4096.0;
            if render_in_low_precision {
                draw_egui_mesh::<2>(
                    self.simd_impl,
                    &self.textures,
                    direct_draw_buffer,
                    &clip_rect,
                    &px_mesh,
                    Vec2::ZERO,
                    self.allow_raster_opt,
                    self.convert_tris_to_rects,
                    #[cfg(all(feature = "raster_stats", not(feature = "rayon")))]
                    &mut self.stats,
                );
            } else {
                draw_egui_mesh::<8>(
                    self.simd_impl,
                    &self.textures,
                    direct_draw_buffer,
                    &clip_rect,
                    &px_mesh,
                    Vec2::ZERO,
                    self.allow_raster_opt,
                    self.convert_tris_to_rects,
                    #[cfg(all(feature = "raster_stats", not(feature = "rayon")))]
                    &mut self.stats,
                );
            }
        }

        #[cfg(feature = "raster_stats")]
        {
            self.stats.render_direct = start.elapsed().as_secs_f32();
        }
        self.free_textures(textures_delta);
    }

    fn prepare_px_mesh(
        output_field_order: ColorFieldOrder,
        pixels_per_point: f32,
        mesh: &egui::Mesh,
        mesh_min: &mut Vec2,
        mesh_max: &mut Vec2,
    ) -> Mesh {
        let mut px_mesh = mesh.clone();

        for v in px_mesh.vertices.iter_mut() {
            v.pos *= pixels_per_point;

            match output_field_order {
                ColorFieldOrder::Rgba => (), // egui uses rgba
                ColorFieldOrder::Bgra => {
                    let d = swizzle_rgba_bgra(v.color.to_array());
                    v.color = Color32::from_rgba_premultiplied(d[0], d[1], d[2], d[3]);
                }
            }

            *mesh_min = mesh_min.min(v.pos.to_vec2());
            *mesh_max = mesh_max.max(v.pos.to_vec2());
        }

        // Make all the tris face forward (ccw) to simplify rasterization.
        // TODO perf: could store the area so it's not recomputed later.
        for i in (0..px_mesh.indices.len()).step_by(3) {
            let i0 = px_mesh.indices[i] as usize;
            let i1 = px_mesh.indices[i + 1] as usize;
            let i2 = px_mesh.indices[i + 2] as usize;
            let v0 = px_mesh.vertices[i0];
            let v1 = px_mesh.vertices[i1];
            let v2 = px_mesh.vertices[i2];
            let area = egui_orient2df(&v0.pos, &v1.pos, &v2.pos);
            if area < 0.0 {
                px_mesh.indices.swap(i + 1, i + 2);
            }
        }
        px_mesh
    }

    fn render_prims_to_cache(&mut self, paint_jobs: &[egui::ClippedPrimitive], pixels_per_point: f32) {
        #[cfg(feature = "raster_stats")]
        let start = std::time::Instant::now();

        // As before, identical jobs share one entry at the last draw position.
        let mut pending = HashMap::with_capacity_and_hasher(paint_jobs.len(), Default::default());
        for (z, job) in paint_jobs.iter().enumerate() {
            if let Some(key) = MeshKey::from_job(job) {
                pending.insert(key, z);
            }
        }
        for prim in &mut self.cached_primitives {
            prim.seen_this_frame = false;
            if prim.valid && prim.scale == pixels_per_point {
                let key = MeshKey { mesh: &prim.mesh, clip_rect: prim.clip_rect };
                if let Some(z) = pending.remove(&key) {
                    prim.seen_this_frame = true;
                    prim.dirty = prim.z_order != z;
                    prim.z_order = z;
                }
            }
        }

        let render_job = |(key, prim_idx): (MeshKey<'_>, usize)| {
            let MeshKey { mesh: input_mesh, clip_rect } = key;
            let clip_rect = egui::Rect { min: clip_rect.min * pixels_per_point, max: clip_rect.max * pixels_per_point };

            let mut mesh_min = egui::Vec2::splat(f32::MAX);
            let mut mesh_max = egui::Vec2::splat(-f32::MAX);

            let px_mesh = Self::prepare_px_mesh(
                self.output_field_order,
                pixels_per_point,
                input_mesh,
                &mut mesh_min,
                &mut mesh_max,
            );

            let cropped_min = mesh_min.max(clip_rect.min.to_vec2());
            let cropped_max = mesh_max.min(clip_rect.max.to_vec2());
            let clip_rect =
                egui::Rect { min: Pos2::ZERO, max: (cropped_max - cropped_min).to_pos2() + egui::Vec2::splat(0.5) };

            let min_x = cropped_min.x as usize;
            let min_y = cropped_min.y as usize;
            let width = (cropped_max.x.ceil() as usize).saturating_sub(min_x);
            let height = (cropped_max.y.ceil() as usize).saturating_sub(min_y);

            if width > 8192 || height > 8192 {
                // TODO it occasionally tries to make giant buffers in the first couple frames initially for some reason.
                return None;
            }

            if width == 0 || height == 0 {
                return None;
            }

            let render_in_low_precision = width > 4096 || height > 4096;

            let mut prim = CachedPrimitive::new(min_x, min_y, width, height, prim_idx);
            let mut buffer_ref = BufferMutRef {
                data: &mut prim.buffer,
                width,
                height,
                width_extent: width - 1,
                height_extent: height - 1,
            };

            let offset = -vec2(cropped_min.x.floor(), cropped_min.y.floor());

            if render_in_low_precision {
                // Seems to not be an issue in direct draw? Seems like a bug.
                draw_egui_mesh::<2>(
                    self.simd_impl,
                    &self.textures,
                    &mut buffer_ref,
                    &clip_rect,
                    &px_mesh,
                    offset,
                    self.allow_raster_opt,
                    self.convert_tris_to_rects,
                    #[cfg(all(feature = "raster_stats", not(feature = "rayon")))]
                    &mut self.stats,
                );
            } else {
                draw_egui_mesh::<8>(
                    self.simd_impl,
                    &self.textures,
                    &mut buffer_ref,
                    &clip_rect,
                    &px_mesh,
                    offset,
                    self.allow_raster_opt,
                    self.convert_tris_to_rects,
                    #[cfg(all(feature = "raster_stats", not(feature = "rayon")))]
                    &mut self.stats,
                );
            }
            prim.update_occupied_tiles(self.tiles_dim[0], self.tiles_dim[1]);

            prim.mesh = input_mesh.clone();
            prim.clip_rect = key.clip_rect;
            prim.scale = pixels_per_point;
            Some(prim)
        };

        #[cfg(feature = "rayon")]
        let updates = {
            use rayon::prelude::*;
            let jobs = pending.into_iter().collect::<Vec<_>>();
            if parallel_jobs(&jobs, pixels_per_point) {
                jobs.into_par_iter().filter_map(render_job).collect::<Vec<_>>()
            } else {
                jobs.into_iter().filter_map(render_job).collect()
            }
        };
        #[cfg(not(feature = "rayon"))]
        let updates = pending.into_iter().filter_map(render_job).collect::<Vec<_>>();
        self.cached_primitives.extend(updates);

        #[cfg(feature = "raster_stats")]
        {
            self.stats.render_prims_to_cache = start.elapsed().as_secs_f32();
        }
    }

    fn update_canvas_from_cached(&mut self) {
        // Building tile lists pays off only for large redraws with many objects.
        const MIN_DIRTY_TILES: usize = 256;
        let indexed = self.cached_primitives.len() >= 512
            && self.dirty_tiles.iter().filter(|&&m| m & Self::DIRTY_TILE_MASK != 0).nth(MIN_DIRTY_TILES - 1).is_some();
        self.compose_tiles(indexed);
    }

    fn compose_tiles(&mut self, indexed: bool) {
        let simd_impl = self.simd_impl;
        #[cfg(feature = "raster_stats")]
        let start = std::time::Instant::now();

        let mut sorted_prim_cache = self.cached_primitives.iter().collect::<Vec<_>>();
        sorted_prim_cache.sort_unstable_by_key(|prim| prim.z_order);
        let columns = self.tiles_dim[0];
        let mut by_tile = Vec::new();
        if indexed {
            by_tile.resize_with(self.dirty_tiles.len(), Vec::new);
            for &prim in &sorted_prim_cache {
                for &[x, y] in &prim.occupied_tiles {
                    let tile = x as usize + y as usize * columns;
                    if self.dirty_tiles[tile] & Self::DIRTY_TILE_MASK != 0 {
                        by_tile[tile].push(prim);
                    }
                }
            }
        }

        let full_height = self.canvas.height;
        let mut canvas = BufferMutRef::new(&mut self.canvas.data, self.canvas.width, full_height);
        for_tile_rows(&mut canvas, &self.dirty_tiles, Self::DIRTY_TILE_MASK, |tile_y, masks, row| {
            for (tile_x, &mask) in masks.iter().enumerate() {
                if mask & Self::DIRTY_TILE_MASK != 0 {
                    let prims = if indexed { &by_tile[tile_x + tile_y * columns] } else { &sorted_prim_cache };
                    update_canvas_tile(simd_impl, prims, row, tile_x, tile_y, indexed);
                }
            }
        });
        #[cfg(feature = "raster_stats")]
        {
            self.stats.update_canvas_from_cached = start.elapsed().as_secs_f32();
        }
    }

    fn clear_unused_cached_prims(&mut self) {
        self.cached_primitives.retain(|prim| prim.seen_this_frame);
    }

    const DIRTY_TILE_MASK: u8 = 0b00000001;
    const OCCUPIED_TILE_MASK: u8 = 0b00000010;
    fn update_dirty_tiles(&mut self) {
        #[cfg(feature = "raster_stats")]
        let start = std::time::Instant::now();
        self.dirty_tiles.resize(self.tiles_dim[0] * self.tiles_dim[1], 0);
        self.dirty_tiles.fill(0);
        for prim in &self.cached_primitives {
            for tile in &prim.occupied_tiles {
                let mask = &mut self.dirty_tiles[tile[0] as usize + tile[1] as usize * self.tiles_dim[0]];
                if !prim.seen_this_frame || prim.dirty {
                    *mask |= Self::DIRTY_TILE_MASK;
                }
                if prim.seen_this_frame {
                    *mask |= Self::OCCUPIED_TILE_MASK;
                }
            }
        }
        #[cfg(feature = "raster_stats")]
        {
            self.stats.update_dirty_tiles = start.elapsed().as_secs_f32();
        }
    }

    fn invalidate_meshes(&mut self, affected: impl Fn(&egui::TextureId) -> bool) {
        // Keep the old coverage until its tiles have been marked dirty.
        for prim in &mut self.cached_primitives {
            if affected(&prim.mesh.texture_id) {
                prim.valid = false;
            }
        }
    }

    fn set_textures(&mut self, textures_delta: &egui::TexturesDelta) {
        #[cfg(feature = "raster_stats")]
        let start = std::time::Instant::now();
        if !textures_delta.set.is_empty() {
            self.invalidate_meshes(|id| textures_delta.set.contains_key(id));
        }
        // egui 0.36: a texture can get several updates in one frame, applied in order.
        for (id, delta) in
            textures_delta.set.iter().flat_map(|(id, deltas)| deltas.iter().map(move |delta| (id, delta)))
        {
            if delta.options.magnification != delta.options.minification {
                // Would need helper lanes to impl?
                #[cfg(feature = "log")]
                log::warn!("TextureOptions magnification and minification not matching is unsupported.");
            }
            let pixels = match &delta.image {
                egui::ImageData::Color(image) => {
                    assert_eq!(image.width() * image.height(), image.pixels().len());
                    Cow::Borrowed(image.pixels())
                }
            };
            let size = delta.image.resolution();
            if let Some(pos) = delta.pos {
                if let Some(texture) = self.textures.get_mut(id) {
                    for y in 0..size[1] {
                        for x in 0..size[0] {
                            let src_pos = x + y * size[0];
                            let dest_pos = (x + pos[0]) + (y + pos[1]) * texture.width;
                            texture.data[dest_pos] = match self.output_field_order {
                                ColorFieldOrder::Rgba => pixels[src_pos].to_array(),
                                ColorFieldOrder::Bgra => swizzle_rgba_bgra(pixels[src_pos].to_array()),
                            };
                        }
                    }
                    texture.uv_zero_val = texture.data[0];
                }
            } else {
                let new_texture = EguiTexture::new(self.output_field_order, delta.options, size, &pixels);

                self.textures.insert(*id, new_texture);
            }
        }
        #[cfg(feature = "raster_stats")]
        {
            self.stats.set_textures = start.elapsed().as_secs_f32();
        }
    }

    fn free_textures(&mut self, textures_delta: &egui::TexturesDelta) {
        if !textures_delta.free.is_empty() {
            self.invalidate_meshes(|id| textures_delta.free.contains(id));
        }
        for free in &textures_delta.free {
            self.textures.remove(free);
        }
    }
}

fn update_canvas_tile(
    simd_impl: AvailableImpl,
    sorted_prim_cache: &[&CachedPrimitive],
    canvas: &mut BufferMutRef,
    tile_x: usize,
    tile_y: usize,
    indexed: bool,
) {
    let tile_x_start = tile_x * TILE_SIZE;
    let tile_y_start = tile_y * TILE_SIZE;
    let canvas_row_offset = tile_y_start;
    let tile_x_end = (tile_x_start + TILE_SIZE).min(canvas.width);
    let tile_y_end = tile_y_start + canvas.height;

    // clear tile
    for y in 0..canvas.height {
        let row_start = y * canvas.width;
        let start = row_start + tile_x_start;
        let end = row_start + tile_x_end;
        canvas.data[start..end].fill([0; 4]);
    }

    let tile_n = [tile_x as u16, tile_y as u16];
    // redraw cached prims on tile
    for prim in sorted_prim_cache {
        if !indexed && !prim.occupied_tiles.contains(&tile_n) {
            continue;
        }

        let mut min_x = prim.min_x;
        let mut min_y = prim.min_y;
        let mut max_x = min_x + prim.width;
        let mut max_y = min_y + prim.height;

        min_x = min_x.max(tile_x_start).min(canvas.width);
        min_y = min_y.max(tile_y_start).min(canvas.height + canvas_row_offset);
        max_x = max_x.min(tile_x_end).min(canvas.width);
        max_y = max_y.min(tile_y_end).min(canvas.height + canvas_row_offset);

        let prim_buf = prim.get_buffer_ref();

        if max_x <= min_x || max_y <= min_y {
            continue;
        }
        let prim_x_min = (min_x - prim.min_x).min(prim_buf.width);
        let prim_x_max = (max_x - prim.min_x).min(prim_buf.width);

        let get_ranges = |y: usize| -> (Range<usize>, Range<usize>) {
            let canvas_row_start = (y - canvas_row_offset).min(canvas.height) * canvas.width;
            let canvas_start = canvas_row_start + min_x;
            let canvas_end = canvas_row_start + max_x;

            let prim_y = (y - prim.min_y).min(prim_buf.height);
            let prim_row_start = prim_y * prim_buf.width;
            let prim_start = prim_row_start + prim_x_min;
            let prim_end = prim_row_start + prim_x_max;

            (canvas_start..canvas_end, prim_start..prim_end)
        };

        dispatch_simd_impl!(simd_impl, |simd_impl| {
            for y in min_y..max_y {
                let (canvas_slice, prim_slice) = get_ranges(y);
                let src_row = &prim_buf.data[prim_slice];
                let dst_row = &mut canvas.data[canvas_slice];
                simd_impl.egui_blend_u8_slice(src_row, dst_row);
            }
        });
    }
}

#[derive(Default)]
struct Canvas {
    data: Vec<[u8; 4]>,
    width: usize,
    height: usize,
    width_extent: usize,
    height_extent: usize,
}

impl Canvas {
    fn clear(&mut self) {
        self.data.iter_mut().for_each(|p| *p = [0; 4]);
    }

    /// returns true if wasn't already the given size
    fn resize(&mut self, width: usize, height: usize) -> bool {
        if width != self.width || height != self.height {
            self.data.resize(width * height, [0; 4]);
            self.width = width;
            self.height = height;
            self.width_extent = width - 1;
            self.height_extent = height - 1;
            true
        } else {
            false
        }
    }

    #[inline(always)]
    pub fn get_range(&self, start: usize, end: usize, y: usize) -> Range<usize> {
        let row_start = y * self.width;
        let start = row_start + start;
        let end = row_start + end;
        start..end
    }

    #[inline(always)]
    pub fn get_span(&self, start: usize, end: usize, y: usize) -> &[[u8; 4]] {
        let range = self.get_range(start, end, y);
        &self.data[range]
    }
}

/// A region of cached rendered image data that corresponds to a ClippedPrimitive.
pub struct CachedPrimitive {
    mesh: Mesh,
    clip_rect: egui::Rect,
    scale: f32,
    valid: bool,
    buffer: Vec<[u8; 4]>,
    min_x: usize,
    min_y: usize,
    width: usize,
    height: usize,
    z_order: usize,
    seen_this_frame: bool,
    dirty: bool,
    occupied_tiles: Vec<[u16; 2]>,
}

impl CachedPrimitive {
    fn get_buffer_ref(&self) -> BufferRef<'_> {
        BufferRef {
            data: &self.buffer,
            width: self.width,
            height: self.height,
            width_extent: self.width - 1,
            height_extent: self.height - 1,
        }
    }

    fn new(min_x: usize, min_y: usize, width: usize, height: usize, z_order: usize) -> Self {
        CachedPrimitive {
            mesh: Mesh::default(),
            clip_rect: egui::Rect::ZERO,
            scale: 1.0,
            valid: true,
            buffer: vec![[0; 4]; width * height],
            min_x,
            min_y,
            width,
            height,
            z_order,
            seen_this_frame: true,
            dirty: true,
            occupied_tiles: Vec::with_capacity(64),
        }
    }

    fn update_occupied_tiles(&mut self, tiles_wide: usize, tiles_tall: usize) {
        // Additive colors can have zero alpha.
        self.occupied_tiles.clear();
        let max_x = self.min_x + self.width;
        let max_y = self.min_y + self.height;
        let first_tile_x = (self.min_x / TILE_SIZE).min(tiles_wide);
        let first_tile_y = (self.min_y / TILE_SIZE).min(tiles_tall);
        let last_tile_x = max_x.div_ceil(TILE_SIZE).min(tiles_wide);
        let last_tile_y = max_y.div_ceil(TILE_SIZE).min(tiles_tall);

        for tile_y in first_tile_y..last_tile_y {
            let px_start_y = (tile_y * TILE_SIZE).saturating_sub(self.min_y);
            let px_end_y = ((tile_y + 1) * TILE_SIZE).min(max_y) - self.min_y;
            for tile_x in first_tile_x..last_tile_x {
                let px_start_x = (tile_x * TILE_SIZE).saturating_sub(self.min_x);
                let px_end_x = ((tile_x + 1) * TILE_SIZE).min(max_x) - self.min_x;

                'px_outer: for y in px_start_y..px_end_y {
                    for x in px_start_x..px_end_x {
                        // Purposefully panicing when out of bounds. If it's out of bounds then the math is wrong and
                        // the tile is not being calculated correctly.
                        if u32::from_le_bytes(self.buffer[x + y * self.width]) > 0 {
                            self.occupied_tiles.push([tile_x as u16, tile_y as u16]);
                            break 'px_outer;
                        }
                    }
                }
            }
        }
    }
}

/// A mutable reference to a slice of image buffer data and corresponding image extents.
#[derive(Debug)]
pub struct BufferMutRef<'a> {
    pub data: &'a mut [[u8; 4]],
    pub width: usize,
    pub height: usize,
    pub width_extent: usize,
    pub height_extent: usize,
}

impl<'a> BufferMutRef<'a> {
    pub fn new(data: &'a mut [[u8; 4]], width: usize, height: usize) -> Self {
        assert!(width > 0);
        assert!(height > 0);
        BufferMutRef { data, width, height, width_extent: width - 1, height_extent: height - 1 }
    }

    #[inline(always)]
    pub fn get_range(&self, start: usize, end: usize, y: usize) -> Range<usize> {
        let row_start = y * self.width;
        let start = row_start + start;
        let end = row_start + end;
        start..end
    }

    #[inline(always)]
    pub fn get_mut_span(&mut self, start: usize, end: usize, y: usize) -> &mut [[u8; 4]] {
        let range = self.get_range(start, end, y);
        &mut self.data[range]
    }

    #[inline(always)]
    pub fn get_mut_clamped(&mut self, x: usize, y: usize) -> &mut [u8; 4] {
        let x = x.min(self.width_extent);
        let y = y.min(self.height_extent);
        &mut self.data[x + y * self.width]
    }

    #[inline(always)]
    pub fn get_mut(&mut self, x: usize, y: usize) -> &mut [u8; 4] {
        &mut self.data[x + y * self.width]
    }
}

/// A reference to a slice of image buffer data and corresponding image extents.
#[derive(Debug)]
pub struct BufferRef<'a> {
    pub data: &'a [[u8; 4]],
    pub width: usize,
    pub height: usize,
    pub width_extent: usize,
    pub height_extent: usize,
}

impl<'a> BufferRef<'a> {
    #[inline(always)]
    pub fn get_ref_clamped(&self, x: usize, y: usize) -> &[u8; 4] {
        let x = x.min(self.width_extent);
        let y = y.min(self.height_extent);
        &self.data[x + y * self.width]
    }

    #[inline(always)]
    pub fn get_ref(&self, x: usize, y: usize) -> &[u8; 4] {
        &self.data[x + y * self.width]
    }
}

/// Trebuchet: drawing only what changed gives the same picture as drawing everything.
#[cfg(test)]
mod trebuchet_tests {
    use super::*;
    use egui::epaint::{ClippedPrimitive, Mesh, Primitive};
    use egui::{Color32, Rect, pos2};

    const WIDTH: usize = 400;
    const HEIGHT: usize = 300;

    #[test]
    fn tile_index_matches_scanning_overlapping_meshes_in_draw_order() {
        let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        let mut jobs = vec![];
        for i in 0..256 {
            let x = (i % 16 * TILE_SIZE + 20) as f32;
            let y = (i / 16 * TILE_SIZE + 30) as f32;
            for color in [Color32::from_black_alpha(170), Color32::from_white_alpha(120)] {
                let mut job = filled(x, y, 24., 24., color);
                job.clip_rect = Rect::EVERYTHING;
                jobs.push(job);
            }
        }
        let mut texture = white_texture();
        renderer.render_to_canvas(1021, 1019, &jobs, &texture, 1.);
        texture.clear();
        assert_eq!(renderer.cached_primitives.len(), 512);
        assert!(renderer.dirty_tiles.iter().all(|m| m & EguiSoftwareRender::DIRTY_TILE_MASK != 0));
        let indexed = renderer.canvas.data.clone();
        renderer.canvas.data.fill([99; 4]);
        renderer.compose_tiles(false);
        assert_eq!(renderer.canvas.data, indexed);

        jobs.reverse();
        renderer.render_to_canvas(1021, 1019, &jobs, &texture, 1.);
        assert_ne!(renderer.canvas.data, indexed);
        let reordered = renderer.canvas.data.clone();
        renderer.compose_tiles(false);
        assert_eq!(renderer.canvas.data, reordered);
    }

    #[test]
    #[cfg(feature = "rayon")]
    fn serial_and_parallel_rows_and_meshes_match() {
        let small = filled(60., 60., 12., 12., Color32::GREEN);
        let large = filled(2., 4., 390., 285., Color32::from_rgba_unmultiplied(220, 40, 80, 120));
        let draw = |threads| {
            rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                let a = MeshKey::from_job(&small).unwrap();
                let b = MeshKey::from_job(&large).unwrap();
                assert!(!parallel_jobs(&[(a, 0), (a, 1)], 1.));
                assert_eq!(parallel_jobs(&[(a, 0), (b, 1)], 1.), threads > 1);
                let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
                let mut textures = white_texture();
                let mut jobs = vec![small.clone(), large.clone()];
                for i in 0..10 {
                    jobs.push(filled(i as f32 * 36., 10., 32., 287., Color32::from_white_alpha(55)));
                }
                renderer.render_to_canvas(WIDTH, HEIGHT, &jobs, &textures, 1.);
                textures.clear();
                let mut pixels = vec![[9, 24, 55, 85]; WIDTH * HEIGHT];
                renderer.blit_canvas_to_buffer(&mut BufferMutRef::new(&mut pixels, WIDTH, HEIGHT));
                pixels
            })
        };
        assert_eq!(draw(1), draw(2));
    }

    #[test]
    fn transparent_edges_do_not_borrow_pixels_from_adjacent_tiles() {
        let mut prim = CachedPrimitive::new(60, 60, 70, 70, 0);
        for (x, y) in [(63, 63), (64, 63), (63, 64), (64, 64), (128, 129)] {
            prim.buffer.fill([0; 4]);
            prim.buffer[(y - 60) * prim.width + x - 60] = [1, 0, 0, 0];
            prim.update_occupied_tiles(3, 3);
            assert_eq!(prim.occupied_tiles, [[(x / 64) as u16, (y / 64) as u16]], "pixel ({x}, {y})");
        }
    }

    fn filled(x: f32, y: f32, w: f32, h: f32, color: Color32) -> ClippedPrimitive {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(Rect::from_min_size(pos2(x, y), vec2(w, h)), color);
        ClippedPrimitive {
            clip_rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(WIDTH as f32, HEIGHT as f32)),
            primitive: Primitive::Mesh(mesh),
        }
    }

    /// The font texture of egui (solid colours take its white pixel).
    fn white_texture() -> egui::TexturesDelta {
        let mut delta = egui::TexturesDelta::default();
        let image = egui::ColorImage::filled([8, 8], Color32::WHITE);
        delta
            .set
            .entry(egui::TextureId::default())
            .or_default()
            .push(egui::epaint::ImageDelta::full(image, egui::TextureOptions::LINEAR));
        delta
    }

    /// The whole picture of the last frame of `renderer`, drawn into a cleared buffer.
    fn whole(renderer: &mut EguiSoftwareRender) -> Vec<[u8; 4]> {
        let mut pixels = vec![[0; 4]; WIDTH * HEIGHT];
        renderer.blit_canvas_to_buffer(&mut BufferMutRef::new(&mut pixels, WIDTH, HEIGHT));
        pixels
    }

    #[test]
    #[cfg(feature = "winit")]
    fn window_copy_matches_clear_and_blend() {
        let translucent = filled(60., 55., 110., 78., Color32::from_rgba_unmultiplied(25, 136, 204, 97));
        let additive = filled(77., 61., 95., 100., Color32::from_rgba_premultiplied(55, 9, 44, 0));
        let both = [translucent.clone(), additive];
        let one = [translucent];
        for &simd in color::available_instrs() {
            for caching in [true, false] {
                let mut new = EguiSoftwareRender::new(ColorFieldOrder::Bgra).with_caching(caching);
                let mut old = EguiSoftwareRender::new(ColorFieldOrder::Bgra).with_caching(caching);
                new.simd_impl = simd;
                old.simd_impl = simd;
                let mut texture = white_texture();
                let mut window = Vec::new();
                for (width, jobs, force, full) in [
                    (173, &both[..], false, true),
                    (173, &both[..], false, false),
                    (173, &one[..], false, false),
                    (173, &one[..], true, true),
                    (173, &[][..], false, false),
                    (149, &both[..], false, true),
                    (149, &[][..], true, true),
                ] {
                    let height = 143;
                    window.resize(width * height, [77; 4]);
                    if full {
                        window.fill([77; 4]);
                    }
                    let mut reference = vec![[0; 4]; window.len()];
                    old.render(&mut BufferMutRef::new(&mut reference, width, height), jobs, &texture, 1.);
                    let damage = new.render_window(
                        &mut BufferMutRef::new(&mut window, width, height),
                        jobs,
                        &texture,
                        1.,
                        force,
                    );
                    texture.clear();
                    assert_eq!(damage.is_none(), full || !caching);
                    assert_eq!(window, reference, "{simd}, caching={caching}");
                }
            }
        }
    }

    #[test]
    fn mesh_reuse_matches_a_fresh_canvas() {
        let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        let mut jobs = [
            filled(2., 8., 210., 90., Color32::from_rgba_unmultiplied(210, 80, 52, 127)),
            filled(20., 4., 180., 110., Color32::from_white_alpha(150)),
        ];
        let mut texture = white_texture();
        let mut window = vec![[0; 4]; WIDTH * HEIGHT];
        let mut draw = |jobs: &[ClippedPrimitive], scale, delta: &egui::TexturesDelta| {
            renderer.render_to_canvas(WIDTH, HEIGHT, jobs, delta, scale);
            let areas = renderer.blit_changes_to_buffer(&mut BufferMutRef::new(&mut window, WIDTH, HEIGHT));
            let mut reference = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
            let mut white = white_texture();
            reference.render_to_canvas(WIDTH, HEIGHT, jobs, &white, scale);
            white.clear();
            assert_eq!(window, whole(&mut reference));
            areas
        };
        draw(&jobs, 1., &texture);
        texture.clear();
        assert!(draw(&jobs, 1., &texture).is_empty());
        jobs.swap(0, 1);
        assert!(!draw(&jobs, 1., &texture).is_empty());
        jobs[0].clip_rect = Rect::from_min_size(pos2(30., 10.), vec2(48., 70.));
        draw(&jobs, 1., &texture);
        jobs[0].clip_rect = jobs[0].clip_rect.translate(vec2(70., 0.));
        draw(&jobs, 1., &texture);
        draw(&jobs, 1.25, &texture);
        // Same lookup sample, different internal vertex.
        let Primitive::Mesh(mesh) = &mut jobs[1].primitive else { unreachable!() };
        mesh.vertices[1].color = Color32::BLUE;
        assert!(!draw(&jobs, 1.25, &texture).is_empty());
        let Primitive::Mesh(mesh) = &mut jobs[1].primitive else { unreachable!() };
        mesh.indices[1] = mesh.indices[0];
        assert!(!draw(&jobs, 1.25, &texture).is_empty());
        draw(&[jobs[0].clone(), jobs[0].clone()], 1.25, &texture);
        draw(&[], 1.25, &texture);
    }

    #[test]
    fn texture_updates_and_free_invalidate_cached_pixels() {
        let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        let jobs = [filled(2., 2., 24., 24., Color32::WHITE)];
        let id = egui::TextureId::default();
        let mut draw = |mut delta: egui::TexturesDelta| {
            renderer.render_to_canvas(WIDTH, HEIGHT, &jobs, &delta, 1.);
            delta.clear();
            whole(&mut renderer)[10 * WIDTH + 10]
        };
        assert_eq!(draw(white_texture()), [255; 4]);
        let mut patch = egui::TexturesDelta::default();
        for color in [Color32::BLUE, Color32::RED] {
            patch.set.entry(id).or_default().push(egui::epaint::ImageDelta::partial(
                [0, 0],
                egui::ColorImage::filled([1, 1], color),
                egui::TextureOptions::LINEAR,
            ));
        }
        assert_eq!(draw(patch), [0, 0, 255, 255]);
        assert_eq!(draw(white_texture()), [255; 4]);
        let mut free = egui::TexturesDelta::default();
        free.free.insert(id);
        assert_eq!(draw(free), [255; 4]);
        assert_eq!(draw(Default::default()), [0; 4]);
        assert_eq!(draw(white_texture()), [255; 4]);
    }

    #[test]
    fn only_the_changed_tiles_are_written_and_the_picture_is_the_same() {
        let mut renderer = EguiSoftwareRender::new(ColorFieldOrder::Bgra);
        let back = filled(0.0, 0.0, WIDTH as f32, HEIGHT as f32, Color32::from_rgb(20, 20, 24));
        let first = [back.clone(), filled(10.0, 10.0, 40.0, 30.0, Color32::RED)];
        let mut textures = white_texture();
        renderer.render_to_canvas(WIDTH, HEIGHT, &first, &textures, 1.0);
        // Applied (egui checks in debug builds that no update of a texture is dropped).
        textures.clear();
        assert!(renderer.redrew_everything(), "the first frame draws everything");
        // The buffer of the window after the first frame.
        let mut window = whole(&mut renderer);
        assert_eq!(window[15 + 15 * WIDTH], [0, 0, 255, 255], "red, as blue-green-red");

        // The same frame again: nothing is written.
        renderer.render_to_canvas(WIDTH, HEIGHT, &first, &Default::default(), 1.0);
        assert!(!renderer.redrew_everything());
        let before = window.clone();
        assert!(renderer.blit_changes_to_buffer(&mut BufferMutRef::new(&mut window, WIDTH, HEIGHT)).is_empty());
        assert_eq!(window, before);

        // The red box is gone, a half transparent green one came further down: two places changed.
        let second = [back.clone(), filled(300.0, 200.0, 50.0, 90.0, Color32::from_rgba_unmultiplied(0, 255, 0, 128))];
        renderer.render_to_canvas(WIDTH, HEIGHT, &second, &Default::default(), 1.0);
        let areas = renderer.blit_changes_to_buffer(&mut BufferMutRef::new(&mut window, WIDTH, HEIGHT));
        assert_eq!(window, whole(&mut renderer), "the same picture as drawn anew");
        assert_ne!(window, before);
        // The tile of the box that went (64 pixels a tile), and the tiles of the new one as one area down to the
        // bottom of the picture.
        assert_eq!(areas, vec![[0, 0, 64, 64], [256, 192, 128, 108]]);

        // Everything gone: the tiles are cleared, also where nothing is drawn any more.
        renderer.render_to_canvas(WIDTH, HEIGHT, &[], &Default::default(), 1.0);
        let areas = renderer.blit_changes_to_buffer(&mut BufferMutRef::new(&mut window, WIDTH, HEIGHT));
        assert_eq!(areas, vec![[0, 0, WIDTH, HEIGHT]]);
        assert!(window.iter().all(|pixel| *pixel == [0; 4]));
    }
}
