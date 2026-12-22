use super::super::*;
use super::data;
use cgmath::{InnerSpace, Zero};

pub struct StlImporter {
    stl: data::Stl,
}

impl StlImporter {
    pub fn new<R: BufRead>(f: R) -> Result<StlImporter> {
        let stl = data::Stl::new(f)?;

        Ok(StlImporter { stl })
    }
}

impl Importer for StlImporter {
    // STL doesn't have vertex identity, we consider them the same if they are bitwise identical
    type VertexId = [u32; 3];

    fn build_vertices(&self) -> (bool, Vec<Vertex>) {
        // The VertexIndex is {3*nface, +1, +2}
        let rotate = |v: Vector3| Vector3::new(v.x, v.z, -v.y);
        let vxs = self.stl.triangles().iter().flat_map(|tri| {
            let vertices = tri.vertices.map(rotate);
            let supplied = rotate(tri.normal);
            let normal = if supplied.magnitude2().is_finite() && supplied.magnitude2() > 0.0 {
                supplied.normalize()
            } else {
                let cross = (vertices[1] - vertices[0]).cross(vertices[2] - vertices[0]);
                if cross.magnitude2().is_finite() && cross.magnitude2() > 0.0 {
                    cross.normalize()
                } else {
                    Vector3::zero()
                }
            };
            vertices.map(|pos| Vertex { pos, normal, uv: Vector2::zero() })
        }).collect();
        (true, vxs)
    }
    fn vertex_map(&self, i_v: VertexIndex) -> Self::VertexId {
        //self.vx_map[usize::from(i_v)]
        let i_v = usize::from(i_v);
        let v: [f32; 3] = self.stl.triangles()[i_v / 3].vertices[i_v % 3].into();
        v.map(|f| f.to_bits())
    }

    fn face_count(&self) -> usize {
        self.stl.triangles().len()
    }

    fn faces(&self) -> impl Iterator<Item = (impl AsRef<[VertexIndex]>, MaterialIndex)> {
        (0..self.stl.triangles().len() as u32).map(|i_face| {
            let i_v0 = 3 * i_face;
            (
                [
                    VertexIndex(i_v0),
                    VertexIndex(i_v0 + 1),
                    VertexIndex(i_v0 + 2),
                ],
                MaterialIndex(0),
            )
        })
    }

    fn build_textures(&self) -> Vec<Texture> {
        vec![Texture::default()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supplied_and_missing_normals_rotate_with_their_triangles() {
        let mut stl = String::from("solid mesh\n");
        for normal in ["0 0 1", "0 0 0"] {
            stl.push_str(&format!("facet normal {normal}\nouter loop\n"));
            stl.push_str("vertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\n");
        }
        stl.push_str("endsolid mesh\n");
        let (has_normals, vertices) = StlImporter::new(stl.as_bytes()).unwrap().build_vertices();
        assert!(has_normals);
        assert_eq!(vertices.len(), 6);
        assert!(vertices.iter().all(|v| v.normal() == Vector3::new(0.0, 1.0, 0.0)));
    }
}
