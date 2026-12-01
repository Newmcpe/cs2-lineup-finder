use std::{
    f32::consts::TAU,
    path::Path,
    sync::{Arc, mpsc},
};

use bevy::{
    asset::RenderAssetUsages,
    camera::{CameraOutputMode, ClearColorConfig, Viewport, visibility::RenderLayers},
    core_pipeline::tonemapping::Tonemapping,
    ecs::system::SystemParam,
    image::{ImageAddressMode, ImageSampler, ImageSamplerDescriptor},
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
    render::render_resource::{BlendState, Extent3d, TextureDimension, TextureFormat},
    window::PrimaryWindow,
};
use bevy_egui::PrimaryEguiContext;

use super::{MapState, SearchState, Viewer};
use crate::{
    map::{self, MIRAGE_ID, RenderBatch, zones::StartZone},
    physics::CollisionWorld,
};

const CAMERA_FOV: f32 = 1.03;
const FLY_SPEED: f32 = 520.0;

pub(super) const TARGET_RGB: [u8; 3] = [250, 177, 91];
pub(super) const LAUNCH_RGB: [u8; 3] = [211, 219, 228];
pub(super) const ZONE_RGB: [u8; 3] = [157, 225, 247];
pub(super) const PATH_RGB: [[u8; 3]; 5] = [
    [102, 233, 193],
    [135, 184, 255],
    [212, 164, 255],
    [255, 135, 153],
    [236, 218, 121],
];

// Source uses Z up. A -90 degree X rotation keeps the coordinate system right handed.
pub(super) fn to_world(source: Vec3) -> Vec3 {
    Vec3::new(source.x, source.z, -source.y)
}

fn to_source(world: Vec3) -> Vec3 {
    Vec3::new(world.x, -world.z, world.y)
}

pub(super) struct MapScene {
    pub(super) world: Arc<CollisionWorld>,
    pick_surfaces: Vec<PickTriangle>,
    bounds: Bounds,
}

pub(super) struct PreparedMap {
    map: MapScene,
    batches: Vec<DisplayMesh>,
}

struct DisplayMesh {
    path: String,
    appearance: Appearance,
    mesh: Mesh,
}

enum Appearance {
    Solid { finish: Finish, tint: Color },
    Glass,
    Decal(SiteMark),
}

impl Appearance {
    fn from_material(path: &str) -> Option<Self> {
        let name = path.rsplit('/').next().unwrap_or(path);
        if let Some(mark) = SiteMark::from_material(name) {
            Some(Self::Decal(mark))
        } else if path.contains("/decals/")
            || path.contains("/overlays/")
            || name.contains("_decal")
            || name.contains("_overlay")
        {
            // The corresponding alpha masks are absent from the procedural materials.
            None
        } else if path.contains("/glass/") || name.ends_with("_glass.vmat") {
            Some(Self::Glass)
        } else {
            Some(Self::Solid {
                finish: Finish::of(path),
                tint: material_tint(path),
            })
        }
    }
}

#[derive(Clone, Copy)]
enum SiteMark {
    LetterA,
    LetterB,
    RingA,
    RingB,
    ArrowLeft,
    ArrowRight,
    Line,
}

impl SiteMark {
    const ALL: [Self; 7] = [
        Self::LetterA,
        Self::LetterB,
        Self::RingA,
        Self::RingB,
        Self::ArrowLeft,
        Self::ArrowRight,
        Self::Line,
    ];

    fn from_material(name: &str) -> Option<Self> {
        Some(match name {
            "bombsite_letter_a.vmat" => Self::LetterA,
            "bombsite_letter_b.vmat" => Self::LetterB,
            "bombsite_a.vmat" => Self::RingA,
            "bombsite_b.vmat" => Self::RingB,
            "bombsite_left_arrow.vmat" => Self::ArrowLeft,
            "bombsite_right_arrow.vmat" => Self::ArrowRight,
            "bombsite_line_spray.vmat" => Self::Line,
            _ => return None,
        })
    }

