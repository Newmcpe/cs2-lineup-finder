use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use bevy::math::{Mat3, Vec3};
use heatel::{
    kv3::Value,
    model::{Mesh, Model, Primitive},
    resource::Resource,
    source::DirSource,
    vertices::Vertices,
    vpk::Vpk,
    world::EntityLump,
};

use super::{array, entities::entity_pose, open_map};

/// A visible draw batch, in CS2's Z-up coordinates and original Hammer units.
#[derive(Debug)]
pub struct RenderBatch {
    pub material: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

pub fn load_render_map(game_root: &Path, name: &str) -> Result<Vec<RenderBatch>> {
    let (files, map) = open_map(game_root, name)?;
    let base = Vpk::open(&files, "pak01_dir.vpk").context("opening CS2 shared assets")?;
    let source = RenderSource {
        files: &files,
        map: &map,
        base: &base,
    };
    let world_path = format!("maps/{name}/world.vwrld_c");
    let world = source.data(&world_path)?;
    let mut scene = Scene::default();
    for node in array(&world, "m_worldNodes") {
        let prefix = text(node, "m_worldNodePrefix").context("world node has no resource path")?;
        let path = format!("{prefix}.vwnod_c");
        let data = source.data(&path)?;
        scene
            .append_node(&source, &data)
            .with_context(|| format!("building world node {path}"))?;
    }
    scene.append_entities(&source, &world)?;
    let batches = scene.into_batches();
    ensure!(!batches.is_empty(), "{name} has no visible world geometry");
    Ok(batches)
}

struct RenderSource<'a> {
    files: &'a DirSource,
    map: &'a Vpk,
    base: &'a Vpk,
}

impl RenderSource<'_> {
    fn read(&self, path: &str) -> Result<Vec<u8>> {
        let package = if self.map.get(path).is_some() {
            self.map
        } else {
            self.base
        };
        package
            .read_file(self.files, path)
            .with_context(|| format!("reading {path}"))
    }

    fn data(&self, path: &str) -> Result<Value> {
        let bytes = self.read(path)?;
        Resource::parse(&bytes)?
            .data()
            .with_context(|| format!("{path} has no DATA block"))?
            .with_context(|| format!("decoding {path}"))
    }

    fn model(&self, path: &str) -> Result<Model> {
        let path = compiled(path);
        let bytes = self.read(&path)?;
        Model::read(&Resource::parse(&bytes)?).with_context(|| format!("decoding {path}"))
    }
}

#[derive(Default)]
struct Scene {
    batches: BTreeMap<String, Buffers>,
}

impl Scene {
    fn append_node(&mut self, source: &RenderSource, node: &Value) -> Result<()> {
        for object in array(node, "m_sceneObjects") {
            let Some(path) = text(object, "m_renderableModel").filter(|path| !path.is_empty())
            else {
                continue;
            };
            let Some(placement) = Placement::from_value(object.get("m_vTransform"))? else {
                continue;
            };
            let model = source.model(path)?;
            self.append_model(&model, &placement, text(object, "m_skin"))
                .with_context(|| format!("placing {path}"))?;
        }
        for object in array(node, "m_aggregateSceneObjects") {
            let Some(path) = text(object, "m_renderableModel").filter(|path| !path.is_empty())
            else {
                continue;
            };
            let model = source.model(path)?;
            self.append_aggregate(&model, object)
                .with_context(|| format!("placing aggregate {path}"))?;
        }
        Ok(())
    }

    fn append_aggregate(&mut self, model: &Model, object: &Value) -> Result<()> {
        let fragments = array(object, "m_aggregateMeshes");
        if fragments
            .first()
            .is_none_or(|fragment| fragment.get("m_nDrawCallIndex").is_none())
        {
            return self.append_model(model, &Placement::IDENTITY, None);
        }
        let [mesh] = model.meshes.as_slice() else {
            anyhow::bail!("aggregate must have one render mesh");
        };
        let mut transforms = array(object, "m_fragmentTransforms").iter();
        for fragment in fragments {
            let transform =
                if fragment.get("m_bHasTransform").and_then(Value::as_bool) == Some(true) {
                    Some(
                        transforms
                            .next()
                            .context("aggregate fragment is missing its transform")?,
                    )
                } else {
                    None
                };
            let Some(placement) = Placement::from_value(transform)? else {
                continue;
            };
            let draw = fragment
                .get("m_nDrawCallIndex")
                .and_then(Value::as_u64)
                .and_then(|index| mesh.primitives.get(index as usize))
                .context("aggregate fragment references a missing draw call")?;
            self.append_draw(mesh, draw, &placement, &draw.material)?;
        }
        ensure!(
            transforms.next().is_none(),
            "aggregate has unused fragment transforms"
        );
        Ok(())
    }

