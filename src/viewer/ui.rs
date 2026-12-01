use std::fmt::Display;

use bevy::{prelude::*, window::PrimaryWindow};
use bevy_egui::{EguiContexts, egui};
use egui::{
    Align, Align2, Button, Color32, Context, FontFamily, FontId, Frame, Id, LayerId, Layout,
    Margin, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};

use crate::{
    map::{MIRAGE_ID, zones::StartZone},
    physics::{Grenade, ThrowStrength, ThrowStyle},
    search::Lineup,
};

use super::{
    MapState, PickMode, SearchState, Viewer,
    scene::{
        LAUNCH_RGB, MapCamera, MapViewport, OrbitCamera, PATH_RGB, TARGET_RGB, ViewMode,
        ViewPreset, WorldCamera, ZONE_RGB,
    },
};

const SHELL: Color32 = Color32::from_rgb(24, 28, 34);
const RAIL: Color32 = Color32::from_rgb(30, 34, 40);
const CONTROL: Color32 = Color32::from_rgb(38, 43, 50);
const HOVER: Color32 = Color32::from_rgb(48, 54, 62);
const STROKE: Color32 = Color32::from_rgb(58, 66, 75);
const INK: Color32 = Color32::from_rgb(230, 234, 238);
const SECONDARY: Color32 = Color32::from_rgb(176, 186, 197);
const MUTED: Color32 = Color32::from_rgb(148, 160, 175);
const ACCENT: Color32 = rgb(TARGET_RGB);
const ACCENT_FILL: Color32 = Color32::from_rgb(68, 50, 31);
const BAD: Color32 = Color32::from_rgb(255, 153, 149);
const GOOD: Color32 = Color32::from_rgb(130, 216, 184);

pub(super) fn draw(
    mut contexts: EguiContexts,
    mut setup_done: Local<bool>,
    mut viewer: NonSendMut<Viewer>,
    mut rig: ResMut<MapCamera>,
    mut viewport: ResMut<MapViewport>,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &GlobalTransform), With<WorldCamera>>,
) -> bevy::prelude::Result {
    let ctx = contexts.ctx_mut()?;
    if !*setup_done {
        configure_style(ctx);
        *setup_done = true;
        ctx.request_repaint();
        return Ok(());
    }
    let content = ctx.content_rect();
    let mut root = Ui::new(
        ctx.clone(),
        Id::new("mirage lineups"),
        UiBuilder::new()
            .layer_id(LayerId::background())
            .max_rect(content),
    );

    egui::Panel::top("map header")
        .exact_size(70.0)
        .frame(
            Frame::new()
                .fill(SHELL)
                .inner_margin(Margin::symmetric(24, 11)),
        )
        .show(&mut root, |ui| header(ui, &viewer.map));
    egui::Panel::bottom("map controls")
        .exact_size(38.0)
        .frame(
            Frame::new()
                .fill(SHELL)
                .inner_margin(Margin::symmetric(24, 7)),
        )
        .show(&mut root, |ui| footer(ui, viewer.pick_mode, rig.mode));
    egui::Panel::right("search rail")
        .resizable(false)
        .exact_size((content.width() * 0.285).clamp(324.0, 384.0))
        .frame(
            Frame::new()
                .fill(RAIL)
                .inner_margin(Margin::symmetric(20, 18)),
        )
        .show(&mut root, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    let ready = viewer.ready_map().is_some();
                    ui.add_enabled_ui(ready, |ui| search_controls(ui, &mut viewer, &mut rig));
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(8.0);
                    results(ui, &mut viewer);
                });
        });

    egui::CentralPanel::default()
        .frame(Frame::NONE)
        .show(&mut root, |ui| {
            let rect = ui.available_rect_before_wrap();
            let response = ui.allocate_rect(rect, Sense::click_and_drag());
            let physical_scale = ctx.pixels_per_point();
            let physical = |point: Pos2| {
                UVec2::new(
                    (point.x * physical_scale).round().max(0.0) as u32,
                    (point.y * physical_scale).round().max(0.0) as u32,
                )
            };
            viewport.physical_position = physical(rect.min);
            viewport.physical_size = physical(rect.max).saturating_sub(viewport.physical_position);

            if viewer.ready_map().is_some() {
                let logical_scale = physical_scale / window.scale_factor();
                handle_scene_input(&response, &mut viewer, &mut rig, *camera, logical_scale);
                scene_controls(ui, rect, &viewer, &mut rig);
            } else {
                scene_placeholder(ui.painter(), rect, &viewer.map);
            }
        });
    Ok(())
}