    fn texture(self) -> Image {
        preview_texture(|x, y, side| {
            let point = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / side as f32;
            let thickness = 0.041;
            let coverage = ((thickness - self.distance(point)) * side as f32 + 0.5).clamp(0.0, 1.0);
            [155, 53, 39, (coverage * 240.0) as u8]
        })
    }

    fn distance(self, point: Vec2) -> f32 {
        const A: [([f32; 2], [f32; 2]); 3] = [
            ([0.20, 0.85], [0.50, 0.15]),
            ([0.50, 0.15], [0.80, 0.85]),
            ([0.32, 0.61], [0.68, 0.61]),
        ];
        const B: [([f32; 2], [f32; 2]); 9] = [
            ([0.29, 0.15], [0.29, 0.85]),
            ([0.29, 0.15], [0.60, 0.15]),
            ([0.60, 0.15], [0.72, 0.27]),
            ([0.72, 0.27], [0.68, 0.42]),
            ([0.68, 0.42], [0.58, 0.48]),
            ([0.29, 0.48], [0.58, 0.48]),
            ([0.58, 0.48], [0.75, 0.60]),
            ([0.75, 0.60], [0.67, 0.81]),
            ([0.67, 0.81], [0.29, 0.85]),
        ];
        const ARROW: [([f32; 2], [f32; 2]); 3] = [
            ([0.15, 0.50], [0.85, 0.50]),
            ([0.85, 0.50], [0.59, 0.23]),
            ([0.85, 0.50], [0.59, 0.77]),
        ];
        match self {
            Self::LetterA => stroke_distance(point, &A),
            Self::LetterB => stroke_distance(point, &B),
            Self::RingA | Self::RingB => {
                let letter = if matches!(self, Self::RingA) {
                    &A[..]
                } else {
                    &B[..]
                };
                let centered = point - Vec2::splat(0.5);
                let letter_distance =
                    stroke_distance(centered / 0.67 + Vec2::splat(0.5), letter) * 0.67;
                let ring_distance = (centered.length() - 0.42).abs();
                letter_distance.min(ring_distance)
            }
            Self::ArrowLeft => stroke_distance(Vec2::new(1.0 - point.x, point.y), &ARROW),
            Self::ArrowRight => stroke_distance(point, &ARROW),
            Self::Line => stroke_distance(point, &[([0.06, 0.5], [0.94, 0.5])]),
        }
    }
}

fn stroke_distance(point: Vec2, segments: &[([f32; 2], [f32; 2])]) -> f32 {
    segments
        .iter()
        .map(|&(start, end)| {
            let start = Vec2::from_array(start);
            let edge = Vec2::from_array(end) - start;
            let projected = (point - start).dot(edge) / edge.length_squared();
            point.distance(start + edge * projected.clamp(0.0, 1.0))
        })
        .fold(f32::INFINITY, f32::min)
}

#[derive(Clone, Copy)]
struct Bounds {
    min: Vec3,
    max: Vec3,
}

struct PickTriangle {
    base: Vec3,
    edge_a: Vec3,
    edge_b: Vec3,
}

impl PickTriangle {
    fn hit_distance(&self, ray: Ray3d) -> Option<f32> {
        let cross = ray.direction.cross(self.edge_b);
        let determinant = self.edge_a.dot(cross);
        if determinant.abs() < 0.00001 {
            return None;
        }
        let inverse = determinant.recip();
        let relative = ray.origin - self.base;
        let u = relative.dot(cross) * inverse;
        if !(0.0..=1.0).contains(&u) {
            return None;
        }
        let cross = relative.cross(self.edge_a);
        let v = ray.direction.dot(cross) * inverse;
        let distance = self.edge_b.dot(cross) * inverse;
        (v >= 0.0 && u + v <= 1.0 && distance >= 0.0).then_some(distance)
    }
}

impl MapScene {
    pub(super) fn pick(&self, ray: Ray3d) -> Option<Vec3> {
        self.pick_distance(ray)
            .map(|distance| to_source(ray.get_point(distance)))
    }

    fn pick_distance(&self, ray: Ray3d) -> Option<f32> {
        self.pick_surfaces
            .iter()
            .filter_map(|surface| surface.hit_distance(ray))
            .min_by(f32::total_cmp)
    }

