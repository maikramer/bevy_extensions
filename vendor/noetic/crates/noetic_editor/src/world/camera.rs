//! MOD-055 The camera of the world map (RES-09 WorldCam): it draws into the canvas of
//! the World view only, zooms with the wheel and the toolbar, pans when the background
//! is dragged, and never leaves the world.
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, Viewport};
use bevy::input::mouse::AccumulatedMouseScroll;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use bevy::ui_widgets::Activate;
use bevy::window::PrimaryWindow;

use super::WorldCanvas;
use super::tools::WorldTool;
use crate::app::Area;
use crate::inspector::LocateAgent;
use crate::project::WORLD_SIZE_M;
use crate::sim_host::SimHost;

// ==== Config =================================================================

/// The render layer of everything the map draws, so the UI camera never draws it.
pub(super) const WORLD_LAYER: usize = 1;
/// The colour around the world, where the map runs past its edge.
const OUTSIDE_COLOR: Color = Color::srgb_u8(0x0B, 0x0F, 0x0C);
/// The closest zoom, as a multiple of the zoom that fits the whole world.
const ZOOM_MAX: f32 = 6.0;
/// How much one click of + or − and one notch of the wheel zoom.
const ZOOM_STEP: f32 = 1.25;
const WHEEL_STEP: f32 = 1.1;
/// The room left around the world when it is fitted.
const FIT_MARGIN: f32 = 1.05;
/// The least zoom the camera takes to show one animal.
const LOCATE_ZOOM: f32 = 2.0;

// ==== Plugin =================================================================

/// Spawns the map camera with the World view and keeps it on the canvas.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<WorldCam>()
        .add_systems(OnEnter(Area::World), spawn_world_camera)
        .add_systems(
            Update,
            (locate_agent, zoom_with_wheel, pan_with_drag, place_camera)
                .chain()
                .run_if(in_state(Area::World)),
        )
        .add_observer(move_camera_on_click);
}

// ==== Components =============================================================

/// The camera of the world map.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct WorldCamera;

/// SCR-05-13, SCR-05-14 A camera button of the toolbar.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum CameraAction {
    #[default]
    ZoomIn,
    ZoomOut,
    Fit,
}

// ==== Resources ==============================================================

/// RES-09 Where the map camera looks (metres) and how close, as a multiple of the zoom
/// that fits the whole world. It outlives the World view, so coming back finds the
/// map as it was left.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub(super) struct WorldCam {
    pub center: Vec2,
    pub zoom: f32,
}

impl Default for WorldCam {
    fn default() -> Self {
        WorldCam {
            center: Vec2::ZERO,
            zoom: 1.0,
        }
    }
}

// ==== Systems ================================================================

/// Spawns the map camera. It draws before the UI, which leaves the canvas clear so
/// the map shows through.
fn spawn_world_camera(mut commands: Commands) {
    commands.spawn((
        WorldCamera,
        Camera2d,
        Camera {
            order: -1,
            clear_color: ClearColorConfig::Custom(OUTSIDE_COLOR),
            ..default()
        },
        RenderLayers::layer(WORLD_LAYER),
        DespawnOnExit(Area::World),
    ));
}

/// API-WLD-001 A camera button was clicked: the map zooms in, out, or fits the world.
fn move_camera_on_click(
    activate: On<Activate>,
    actions: Query<&CameraAction>,
    mut cam: ResMut<WorldCam>,
) {
    let Ok(action) = actions.get(activate.entity) else {
        return;
    };
    let next = match action {
        CameraAction::ZoomIn => WorldCam {
            zoom: cam.zoom * ZOOM_STEP,
            ..*cam
        },
        CameraAction::ZoomOut => WorldCam {
            zoom: cam.zoom / ZOOM_STEP,
            ..*cam
        },
        CameraAction::Fit => WorldCam::default(),
    };
    *cam = clamp_cam(next);
}

/// API-DBG-003 Centres the camera on the animal the inspector asked for, zooming in
/// if the map is far out.
fn locate_agent(
    mut asked: MessageReader<LocateAgent>,
    host: Res<SimHost>,
    mut cam: ResMut<WorldCam>,
) {
    for LocateAgent(index) in asked.read() {
        if let Some(agent) = host.world.agents.get(*index) {
            *cam = clamp_cam(WorldCam {
                center: agent.pos,
                zoom: cam.zoom.max(LOCATE_ZOOM),
            });
        }
    }
}