fn configure_style(ctx: &Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut style = egui::Style::default();
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 5.0);
    style.spacing.interact_size.y = 32.0;
    style.spacing.slider_width = 120.0;
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = SHELL;
    visuals.window_fill = RAIL;
    visuals.extreme_bg_color = SHELL;
    visuals.override_text_color = Some(INK);
    visuals.selection.bg_fill = ACCENT_FILL;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, STROKE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, SECONDARY);
    for (widget, background, foreground) in [
        (&mut visuals.widgets.inactive, CONTROL, INK),
        (&mut visuals.widgets.hovered, HOVER, INK),
        (&mut visuals.widgets.active, ACCENT_FILL, ACCENT),
        (&mut visuals.widgets.open, CONTROL, ACCENT),
    ] {
        widget.bg_fill = background;
        widget.weak_bg_fill = background;
        widget.bg_stroke = Stroke::new(1.0, STROKE);
        widget.fg_stroke = Stroke::new(1.0, foreground);
        widget.corner_radius = 5.into();
        widget.expansion = 0.0;
    }
    style.visuals = visuals;
    ctx.set_style_of(egui::Theme::Dark, style);
    let mut fonts = egui::FontDefinitions::default();
    let mut headings = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some(font_file) = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .map(|windir| windir.join("Fonts/bahnschrift.ttf"))
        && let Ok(font) = std::fs::read(font_file)
    {
        let name = "Mirage Heading".to_owned();
        fonts
            .font_data
            .insert(name.clone(), egui::FontData::from_owned(font).into());
        headings.insert(0, name);
    }
    fonts.families.insert(heading_family(), headings);
    ctx.set_fonts(fonts);
}

fn heading_family() -> FontFamily {
    FontFamily::Name("mirage title".into())
}

fn heading(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text)
        .font(FontId::new(size, heading_family()))
        .color(INK)
}

fn mono(text: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(text)
        .font(FontId::monospace(size))
        .color(color)
}

const fn rgb(color: [u8; 3]) -> Color32 {
    let [r, g, b] = color;
    Color32::from_rgb(r, g, b)
}

fn header(ui: &mut Ui, map: &MapState) {
    ui.horizontal_centered(|ui| {
        let (mark, _) = ui.allocate_exact_size(vec2(42.0, 40.0), Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(mark, 8.0, ACCENT_FILL);
        painter.rect_stroke(
            mark,
            8.0,
            Stroke::new(1.0, ACCENT.gamma_multiply(0.48)),
            StrokeKind::Inside,
        );
        let curve = (0..=20)
            .map(|step| {
                let x = step as f32 / 20.0;
                mark.left_top() + vec2(8.0 + 26.0 * x, 29.0 - 19.0 * 4.0 * x * (1.0 - x) - 5.0 * x)
            })
            .collect();
        painter.add(egui::Shape::line(curve, Stroke::new(1.8, ACCENT)));
        painter.circle_filled(mark.left_top() + vec2(34.0, 24.0), 2.7, ACCENT);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(heading("Mirage Lineup Finder", 25.0));
            ui.label(mono(MIRAGE_ID, 12.0, MUTED));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (status, tint) = match map {
                MapState::Loading(_) => ("Reading installed map", ACCENT),
                MapState::Ready(_) => ("Local practice", GOOD),
                MapState::Failed(_) => ("Map unavailable", BAD),
            };
            ui.label(mono(status, 12.0, SECONDARY));
            let (dot, _) = ui.allocate_exact_size(vec2(7.0, 7.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.0, tint);
        });
    });
}