    fn zone_camera(&self, zone: StartZone, viewport: UVec2) -> FlyCamera {
        let (lower, upper) = zone.bounds();
        let focus = to_world((lower + upper) * 0.5);
        let radius = lower.distance(upper) * 0.5;
        let aspect = if viewport.y > 1 {
            (viewport.x as f32 / viewport.y as f32).clamp(0.35, 2.0)
        } else {
            0.85
        };
        let vertical = CAMERA_FOV * 0.5;
        let horizontal = (vertical.tan() * aspect).atan();
        let fitted = (radius * 1.08 / vertical.min(horizontal).sin()).max(150.0);
        for rise in [0.42, 0.65] {
            for index in 0..8 {
                let angle = (index as f32 + 0.5) * TAU / 8.0;
                let direction = Vec3::new(angle.cos(), rise, angle.sin()).normalize();
                let camera = focus + direction * fitted;
                if self.zone_camera_visible(focus, camera) {
                    return FlyCamera::facing(camera, focus);
                }
            }
        }

        // Enclosed rooms can block every fitted view. Use a nearby opening in that case.
        let focus = to_world(zone.center()) + Vec3::Y * 10.0;
        for distance in [132.0, 70.0] {
            for index in 0..8 {
                let angle = index as f32 * TAU / 8.0;
                let camera =
                    focus + Vec3::new(angle.cos() * distance, 76.0, angle.sin() * distance);
                if self.zone_camera_visible(focus, camera) {
                    return FlyCamera::facing(camera, focus);
                }
            }
        }
        FlyCamera::facing(focus + Vec3::new(16.0, 52.0, 0.0), focus)
    }

    fn zone_camera_visible(&self, focus: Vec3, camera: Vec3) -> bool {
        let offset = camera - focus;
        Dir3::new(offset).is_ok_and(|direction| {
            self.pick_distance(Ray3d::new(focus, direction))
                .is_none_or(|hit| hit > offset.length() + 12.0)
        })
    }
}

#[derive(Clone, Copy)]
enum Finish {
    Plaster,
    Paving,
    Masonry,
    Sand,
    Metal,
    Wood,
    Tile,
    Plant,
}

impl Finish {
    const ALL: [Self; 8] = [
        Self::Plaster,
        Self::Paving,
        Self::Masonry,
        Self::Sand,
        Self::Metal,
        Self::Wood,
        Self::Tile,
        Self::Plant,
    ];

    fn of(path: &str) -> Self {
        if path.contains("metal")
            || path.contains("chain")
            || path.contains("fence")
            || path.contains("pipe")
        {
            Self::Metal
        } else if path.contains("wood") || path.contains("crate") || path.contains("cardboard") {
            Self::Wood
        } else if path.contains("tile") || path.contains("glass") || path.contains("mosaic") {
            Self::Tile
        } else if path.contains("foliage")
            || path.contains("grass")
            || path.contains("plant")
            || path.contains("palm")
        {
            Self::Plant
        } else if path.contains("brick") || path.contains("gravel") || path.contains("cinder") {
            Self::Masonry
        } else if path.contains("pav") || path.contains("floor") || path.contains("asphalt") {
            Self::Paving
        } else if path.contains("sand") || path.contains("dirt") || path.contains("road") {
            Self::Sand
        } else {
            Self::Plaster
        }
    }

    fn color(self) -> [u8; 3] {
        match self {
            Self::Plaster => [213, 185, 150],
            Self::Paving => [164, 158, 145],
            Self::Masonry => [164, 131, 113],
            Self::Sand => [202, 176, 133],
            Self::Metal => [126, 135, 140],
            Self::Wood => [155, 119, 91],
            Self::Tile => [149, 163, 162],
            Self::Plant => [110, 128, 80],
        }
    }

