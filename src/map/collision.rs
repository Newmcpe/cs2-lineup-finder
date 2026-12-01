use std::collections::HashMap;

use anyhow::{Context, Result, bail, ensure};
use bevy::math::Vec3;
use heatel::kv3::Value;

use super::{ContactKind, MapGeometry, MapTriangle, array, vector};

#[derive(Clone, Copy)]
enum Collision {
    Solid { player: bool, ladder: bool },
    PlayerClip { ladder: bool },
    GrenadeClip,
    Sky,
    Ignore,
}

impl Collision {
    fn from_attributes(value: &Value) -> Self {
        let tags = value
            .get("m_InteractAsStrings")
            .or_else(|| value.get("m_PhysicsTagStrings"))
            .and_then(Value::as_array)
            .unwrap_or_default();
        let contains =
            |values: &[Value], tag: &str| values.iter().any(|value| value.as_str() == Some(tag));
        let ignored = array(value, "m_InteractExcludeStrings");
        let player = !contains(ignored, "player");
        let ladder = contains(tags, "ladder");
        if contains(tags, "sky") {
            Self::Sky
        } else if contains(tags, "csgo_grenadeclip") {
            Self::GrenadeClip
        } else if contains(ignored, "grenade") || contains(ignored, "csgo_grenade") {
            if player && contains(tags, "playerclip") {
                Self::PlayerClip { ladder }
            } else {
                Self::Ignore
            }
        } else if tags.is_empty() || contains(tags, "passbullets") || contains(tags, "window") {
            Self::Solid { player, ladder }
        } else if player && contains(tags, "playerclip") {
            Self::PlayerClip { ladder }
        } else {
            Self::Ignore
        }
    }

    fn append(self, geometry: &mut MapGeometry, vertices: [Vec3; 3], surface: &str) {
        if triangle_normal(vertices).length_squared() < 1e-10 {
            return;
        }
        let (surface, contact) = match self {
            Self::Solid { ladder, .. } => (surface, contact_kind(ladder, surface)),
            Self::PlayerClip { ladder } => ("playerclip", contact_kind(ladder, surface)),
            Self::GrenadeClip => ("grenadeclip", ContactKind::GrenadeClip),
            Self::Sky => ("sky", ContactKind::Sky),
            Self::Ignore => return,
        };
        let triangle = MapTriangle {
            vertices,
            surface: surface.to_owned(),
            contact,
        };
        if matches!(self, Self::PlayerClip { .. }) {
            geometry.player_clip.push(triangle);
        } else {
            if !matches!(self, Self::Solid { player: true, .. }) {
                geometry.player_excluded.push(geometry.triangles.len());
            }
            geometry.triangles.push(triangle);
        }
    }
}

fn contact_kind(ladder: bool, surface: &str) -> ContactKind {
    if ladder || surface == "ladder" || surface.ends_with("_ladder") {
        ContactKind::Ladder
    } else {
        ContactKind::Solid
    }
}

pub(super) fn append(
    root: &Value,
    names: &HashMap<u32, String>,
    geometry: &mut MapGeometry,
) -> Result<()> {
    let attributes: Vec<_> = array(root, "m_collisionAttributes")
        .iter()
        .map(Collision::from_attributes)
        .collect();
    let surfaces: Vec<_> = array(root, "m_surfacePropertyHashes")
        .iter()
        .map(|value| {
            let Some(hash) = value.as_u64().and_then(|hash| u32::try_from(hash).ok()) else {
                return "default".to_owned();
            };
            names
                .get(&hash)
                .cloned()
                .unwrap_or_else(|| format!("surface_{hash:08x}"))
        })
        .collect();
    for part in array(root, "m_parts") {
        let shape = field(part, "m_rnShape")?;
        for (descriptors, payload, decode) in [
            ("m_hulls", "m_Hull", decode_hull as ShapeDecoder),
            ("m_meshes", "m_Mesh", decode_mesh as ShapeDecoder),
        ] {
            for (index, descriptor) in array(shape, descriptors).iter().enumerate() {
                let collision = descriptor_collision(descriptor, &attributes)?;
                if matches!(collision, Collision::Ignore) {
                    continue;
                }
                let surface = index_of(descriptor, "m_nSurfacePropertyIndex");
                decode(
                    field(descriptor, payload)?,
                    surface,
                    &surfaces,
                    collision,
                    geometry,
                )
                .with_context(|| format!("decoding {descriptors}[{index}]"))?;
            }
        }
        for descriptor in array(shape, "m_compounds") {
            let collision = descriptor_collision(descriptor, &attributes)?;
            if matches!(collision, Collision::Ignore) {
                continue;
            }
            let compound = field(descriptor, "m_Compound")?;
            let surface = index_of(descriptor, "m_nSurfacePropertyIndex");
            for hull in array(compound, "m_Hulls") {
                decode_hull(hull, surface, &surfaces, collision, geometry)?;
            }
            for mesh in array(compound, "m_Meshes") {
                decode_mesh(mesh, surface, &surfaces, collision, geometry)?;
            }
        }
    }
    Ok(())
}