fn footer(ui: &mut Ui, mode: PickMode, view_mode: ViewMode) {
    ui.horizontal_centered(|ui| {
        let pick = match mode {
            PickMode::Target => Some("Set target"),
            PickMode::ExactStart => Some("Set exact start"),
            PickMode::Orbit => None,
        };
        let viewport_controls: &[(&str, &str)] = match view_mode {
            ViewMode::Fly => &[
                ("Right drag", "Look"),
                ("WASD", "Fly"),
                ("Q / E", "Down / up"),
                ("Shift", "Faster"),
                ("Wheel", "Speed"),
                ("Home", "Reset"),
            ],
            ViewMode::Overview => &[
                ("Drag", "Orbit"),
                ("Shift + drag", "Pan"),
                ("Scroll", "Zoom"),
                ("Home", "Fit"),
            ],
        };
        let controls = pick
            .into_iter()
            .map(|action| ("Click", action))
            .chain(viewport_controls.iter().copied());
        for (key, action) in controls {
            ui.label(mono(key, 11.0, INK));
            ui.label(RichText::new(action).size(12.0).color(MUTED));
            ui.add_space(10.0);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(mono("CS2  /  SOURCE UNITS", 11.0, MUTED));
        });
    });
}

fn point_control(
    ui: &mut Ui,
    label: &str,
    value: Option<Vec3>,
    caption: &str,
    active: bool,
    color: Color32,
) -> (bool, bool) {
    ui.label(RichText::new(label).size(13.0).color(SECONDARY));
    let mut clear = false;
    let set = ui
        .horizontal(|ui| {
            let value_text = match value {
                Some(point) => format!("{:.0}, {:.0}, {:.0}", point.x, point.y, point.z),
                None => caption.to_owned(),
            };
            let caption = if active {
                "Click the map".to_owned()
            } else {
                value_text
            };
            let button = Button::new(mono(caption, 12.0, color))
                .selected(active)
                .min_size(vec2(
                    if value.is_some() {
                        ui.available_width() - 61.0
                    } else {
                        ui.available_width()
                    },
                    34.0,
                ));
            let set = ui
                .add(button)
                .on_hover_text(if value.is_some() {
                    "Choose a different point on the map"
                } else {
                    "Choose a point on the map"
                })
                .clicked();
            if value.is_some() {
                clear = ui.button("Clear").clicked();
            }
            set
        })
        .inner;
    (set, clear)
}