    fn texel(self, x: u32, y: u32) -> [u8; 4] {
        let noise = ((x * 3_371 + y * 7_927 + x * y * 119) % 27) as i32 - 13;
        let patch = (((x / 8 * 17 + y / 8 * 29) % 11) as i32 - 5) * 2;
        let pattern = match self {
            Self::Masonry if y.is_multiple_of(16) || (x + y / 16 * 16).is_multiple_of(32) => -24,
            Self::Paving if y.is_multiple_of(32) || (x + y / 32 * 16).is_multiple_of(32) => -13,
            Self::Tile if x.is_multiple_of(16) || y.is_multiple_of(16) => -25,
            Self::Metal if x.is_multiple_of(16) => -18,
            Self::Wood if x.is_multiple_of(16) => -26,
            Self::Wood => (x % 7) as i32 - 3,
            _ => 0,
        };
        let [r, g, b] = self
            .color()
            .map(|value| (i32::from(value) + noise / 3 + patch / 2 + pattern).clamp(0, 255) as u8);
        [r, g, b, 255]
    }

    fn texture(self) -> Image {
        let mut image = preview_texture(|x, y, _| self.texel(x, y));
        image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            ..ImageSamplerDescriptor::linear()
        });
        image
    }
}

fn preview_texture(texel: impl Fn(u32, u32, u32) -> [u8; 4]) -> Image {
    const SIDE: u32 = 64;
    let pixels = (0..SIDE)
        .flat_map(|y| {
            let texel = &texel;
            (0..SIDE).flat_map(move |x| texel(x, y, SIDE))
        })
        .collect();
    let mut image = Image::new(
        Extent3d {
            width: SIDE,
            height: SIDE,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor::linear());
    image
}

fn material_tint(path: &str) -> Color {
    let color_name = |name: &str| {
        path.split(['/', '_', '-', '.']).any(|part| {
            part == name
                || part
                    .strip_prefix(name)
                    .is_some_and(|suffix| suffix.as_bytes().first().is_some_and(u8::is_ascii_digit))
        })
    };
    let [red, green, blue] = if color_name("blue") || color_name("turquoise") {
        [0.48, 0.78, 0.95]
    } else if color_name("red") || color_name("rusty") {
        [0.96, 0.62, 0.51]
    } else if color_name("green") || color_name("olive") {
        [0.66, 0.83, 0.56]
    } else if color_name("white") {
        [1.18, 1.22, 1.29]
    } else if color_name("black") || color_name("dark") {
        [0.59, 0.60, 0.63]
    } else {
        let variation = path
            .bytes()
            .fold(0_u32, |value, part| value.rotate_left(5) ^ u32::from(part))
            % 100;
        let neutral = 0.79 + variation as f32 / 440.0;
        [neutral; 3]
    };
    Color::linear_rgb(red, green, blue)
}

fn prepare_display(batch: RenderBatch) -> Option<DisplayMesh> {
    let RenderBatch {
        material,
        mut positions,
        mut normals,
        uvs,
        indices,
    } = batch;
    let appearance = Appearance::from_material(&material)?;
    for point in &mut positions {
        *point = to_world(Vec3::from_array(*point)).to_array();
    }
    let sun = Vec3::new(0.40, 0.83, 0.39);
    let colors: Vec<_> = normals
        .iter_mut()
        .map(|components| {
            let normal = to_world(Vec3::from_array(*components));
            *components = normal.to_array();
            let shade = 0.43 + 0.57 * normal.dot(sun).clamp(0.0, 1.0);
            [shade + 0.03, shade, shade + 0.015, 1.0]
        })
        .collect();
    let mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    .with_inserted_indices(Indices::U32(indices));
    Some(DisplayMesh {
        path: material,
        appearance,
        mesh,
    })
}

pub(super) fn prepare(game_root: &Path) -> anyhow::Result<PreparedMap> {
    let map = map::load_map(game_root, MIRAGE_ID)?;
    let mut pick_surfaces = Vec::with_capacity(map.triangles.len());
    let mut bounds = Bounds {
        min: Vec3::splat(f32::INFINITY),
        max: Vec3::splat(f32::NEG_INFINITY),
    };
    for triangle in &map.triangles {
        let surface = triangle.surface.as_str();
        if surface.contains("grenadeclip") || surface.contains("sky") {
            continue;
        }
        let [a, b, c] = triangle.vertices.map(to_world);
        let (edge_a, edge_b) = (b - a, c - a);
        if edge_a.cross(edge_b).length_squared() <= f32::EPSILON {
            continue;
        }
        pick_surfaces.push(PickTriangle {
            base: a,
            edge_a,
            edge_b,
        });
        for point in [a, b, c] {
            bounds.min = bounds.min.min(point);
            bounds.max = bounds.max.max(point);
        }
    }
    anyhow::ensure!(
        !pick_surfaces.is_empty(),
        "Mirage contains no visible collision surfaces"
    );
    let batches: Vec<_> = map::load_render_map(game_root, MIRAGE_ID)?
        .into_iter()
        .filter_map(prepare_display)
        .collect();
    anyhow::ensure!(!batches.is_empty(), "Mirage contains no renderable models");
    Ok(PreparedMap {
        map: MapScene {
            world: Arc::new(CollisionWorld::new(&map)),
            pick_surfaces,
            bounds,
        },
        batches,
    })
}

#[derive(Component)]
pub(super) struct WorldCamera;

#[derive(Resource, Default)]
pub(super) struct MapViewport {
    pub(super) physical_position: UVec2,
    pub(super) physical_size: UVec2,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ViewMode {
    #[default]
    Fly,
    Overview,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ViewPreset {
    #[default]
    BombsiteA,
    Mid,
    BombsiteB,
}

impl ViewPreset {
    pub(super) const ALL: [Self; 3] = [Self::BombsiteA, Self::Mid, Self::BombsiteB];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::BombsiteA => "Bombsite A",
            Self::Mid => "Mid",
            Self::BombsiteB => "Bombsite B",
        }
    }

    fn camera(self) -> FlyCamera {
        // These Source coordinates and view angles are authored view entities in de_mirage.
        let (position, pitch_degrees, yaw_degrees): (Vec3, f32, f32) = match self {
            Self::BombsiteA => (Vec3::new(-655.0, -2370.0, -51.0), 15.0, 58.0),
            Self::Mid => (Vec3::new(-1220.0, -630.0, -101.0), 0.0, 0.0),
            Self::BombsiteB => (Vec3::new(-1576.0, 616.0, -60.0), -9.0, 241.0),
        };
        FlyCamera {
            position: to_world(position),
            yaw: yaw_degrees.to_radians(),
            pitch: -pitch_degrees.to_radians(),
            speed: FLY_SPEED,
        }
    }
}

#[derive(Resource, Default)]
pub(super) struct MapCamera {
    pub(super) mode: ViewMode,
    home: FlyHome,
    pub(super) orbit: OrbitCamera,
    pub(super) fly: FlyCamera,
    viewport_size: UVec2,
}

enum FlyHome {
    Preset(ViewPreset),
    Zone(StartZone, FlyCamera),
}

impl Default for FlyHome {
    fn default() -> Self {
        Self::Preset(ViewPreset::default())
    }
}

impl MapCamera {
    pub(super) fn transform(&self) -> Transform {
        match self.mode {
            ViewMode::Fly => self.fly.transform(),
            ViewMode::Overview => self.orbit.transform(),
        }
    }

    pub(super) fn reset(&mut self) {
        match self.mode {
            ViewMode::Fly => {
                self.fly = match self.home {
                    FlyHome::Preset(preset) => preset.camera(),
                    FlyHome::Zone(_, camera) => camera,
                }
            }
            ViewMode::Overview => self.orbit.needs_fit = true,
        }
    }

    pub(super) fn jump_to(&mut self, preset: ViewPreset) {
        self.home = FlyHome::Preset(preset);
        self.mode = ViewMode::Fly;
        self.reset();
    }

    pub(super) fn jump_to_zone(&mut self, zone: StartZone, map: &MapScene) {
        self.home = FlyHome::Zone(zone, map.zone_camera(zone, self.viewport_size));
        self.mode = ViewMode::Fly;
        self.reset();
    }

    pub(super) fn home_label(&self) -> String {
        match self.home {
            FlyHome::Preset(preset) => preset.label().into(),
            FlyHome::Zone(zone, _) => zone.to_string(),
        }
    }

    pub(super) fn preset_active(&self, preset: ViewPreset) -> bool {
        matches!(self.home, FlyHome::Preset(active) if active == preset)
    }
}

#[derive(Clone, Copy)]
pub(super) struct FlyCamera {
    position: Vec3,
    yaw: f32,
    pitch: f32,
    speed: f32,
}

impl Default for FlyCamera {
    fn default() -> Self {
        ViewPreset::default().camera()
    }
}

impl FlyCamera {
    fn facing(position: Vec3, focus: Vec3) -> Self {
        let direction = (focus - position).normalize_or_zero();
        Self {
            position,
            yaw: (-direction.z).atan2(direction.x),
            pitch: direction.y.asin(),
            speed: FLY_SPEED,
        }
    }

    fn transform(&self) -> Transform {
        let (yaw_sin, yaw_cos) = self.yaw.sin_cos();
        let (pitch_sin, pitch_cos) = self.pitch.sin_cos();
        Transform::from_translation(self.position).looking_to(
            Vec3::new(yaw_cos * pitch_cos, pitch_sin, -yaw_sin * pitch_cos),
            Vec3::Y,
        )
    }

    pub(super) fn look(&mut self, delta: Vec2) {
        self.yaw = (self.yaw - delta.x * 0.004).rem_euclid(TAU);
        self.pitch = (self.pitch - delta.y * 0.004).clamp(-1.54, 1.54);
    }

    pub(super) fn move_by(&mut self, direction: Vec3, seconds: f32, fast: bool) {
        let (sin, cos) = self.yaw.sin_cos();
        let forward = Vec3::new(cos, 0.0, -sin);
        let right = forward.cross(Vec3::Y);
        let step = right * direction.x + Vec3::Y * direction.y + forward * direction.z;
        let speed = self.speed * if fast { 2.6 } else { 1.0 };
        self.position += step.normalize_or_zero() * speed * seconds;
    }

    pub(super) fn change_speed(&mut self, amount: f32) {
        self.speed = (self.speed * (amount * 0.004).exp()).clamp(125.0, 1700.0);
    }
}

pub(super) struct OrbitCamera {
    pub(super) target: Vec3,
    pub(super) yaw: f32,
    pub(super) pitch: f32,
    pub(super) distance: f32,
    extent: f32,
    needs_fit: bool,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            yaw: 0.55,
            pitch: 1.11,
            distance: 5000.0,
            extent: 1500.0,
            needs_fit: true,
        }
    }
}

