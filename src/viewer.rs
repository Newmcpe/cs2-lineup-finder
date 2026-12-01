mod scene;
mod ui;

use std::{path::PathBuf, sync::mpsc, thread};

use bevy::{
    app::AppExit,
    prelude::*,
    render::{
        RenderPlugin,
        settings::{Backends, WgpuSettings},
    },
    window::{MonitorSelection, WindowPosition, WindowResolution},
};
use bevy_egui::{EguiGlobalSettings, EguiPlugin, EguiPrimaryContextPass};

use crate::{
    map::zones::StartZone,
    physics::{Grenade, ThrowStrength, ThrowStyle},
    search::{Lineup, SearchJob, SearchRequest},
};
use scene::{MapScene, PreparedMap};

pub fn run(game_root: PathBuf) -> AppExit {
    let mut app = App::new();
    let mut renderer = WgpuSettings::default();
    if cfg!(target_os = "windows") && Backends::from_env().is_none() {
        renderer.backends = Some(Backends::DX12);
    }
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "Mirage Lineup Finder".into(),
                    resolution: WindowResolution::new(1360, 810),
                    position: WindowPosition::Centered(MonitorSelection::Primary),
                    resize_constraints: bevy::window::WindowResizeConstraints {
                        min_width: 880.0,
                        min_height: 560.0,
                        ..default()
                    },
                    ..default()
                }),
                ..default()
            })
            .set(RenderPlugin {
                render_creation: renderer.into(),
                ..default()
            }),
    )
    .init_gizmo_group::<scene::ZoneOutlineGizmos>()
    .add_plugins(EguiPlugin {
        // Bindless textures caused alternating glyph rasterization on DX12.
        bindless_mode_array_size: None,
        ..default()
    })
    .insert_resource(EguiGlobalSettings {
        auto_create_primary_context: false,
        ..default()
    })
    .insert_resource(ClearColor(Color::srgb_u8(18, 22, 27)))
    .insert_non_send(Viewer::new(game_root))
    .init_resource::<scene::MapCamera>()
    .init_resource::<scene::MapViewport>()
    .add_systems(Startup, scene::setup)
    .add_systems(
        Update,
        (
            scene::poll_map,
            poll_search,
            scene::sync_camera,
            scene::draw_markers,
        )
            .chain(),
    )
    .add_systems(EguiPrimaryContextPass, ui::draw);
    app.run()
}

enum MapState {
    Loading(mpsc::Receiver<anyhow::Result<PreparedMap>>),
    Ready(MapScene),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickMode {
    Target,
    ExactStart,
    Orbit,
}

#[derive(Clone, Copy)]
struct LaunchSelection {
    zone: StartZone,
    exact: Option<Vec3>,
}

enum SearchState {
    Idle,
    Running(SearchJob),
    Results(Vec<Lineup>),
    Failed(String),
}

struct Viewer {
    game_root: PathBuf,
    map: MapState,
    target: Option<Vec3>,
    target_height: f32,
    launch: Option<LaunchSelection>,
    pick_mode: PickMode,
    grenade: Grenade,
    style: Option<ThrowStyle>,
    strength: Option<ThrowStrength>,
    search: SearchState,
    selected: Option<usize>,
    copy_feedback: Option<(usize, f64)>,
    show_all: bool,
    pick_feedback: Option<String>,
}

impl Viewer {
    fn new(game_root: PathBuf) -> Self {
        let map = load_on_thread(game_root.clone());
        Self {
            game_root,
            map,
            target: None,
            target_height: 0.0,
            launch: None,
            pick_mode: PickMode::Target,
            grenade: Grenade::Smoke,
            style: None,
            strength: None,
            search: SearchState::Idle,
            selected: None,
            copy_feedback: None,
            show_all: true,
            pick_feedback: None,
        }
    }

    fn ready_map(&self) -> Option<&MapScene> {
        match &self.map {
            MapState::Ready(map) => Some(map),
            _ => None,
        }
    }

    fn reload_map(&mut self) {
        self.map = load_on_thread(self.game_root.clone());
    }