fn search_controls(ui: &mut Ui, viewer: &mut Viewer, rig: &mut MapCamera) {
    ui.label(heading("Throw setup", 23.0));
    ui.add_space(4.0);
    launch_controls(ui, viewer, rig);
    let (set, clear) = point_control(
        ui,
        "Target",
        viewer.target_position(),
        "Set landing point",
        viewer.pick_mode == PickMode::Target,
        ACCENT,
    );
    if set {
        viewer.select_mode(PickMode::Target);
    }
    if clear {
        viewer.target = None;
        viewer.target_height = 0.0;
        viewer.pick_mode = PickMode::Target;
        viewer.pick_feedback = None;
        viewer.invalidate_results();
    }
    if viewer.target.is_some()
        && ui
            .add(
                egui::Slider::new(&mut viewer.target_height, 0.0..=256.0)
                    .step_by(1.0)
                    .suffix(" u")
                    .text("Target height"),
            )
            .on_hover_text("Height above the clicked surface for an airburst target.")
            .changed()
    {
        viewer.invalidate_results();
    }
    ui.add_space(3.0);
    ui.label(RichText::new("Grenade").size(13.0).color(SECONDARY));
    let prior_grenade = viewer.grenade;
    egui::ComboBox::from_id_salt("grenade type")
        .width(ui.available_width())
        .selected_text(viewer.grenade.to_string())
        .show_ui(ui, |ui| {
            for grenade in Grenade::ALL {
                ui.selectable_value(&mut viewer.grenade, grenade, grenade.to_string());
            }
        });
    let prior = (viewer.style, viewer.strength);
    ui.columns(2, |columns| {
        filter(
            &mut columns[0],
            "Throw style",
            &mut viewer.style,
            ThrowStyle::ALL,
        );
        filter(
            &mut columns[1],
            "Strength",
            &mut viewer.strength,
            ThrowStrength::ALL,
        );
    });
    if viewer.grenade != prior_grenade || (viewer.style, viewer.strength) != prior {
        viewer.invalidate_results();
    }
    ui.add_space(5.0);
    let running = matches!(viewer.search, SearchState::Running(_));
    let available = viewer.can_search();
    let primary = Button::new(
        RichText::new(if running {
            "Cancel search"
        } else {
            "Find lineups"
        })
        .strong()
        .color(if running { INK } else { SHELL }),
    )
    .fill(if running { CONTROL } else { ACCENT })
    .min_size(vec2(ui.available_width(), 42.0));
    if ui.add_enabled(available || running, primary).clicked() {
        if running {
            viewer.invalidate_results();
        } else {
            viewer.begin_search();
        }
    }
}

fn launch_controls(ui: &mut Ui, viewer: &mut Viewer, rig: &mut MapCamera) {
    ui.label(
        RichText::new("Launch zone · required")
            .size(13.0)
            .color(SECONDARY),
    );
    let original_zone = viewer.launch.map(|launch| launch.zone);
    let mut selected = original_zone;
    ui.horizontal(|ui| {
        let caption =
            original_zone.map_or_else(|| "Choose a Mirage callout".into(), |zone| zone.to_string());
        let color = if original_zone.is_some() {
            rgb(ZONE_RGB)
        } else {
            INK
        };
        egui::ComboBox::from_id_salt("mirage launch zone")
            .width((ui.available_width() - 92.0).max(100.0))
            .selected_text(RichText::new(caption).color(color))
            .show_ui(ui, |ui| {
                for &zone in StartZone::ALL.iter() {
                    ui.selectable_value(&mut selected, Some(zone), zone.to_string());
                }
            });
        if ui
            .add_enabled(selected.is_some(), Button::new("View zone"))
            .on_hover_text("Move the camera to the selected launch zone")
            .clicked()
            && let (Some(zone), Some(map)) = (selected, viewer.ready_map())
        {
            rig.jump_to_zone(zone, map);
        }
    });
    if let Some(zone) = selected
        && selected != original_zone
    {
        viewer.choose_zone(zone);
        if rig.mode == ViewMode::Fly
            && let Some(map) = viewer.ready_map()
        {
            rig.jump_to_zone(zone, map);
        }
    }
    if let Some(launch) = viewer.launch {
        let (set, clear) = point_control(
            ui,
            "Exact start · optional",
            launch.exact,
            "Set exact start",
            viewer.pick_mode == PickMode::ExactStart,
            rgb(LAUNCH_RGB),
        );
        if set {
            viewer.select_mode(PickMode::ExactStart);
        }
        if clear {
            viewer.clear_exact_start();
        }
    }
}

fn filter<T: Copy + Display + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut Option<T>,
    all: impl IntoIterator<Item = T>,
) {
    ui.label(RichText::new(label).size(13.0).color(SECONDARY));
    let selected = value.map_or_else(|| "Any".into(), |choice| choice.to_string());
    egui::ComboBox::from_id_salt(label)
        .width(ui.available_width())
        .selected_text(selected)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, None, "Any");
            for option in all {
                ui.selectable_value(value, Some(option), option.to_string());
            }
        });
}