impl OrbitCamera {
    pub(super) fn transform(&self) -> Transform {
        let (pitch_sin, pitch_cos) = self.pitch.sin_cos();
        let (yaw_sin, yaw_cos) = self.yaw.sin_cos();
        let offset = Vec3::new(yaw_sin * pitch_cos, pitch_sin, yaw_cos * pitch_cos);
        Transform::from_translation(self.target + offset * self.distance)
            .looking_at(self.target, Vec3::Y)
    }

    fn fit(&mut self, bounds: Bounds, size: UVec2) {
        self.target = (bounds.min + bounds.max) * 0.5;
        self.extent = (bounds.max - bounds.min).length() * 0.5;
        let aspect = (size.x as f32 / size.y.max(1) as f32).clamp(0.4, 2.0);
        let vertical_half_angle = CAMERA_FOV * 0.5;
        let horizontal_half_angle = (vertical_half_angle.tan() * aspect).atan();
        *self = Self {
            target: self.target,
            distance: (self.extent * 0.94 / vertical_half_angle.min(horizontal_half_angle).sin())
                .max(180.0),
            extent: self.extent,
            needs_fit: false,
            ..default()
        };
    }

    pub(super) fn zoom(&mut self, amount: f32) {
        self.distance =
            (self.distance * (-amount * 0.0019).exp()).clamp(48.0, (self.extent * 9.0).max(1500.0));
    }
}

