use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use bevy::math::{EulerRot, Quat, Vec3};
use heatel::{
    kv3::{Value, parse_text},
    resource::Resource,
    source::DirSource,
    vpk::Vpk,
    world::EntityLump,
};

use super::{ContactKind, MapGeometry, MapTriangle, collision, vector};

pub(super) fn append(
    package: &Vpk,
    base: Option<&Vpk>,
    files: &DirSource,
    surfaces: &HashMap<u32, String>,
    geometry: &mut MapGeometry,
) -> Result<()> {
    let mut next_entity = 0u32;
    for entry in package.entries().filter(|entry| entry.ext() == "vents_c") {
        let bytes = package.read(files, entry)?;
        let resource = Resource::parse(&bytes)?;
        let lump = EntityLump::read(&resource).with_context(|| entry.path())?;
        for entity in &lump.entities {
            // The import order gives each placement its own key, even if models are shared.
            let entity_id = next_entity;
            next_entity = next_entity
                .checked_add(1)
                .context("too many map entities")?;
            let Some(class) = string(entity, "classname") else {
                continue;
            };
            if matches!(
                class,
                "info_player_terrorist" | "info_player_counterterrorist"
            ) && entity.get("enabled").and_then(Value::as_bool) != Some(false)
                && let Some(point) = entity_vector(entity, "origin")
            {
                geometry.spawn_points.push(point);
            }
            if is_collidable(entity, class)
                && let Some(model) = string(entity, "model").filter(|model| !model.is_empty())
            {
                let path = format!("{model}_c");
                let archive = if package.get(&path).is_some() {
                    Some(package)
                } else {
                    base
                };
                if let Some(archive) = archive {
                    append_model(archive, files, &path, entity, entity_id, surfaces, geometry)
                        .with_context(|| format!("decoding collision for {path}"))?;
                }
            }
        }
    }
    Ok(())
}

fn is_collidable(entity: &Value, class: &str) -> bool {
    if string(entity, "parentname").is_some_and(|parent| !parent.is_empty()) {
        return false;
    }
    let disabled = entity.get("StartDisabled").and_then(Value::as_bool) == Some(true);
    match class {
        "func_brush" => match integer(entity, "Solidity") {
            Some(0) => !disabled,
            Some(2) => true,
            _ => false,
        },
        "prop_dynamic" | "prop_dynamic_override" => {
            !disabled && integer(entity, "solid") == Some(6)
        }
        "func_breakable" => !disabled,
        _ => false,
    }
}

fn append_model(
    archive: &Vpk,
    files: &DirSource,
    path: &str,
    entity: &Value,
    entity_id: u32,
    surfaces: &HashMap<u32, String>,
    geometry: &mut MapGeometry,
) -> Result<()> {
    let Some(entry) = archive.get(path) else {
        return Ok(());
    };
    let bytes = archive.read(files, entry)?;
    let resource = Resource::parse(&bytes)?;
    let Some(physics) = resource.kv3(b"PHYS").transpose()? else {
        return Ok(());
    };
    let breakable = breakable_health(&resource, entity)?.map(|health| ContactKind::Breakable {
        entity: entity_id,
        health,
    });
    let (origin, scale, rotation) = entity_pose(entity);
    ensure!(
        scale.abs().min_element() > f32::EPSILON,
        "entity has singular scale"
    );
    let first_grenade = geometry.triangles.len();
    let first_player = geometry.player_clip.len();
    collision::append(&physics.root, surfaces, geometry)?;
    for triangle in geometry.triangles[first_grenade..]
        .iter_mut()
        .chain(&mut geometry.player_clip[first_player..])
    {
        place_triangle(triangle, origin, scale, rotation);
        if let Some(contact) = breakable {
            triangle.contact = contact;
        }
    }
    Ok(())
}

fn breakable_health(resource: &Resource, entity: &Value) -> Result<Option<f32>> {
    let health = |value: &Value| {
        let health = value.as_f64()? as f32;
        (health.is_finite() && health > 0.0).then_some(health)
    };
    let authored = entity.get("health").and_then(health);
    match string(entity, "classname") {
        Some("func_breakable") => Ok(authored),
        Some("prop_dynamic" | "prop_dynamic_override") => {
            if authored.is_some() {
                return Ok(authored);
            }
            let Some(model) = resource.data().transpose()? else {
                return Ok(None);
            };
            let embedded = model
                .get("m_modelInfo")
                .and_then(|info| string(info, "m_keyValueText"));
            let Some(embedded) = embedded.filter(|text| !text.is_empty()) else {
                return Ok(None);
            };
            let model_keys = parse_text(embedded.as_bytes()).context("decoding model prop data")?;
            Ok(model_keys
                .root
                .get("prop_data")
                .and_then(|prop| prop.get("health"))
                .and_then(health))
        }
        _ => Ok(None),
    }
}

pub(super) fn entity_pose(entity: &Value) -> (Vec3, Vec3, Quat) {
    let origin = entity_vector(entity, "origin").unwrap_or_default();
    let scale = entity_vector(entity, "scales").unwrap_or(Vec3::ONE);
    let angles = entity_vector(entity, "angles").unwrap_or_default();
    let rotation = Quat::from_euler(
        EulerRot::ZYX,
        angles.y.to_radians(),
        angles.x.to_radians(),
        angles.z.to_radians(),
    );
    (origin, scale, rotation)
}

fn place_triangle(triangle: &mut MapTriangle, origin: Vec3, scale: Vec3, rotation: Quat) {
    triangle.vertices = triangle
        .vertices
        .map(|vertex| origin + rotation * (scale * vertex));
    if scale.x * scale.y * scale.z < 0.0 {
        triangle.vertices.swap(1, 2);
    }
}

fn entity_vector(entity: &Value, key: &str) -> Option<Vec3> {
    vector(entity.get(key)?)
}

fn string<'a>(entity: &'a Value, key: &str) -> Option<&'a str> {
    entity.get(key)?.as_str()
}

fn integer(entity: &Value, key: &str) -> Option<i64> {
    entity.get(key)?.as_i64()
}