    fn append_entities(&mut self, source: &RenderSource, world: &Value) -> Result<()> {
        let mut models = HashMap::<String, Option<Model>>::new();
        for lump in array(world, "m_entityLumps")
            .iter()
            .filter_map(Value::as_str)
        {
            let path = compiled(lump);
            let bytes = source.read(&path)?;
            let lump = EntityLump::read(&Resource::parse(&bytes)?)
                .with_context(|| format!("decoding world entity lump {path}"))?;
            for entity in &lump.entities {
                let Some(path) = visible_entity_model(entity) else {
                    continue;
                };
                let (origin, scale, rotation) = entity_pose(entity);
                let linear = Mat3::from_quat(rotation) * Mat3::from_diagonal(scale);
                let Some(placement) = Placement::new(linear, origin) else {
                    continue;
                };
                if !models.contains_key(path) {
                    let model = match source.model(path) {
                        Ok(model) => Some(model),
                        Err(error) => {
                            eprintln!("CS2 render model {path} unavailable: {error:#}");
                            None
                        }
                    };
                    models.insert(path.to_owned(), model);
                }
                if let Some(Some(model)) = models.get(path) {
                    self.append_model(model, &placement, text(entity, "skin"))
                        .with_context(|| format!("placing entity model {path}"))?;
                }
            }
        }
        Ok(())
    }

    fn append_model(
        &mut self,
        model: &Model,
        placement: &Placement,
        skin: Option<&str>,
    ) -> Result<()> {
        let materials = skin.filter(|skin| !skin.is_empty()).and_then(|skin| {
            let (_, default) = model.material_groups.first()?;
            let (_, variant) = model
                .material_groups
                .iter()
                .find(|(name, _)| name == skin)?;
            Some((default, variant))
        });
        for mesh in &model.meshes {
            for draw in &mesh.primitives {
                let material = materials
                    .and_then(|(default, variant)| {
                        let index = default.iter().position(|path| path == &draw.material)?;
                        variant.get(index)
                    })
                    .unwrap_or(&draw.material);
                self.append_draw(mesh, draw, placement, material)?;
            }
        }
        Ok(())
    }

    fn append_draw(
        &mut self,
        mesh: &Mesh,
        draw: &Primitive,
        placement: &Placement,
        material: &str,
    ) -> Result<()> {
        if is_utility_material(material) || draw.indices.is_empty() {
            return Ok(());
        }
        let vertices = mesh
            .vertices
            .get(draw.vertices)
            .context("draw call has no vertex buffer")?;
        self.batches.entry(material.to_owned()).or_default().append(
            vertices,
            &draw.indices,
            placement,
        )
    }

    fn into_batches(self) -> Vec<RenderBatch> {
        self.batches
            .into_iter()
            .map(|(material, buffers)| RenderBatch {
                material,
                positions: buffers.positions,
                normals: buffers.normals,
                uvs: buffers.uvs,
                indices: buffers.indices,
            })
            .collect()
    }
}

fn visible_entity_model(entity: &Value) -> Option<&str> {
    if entity.get("StartDisabled").and_then(Value::as_bool) == Some(true)
        || text(entity, "parentname").is_some_and(|parent| !parent.is_empty())
    {
        return None;
    }
    let class = text(entity, "classname")?;
    matches!(
        class,
        "func_brush"
            | "func_breakable"
            | "prop_dynamic"
            | "prop_dynamic_override"
            | "prop_physics_multiplayer"
    )
    .then(|| text(entity, "model"))?
    .filter(|model| !model.is_empty())
}

fn is_utility_material(material: &str) -> bool {
    material.is_empty()
        || material.starts_with("materials/tools/")
        || material.starts_with("materials/skybox/")
        || material.ends_with("/nodraw.vmat")
}