#[derive(Default, Reflect, GizmoConfigGroup)]
pub(super) struct ZoneOutlineGizmos;

pub(super) fn setup(mut commands: Commands, mut gizmos: ResMut<GizmoConfigStore>) {
    commands.spawn((
        WorldCamera,
        Camera3d::default(),
        Projection::Perspective(PerspectiveProjection {
            fov: CAMERA_FOV,
            near: 3.0,
            far: 75_000.0,
            ..default()
        }),
        Tonemapping::None,
        Msaa::Sample4,
    ));
    commands.spawn((
        Camera2d,
        Camera {
            order: 1,
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
        Msaa::Off,
        RenderLayers::none(),
        PrimaryEguiContext,
    ));
    let (config, _) = gizmos.config_mut::<DefaultGizmoConfigGroup>();
    config.line.width = 2.5;
    config.depth_bias = -0.00002;
    let (config, _) = gizmos.config_mut::<ZoneOutlineGizmos>();
    config.line.width = 3.0;
    // Some zone limits run through or beneath the visible map.
    config.depth_bias = -1.0;
}

#[derive(SystemParam)]
pub(super) struct MapAssets<'w> {
    materials: ResMut<'w, Assets<StandardMaterial>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    images: ResMut<'w, Assets<Image>>,
}

