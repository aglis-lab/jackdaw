//! Draws [`RawHeightmap`] terrains: a surface the game builds for itself,
//! shown here from the heightmap it was baked to so a level can be laid out
//! against it.
//!
//! The file is read and meshed on a worker, then drawn as chunk children of
//! the entity. The chunks are derived, so they are hidden from the outliner
//! and never saved, and a click on one selects the entity that owns it. The
//! decoded heights stay on the entity for [`height_under`], which is what
//! lets `entity.snap_to_ground` land on this surface.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, futures_lite::future};
use jackdaw_editor_core::NonSerializable;
use jackdaw_scene_types::{EditorHidden, RawHeightmap, SkipSerialization};

/// Quads along one edge of a chunk. Chunks keep each mesh small enough to
/// cull and to raycast for picking without walking the whole surface.
const CHUNK_QUADS: usize = 64;
/// Vertices the whole drawn surface aims to stay under. A heightmap with
/// more samples than this is drawn every second, third, ... sample; height
/// queries still read every sample.
const VERTEX_BUDGET: usize = 1_500_000;

pub(super) fn plugin(app: &mut App) {
    app.add_systems(
        Update,
        (start_loads, finish_loads, clear_removed)
            .chain()
            .run_if(in_state(jackdaw_editor_core::AppState::Editor)),
    );
}

/// Decoded heights of a raw heightmap, in metres, row by row.
pub struct Heights {
    width: usize,
    height: usize,
    spacing: f32,
    flip_z: bool,
    data: Vec<f32>,
}

impl Heights {
    /// Decode headerless 16-bit little-endian samples. Fails when the file
    /// is not the size the component declares, which is the usual sign of a
    /// wrong `width` or `height`.
    fn decode(spec: &RawHeightmap, bytes: &[u8]) -> Result<Self, String> {
        let (width, height) = (spec.width as usize, spec.height as usize);
        if width < 2 || height < 2 {
            return Err(format!(
                "width and height must be at least 2, got {width} x {height}"
            ));
        }
        if !(spec.meters_per_sample > 0.0) {
            return Err(format!(
                "meters_per_sample must be above zero, got {}",
                spec.meters_per_sample
            ));
        }
        let expected = width * height * 2;
        if bytes.len() != expected {
            return Err(format!(
                "{width} x {height} 16-bit samples is {expected} bytes, but the file is {}",
                bytes.len()
            ));
        }
        let range = spec.max_height - spec.min_height;
        let data = bytes
            .chunks_exact(2)
            .map(|pair| {
                let raw = u16::from_le_bytes([pair[0], pair[1]]);
                spec.min_height + f32::from(raw) / 65535.0 * range
            })
            .collect();
        Ok(Self {
            width,
            height,
            spacing: spec.meters_per_sample,
            flip_z: spec.flip_z,
            data,
        })
    }

    fn at(&self, column: usize, row: usize) -> f32 {
        self.data[row * self.width + column]
    }

    /// Where sample `(column, row)` sits in the entity's own space.
    fn local(&self, column: usize, row: usize) -> Vec3 {
        let along_z = row as f32 * self.spacing;
        Vec3::new(
            column as f32 * self.spacing,
            self.at(column, row),
            if self.flip_z { -along_z } else { along_z },
        )
    }

    /// Height under a point in the entity's own XZ plane, bilinear between
    /// the four samples around it, or `None` off the edge of the data.
    fn height_at_local(&self, point: Vec2) -> Option<f32> {
        let column = point.x / self.spacing;
        let row = if self.flip_z { -point.y } else { point.y } / self.spacing;
        let (max_column, max_row) = ((self.width - 1) as f32, (self.height - 1) as f32);
        if !(0.0..=max_column).contains(&column) || !(0.0..=max_row).contains(&row) {
            return None;
        }
        let (c0, r0) = (
            (column.floor() as usize).min(self.width - 2),
            (row.floor() as usize).min(self.height - 2),
        );
        let (fc, fr) = (column - c0 as f32, row - r0 as f32);
        let near = self.at(c0, r0).lerp(self.at(c0 + 1, r0), fc);
        let far = self.at(c0, r0 + 1).lerp(self.at(c0 + 1, r0 + 1), fc);
        Some(near.lerp(far, fr))
    }

    /// The surface normal at a sample, from its neighbours' heights.
    fn normal(&self, column: usize, row: usize) -> Vec3 {
        let left = self.at(column.saturating_sub(1), row);
        let right = self.at((column + 1).min(self.width - 1), row);
        let down = self.at(column, row.saturating_sub(1));
        let up = self.at(column, (row + 1).min(self.height - 1));
        let span = 2.0 * self.spacing;
        let along_rows = (up - down) / span;
        Vec3::new(
            -(right - left) / span,
            1.0,
            if self.flip_z { along_rows } else { -along_rows },
        )
        .normalize()
    }
}