type ShapeDecoder = fn(&Value, Option<usize>, &[String], Collision, &mut MapGeometry) -> Result<()>;

fn descriptor_collision(descriptor: &Value, attributes: &[Collision]) -> Result<Collision> {
    if attributes.is_empty() {
        return Ok(Collision::Solid {
            player: true,
            ladder: false,
        });
    }
    index_of(descriptor, "m_nCollisionAttributeIndex")
        .and_then(|index| attributes.get(index).copied())
        .context("invalid m_nCollisionAttributeIndex")
}

fn decode_mesh(
    mesh: &Value,
    default_surface: Option<usize>,
    surfaces: &[String],
    collision: Collision,
    geometry: &mut MapGeometry,
) -> Result<()> {
    let vertices = points(field(mesh, "m_Vertices")?)?;
    let material = mesh.get("m_Materials");
    let surface = |index| {
        let index = material.and_then(|value| mesh_material_index(value, index));
        name_for_index(surfaces, index.or(default_surface))
    };
    let mut append = |triangle_index, indices: [usize; 3]| -> Result<()> {
        let [Some(&a), Some(&b), Some(&c)] = indices.map(|index| vertices.get(index)) else {
            bail!("triangle references a missing mesh vertex");
        };
        collision.append(geometry, [a, b, c], surface(triangle_index));
        Ok(())
    };
    let triangles = field(mesh, "m_Triangles")?;
    if let Some(blob) = triangles.as_blob() {
        let chunks = blob.as_chunks::<12>();
        ensure!(
            chunks.1.is_empty(),
            "mesh index data has incomplete triangle"
        );
        for (i, &[ax, ay, az, aw, bx, by, bz, bw, cx, cy, cz, cw]) in chunks.0.iter().enumerate() {
            append(
                i,
                [
                    u32::from_le_bytes([ax, ay, az, aw]) as usize,
                    u32::from_le_bytes([bx, by, bz, bw]) as usize,
                    u32::from_le_bytes([cx, cy, cz, cw]) as usize,
                ],
            )?;
        }
    } else {
        for (i, triangle) in triangles
            .as_array()
            .context("invalid m_Triangles")?
            .iter()
            .enumerate()
        {
            let indices = triangle.get("m_nIndex").unwrap_or(triangle);
            let [a, b, c] = indices
                .as_array()
                .context("invalid mesh triangle indices")?
            else {
                bail!("mesh triangle must have three indices");
            };
            append(i, [index(a)?, index(b)?, index(c)?])?;
        }
    }
    Ok(())
}

fn mesh_material_index(materials: &Value, index: usize) -> Option<usize> {
    if let Some(blob) = materials.as_blob() {
        return Some(u32::from_le_bytes(*blob.as_chunks::<4>().0.get(index)?) as usize);
    }
    usize::try_from(materials.as_array()?.get(index)?.as_u64()?).ok()
}

#[derive(Clone, Copy)]
struct HalfEdge {
    next: usize,
    origin: usize,
}