/// KEY-08 The wheel over the map zooms it.
fn zoom_with_wheel(
    scroll: Res<AccumulatedMouseScroll>,
    canvas: Single<&Hovered, With<WorldCanvas>>,
    mut cam: ResMut<WorldCam>,
) {
    if !canvas.0 || scroll.delta.y == 0.0 {
        return;
    }
    let step = if scroll.delta.y > 0.0 {
        WHEEL_STEP
    } else {
        WHEEL_STEP.recip()
    };
    *cam = clamp_cam(WorldCam {
        zoom: cam.zoom * step,
        ..*cam
    });
}

/// KEY-09 Dragging the background of the map with the select tool pans it, the world
/// following the pointer.
fn pan_with_drag(
    tool: Res<WorldTool>,
    mouse: Res<ButtonInput<MouseButton>>,
    window: Single<&Window, With<PrimaryWindow>>,
    canvas: Single<&Hovered, With<WorldCanvas>>,
    camera: Single<&Projection, With<WorldCamera>>,
    mut last: Local<Option<Vec2>>,
    mut cam: ResMut<WorldCam>,
) {
    let cursor = window.cursor_position();
    if *tool != WorldTool::Select {
        *last = None;
        return;
    }
    if mouse.just_pressed(MouseButton::Left) && canvas.0 {
        *last = cursor;
    }
    if !mouse.pressed(MouseButton::Left) {
        *last = None;
        return;
    }
    let (Some(from), Some(to), Projection::Orthographic(projection)) = (*last, cursor, *camera)
    else {
        return;
    };
    // the screen counts y down, the world up
    let moved = (to - from) * Vec2::new(1.0, -1.0) * projection.scale;
    *cam = clamp_cam(WorldCam {
        center: cam.center - moved,
        ..*cam
    });
    *last = Some(to);
}

/// Keeps the map camera on the canvas: its viewport over the canvas, its scale from
/// the zoom, its position on the centre of the view.
fn place_camera(
    cam: Res<WorldCam>,
    canvas: Single<(&ComputedNode, &UiGlobalTransform), With<WorldCanvas>>,
    camera: Single<(&mut Camera, &mut Projection, &mut Transform), With<WorldCamera>>,
) {
    let (node, ui_transform) = *canvas;
    let (mut camera, mut projection, mut transform) = camera.into_inner();
    let size = node.size();
    if size.min_element() < 1.0 {
        return;
    }
    // the UI places a node by its centre, in physical pixels
    let corner = (ui_transform.translation - size / 2.0).max(Vec2::ZERO);
    let viewport = Viewport {
        physical_position: corner.as_uvec2(),
        physical_size: size.as_uvec2(),
        ..default()
    };
    let same = camera.viewport.as_ref().is_some_and(|old| {
        old.physical_position == viewport.physical_position
            && old.physical_size == viewport.physical_size
    });
    if !same {
        camera.viewport = Some(viewport);
    }
    if let Projection::Orthographic(projection) = projection.as_mut() {
        projection.scale = fit_scale(size * node.inverse_scale_factor()) / cam.zoom;
    }
    transform.translation = cam.center.extend(transform.translation.z);
}

// ==== Helpers ================================================================

/// The scale (metres per logical pixel) at which the whole world fits a view of
/// `view` logical pixels, with a margin.
fn fit_scale(view: Vec2) -> f32 {
    if view.min_element() <= 0.0 {
        return 1.0;
    }
    (WORLD_SIZE_M * FIT_MARGIN / view).max_element()
}

/// `cam` brought back inside its limits: from the zoom that fits the world to
/// `ZOOM_MAX`, looking at a point of the world.
fn clamp_cam(cam: WorldCam) -> WorldCam {
    let half = WORLD_SIZE_M / 2.0;
    WorldCam {
        center: cam.center.clamp(-half, half),
        zoom: cam.zoom.clamp(1.0, ZOOM_MAX),
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- clamp_cam and fit_scale --------------------------------------------

    /// UT-108 The zoom stays between fitting the world and `ZOOM_MAX`, the view never
    /// looks past the edge of the world, and the fitted world fills the narrower side
    /// of the view.
    #[test]
    fn the_camera_stays_on_the_world() {
        let far = clamp_cam(WorldCam {
            center: WORLD_SIZE_M * 2.0,
            zoom: ZOOM_MAX * 2.0,
        });
        assert_eq!(far.center, WORLD_SIZE_M / 2.0);
        assert!((far.zoom - ZOOM_MAX).abs() <= f32::EPSILON);
        let near = clamp_cam(WorldCam {
            center: Vec2::ZERO,
            zoom: 0.5,
        });
        assert!((near.zoom - 1.0).abs() <= f32::EPSILON);
        // a view as wide as the world but twice as tall fits its width
        let view = WORLD_SIZE_M * Vec2::new(1.0, 2.0);
        assert!((fit_scale(view) - FIT_MARGIN).abs() <= 1e-5);
    }
}