/// What a [`RawHeightmap`] entity is showing: the component it was built
/// from, and the heights when the file could be read.
#[derive(Component)]
pub struct RawHeightmapSurface {
    built_from: RawHeightmap,
    heights: Option<Arc<Heights>>,
}

/// A read-and-mesh under way on a worker.
#[derive(Component)]
struct RawHeightmapLoad {
    spec: RawHeightmap,
    task: Task<Result<Built, String>>,
}

struct Built {
    heights: Heights,
    chunks: Vec<Mesh>,
}

/// One drawn piece of a raw heightmap's surface.
#[derive(Component)]
#[require(EditorHidden, NonSerializable, SkipSerialization)]
struct RawHeightmapChunk;

/// Height of the highest raw-heightmap surface under a world-space XZ
/// point, or `None` when none covers it.
pub fn height_under<'a>(
    surfaces: impl IntoIterator<Item = (&'a RawHeightmapSurface, &'a GlobalTransform)>,
    point: Vec2,
) -> Option<f32> {
    surfaces
        .into_iter()
        .filter_map(|(surface, transform)| {
            let heights = surface.heights.as_ref()?;
            let local = transform
                .affine()
                .inverse()
                .transform_point3(Vec3::new(point.x, 0.0, point.y));
            let height = heights.height_at_local(local.xz())?;
            Some(
                transform
                    .transform_point(Vec3::new(local.x, height, local.z))
                    .y,
            )
        })
        .max_by(f32::total_cmp)
}

/// Start a load for every heightmap that is new or whose component changed
/// since it was last built.
fn start_loads(
    mut commands: Commands,
    heightmaps: Query<(
        Entity,
        &RawHeightmap,
        Option<&RawHeightmapSurface>,
        Option<&RawHeightmapLoad>,
    )>,
) {
    for (entity, spec, surface, load) in &heightmaps {
        let current = load
            .map(|load| &load.spec)
            .or(surface.map(|surface| &surface.built_from));
        if current == Some(spec) {
            continue;
        }
        let file = resolve(&spec.path);
        let task_spec = spec.clone();
        let task = AsyncComputeTaskPool::get().spawn(async move { build(&task_spec, file) });
        commands.entity(entity).insert(RawHeightmapLoad {
            spec: spec.clone(),
            task,
        });
    }
}

/// The file a heightmap's asset path names: under the open project's
/// assets, or as given when it is already absolute.
fn resolve(path: &str) -> Option<PathBuf> {
    if path.is_empty() {
        return None;
    }
    let path = Path::new(path);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    jackdaw_editor_core::project::open_project_assets_dir().map(|assets| assets.join(path))
}

fn build(spec: &RawHeightmap, file: Option<PathBuf>) -> Result<Built, String> {
    let file = file.ok_or("no heightmap path is set, or no project is open")?;
    let bytes =
        std::fs::read(&file).map_err(|error| format!("cannot read {}: {error}", file.display()))?;
    let heights = Heights::decode(spec, &bytes).map_err(|why| format!("{}: {why}", file.display()))?;
    let chunks = chunk_meshes(&heights, spec.color_map.is_empty());
    Ok(Built { heights, chunks })
}

/// How many samples apart drawn vertices sit, so the whole surface stays
/// within [`VERTEX_BUDGET`].
fn draw_step(width: usize, height: usize) -> usize {
    let samples = (width * height) as f32;
    (samples / VERTEX_BUDGET as f32).sqrt().ceil().max(1.0) as usize
}

/// The surface cut into chunk meshes. `shade` colours vertices by slope and
/// height; without it they are left white for a colour map to show through.
fn chunk_meshes(heights: &Heights, shade: bool) -> Vec<Mesh> {
    let step = draw_step(heights.width, heights.height);
    // Sample indices of the drawn grid lines, always ending on the last
    // sample so the surface reaches the edge of the data.
    let lines = |count: usize| {
        let mut lines: Vec<usize> = (0..count).step_by(step).collect();
        if lines.last() != Some(&(count - 1)) {
            lines.push(count - 1);
        }
        lines
    };
    let (columns, rows) = (lines(heights.width), lines(heights.height));
    let (low, high) = heights
        .data
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), &h| {
            (low.min(h), high.max(h))
        });

    let mut chunks = Vec::new();
    for row_start in (0..rows.len() - 1).step_by(CHUNK_QUADS) {
        let chunk_rows = &rows[row_start..(row_start + CHUNK_QUADS + 1).min(rows.len())];
        for column_start in (0..columns.len() - 1).step_by(CHUNK_QUADS) {
            let chunk_columns =
                &columns[column_start..(column_start + CHUNK_QUADS + 1).min(columns.len())];
            chunks.push(chunk_mesh(
                heights,
                chunk_columns,
                chunk_rows,
                shade.then_some((low, high)),
            ));
        }
    }
    chunks
}

