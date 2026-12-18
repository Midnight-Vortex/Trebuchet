use core::hash::{Hash, Hasher};
use egui::{ClippedPrimitive, Mesh, Rect, epaint::Primitive};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct MeshKey<'a> {
    pub mesh: &'a Mesh,
    pub clip_rect: Rect,
}

impl<'a> MeshKey<'a> {
    pub fn from_job(job: &'a ClippedPrimitive) -> Option<Self> {
        match &job.primitive {
            Primitive::Mesh(mesh) if !mesh.vertices.is_empty() && !mesh.indices.is_empty() => {
                Some(Self { mesh, clip_rect: job.clip_rect })
            }
            Primitive::Callback(_) => {
                #[cfg(feature = "log")]
                log::error!("egui::epaint::Primitive::Callback(PaintCallback) not supported");
                None
            }
            _ => None,
        }
    }
}

impl Hash for MeshKey<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Sample only for lookup. Equality checks the entire mesh and clip, including on collisions.
        self.mesh.texture_id.hash(state);
        self.mesh.indices.len().hash(state);
        self.mesh.vertices.len().hash(state);
        for v in [self.mesh.vertices.first(), self.mesh.vertices.last()].into_iter().flatten() {
            // Equal coordinates include both signs of zero.
            (v.pos.x + 0.0).to_bits().hash(state);
            (v.pos.y + 0.0).to_bits().hash(state);
            v.color.hash(state);
        }
    }
}
