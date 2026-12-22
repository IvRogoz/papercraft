use std::{borrow::Cow, path::Path};

use crate::{
    paper::{EdgeStatus, FaceIndex, Model, Papercraft, VertexIndex},
    util_3d::{Vector2, Vector3},
};
use anyhow::Result;
use cgmath::MetricSpace;
use fxhash::FxHashMap;

// A vertex can occur in several triangles with different UVs or normals.
// Weld positions only across connected edges, keeping the per-corner attributes.
fn position_map(model: &Model) -> (Vec<usize>, Vec<Vector3>) {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }

    let mut parent: Vec<_> = (0..model.num_vertices()).collect();
    for (edge_index, edge) in model.edges() {
        let (a, Some(b)) = edge.faces() else { continue };
        let (v0, v1) = model[a].vertices_of_edge(edge_index).unwrap();
        let (mut w0, mut w1) = model[b].vertices_of_edge(edge_index).unwrap();
        if model[v0].pos().distance2(model[w1].pos()) < model[v0].pos().distance2(model[w0].pos()) {
            std::mem::swap(&mut w0, &mut w1);
        }
        for (v, w) in [(v0, w0), (v1, w1)] {
            let a = root(&mut parent, usize::from(v));
            let b = root(&mut parent, usize::from(w));
            parent[a.max(b)] = a.min(b);
        }
    }

    // Zero is not an OBJ index. Leave vertices from skipped faces unmapped.
    let mut ids = vec![0; model.num_vertices()];
    let mut positions = Vec::new();
    for (_, face) in model.faces() {
        for v in face.index_vertices() {
            let i = usize::from(v);
            let representative = root(&mut parent, i);
            if ids[representative] == 0 {
                positions.push(model[v].pos());
                ids[representative] = positions.len();
            }
            ids[i] = ids[representative];
        }
    }
    (ids, positions)
}

/// A single OBJ polygon can represent only one closed loop with one set
/// of attributes per corner. Keep the original triangles for anything else.
fn flat_polygon(
    craft: &Papercraft,
    faces: &fxhash::FxHashSet<FaceIndex>,
    ids: &[usize],
) -> Option<Vec<VertexIndex>> {
    let model = craft.model();
    let material = model[*faces.iter().next()?].material();
    let mut corners = FxHashMap::default();
    let mut boundary = FxHashMap::default();
    for &index in faces {
        let face = &model[index];
        if face.material() != material {
            return None;
        }
        for (v, w, edge) in face.vertices_with_edges() {
            let start = ids[usize::from(v)];
            let attrs = (model[v].uv(), model[v].normal());
            if corners.insert(start, attrs).is_some_and(|prev| prev != attrs) {
                return None;
            }
            if craft.edge_status(edge) != EdgeStatus::Hidden
                && boundary.insert(start, (v, ids[usize::from(w)])).is_some()
            {
                return None;
            }
        }
    }
    if boundary.len() != faces.len() + 2 || boundary.len() != corners.len() {
        return None;
    }
    let first = *boundary.keys().min()?;
    let mut next = first;
    let mut polygon = Vec::with_capacity(boundary.len());
    while !boundary.is_empty() {
        let (v, end) = boundary.remove(&next)?;
        polygon.push(v);
        next = end;
    }
    (next == first).then_some(polygon)
}

