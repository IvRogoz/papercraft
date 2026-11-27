use cgmath::{InnerSpace, Vector4};
use easy_imgui_window::easy_imgui::{self as imgui, Color, MouseButton, Vector2, vec2};

use crate::ui::Transformation3D;
use crate::util_3d::Vector3;

#[derive(Default)]
pub struct SceneTools {
    drag: Option<Drag>,
}

struct Drag {
    axis: usize,
    start_mouse: Vector2,
    direction: Vector2,
    projected_length: f32,
    ratio: f32,
}

#[derive(Default)]
pub struct SceneToolResult {
    pub consumed: bool,
    /// A completed drag: dimension axis and multiplicative size change.
    pub edit: Option<(usize, f32)>,
}

fn project(
    p: Vector3,
    transform: &Transformation3D,
    origin: Vector2,
    size: Vector2,
) -> Option<Vector2> {
    let clip = transform.persp * transform.view * Vector4::new(p.x, p.y, p.z, 1.0);
    if clip.w <= 0.001 || !clip.w.is_finite() {
        return None;
    }
    let x = clip.x / clip.w;
    let y = clip.y / clip.w;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some(origin + vec2((x + 1.0) * size.x * 0.5, (1.0 - y) * size.y * 0.5))
}

impl SceneTools {
    /// Draw after the scene blit. Coordinates are logical ImGui screen coordinates.
    /// Only call while the dimension tool is active. Apply an edit once on release.
    pub fn draw<A>(
        &mut self,
        ui: &imgui::Ui<A>,
        bbox: (Vector3, Vector3),
        transform: &Transformation3D,
        origin: Vector2,
        size: Vector2,
        scale: f32,
        interactive: bool,
    ) -> SceneToolResult {
        let mut result = SceneToolResult::default();
        let (min, max) = bbox;
        let corners: Vec<_> = (0..8)
            .map(|i| {
                project(
                    Vector3::new(
                        if i & 1 == 0 { min.x } else { max.x },
                        if i & 2 == 0 { min.y } else { max.y },
                        if i & 4 == 0 { min.z } else { max.z },
                    ),
                    transform,
                    origin,
                    size,
                )
            })
            .collect();
        let Some(points) = corners.into_iter().collect::<Option<Vec<_>>>() else {
            self.drag = None;
            return result;
        };
        let dl = ui.window_draw_list();
        let outline = Color::new(0.15, 0.78, 0.79, 0.72);
        for a in 0..8 {
            for bit in [1, 2, 4] {
                if a & bit == 0 {
                    dl.add_line(points[a], points[a | bit], outline, 1.5);
                }
            }
        }
        let center = points.iter().copied().fold(vec2(0.0, 0.0), |a, b| a + b) / 8.0;
        let mouse = ui.get_mouse_pos();
        let hovered_canvas = ui.is_item_hovered()
            && mouse.x >= origin.x
            && mouse.y >= origin.y
            && mouse.x <= origin.x + size.x
            && mouse.y <= origin.y + size.y;
        let dimensions = [max.x - min.x, max.y - min.y, max.z - min.z];
        let names = ["X", "Y", "Z"];
        let colors = [
            Color::new(0.96, 0.43, 0.35, 1.0),
            Color::new(0.47, 0.82, 0.46, 1.0),
            Color::new(0.39, 0.67, 0.98, 1.0),
        ];
        let mut handles = Vec::new();
        for axis in 0..3 {
            let p0 = points[0];
            let p1 = points[1 << axis];
            let edge = p1 - p0;
            let length = edge.magnitude();
            if length < 8.0 || dimensions[axis] <= 0.0 {
                continue;
            }
            let direction = edge / length;
            let mid = (p0 + p1) * 0.5;
            let normal = vec2(-direction.y, direction.x);
            let normal = if normal.dot(mid - center) < 0.0 {
                -normal
            } else {
                normal
            };
            let offset = normal * 22.0;
            let q0 = p0 + offset;
            let q1 = p1 + offset;
            let handle = q1;
            let hit = interactive && hovered_canvas && (mouse - handle).magnitude2() <= 100.0;
            handles.push((axis, handle, direction, length, hit));
            dl.add_line(p0, q0, outline, 1.0);
            dl.add_line(p1, q1, outline, 1.0);
            dl.add_line(q0, q1, colors[axis], 2.0);
            let ratio = self
                .drag
                .as_ref()
                .filter(|drag| drag.axis == axis)
                .map_or(1.0, |drag| drag.ratio);
            dl.add_text(
                (q0 + q1) * 0.5 + normal * 4.0,
                colors[axis],
                &format!(
                    "{}  {:.1} mm",
                    names[axis],
                    dimensions[axis] * scale * ratio
                ),
            );
            if interactive {
                dl.add_circle_filled(handle, if hit { 7.0 } else { 5.0 }, colors[axis], 16);
            }
        }
        if interactive && self.drag.is_none() && ui.is_mouse_clicked(MouseButton::Left) {
            if let Some(&(axis, _, direction, projected_length, _)) =
                handles.iter().filter(|h| h.4).min_by(|a, b| {
                    (mouse - a.1)
                        .magnitude2()
                        .total_cmp(&(mouse - b.1).magnitude2())
                })
            {
                self.drag = Some(Drag {
                    axis,
                    start_mouse: mouse,
                    direction,
                    projected_length,
                    ratio: 1.0,
                });
            }
        }
        if let Some(drag) = &mut self.drag {
            result.consumed = true;
            drag.ratio = (1.0
                + (mouse - drag.start_mouse).dot(drag.direction) / drag.projected_length)
                .clamp(0.01, 100.0);
            if ui.is_mouse_released(MouseButton::Left) || !ui.is_mouse_down(MouseButton::Left) {
                if (drag.ratio - 1.0).abs() > 0.001 {
                    result.edit = Some((drag.axis, drag.ratio));
                }
                self.drag = None;
            }
        }
        result
    }