fn chunk_mesh(
    heights: &Heights,
    columns: &[usize],
    rows: &[usize],
    shade: Option<(f32, f32)>,
) -> Mesh {
    let count = columns.len() * rows.len();
    let mut positions = Vec::with_capacity(count);
    let mut normals = Vec::with_capacity(count);
    let mut uvs = Vec::with_capacity(count);
    let mut colors = Vec::with_capacity(count);
    for &row in rows {
        for &column in columns {
            let normal = heights.normal(column, row);
            let position = heights.local(column, row);
            positions.push(position.to_array());
            normals.push(normal.to_array());
            // Image rows run top to bottom; with `flip_z` the last data row
            // is the far (-Z) edge, which is the top of the picture.
            let u = column as f32 / (heights.width - 1) as f32;
            let v = row as f32 / (heights.height - 1) as f32;
            uvs.push([u, if heights.flip_z { 1.0 - v } else { v }]);
            colors.push(match shade {
                Some((low, high)) => shade_of(position.y, normal, low, high),
                None => [1.0; 4],
            });
        }
    }

    let width = columns.len() as u32;
    let mut indices = Vec::with_capacity((columns.len() - 1) * (rows.len() - 1) * 6);
    for row in 0..rows.len() as u32 - 1 {
        for column in 0..width - 1 {
            let near = row * width + column;
            let far = near + width;
            // Wound so the face points up; flipping Z mirrors the grid, so
            // the order mirrors with it.
            let quad = if heights.flip_z {
                [near, near + 1, far, near + 1, far + 1, far]
            } else {
                [near, far, near + 1, near + 1, far, far + 1]
            };
            indices.extend_from_slice(&quad);
        }
    }

    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
        .with_inserted_indices(Indices::U32(indices))
}

/// A plain landscape colour for a point: green on the flat, rock on the
/// steep, lighter with height so relief reads from above.
fn shade_of(height: f32, normal: Vec3, low: f32, high: f32) -> [f32; 4] {
    const FLAT: Vec3 = Vec3::new(0.16, 0.24, 0.10);
    const STEEP: Vec3 = Vec3::new(0.23, 0.21, 0.19);
    let steepness = ((1.0 - normal.y) / 0.35).clamp(0.0, 1.0);
    let lift = if high > low {
        (height - low) / (high - low)
    } else {
        0.0
    };
    let color = FLAT.lerp(STEEP, steepness) * (0.7 + 0.6 * lift);
    [color.x, color.y, color.z, 1.0]
}

/// Swap a finished load in: the old chunks out, the new ones in.
fn finish_loads(
    mut commands: Commands,
    mut loads: Query<(Entity, &mut RawHeightmapLoad, Option<&Name>)>,
    chunks: Query<(Entity, &ChildOf), With<RawHeightmapChunk>>,
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    for (entity, mut load, name) in &mut loads {
        let Some(result) = future::block_on(future::poll_once(&mut load.task)) else {
            continue;
        };
        for (chunk, child_of) in &chunks {
            if child_of.parent() == entity {
                commands.entity(chunk).despawn();
            }
        }
        let spec = load.spec.clone();
        let heights = match result {
            Ok(built) => {
                let material = materials.add(StandardMaterial {
                    base_color_texture: (!spec.color_map.is_empty())
                        .then(|| asset_server.load(spec.color_map.clone())),
                    perceptual_roughness: 0.95,
                    reflectance: 0.1,
                    ..default()
                });
                for mesh in built.chunks {
                    commands.spawn((
                        RawHeightmapChunk,
                        Mesh3d(meshes.add(mesh)),
                        MeshMaterial3d(material.clone()),
                        Transform::default(),
                        Visibility::default(),
                        ChildOf(entity),
                    ));
                }
                Some(Arc::new(built.heights))
            }
            Err(why) => {
                let who = name.map_or_else(|| entity.to_string(), |name| name.to_string());
                warn!("Raw heightmap `{who}` is not drawn: {why}");
                None
            }
        };
        commands
            .entity(entity)
            .remove::<RawHeightmapLoad>()
            .insert(RawHeightmapSurface {
                built_from: spec,
                heights,
            });
    }
}