pub fn export(papercraft: &Papercraft, file_name: &Path) -> Result<()> {
    use std::collections::hash_map::Entry;
    use std::io::prelude::*;

    let model = papercraft.model();

    // f32 cannot be used as a hash index because it does not implement Eq nor Hash, something to do with precision and ambiguous representations and NaNs...
    // But we never operate with the values in model, so same f32 values should always have the same bit pattern, and we can use that bit-pattern as the hash index.
    fn index_vector2(v: Vector2) -> (u32, u32) {
        (v.x.to_bits(), v.y.to_bits())
    }
    fn index_vector3(v: Vector3) -> (u32, u32, u32) {
        (v.x.to_bits(), v.y.to_bits(), v.z.to_bits())
    }

    let title = file_name
        .file_stem()
        .map_or(Cow::Borrowed("object"), |s| s.to_string_lossy());
    let title: String = title
        .as_ref()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let mtl_file_name = file_name.with_extension("mtl");

    let has_textures = model.has_textures();

    let f = std::fs::File::create(file_name)?;
    let mut f = std::io::BufWriter::new(f);

    let (vertex_map, vertex_pos) = position_map(model);

    if has_textures && let Some(mtllib) = mtl_file_name.file_name() {
        writeln!(f, "mtllib {}", mtllib.display())?;
    }
    writeln!(f, "o {title}")?;
    for pos in &vertex_pos {
        writeln!(f, "v {} {} {}", pos[0], pos[1], pos[2])?;
    }

    // Normals and UVs are deduplicated by value, they don't affect the geometry
    let mut index_vn = FxHashMap::default();
    let mut index_vt = FxHashMap::default();

    for (index, v) in model.vertices() {
        if vertex_map[usize::from(index)] == 0 {
            continue;
        }
        let n = v.normal();
        let id = index_vn.len() + 1;
        let e = index_vn.entry(index_vector3(n));
        if let Entry::Vacant(vacant) = e {
            writeln!(f, "vn {} {} {}", n[0], n[1], n[2])?;
            vacant.insert(id);
        }
    }
    for (index, v) in model.vertices() {
        if vertex_map[usize::from(index)] == 0 {
            continue;
        }
        let uv = v.uv();
        let id = index_vt.len() + 1;
        let e = index_vt.entry(index_vector2(uv));
        if let Entry::Vacant(vacant) = e {
            writeln!(f, "vt {} {}", uv[0], 1.0 - uv[1])?;
            vacant.insert(id);
        }
    }
    writeln!(f, "s 0")?;

    let by_mat = if has_textures {
        let mut by_mat = vec![Vec::new(); model.num_textures()];
        for (i_face, face) in model.faces() {
            by_mat[usize::from(face.material())].push(i_face);
        }
        by_mat
    } else {
        vec![(0..model.num_faces()).map(FaceIndex::from).collect()]
    };

    let mut done_faces = vec![false; model.num_faces()];
    let mut keep_triangles = vec![false; model.num_faces()];
    for (i_mat, face_by_mat) in by_mat.iter().enumerate() {
        if face_by_mat.is_empty() {
            continue;
        }
        if has_textures {
            writeln!(f, "usemtl Material.{i_mat:03}")?;
        }
        for &i_face in face_by_mat {
            if done_faces[usize::from(i_face)] {
                continue;
            }
            let mut polygon = None;
            if !keep_triangles[usize::from(i_face)] {
                let group = papercraft.get_real_flat_faces(i_face);
                polygon = flat_polygon(papercraft, &group, &vertex_map);
                for index in group {
                    if polygon.is_some() {
                        done_faces[usize::from(index)] = true;
                    } else {
                        keep_triangles[usize::from(index)] = true;
                    }
                }
            }
            let triangle = model[i_face].index_vertices();
            write!(f, "f")?;
            for &corner in polygon.as_deref().unwrap_or(&triangle) {
                let v0 = vertex_map[usize::from(corner)];
                let vx = &model[corner];
                let t = index_vt[&index_vector2(vx.uv())];
                let n = index_vn[&index_vector3(vx.normal())];
                write!(f, " {v0}/{t}/{n}")?;
            }
            writeln!(f)?;
        }
    }
    f.flush()?;

    if has_textures {
        let fm = std::fs::File::create(mtl_file_name)?;
        let mut fm = std::io::BufWriter::new(fm);

        let dir = file_name.parent().unwrap_or_else(|| Path::new("."));
        let mut names = fxhash::FxHashSet::default();
        for (i_mat, (tex, faces)) in model.textures().zip(&by_mat).enumerate() {
            if faces.is_empty() {
                continue;
            }
            writeln!(fm, "newmtl Material.{i_mat:03}")?;

            if let Some(pixbuf) = tex.pixbuf() {
                // Embedded glTF images often have a label without a file extension.
                let mut name = Path::new(tex.file_name()).file_name()
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| format!("{title}_{i_mat}").into());
                if !matches!(
                    image::ImageFormat::from_path(&name),
                    Ok(image::ImageFormat::Jpeg | image::ImageFormat::Png)
                ) {
                    name.set_extension("png");
                }
                let mut suffix = 0;
                while !names.insert(name.to_string_lossy().to_lowercase()) {
                    suffix += 1;
                    name = format!("{title}_{i_mat}_{suffix}.png").into();
                }
                pixbuf.save(dir.join(&name))?;
                writeln!(fm, "map_Kd {}", name.display())?;
            }
        }
        fm.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glb_export_uses_only_live_positions_and_complete_faces() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("papercraft-obj-test-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        for name in ["kenney-toy-racer", "kenney-arcade-machine"] {
            let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("examples").join(format!("{name}.glb"));
            let (craft, _) = crate::paper::formats::import_model_file(&source)?;
            let target = dir.join(format!("{name}.obj"));
            export(&craft, &target)?;
            let obj = std::fs::read_to_string(&target)?;
            let count = obj.lines().filter(|l| l.starts_with("v ")).count();
            let mut triangles = 0;
            for face in obj.lines().filter_map(|l| l.strip_prefix("f ")) {
                let mut corners = 0;
                for corner in face.split_ascii_whitespace() {
                    let pos = corner.split('/').next().unwrap().parse::<usize>()?;
                    assert!((1..=count).contains(&pos));
                    corners += 1;
                }
                assert!(corners >= 3);
                triangles += corners - 2;
            }
            assert_eq!(triangles, craft.model().num_faces());
            assert!(dir.join("colormap.png").is_file());
            std::fs::remove_file(dir.join("colormap.png"))?;
            std::fs::remove_file(target.with_extension("mtl"))?;
            std::fs::remove_file(target)?;
        }
        std::fs::remove_dir(dir)?;
        Ok(())
    }
}