fn compiled(path: &str) -> String {
    if path.ends_with("_c") {
        path.to_owned()
    } else {
        format!("{path}_c")
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

struct Placement {
    linear: Mat3,
    normal: Mat3,
    origin: Vec3,
    mirrored: bool,
}

impl Placement {
    const IDENTITY: Self = Self {
        linear: Mat3::IDENTITY,
        normal: Mat3::IDENTITY,
        origin: Vec3::ZERO,
        mirrored: false,
    };

    fn new(linear: Mat3, origin: Vec3) -> Option<Self> {
        let determinant = linear.determinant();
        (determinant.is_finite() && determinant.abs() > 1e-12 && origin.is_finite()).then(|| Self {
            linear,
            normal: linear.inverse().transpose(),
            origin,
            mirrored: determinant < 0.0,
        })
    }

    fn from_value(value: Option<&Value>) -> Result<Option<Self>> {
        let Some(value) = value else {
            return Ok(Some(Self::IDENTITY));
        };
        let matrix = value.as_array().context("invalid world transform")?;
        let values = matrix
            .iter()
            .flat_map(|entry| entry.as_array().unwrap_or(std::slice::from_ref(entry)))
            .map(|entry| {
                entry
                    .as_f64()
                    .map(|value| value as f32)
                    .context("invalid world transform component")
            })
            .collect::<Result<Vec<_>>>()?;
        let [a, b, c, x, d, e, f, y, g, h, i, z] = values.as_slice() else {
            anyhow::bail!("world transform must contain 12 components");
        };
        let linear = Mat3::from_cols(
            Vec3::new(*a, *d, *g),
            Vec3::new(*b, *e, *h),
            Vec3::new(*c, *f, *i),
        );
        Ok(Self::new(linear, Vec3::new(*x, *y, *z)))
    }
}

#[derive(Default)]
struct Buffers {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl Buffers {
    fn append(
        &mut self,
        vertices: &Vertices,
        indices: &[u32],
        placement: &Placement,
    ) -> Result<()> {
        let (triangles, remainder) = indices.as_chunks::<3>();
        ensure!(
            remainder.is_empty(),
            "render index buffer has an incomplete triangle"
        );
        let first = indices
            .iter()
            .copied()
            .min()
            .context("empty render draw call")?;
        let last = indices
            .iter()
            .copied()
            .max()
            .context("empty render draw call")?;
        ensure!(
            (last as usize) < vertices.positions.len(),
            "render index is out of bounds"
        );
        let mut remap = vec![u32::MAX; (last - first) as usize + 1];
        let from = self.positions.len();
        let source_normals = vertices.normals.as_deref();
        let uv = vertices.uvs.first();
        self.indices.reserve(indices.len());
        for mut triangle in triangles.iter().copied() {
            if placement.mirrored {
                triangle.swap(1, 2);
            }
            for index in &mut triangle {
                let mapped = &mut remap[(*index - first) as usize];
                if *mapped == u32::MAX {
                    *mapped =
                        u32::try_from(self.positions.len()).context("render batch is too large")?;
                    let at = *index as usize;
                    let pos = source_vector(vertices.positions[at]) / 0.0254;
                    self.positions
                        .push((placement.linear * pos + placement.origin).to_array());
                    let normal = source_normals.and_then(|values| values.get(at)).map_or(
                        Vec3::ZERO,
                        |&normal| {
                            (placement.normal * source_vector(normal))
                                .try_normalize()
                                .unwrap_or(Vec3::Z)
                        },
                    );
                    self.normals.push(normal.to_array());
                    self.uvs.push(
                        uv.and_then(|values| values.get(at))
                            .copied()
                            .unwrap_or_default(),
                    );
                }
                *index = *mapped;
            }
            if source_normals.is_none() {
                let [a, b, c] =
                    triangle.map(|index| Vec3::from_array(self.positions[index as usize]));
                let cross = (b - a).cross(c - a);
                for index in triangle {
                    let normal = &mut self.normals[index as usize];
                    *normal = (Vec3::from_array(*normal) + cross).to_array();
                }
            }
            self.indices.extend(triangle);
        }
        if source_normals.is_none() {
            for normal in &mut self.normals[from..] {
                *normal = Vec3::from_array(*normal)
                    .try_normalize()
                    .unwrap_or(Vec3::Z)
                    .to_array();
            }
        }
        if uv.is_none() {
            for ((&position, &normal), uv) in self.positions[from..]
                .iter()
                .zip(&self.normals[from..])
                .zip(&mut self.uvs[from..])
            {
                let [x, y, z] = position.map(|coord| coord / 96.0);
                let [nx, ny, nz] = normal.map(f32::abs);
                *uv = if nz >= nx.max(ny) {
                    [x, y]
                } else if nx >= ny {
                    [y, z]
                } else {
                    [x, z]
                };
            }
        }
        Ok(())
    }
}

// Model decoding exposes glTF coordinates (Y, Z, X); both import paths use Source (X, Y, Z).
fn source_vector([y, z, x]: [f32; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}