/// Take the surface down with the component that asked for it.
fn clear_removed(
    mut commands: Commands,
    mut removed: RemovedComponents<RawHeightmap>,
    chunks: Query<(Entity, &ChildOf), With<RawHeightmapChunk>>,
) {
    for entity in removed.read() {
        for (chunk, child_of) in &chunks {
            if child_of.parent() == entity {
                commands.entity(chunk).despawn();
            }
        }
        if let Ok(mut entity) = commands.get_entity(entity) {
            entity.try_remove::<(RawHeightmapSurface, RawHeightmapLoad)>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(width: u32, height: u32) -> RawHeightmap {
        RawHeightmap {
            width,
            height,
            meters_per_sample: 2.0,
            min_height: -20.0,
            max_height: 240.0,
            ..default()
        }
    }

    fn raw(samples: &[u16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    #[test]
    fn decode_reads_little_endian_rows_into_the_height_range() {
        let heights = Heights::decode(&spec(2, 2), &raw(&[0, 65535, 256, 1])).unwrap();
        assert_eq!(heights.at(0, 0), -20.0);
        assert_eq!(heights.at(1, 0), 240.0);
        // 256 is 0x0100: read big-endian it would be 1.
        assert!((heights.at(0, 1) - (-20.0 + 256.0 / 65535.0 * 260.0)).abs() < 1e-4);
        assert!(heights.at(1, 1) < heights.at(0, 1));
    }

    #[test]
    fn decode_refuses_a_file_of_the_wrong_size() {
        let Err(error) = Heights::decode(&spec(3, 2), &raw(&[0, 0, 0, 0])) else {
            panic!("a short file decoded");
        };
        assert!(error.contains("12 bytes"), "{error}");
    }

    #[test]
    fn height_is_bilinear_and_stops_at_the_edge() {
        let heights = Heights::decode(&spec(2, 2), &raw(&[0, 65535, 0, 65535])).unwrap();
        // Halfway along X between -20 and 240, anywhere along Z.
        assert!((heights.height_at_local(Vec2::new(1.0, 1.0)).unwrap() - 110.0).abs() < 1e-3);
        assert!(heights.height_at_local(Vec2::new(2.0, 2.0)).is_some());
        assert!(heights.height_at_local(Vec2::new(2.1, 0.0)).is_none());
        assert!(heights.height_at_local(Vec2::new(0.0, -0.1)).is_none());
    }

    #[test]
    fn flipping_z_lays_rows_out_toward_negative_z() {
        let mut flipped = spec(2, 2);
        flipped.flip_z = true;
        let heights = Heights::decode(&flipped, &raw(&[0, 0, 65535, 65535])).unwrap();
        assert_eq!(heights.local(0, 1).z, -2.0);
        assert!((heights.height_at_local(Vec2::new(0.0, -2.0)).unwrap() - 240.0).abs() < 1e-3);
        assert!(heights.height_at_local(Vec2::new(0.0, 1.0)).is_none());
    }

    #[test]
    fn every_face_points_up_either_way_round() {
        for flip_z in [false, true] {
            let mut spec = spec(3, 3);
            spec.flip_z = flip_z;
            let heights = Heights::decode(&spec, &raw(&[100; 9])).unwrap();
            let mesh = chunk_meshes(&heights, true).remove(0);
            let positions = mesh
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .and_then(|a| a.as_float3())
                .unwrap();
            let Some(Indices::U32(indices)) = mesh.indices() else {
                panic!("u32 indices");
            };
            for face in indices.chunks_exact(3) {
                let [a, b, c] = [face[0], face[1], face[2]].map(|i| Vec3::from(positions[i as usize]));
                assert!((b - a).cross(c - a).y > 0.0, "flip_z {flip_z}: face points down");
            }
        }
    }

    #[test]
    fn a_coarse_draw_still_reaches_the_last_sample() {
        let heights = Heights::decode(&spec(2000, 1000), &vec![0; 2000 * 1000 * 2]).unwrap();
        assert_eq!(draw_step(2000, 1000), 2);
        let far_edge = chunk_meshes(&heights, false)
            .iter()
            .flat_map(|mesh| {
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
                    .and_then(|a| a.as_float3())
                    .unwrap()
                    .to_vec()
            })
            .fold(Vec2::ZERO, |far, p| far.max(Vec2::new(p[0], p[2])));
        assert_eq!(far_edge, Vec2::new(1999.0 * 2.0, 999.0 * 2.0));
    }
}