fn results(ui: &mut Ui, viewer: &mut Viewer) {
    ui.label(heading("Lineups", 23.0));
    match &viewer.map {
        MapState::Loading(_) => {
            ui.label(RichText::new("Preparing Mirage for search.").color(MUTED));
            return;
        }
        MapState::Failed(error) => {
            ui.label(RichText::new(error).color(BAD));
            if ui.button("Retry map load").clicked() {
                viewer.reload_map();
            }
            return;
        }
        MapState::Ready(_) => {}
    }
    match &viewer.search {
        SearchState::Idle => {
            let hint = match (viewer.launch, viewer.target) {
                (None, _) => "Choose a launch zone to narrow the search.",
                (Some(_), None) => "Pick where the grenade should land.",
                (Some(_), Some(_)) => "Run a search to compare trajectories by landing distance.",
            };
            ui.label(RichText::new(hint).color(MUTED));
        }
        SearchState::Running(job) => {
            let progress = job.progress();
            let label = viewer.launch.map_or_else(
                || "Simulating grenade throws…".into(),
                |launch| format!("Searching {}…", launch.zone),
            );
            ui.label(RichText::new(label).color(SECONDARY));
            ui.add(
                egui::ProgressBar::new(progress.fraction())
                    .show_percentage()
                    .fill(ACCENT),
            );
        }
        SearchState::Failed(error) => {
            ui.label(RichText::new(error).color(BAD));
        }
        SearchState::Results(lineups) if lineups.is_empty() => {
            let label = viewer.launch.map_or_else(
                || "No viable throws found.".into(),
                |launch| format!("No viable throws from {}.", launch.zone),
            );
            ui.label(RichText::new(label).color(INK));
            let hint = if viewer.launch.is_some_and(|launch| launch.exact.is_some()) {
                "Clear the exact start to search the whole zone."
            } else {
                "Move the target, choose another zone, or allow more throw styles."
            };
            ui.label(RichText::new(hint).color(MUTED));
        }
        SearchState::Results(lineups) => {
            if let Some(launch) = viewer.launch {
                let scope = if launch.exact.is_some() {
                    " · exact start"
                } else {
                    ""
                };
                ui.label(mono(
                    format!("From {}{scope}", launch.zone),
                    12.0,
                    rgb(ZONE_RGB),
                ));
            }
            ui.horizontal(|ui| {
                ui.label(mono("SIMULATED MISS", 10.0, MUTED)).on_hover_text(
                    "Jump throws show the largest miss around CS2's delayed jump snapshot.",
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.checkbox(&mut viewer.show_all, "Show all paths");
                });
            });
            let now = ui.input(|input| input.time);
            for (rank, lineup) in lineups.iter().take(PATH_RGB.len()).enumerate() {
                let selected = viewer.selected == Some(rank);
                let copied = viewer
                    .copy_feedback
                    .is_some_and(|(index, until)| index == rank && now < until);
                let (choose, copy) = lineup_card(ui, rank, lineup, selected, copied);
                if choose {
                    viewer.selected = Some(rank);
                }
                if copy {
                    ui.ctx().copy_text(lineup.command());
                    viewer.copy_feedback = Some((rank, now + 2.3));
                }
            }
        }
    }
}

