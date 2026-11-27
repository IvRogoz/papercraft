use super::*;

#[derive(Debug)]
pub struct AxisScaleUndo {
    vertices: Vec<Vertex>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_and_restore_geometry_without_changing_seams() {
        let file = std::io::Cursor::new(include_bytes!("../../../examples/die.craft"));
        let mut craft = Papercraft::load(file).unwrap();
        let before: Vec<_> = craft
            .model
            .vertices()
            .map(|(_, v)| (v.pos(), v.normal()))
            .collect();
        let seams = craft.edges.clone();
        let transforms: Vec<_> = craft
            .islands()
            .map(|(_, i)| (i.root_face(), i.rotation(), i.location()))
            .collect();
        let undo = craft.scale_axis(0, 2.0).unwrap();
        for ((_, vertex), (pos, _)) in craft.model.vertices().zip(&before) {
            assert_eq!(vertex.pos(), Vector3::new(pos.x * 2.0, pos.y, pos.z));
        }
        assert_eq!(craft.edges, seams);
        assert_eq!(
            craft
                .islands()
                .map(|(_, i)| (i.root_face(), i.rotation(), i.location()))
                .collect::<Vec<_>>(),
            transforms
        );
        craft.restore_axis_scale(undo);
        let restored: Vec<_> = craft
            .model
            .vertices()
            .map(|(_, v)| (v.pos(), v.normal()))
            .collect();
        assert_eq!(restored, before);
        assert!(craft.scale_axis(3, 2.0).is_none());
        assert!(craft.scale_axis(0, 0.0).is_none());
    }
}

impl Papercraft {
    /// Scale geometry along one model axis while preserving topology and island transforms.
    pub fn scale_axis(&mut self, axis: usize, factor: f32) -> Option<AxisScaleUndo> {
        let vertices = self.model.scale_axis_vertices(axis, factor)?;
        self.memo = Memoization::default();
        Some(AxisScaleUndo { vertices })
    }

    pub fn restore_axis_scale(&mut self, undo: AxisScaleUndo) {
        self.model.restore_vertices(undo.vertices);
        self.memo = Memoization::default();
    }
}