fn decode_hull(
    hull: &Value,
    surface: Option<usize>,
    surfaces: &[String],
    collision: Collision,
    geometry: &mut MapGeometry,
) -> Result<()> {
    let positions = hull
        .get("m_VertexPositions")
        .or_else(|| hull.get("m_Vertices"))
        .context("hull has no vertex positions")?;
    let vertices = points(positions)?;
    ensure!(!vertices.is_empty(), "hull has no vertices");
    let center = vertices.iter().copied().sum::<Vec3>() / vertices.len() as f32;
    let edges = hull_edges(field(hull, "m_Edges")?)?;
    let faces = hull_faces(field(hull, "m_Faces")?)?;
    let material = name_for_index(surfaces, surface);
    for start in faces {
        let first_edge = edges
            .get(start)
            .context("hull face references missing edge")?;
        let first = *vertices
            .get(first_edge.origin)
            .context("hull edge references missing vertex")?;
        let mut previous = first;
        let mut current = first_edge.next;
        let mut steps = 1;
        while current != start && steps < edges.len() {
            let edge = edges
                .get(current)
                .context("hull has invalid half-edge link")?;
            let vertex = *vertices
                .get(edge.origin)
                .context("hull edge references missing vertex")?;
            if steps > 1 {
                let mut face = [first, previous, vertex];
                if triangle_normal(face).dot(first - center) < 0.0 {
                    face.swap(1, 2);
                }
                collision.append(geometry, face, material);
            }
            previous = vertex;
            current = edge.next;
            steps += 1;
        }
        ensure!(
            current == start && steps >= 3,
            "hull face has invalid edge loop"
        );
    }
    Ok(())
}

fn hull_edges(edges: &Value) -> Result<Vec<HalfEdge>> {
    if let Some(blob) = edges.as_blob() {
        let (edges, remainder) = blob.as_chunks::<4>();
        ensure!(remainder.is_empty(), "hull half-edge data is incomplete");
        return Ok(edges
            .iter()
            .map(|&[next, _, origin, _]| HalfEdge {
                next: next.into(),
                origin: origin.into(),
            })
            .collect());
    }
    edges
        .as_array()
        .context("invalid hull edges")?
        .iter()
        .map(|edge| {
            Ok(HalfEdge {
                next: index(field(edge, "m_nNext")?)?,
                origin: index(field(edge, "m_nOrigin")?)?,
            })
        })
        .collect()
}

fn hull_faces(faces: &Value) -> Result<Vec<usize>> {
    if let Some(blob) = faces.as_blob() {
        return Ok(blob.iter().copied().map(usize::from).collect());
    }
    faces
        .as_array()
        .context("invalid hull faces")?
        .iter()
        .map(|face| index(face.get("m_nEdge").unwrap_or(face)))
        .collect()
}

fn points(value: &Value) -> Result<Vec<Vec3>> {
    if let Some(blob) = value.as_blob() {
        let (vertices, remainder) = blob.as_chunks::<12>();
        ensure!(remainder.is_empty(), "vertex data has incomplete vector");
        return vertices
            .iter()
            .map(|&[ax, bx, cx, dx, ay, by, cy, dy, az, bz, cz, dz]| {
                let position = Vec3::new(
                    f32::from_le_bytes([ax, bx, cx, dx]),
                    f32::from_le_bytes([ay, by, cy, dy]),
                    f32::from_le_bytes([az, bz, cz, dz]),
                );
                ensure!(position.is_finite(), "vertex is not finite");
                Ok(position)
            })
            .collect();
    }
    value
        .as_array()
        .context("invalid vertex data")?
        .iter()
        .map(|position| vector(position).context("invalid vertex position"))
        .collect()
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a Value> {
    value.get(name).with_context(|| format!("missing {name}"))
}

fn index(value: &Value) -> Result<usize> {
    usize::try_from(value.as_u64().context("invalid unsigned index")?).context("index is too large")
}

fn index_of(value: &Value, name: &str) -> Option<usize> {
    usize::try_from(value.get(name)?.as_u64()?).ok()
}

fn name_for_index(surfaces: &[String], index: Option<usize>) -> &str {
    index
        .and_then(|index| surfaces.get(index))
        .map_or("default", String::as_str)
}

fn triangle_normal([a, b, c]: [Vec3; 3]) -> Vec3 {
    (b - a).cross(c - a)
}