    pub fn cancel(&mut self) {
        self.drag = None;
    }
}

impl SceneTools {
    /// Draw an optional neutral mannequin at its real height, aligned with the model top.
    pub fn draw_reference<A>(
        ui: &imgui::Ui<A>,
        bbox: (Vector3, Vector3),
        transform: &Transformation3D,
        origin: Vector2,
        size: Vector2,
        document_scale: f32,
        height_mm: f32,
    ) {
        if !height_mm.is_finite()
            || !document_scale.is_finite()
            || height_mm <= 0.0
            || document_scale <= 0.0
        {
            return;
        }
        let height = height_mm / document_scale;
        if !height.is_finite() {
            return;
        }
        let center_x = (bbox.0.x + bbox.1.x) * 0.5;
        let center_z = (bbox.0.z + bbox.1.z) * 0.5;
        let floor = bbox.1.y - height;
        // Proportions are fractions of total height. Each component is an ellipsoid.
        let parts = [
            (0.0, 0.91, 0.0, 0.075, 0.09, 0.07),     // head
            (0.0, 0.805, 0.0, 0.035, 0.035, 0.035),  // neck
            (0.0, 0.675, 0.0, 0.145, 0.14, 0.07),    // chest
            (0.0, 0.54, 0.0, 0.105, 0.10, 0.065),    // abdomen
            (-0.17, 0.635, 0.0, 0.047, 0.15, 0.045), // arms
            (0.17, 0.635, 0.0, 0.047, 0.15, 0.045),
            (-0.195, 0.39, 0.0, 0.043, 0.115, 0.04),
            (0.195, 0.39, 0.0, 0.043, 0.115, 0.04),
            (-0.06, 0.31, 0.0, 0.06, 0.19, 0.055), // legs
            (0.06, 0.31, 0.0, 0.06, 0.19, 0.055),
            (-0.06, 0.105, 0.0, 0.043, 0.105, 0.045),
            (0.06, 0.105, 0.0, 0.043, 0.105, 0.045),
        ];
        let mut triangles = Vec::new();
        const LAT: usize = 8;
        const LON: usize = 12;
        for (cx, cy, cz, rx, ry, rz) in parts {
            let vertex = |lat: usize, lon: usize| {
                let phi = std::f32::consts::PI * lat as f32 / LAT as f32;
                let theta = std::f32::consts::TAU * lon as f32 / LON as f32;
                Vector3::new(
                    center_x + height * (cx + rx * phi.sin() * theta.cos()),
                    floor + height * (cy + ry * phi.cos()),
                    center_z + height * (cz + rz * phi.sin() * theta.sin()),
                )
            };
            for lat in 0..LAT {
                for lon in 0..LON {
                    let v = [
                        vertex(lat, lon),
                        vertex(lat + 1, lon),
                        vertex(lat + 1, lon + 1),
                        vertex(lat, lon + 1),
                    ];
                    for indices in [[0, 1, 2], [0, 2, 3]] {
                        let [a, b, c] = indices.map(|i| v[i]);
                        let Some(pa) = project(a, transform, origin, size) else {
                            continue;
                        };
                        let Some(pb) = project(b, transform, origin, size) else {
                            continue;
                        };
                        let Some(pc) = project(c, transform, origin, size) else {
                            continue;
                        };
                        let cross = (pb.x - pa.x) * (pc.y - pa.y) - (pb.y - pa.y) * (pc.x - pa.x);
                        if cross >= 0.0 {
                            continue;
                        }
                        let p = (a + b + c) / 3.0;
                        let view = transform.view * Vector4::new(p.x, p.y, p.z, 1.0);
                        triangles.push((view.z, pa, pb, pc));
                    }
                }
            }
        }
        triangles.sort_by(|a, b| a.0.total_cmp(&b.0));
        let dl = ui.window_draw_list();
        let color = Color::new(0.82, 0.88, 0.92, 0.19);
        for (_, a, b, c) in triangles {
            dl.add_triangle_filled(a, b, c, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cgmath::{Matrix3, Matrix4, One, Quaternion, Zero};
    use easy_imgui_window::easy_imgui::{self as imgui, lbl};

    struct Harness {
        tools: SceneTools,
        transform: Transformation3D,
        last: SceneToolResult,
        handle: Vector2,
    }

    impl imgui::UiBuilder for Harness {
        fn do_ui(&mut self, ui: &imgui::Ui<Self>) {
            ui.set_next_window_pos(vec2(0.0, 0.0), imgui::Cond::Always, vec2(0.0, 0.0));
            ui.set_next_window_size(vec2(420.0, 420.0), imgui::Cond::Always);
            ui.window_config(lbl("test"))
                .flags(imgui::WindowFlags::NoDecoration)
                .with(|| {
                    let origin = ui.get_cursor_screen_pos();
                    let size = vec2(400.0, 400.0);
                    ui.invisible_button_config("canvas").size(size).build();
                    // The X edge is 100 pixels long; the handle is 22 pixels below it.
                    self.handle = origin + vec2(300.0, 222.0);
                    self.last = self.tools.draw(
                        ui,
                        (Vector3::zero(), Vector3::new(0.5, 0.5, 0.5)),
                        &self.transform,
                        origin,
                        size,
                        1.0,
                        true,
                    );
                });
        }
    }

    #[test]
    fn handle_drag_commits_only_on_release_and_cancel_discards() {
        unsafe {
            let mut context = imgui::ContextBuilder::new().set_clipboard(false).build();
            context
                .io_mut()
                .inner()
                .add_backend_flags(imgui::BackendFlags::RendererHasTextures);
            context.set_size(vec2(420.0, 420.0), 1.0);
            let mut current = context.set_current();
            let mut harness = Harness {
                tools: SceneTools::default(),
                transform: Transformation3D {
                    location: Vector3::zero(),
                    rotation: Quaternion::one(),
                    scale: 1.0,
                    obj: Matrix4::one(),
                    persp: Matrix4::one(),
                    persp_inv: Matrix4::one(),
                    view: Matrix4::one(),
                    view_inv: Matrix4::one(),
                    mnormal: Matrix3::one(),
                },
                last: SceneToolResult::default(),
                handle: vec2(0.0, 0.0),
            };
            current.do_frame(&mut harness, |_| {}, |_| {});
            current.do_frame(&mut harness, |_| {}, |_| {});
            let handle = harness.handle;
            let io = current.io_mut().inner();
            io.AddMousePosEvent(handle.x, handle.y);
            io.AddMouseButtonEvent(0, true);
            current.do_frame(&mut harness, |_| {}, |_| {});
            assert!(harness.last.consumed);
            assert!(harness.last.edit.is_none());
            current
                .io_mut()
                .inner()
                .AddMousePosEvent(handle.x + 50.0, handle.y);
            current.do_frame(&mut harness, |_| {}, |_| {});
            assert!(harness.last.consumed);
            assert!(harness.last.edit.is_none());
            current.io_mut().inner().AddMouseButtonEvent(0, false);
            current.do_frame(&mut harness, |_| {}, |_| {});
            assert!(harness.last.consumed);
            let (axis, ratio) = harness.last.edit.expect("release commits the drag");
            assert_eq!(axis, 0);
            assert!((ratio - 1.5).abs() < 0.001, "ratio: {ratio}");

            let io = current.io_mut().inner();
            io.AddMousePosEvent(handle.x, handle.y);
            io.AddMouseButtonEvent(0, true);
            current.do_frame(&mut harness, |_| {}, |_| {});
            assert!(harness.last.consumed);
            current
                .io_mut()
                .inner()
                .AddMousePosEvent(handle.x + 25.0, handle.y);
            current.do_frame(&mut harness, |_| {}, |_| {});
            assert!(harness.last.consumed);
            assert!(harness.last.edit.is_none());
            harness.tools.cancel();
            current.io_mut().inner().AddMouseButtonEvent(0, false);
            current.do_frame(&mut harness, |_| {}, |_| {});
            assert!(!harness.last.consumed);
            assert!(harness.last.edit.is_none());
        }
    }
}