    fn target_position(&self) -> Option<Vec3> {
        self.target.map(|base| base + Vec3::Z * self.target_height)
    }

    fn choose_zone(&mut self, zone: StartZone) {
        self.launch = Some(LaunchSelection { zone, exact: None });
        if self.target.is_none() && self.pick_mode == PickMode::Orbit {
            self.pick_mode = PickMode::Target;
        }
        self.pick_feedback = None;
        self.invalidate_results();
    }

    fn clear_exact_start(&mut self) {
        if let Some(launch) = &mut self.launch {
            launch.exact = None;
        }
        self.finish_placement();
    }

    fn can_search(&self) -> bool {
        self.ready_map().is_some() && self.target.is_some() && self.launch.is_some()
    }

    fn begin_search(&mut self) {
        let (Some(map), Some(target), Some(launch)) =
            (self.ready_map(), self.target_position(), self.launch)
        else {
            return;
        };
        let world = map.world.clone();
        let request = SearchRequest {
            target,
            zone: launch.zone,
            exact_start: launch.exact,
            grenade: self.grenade,
            style: self.style,
            strength: self.strength,
        };
        self.invalidate_results();
        self.search = match SearchJob::spawn(world, request) {
            Ok(job) => SearchState::Running(job),
            Err(error) => SearchState::Failed(format!("Could not start search. {error}")),
        };
        self.pick_mode = PickMode::Orbit;
    }

    fn invalidate_results(&mut self) {
        if let SearchState::Running(job) = &self.search {
            job.cancel();
        }
        self.search = SearchState::Idle;
        self.selected = None;
        self.copy_feedback = None;
    }

    fn select_mode(&mut self, mode: PickMode) {
        self.pick_mode = if self.pick_mode == mode {
            PickMode::Orbit
        } else {
            mode
        };
        self.pick_feedback = None;
    }

    fn place(&mut self, point: Vec3) {
        match self.pick_mode {
            PickMode::Target => self.target = Some(point),
            PickMode::ExactStart => {
                let Some(mut launch) = self.launch else {
                    return;
                };
                if !launch.zone.contains(point) {
                    self.pick_feedback = Some(format!("That point is outside {}.", launch.zone));
                    return;
                }
                let Some(ground) = self
                    .ready_map()
                    .and_then(|map| map.world.ground_below(point + Vec3::Z * 12.0, 24.0))
                else {
                    self.pick_feedback =
                        Some("Choose a walkable floor for the exact start.".into());
                    return;
                };
                if !launch.zone.contains(ground) {
                    self.pick_feedback = Some(format!("That floor is outside {}.", launch.zone));
                    return;
                }
                launch.exact = Some(ground);
                self.launch = Some(launch);
            }
            PickMode::Orbit => return,
        }
        self.finish_placement();
    }

    fn finish_placement(&mut self) {
        self.pick_mode = if self.target.is_some() {
            PickMode::Orbit
        } else {
            PickMode::Target
        };
        self.pick_feedback = None;
        self.invalidate_results();
    }
}

fn load_on_thread(game_root: PathBuf) -> MapState {
    let (sender, receiver) = mpsc::channel();
    match thread::Builder::new()
        .name("mirage-map-loader".into())
        .spawn(move || {
            let result = scene::prepare(&game_root);
            if sender.send(result).is_err() {
                debug!("Map viewer closed before map preparation finished");
            }
        }) {
        Ok(_) => MapState::Loading(receiver),
        Err(error) => MapState::Failed(format!("Could not start the map loader. {error}")),
    }
}

fn poll_search(mut viewer: NonSendMut<Viewer>) {
    let SearchState::Running(job) = &mut viewer.search else {
        return;
    };
    let Some(result) = job.try_result() else {
        return;
    };
    match result {
        Ok(lineups) => {
            viewer.selected = (!lineups.is_empty()).then_some(0);
            viewer.search = SearchState::Results(lineups);
        }
        Err(error) => viewer.search = SearchState::Failed(error.to_string()),
    }
}