fn lineup_card(
    ui: &mut Ui,
    rank: usize,
    lineup: &Lineup,
    selected: bool,
    copied: bool,
) -> (bool, bool) {
    let color = rgb(PATH_RGB[rank]);
    Frame::new()
        .inner_margin(Margin::symmetric(11, 8))
        .corner_radius(7)
        .fill(if selected { CONTROL } else { RAIL })
        .stroke(Stroke::new(
            1.0,
            if selected {
                color.gamma_multiply(0.5)
            } else {
                STROKE
            },
        ))
        .show(ui, |ui| {
            let title = format!("{:02}   {}", rank + 1, lineup.style);
            let label = RichText::new(title).strong().size(15.0).color(color);
            let distance = mono(format!("{:.1} u", lineup.deviation), 13.0, INK);
            let button = Button::new(label)
                .right_text(distance)
                .frame_when_inactive(false)
                .min_size(vec2(ui.available_width(), 32.0));
            let choose = ui
                .add(button)
                .on_hover_text("Highlight this trajectory")
                .clicked();
            ui.label(mono(
                format!(
                    "{}  ·  {}  ·  {} bounce{}  ·  {:.2} s",
                    lineup.grenade,
                    lineup.strength,
                    lineup.bounces,
                    if lineup.bounces == 1 { "" } else { "s" },
                    lineup.flight_seconds
                ),
                11.0,
                MUTED,
            ));
            let copy = selected && lineup_detail(ui, lineup, copied);
            (choose, copy)
        })
        .inner
}

fn lineup_detail(ui: &mut Ui, lineup: &Lineup, copied: bool) -> bool {
    ui.label(mono(
        format!(
            "Start {:.1}, {:.1}, {:.1}",
            lineup.start.x, lineup.start.y, lineup.start.z
        ),
        11.0,
        SECONDARY,
    ));
    ui.label(mono(
        format!("Pitch {:+.2}°    Yaw {:+.2}°", lineup.pitch, lineup.yaw),
        11.0,
        SECONDARY,
    ));
    let instructions = ui.label(
        RichText::new(&lineup.instruction)
            .size(13.0)
            .color(SECONDARY),
    );
    if !lineup.style.is_jump() {
        instructions.on_hover_text(format!("Release timing: {}", lineup.timing));
    }
    ui.add_sized(
        [ui.available_width(), 32.0],
        Button::new(if copied {
            "Copied to clipboard"
        } else {
            "Copy practice command"
        }),
    )
    .on_hover_text("Paste into the CS2 console in a local practice match with sv_cheats enabled.")
    .clicked()
}