pub(super) fn poll_map(
    mut commands: Commands,
    mut viewer: NonSendMut<Viewer>,
    mut assets: MapAssets,
) {
    let MapState::Loading(receiver) = &viewer.map else {
        return;
    };
    let prepared = match receiver.try_recv() {
        Ok(Ok(prepared)) => prepared,
        Err(mpsc::TryRecvError::Empty) => return,
        Err(mpsc::TryRecvError::Disconnected) => {
            viewer.map = MapState::Failed("The map loader stopped before Mirage was ready.".into());
            return;
        }
        Ok(Err(error)) => {
            viewer.map = MapState::Failed(format!("{error:#}"));
            return;
        }
    };
    let textures = Finish::ALL.map(|finish| assets.images.add(finish.texture()));
    let site_marks = SiteMark::ALL.map(|mark| assets.images.add(mark.texture()));
    for DisplayMesh {
        path,
        appearance,
        mesh,
    } in prepared.batches
    {
        let material = assets.materials.add(match appearance {
            Appearance::Solid { finish, tint } => StandardMaterial {
                base_color: tint,
                base_color_texture: Some(textures[finish as usize].clone()),
                unlit: true,
                ..default()
            },
            Appearance::Glass => StandardMaterial {
                base_color: Color::srgba(0.47, 0.61, 0.65, 0.28),
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                unlit: true,
                ..default()
            },
            Appearance::Decal(mark) => StandardMaterial {
                base_color_texture: Some(site_marks[mark as usize].clone()),
                alpha_mode: AlphaMode::Blend,
                depth_bias: 1.0,
                unlit: true,
                ..default()
            },
        });
        commands.spawn((
            Name::new(path),
            Mesh3d(assets.meshes.add(mesh)),
            MeshMaterial3d(material),
        ));
    }
    viewer.map = MapState::Ready(prepared.map);
}

pub(super) fn sync_camera(
    mut rig: ResMut<MapCamera>,
    viewport: Res<MapViewport>,
    viewer: NonSendMut<Viewer>,
    window: Single<&Window, With<PrimaryWindow>>,
    mut camera: Single<(&mut Camera, &mut Transform), With<WorldCamera>>,
) {
    let (camera, transform) = &mut *camera;
    let window_size = UVec2::new(window.physical_width(), window.physical_height());
    let position = viewport
        .physical_position
        .min(window_size.saturating_sub(UVec2::ONE));
    let size = viewport
        .physical_size
        .min(window_size.saturating_sub(position));
    // Waiting avoids a full-window flash while egui measures its panels on the first frame.
    let active = size.x > 1 && size.y > 1;
    if camera.is_active != active {
        camera.is_active = active;
    }
    if !active {
        return;
    }
    if rig.viewport_size != size {
        rig.viewport_size = size;
    }
    if camera
        .viewport
        .as_ref()
        .is_none_or(|old| old.physical_position != position || old.physical_size != size)
    {
        camera.viewport = Some(Viewport {
            physical_position: position,
            physical_size: size,
            ..default()
        });
    }
    if rig.mode == ViewMode::Overview
        && rig.orbit.needs_fit
        && let Some(map) = viewer.ready_map()
    {
        rig.orbit.fit(map.bounds, size);
    }
    let background = if rig.mode == ViewMode::Fly {
        Color::srgb_u8(139, 163, 178)
    } else {
        Color::srgb_u8(18, 22, 27)
    };
    if !matches!(camera.clear_color, ClearColorConfig::Custom(current) if current == background) {
        camera.clear_color = ClearColorConfig::Custom(background);
    }
    let next = rig.transform();
    if **transform != next {
        **transform = next;
    }
}

