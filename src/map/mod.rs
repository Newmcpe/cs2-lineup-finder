mod collision;
mod entities;
mod navigation;
mod render;
pub(crate) mod zones;

use std::{collections::HashMap, path::Path};

use anyhow::{Context, Result, ensure};
use bevy::math::Vec3;
use heatel::{Budget, kv3::Value, resource::Resource, source::DirSource, vpk::Vpk};

pub use render::{RenderBatch, load_render_map};

pub(crate) const MIRAGE_ID: &str = "de_mirage";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ContactKind {
    #[default]
    Solid,
    GrenadeClip,
    Sky,
    Ladder,
    Breakable {
        entity: u32,
        health: f32,
    },
}

#[derive(Debug)]
pub struct MapTriangle {
    pub vertices: [Vec3; 3],
    pub surface: String,
    pub contact: ContactKind,
}

#[derive(Debug)]
pub struct MapGeometry {
    pub name: String,
    pub triangles: Vec<MapTriangle>,
    pub player_clip: Vec<MapTriangle>,
    pub player_excluded: Vec<usize>,
    pub spawn_points: Vec<Vec3>,
    pub navigation: Vec<[Vec3; 3]>,
}

pub fn load_map(game_root: &Path, name: &str) -> Result<MapGeometry> {
    let (files, package) = open_map(game_root, name)?;
    let package_path = format!("maps/{name}.vpk");
    let physics = [
        format!("maps/{name}/world_physics.vmdl_c"),
        format!("maps/{name}/world_physics.vphys_c"),
    ]
    .into_iter()
    .find(|path| package.get(path).is_some())
    .with_context(|| format!("{package_path} has no world collision resource"))?;
    let bytes = package.read_file(&files, &physics)?;
    let resource = Resource::parse(&bytes).with_context(|| format!("reading {physics}"))?;
    let block = if resource.block(b"PHYS").is_some() {
        b"PHYS"
    } else {
        b"DATA"
    };
    let document = resource
        .kv3_in(block, &mut Budget::new(768 * 1024 * 1024))
        .context("world collision resource has no physics block")?
        .with_context(|| format!("decoding {physics}"))?;

    let base = match Vpk::open(&files, "pak01_dir.vpk") {
        Ok(package) => Some(package),
        Err(error) => {
            eprintln!("CS2 shared asset archive unavailable: {error:#}");
            None
        }
    };
    let surface_names = match base
        .as_ref()
        .map(|base| load_surfaces(base, &files))
        .transpose()
    {
        Ok(names) => names.unwrap_or_default(),
        Err(error) => {
            eprintln!("CS2 surface names unavailable: {error:#}");
            HashMap::new()
        }
    };
    let mut geometry = MapGeometry {
        name: name.to_owned(),
        triangles: Vec::new(),
        player_clip: Vec::new(),
        player_excluded: Vec::new(),
        spawn_points: Vec::new(),
        navigation: Vec::new(),
    };
    collision::append(&document.root, &surface_names, &mut geometry)
        .with_context(|| format!("reading {physics} geometry"))?;
    ensure!(
        !geometry.triangles.is_empty(),
        "{name} has no collision triangles"
    );
    entities::append(
        &package,
        base.as_ref(),
        &files,
        &surface_names,
        &mut geometry,
    )
    .with_context(|| format!("reading {name} entities"))?;

    if let Some(nav) = package.get(&format!("maps/{name}.nav")) {
        match package
            .read(&files, nav)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| navigation::triangles(&bytes))
        {
            Ok(triangles) => geometry.navigation = triangles,
            Err(error) => eprintln!("CS2 navigation data for {name} unavailable: {error:#}"),
        }
    }
    Ok(geometry)
}

fn open_map(game_root: &Path, name: &str) -> Result<(DirSource, Vpk)> {
    ensure!(
        !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'),
        "invalid map name {name:?}"
    );
    let game = game_root.join("game/csgo");
    let root = if game.is_dir() { &game } else { game_root };
    let files = DirSource::new(root);
    let package_path = format!("maps/{name}.vpk");
    let package = Vpk::open(&files, &package_path)
        .with_context(|| format!("opening {}", root.join(&package_path).display()))?;
    Ok((files, package))
}

fn load_surfaces(package: &Vpk, files: &DirSource) -> Result<HashMap<u32, String>> {
    let bytes = package.read_file(files, "surfaceproperties/surfaceproperties.vsurf_c")?;
    let resource = Resource::parse(&bytes)?;
    let data = resource
        .data()
        .context("surface properties have no DATA block")??;
    Ok(array(&data, "SurfacePropertiesList")
        .iter()
        .filter_map(|surface| {
            let name = surface.get("surfacePropertyName")?.as_str()?;
            let hash = u32::try_from(surface.get("m_nameHash")?.as_u64()?).ok()?;
            Some((hash, name.to_ascii_lowercase()))
        })
        .collect())
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(Value::as_array).unwrap_or_default()
}

fn vector(value: &Value) -> Option<Vec3> {
    let [x, y, z] = value.as_array()? else {
        return None;
    };
    let point = Vec3::new(x.as_f64()? as f32, y.as_f64()? as f32, z.as_f64()? as f32);
    point.is_finite().then_some(point)
}