fn handle_scene_input(
    response: &Response,
    viewer: &mut Viewer,
    rig: &mut MapCamera,
    (camera, camera_transform): (&Camera, &GlobalTransform),
    logical_scale: f32,
) {
    let ctx = &response.ctx;
    let (delta, wheel, shift, home, escape, enter) = ctx.input(|input| {
        (
            input.pointer.delta(),
            input.smooth_scroll_delta.y,
            input.modifiers.shift,
            input.key_pressed(egui::Key::Home),
            input.key_pressed(egui::Key::Escape),
            input.key_pressed(egui::Key::Enter),
        )
    });
    let keyboard = response.has_focus() || !ctx.egui_wants_keyboard_input();
    if home && keyboard {
        rig.reset();
    }
    if enter && keyboard && viewer.can_search() && !matches!(viewer.search, SearchState::Running(_))
    {
        viewer.begin_search();
    }
    if escape {
        viewer.pick_mode = PickMode::Orbit;
        viewer.pick_feedback = None;
    }
    let motion = Vec2::new(delta.x, delta.y);
    let dragged = match rig.mode {
        ViewMode::Fly => fly_input(response, rig, motion, wheel, keyboard, shift),
        ViewMode::Overview => orbit_input(response, &mut rig.orbit, motion, wheel, shift),
    };
    if response.hovered() {
        ctx.set_cursor_icon(if viewer.pick_mode == PickMode::Orbit {
            egui::CursorIcon::Default
        } else {
            egui::CursorIcon::Crosshair
        });
    }
    if dragged {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    if viewer.pick_mode != PickMode::Orbit
        && response.clicked_by(egui::PointerButton::Primary)
        && let Some(position) = response.interact_pointer_pos()
    {
        let logical_position = Vec2::new(position.x, position.y) * logical_scale;
        let picked = camera
            .viewport_to_world(camera_transform, logical_position)
            .ok()
            .and_then(|ray| viewer.ready_map().and_then(|map| map.pick(ray)));
        if let Some(point) = picked {
            viewer.place(point);
        } else {
            viewer.pick_feedback = Some("Click a visible map surface.".into());
        }
    }
}

fn fly_input(
    response: &Response,
    rig: &mut MapCamera,
    motion: Vec2,
    wheel: f32,
    keyboard: bool,
    fast: bool,
) -> bool {
    let look = response.dragged_by(egui::PointerButton::Secondary);
    if look {
        response.request_focus();
        rig.fly.look(motion);
    }
    if response.hovered() && wheel != 0.0 {
        rig.fly.change_speed(wheel);
    }
    if keyboard || look {
        let (direction, seconds) = response.ctx.input(|input| {
            use egui::Key::{A, D, E, Q, S, Space, W};
            let pressed = |key| input.key_down(key);
            let axis = |positive: bool, negative: bool| {
                f32::from(u8::from(positive)) - f32::from(u8::from(negative))
            };
            let direction = Vec3::new(
                axis(pressed(D), pressed(A)),
                axis(
                    pressed(E) || pressed(Space),
                    pressed(Q) || input.modifiers.ctrl,
                ),
                axis(pressed(W), pressed(S)),
            );
            (direction, input.stable_dt.min(0.05))
        });
        if direction != Vec3::ZERO {
            rig.fly.move_by(direction, seconds, fast);
            response.ctx.request_repaint();
        }
    }
    look
}

fn orbit_input(
    response: &Response,
    orbit: &mut OrbitCamera,
    motion: Vec2,
    zoom: f32,
    shift: bool,
) -> bool {
    use egui::PointerButton::{Middle, Primary, Secondary};
    let pan = response.dragged_by(Middle) || (shift && response.dragged_by(Primary));
    let rotate = response.dragged_by(Secondary) || response.dragged_by(Primary);
    if pan {
        let transform = orbit.transform();
        let units_per_point = orbit.distance * 0.82 / response.rect.height().max(1.0);
        orbit.target += (transform.right().as_vec3() * -motion.x
            + transform.up().as_vec3() * motion.y)
            * units_per_point;
    } else if rotate {
        orbit.yaw -= motion.x * 0.006;
        orbit.pitch = (orbit.pitch + motion.y * 0.006).clamp(-0.55, 1.54);
    }
    if response.hovered() && zoom != 0.0 {
        orbit.zoom(zoom);
    }
    pan || rotate
}

fn scene_controls(ui: &mut Ui, rect: Rect, viewer: &Viewer, rig: &mut MapCamera) {
    let painter = ui.painter();
    let (label, color) = match viewer.pick_mode {
        PickMode::Target => ("Click a surface to set the target".into(), ACCENT),
        PickMode::ExactStart => (
            viewer.launch.map_or_else(String::new, |launch| {
                format!("Click a floor inside {}", launch.zone)
            }),
            rgb(LAUNCH_RGB),
        ),
        PickMode::Orbit => (String::new(), MUTED),
    };
    let inset = vec2(20.0, 17.0);
    let corner = rect.left_top() + inset;
    if !label.is_empty() {
        let galley = painter.layout_no_wrap(label, FontId::proportional(14.0), color);
        let box_rect = Rect::from_min_size(corner, galley.size() + vec2(30.0, 18.0));
        painter.rect_filled(box_rect, 6.0, SHELL);
        painter.rect_stroke(box_rect, 6.0, Stroke::new(1.0, STROKE), StrokeKind::Inside);
        painter.galley(corner + vec2(15.0, 9.0), galley, color);
    }
    if let Some(feedback) = &viewer.pick_feedback {
        painter.text(
            corner + vec2(0.0, 47.0),
            Align2::LEFT_TOP,
            feedback,
            FontId::proportional(14.0),
            BAD,
        );
    }
    let action_rect = Rect::from_min_max(
        rect.right_bottom() - vec2(348.0, 56.0),
        rect.right_bottom() - vec2(20.0, 20.0),
    );
    let mut actions = ui.new_child(
        UiBuilder::new()
            .max_rect(action_rect)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let (reset_label, switch_label) = match rig.mode {
        ViewMode::Fly => ("Reset view", "Overview"),
        ViewMode::Overview => ("Fit map", "Fly view"),
    };
    if actions
        .add(Button::new(reset_label).fill(SHELL))
        .on_hover_text("Reset the camera (Home)")
        .clicked()
    {
        rig.reset();
    }
    if actions.add(Button::new(switch_label).fill(SHELL)).clicked() {
        rig.mode = match rig.mode {
            ViewMode::Fly => ViewMode::Overview,
            ViewMode::Overview => ViewMode::Fly,
        };
    }
    if rig.mode == ViewMode::Fly {
        let mut selected = None;
        egui::ComboBox::from_id_salt("fly view preset")
            .width(105.0)
            .selected_text(rig.home_label())
            .show_ui(&mut actions, |ui| {
                for preset in ViewPreset::ALL {
                    if ui
                        .selectable_label(rig.preset_active(preset), preset.label())
                        .clicked()
                    {
                        selected = Some(preset);
                        ui.close();
                    }
                }
            });
        if let Some(selected) = selected {
            rig.jump_to(selected);
        }
    }
    compass(
        ui.painter(),
        rect.left_bottom() + vec2(47.0, -45.0),
        rig.transform(),
    );
}

fn compass(painter: &egui::Painter, origin: Pos2, camera: Transform) {
    let inverse = camera.rotation.inverse();
    painter.circle_filled(origin, 29.0, SHELL.gamma_multiply(0.87));
    painter.circle_stroke(origin, 29.0, Stroke::new(1.0, STROKE));
    for (axis, label, tint) in [
        (Vec3::X, "X", ACCENT),
        (Vec3::NEG_Z, "Y", Color32::from_rgb(151, 198, 174)),
        (Vec3::Y, "Z", Color32::from_rgb(155, 180, 241)),
    ] {
        let view = inverse * axis;
        let projected = vec2(view.x, -view.y);
        painter.line_segment([origin, origin + projected * 19.0], Stroke::new(1.25, tint));
        painter.text(
            origin + projected * 24.0,
            Align2::CENTER_CENTER,
            label,
            FontId::monospace(9.0),
            tint,
        );
    }
    painter.circle_filled(origin, 1.5, INK);
}

fn scene_placeholder(painter: &egui::Painter, rect: Rect, map: &MapState) {
    painter.rect_filled(rect, 0.0, Color32::from_rgb(18, 22, 27));
    let center = rect.center();
    let edge = STROKE.gamma_multiply(0.66);
    for offset in [-96.0, -48.0, 0.0, 48.0, 96.0] {
        painter.line_segment(
            [center + vec2(offset, -96.0), center + vec2(offset, 96.0)],
            Stroke::new(1.0, edge),
        );
        painter.line_segment(
            [center + vec2(-96.0, offset), center + vec2(96.0, offset)],
            Stroke::new(1.0, edge),
        );
    }
    let failed = matches!(map, MapState::Failed(_));
    let color = if failed { BAD } else { ACCENT };
    painter.circle_filled(center, 13.0, color.gamma_multiply(0.16));
    painter.circle_stroke(center, 13.0, Stroke::new(1.5, color));
    painter.circle_filled(center, 3.0, color);
    painter.text(
        pos2(center.x, center.y + 122.0),
        Align2::CENTER_TOP,
        if failed {
            "Mirage is unavailable"
        } else {
            "Loading Mirage"
        },
        FontId::new(20.0, heading_family()),
        INK,
    );
}