fn bevy_color(rgb: [u8; 3], alpha: f32) -> Color {
    let [r, g, b] = rgb.map(|channel| f32::from(channel) / 255.0);
    Color::srgba(r, g, b, alpha)
}

fn pin(gizmos: &mut Gizmos, source: Vec3, rgb: [u8; 3], size: f32) {
    let base = to_world(source) + Vec3::Y * 4.0;
    let tip = base + Vec3::Y * size;
    let color = bevy_color(rgb, 1.0);
    gizmos.line(base, tip, color);
    let diamond = [Vec3::X, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Z, Vec3::X]
        .map(|direction| tip + direction * size * 0.25);
    gizmos.linestrip(diamond, color);
}

fn draw_circle(gizmos: &mut Gizmos, center: Vec3, radius: f32, color: Color) {
    const STEPS: usize = 72;
    gizmos.linestrip(
        (0..=STEPS).map(|step| {
            let (sin, cos) = (step as f32 / STEPS as f32 * TAU).sin_cos();
            center + Vec3::new(cos * radius, 0.0, sin * radius)
        }),
        color,
    );
}

fn draw_zone_outline(gizmos: &mut Gizmos<ZoneOutlineGizmos>, zone: StartZone) {
    let (lower, upper) = zone.bounds();
    let bottom = bevy_color(ZONE_RGB, 0.49);
    let top = bevy_color(ZONE_RGB, 1.0);
    let vertical = bevy_color(ZONE_RGB, 0.70);
    let outline = zone.outline();
    let point = |[x, y]: [f32; 2], z| to_world(Vec3::new(x, y, z));
    for (&from, &to) in outline.iter().zip(outline.iter().cycle().skip(1)) {
        let base = point(from, lower.z);
        let cap = point(from, upper.z);
        gizmos.line(base, point(to, lower.z), bottom);
        gizmos.line(cap, point(to, upper.z), top);
        gizmos.line(base, cap, vertical);
    }
}

pub(super) fn draw_markers(
    viewer: NonSendMut<Viewer>,
    mut gizmos: Gizmos,
    mut zone_gizmos: Gizmos<ZoneOutlineGizmos>,
) {
    if let (Some(base), Some(target)) = (viewer.target, viewer.target_position()) {
        pin(&mut gizmos, target, TARGET_RGB, 65.0);
        draw_circle(
            &mut gizmos,
            to_world(base) + Vec3::Y * 6.0,
            43.0,
            bevy_color(TARGET_RGB, 0.9),
        );
        if viewer.target_height > 0.0 {
            gizmos.line(
                to_world(base) + Vec3::Y * 6.0,
                to_world(target) + Vec3::Y * 4.0,
                bevy_color(TARGET_RGB, 0.64),
            );
        }
    }
    if let Some(launch) = viewer.launch {
        draw_zone_outline(&mut zone_gizmos, launch.zone);
        if let Some(exact) = launch.exact {
            pin(&mut gizmos, exact, LAUNCH_RGB, 56.0);
        }
    }
    let SearchState::Results(lineups) = &viewer.search else {
        return;
    };
    let active = viewer.selected;
    for (rank, lineup) in lineups.iter().take(PATH_RGB.len()).enumerate().rev() {
        let focus = active == Some(rank);
        if !viewer.show_all && !focus {
            continue;
        }
        let color = bevy_color(PATH_RGB[rank], if focus { 1.0 } else { 0.53 });
        gizmos.linestrip(lineup.trajectory.iter().copied().map(to_world), color);
        if focus {
            pin(&mut gizmos, lineup.start, PATH_RGB[rank], 45.0);
            draw_circle(
                &mut gizmos,
                to_world(lineup.endpoint) + Vec3::Y * 4.0,
                27.0,
                color,
            );
        }
    }
}
