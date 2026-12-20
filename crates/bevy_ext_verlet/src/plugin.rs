//! A camada Bevy: componentes autoráveis, o estado da simulação e os sistemas.

use std::collections::HashMap;

use bevy::camera::primitives::Aabb;
use bevy::camera::visibility::VisibilityRange;
use bevy::math::Affine3A;
use bevy::prelude::*;
use bevy::transform::TransformSystems;

use crate::mesh;
use crate::solver::{self, Body, Sphere, Step};

/// Corda entre duas pontas. As pontas estão em espaço LOCAL da entidade; uma
/// entidade em `start_follow`/`end_follow` substitui a ponta pela posição
/// dela (um barco amarrado, uma lanterna na mão).
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
#[require(Transform, Visibility)]
#[type_path = "bevy_ext_verlet"]
pub struct VerletRope {
    pub start: Vec3,
    pub end: Vec3,
    /// A ponta final fica solta (um balde, uma lanterna pendurada).
    pub free_end: bool,
    /// Comprimento em metros; 0 = distância entre as pontas × `slack`.
    pub length: f32,
    pub slack: f32,
    pub segments: u32,
    pub radius: f32,
    pub sides: u32,
    pub color: Color,
    pub stiffness: f32,
    pub iterations: u32,
    /// Fração da velocidade perdida por segundo.
    pub damping: f32,
    pub gravity_scale: f32,
    /// Arrasto para a velocidade do vento (1/s); 0 = indiferente ao vento.
    pub wind_scale: f32,
    /// Colide com o chão e com os [`VerletCollider`].
    pub collide: bool,
    /// Metros por repetição da textura ao longo da corda (0 = uma repetição
    /// na corda toda). Um material com textura (`VerletMaterial`) pede-o.
    pub uv_tile: f32,
    #[reflect(ignore)]
    pub start_follow: Option<Entity>,
    #[reflect(ignore)]
    pub end_follow: Option<Entity>,
}

impl Default for VerletRope {
    fn default() -> Self {
        Self {
            start: Vec3::ZERO,
            end: Vec3::new(2.0, 0.0, 0.0),
            free_end: false,
            length: 0.0,
            slack: 1.06,
            segments: 16,
            radius: 0.018,
            sides: 6,
            color: Color::srgb(0.56, 0.46, 0.32),
            stiffness: 0.9,
            iterations: 10,
            damping: 0.8,
            gravity_scale: 1.0,
            wind_scale: 0.35,
            collide: true,
            uv_tile: 0.0,
            start_follow: None,
            end_follow: None,
        }
    }
}

impl VerletRope {
    /// Comprimento efectivo para pontas a `distance` uma da outra.
    pub fn effective_length(&self, distance: f32) -> f32 {
        if self.length > 0.0 {
            self.length
        } else {
            (distance * self.slack.max(1.0)).max(0.05)
        }
    }
}

/// Que partículas do pano ficam presas ao dono.
#[derive(Reflect, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[type_path = "bevy_ext_verlet"]
pub enum ClothPin {
    /// A aresta de cima inteira (estandarte numa travessa).
    #[default]
    Top,
    /// Só os dois cantos de cima (roupa presa por molas, toldo frouxo).
    TopCorners,
    /// A aresta esquerda (bandeira num mastro).
    Left,
    /// Os quatro cantos (toldo esticado).
    Corners,
}

/// Pano em grelha no plano XY local: a aresta de cima em `y = 0`, centrado em
/// X, a descer `size.y`. A face da frente olha para `+Z`.
#[derive(Component, Reflect, Clone, Debug, PartialEq)]
#[reflect(Component, Default)]
#[require(Transform, Visibility)]
#[type_path = "bevy_ext_verlet"]
pub struct VerletCloth {
    pub size: Vec2,
    pub cols: u32,
    pub rows: u32,
    pub pin: ClothPin,
    pub color: Color,
    pub stiffness: f32,
    pub iterations: u32,
    pub damping: f32,
    pub gravity_scale: f32,
    /// Quanto o vento empurra a vela (por área).
    pub wind_scale: f32,
    /// Meia espessura nas colisões.
    pub thickness: f32,
    /// As ligações só puxam (Silkload): o pano enruga em vez de empurrar.
    pub bunch: bool,
    pub collide: bool,
}

impl Default for VerletCloth {
    fn default() -> Self {
        Self {
            size: Vec2::new(0.9, 1.4),
            cols: 8,
            rows: 12,
            pin: ClothPin::Top,
            color: Color::srgb(0.62, 0.18, 0.14),
            stiffness: 0.9,
            iterations: 8,
            damping: 0.9,
            gravity_scale: 1.0,
            wind_scale: 1.1,
            thickness: 0.03,
            bunch: true,
            collide: true,
        }
    }
}

/// Esfera de colisão para as cordas e os panos.
#[derive(Component, Reflect, Clone, Copy, Debug, PartialEq)]
#[reflect(Component, Default)]
#[type_path = "bevy_ext_verlet"]
pub struct VerletCollider {
    pub radius: f32,
    /// Centro em espaço local da entidade.
    pub offset: Vec3,
}

impl Default for VerletCollider {
    fn default() -> Self {
        Self {
            radius: 0.35,
            offset: Vec3::new(0.0, 1.0, 0.0),
        }
    }
}

/// Material próprio para a corda/pano desta entidade (senão nasce um da cor).
#[derive(Component, Clone, Debug)]
pub struct VerletMaterial(pub Handle<StandardMaterial>);

/// A malha de uma corda/pano (filha do dono).
#[derive(Component, Debug)]
pub struct VerletVisual;

/// O vento: direção horizontal, velocidade (m/s) e rajada (0 = constante).
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct VerletWind {
    pub direction: Vec3,
    pub speed: f32,
    pub gust: f32,
}

impl Default for VerletWind {
    fn default() -> Self {
        Self {
            direction: Vec3::X,
            speed: 0.0,
            gust: 0.35,
        }
    }
}

impl VerletWind {
    /// O vento num ponto e instante: a rajada é uma soma de senos lenta, com a
    /// fase pela posição (dois estandartes lado a lado não batem juntos).
    pub fn at(&self, t: f32, p: Vec3) -> Vec3 {
        let dir = Vec3::new(self.direction.x, 0.0, self.direction.z).normalize_or(Vec3::X);
        let wave = (t * 1.7 + p.x * 0.31 + p.z * 0.17).sin() * 0.6
            + (t * 0.53 + p.z * 0.23 - p.x * 0.11).sin() * 0.4;
        dir * self.speed * (1.0 + self.gust * wave).max(0.0)
    }
}

/// Chão de recurso: um plano a `height` (cenas sem terreno). Com a feature
/// `terrain`, o `TerrainRuntime` ganha onde tem campo.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct VerletGround {
    pub height: Option<f32>,
}

/// Orçamento.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct VerletSettings {
    pub enabled: bool,
    /// Além desta distância à câmara a simulação dorme (a malha fica parada).
    pub max_distance: f32,
    pub substep: f32,
    pub max_substeps: u32,
    /// Um frame mais longo do que isto não simula (pausas, carregamentos):
    /// o `DeltaSkipMs` do Verlet Rope.
    pub skip_delta: f32,
    pub gravity: Vec3,
    /// Além desta distância à câmara a malha não se desenha (0 = sempre).
    /// A caixa (`Aabb`) segue o corpo, por isso o frustum culling já corta o
    /// que está fora de vista.
    pub visible_distance: f32,
}

impl Default for VerletSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            max_distance: 70.0,
            substep: 1.0 / 60.0,
            max_substeps: 3,
            skip_delta: 0.25,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            visible_distance: 220.0,
        }
    }
}

/// Os sistemas do crate (para ordenar o que escreve as pontas antes).
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct VerletSystems;

type RopeChanged<'a> = (
    Entity,
    &'a VerletRope,
    &'a GlobalTransform,
    Option<&'a RopeSim>,
    Option<&'a VerletMaterial>,
);
type ClothChanged<'a> = (
    Entity,
    &'a VerletCloth,
    &'a GlobalTransform,
    Option<&'a ClothSim>,
    Option<&'a VerletMaterial>,
);

/// Estado de uma corda.
#[derive(Component)]
struct RopeSim {
    body: Body,
    mesh: Handle<Mesh>,
    visual: Entity,
    accum: f32,
    accel: Vec<Vec3>,
    source: VerletRope,
}

/// Estado de um pano.
#[derive(Component)]
struct ClothSim {
    body: Body,
    rest: Vec<Vec3>,
    pinned: Vec<usize>,
    tris: Vec<[u32; 3]>,
    mesh: Handle<Mesh>,
    visual: Entity,
    accum: f32,
    accel: Vec<Vec3>,
    source: VerletCloth,
}

/// Materiais partilhados por (cor, dupla-face): um por tom, não um por objecto.
#[derive(Resource, Default)]
struct MaterialCache(HashMap<([u32; 4], bool), Handle<StandardMaterial>>);

impl MaterialCache {
    fn get(
        &mut self,
        materials: &mut Assets<StandardMaterial>,
        color: Color,
        double_sided: bool,
    ) -> Handle<StandardMaterial> {
        let key = (
            color.to_linear().to_f32_array().map(f32::to_bits),
            double_sided,
        );
        self.0
            .entry(key)
            .or_insert_with(|| {
                materials.add(StandardMaterial {
                    base_color: color,
                    // Guache mate (docs/ART.md do Vael): sem brilho especular.
                    perceptual_roughness: 0.92,
                    reflectance: 0.2,
                    double_sided,
                    // Pano fino contra o sol: deixa passar parte da luz (sem
                    // isto o lado à sombra de um estandarte lia-se preto).
                    diffuse_transmission: if double_sided { 0.45 } else { 0.0 },
                    cull_mode: if double_sided {
                        None
                    } else {
                        Some(bevy::render::render_resource::Face::Back)
                    },
                    ..default()
                })
            })
            .clone()
    }
}

pub struct VerletPlugin;

impl Plugin for VerletPlugin {
    fn build(&self, app: &mut App) {
        app.register_type::<VerletRope>()
            .register_type::<VerletCloth>()
            .register_type::<ClothPin>()
            .register_type::<VerletCollider>()
            .init_resource::<VerletWind>()
            .init_resource::<VerletGround>()
            .init_resource::<VerletSettings>()
            .init_resource::<MaterialCache>()
            .configure_sets(PostUpdate, VerletSystems.after(TransformSystems::Propagate))
            .add_systems(
                PostUpdate,
                (cleanup, build_ropes, build_cloths, simulate)
                    .chain()
                    .in_set(VerletSystems),
            );
    }
}

/// Pontas de uma corda em mundo.
fn rope_anchors(
    rope: &VerletRope,
    owner: &GlobalTransform,
    globals: &Query<&GlobalTransform>,
) -> (Vec3, Vec3) {
    let follow = |e: Option<Entity>, local: Vec3| {
        e.and_then(|e| globals.get(e).ok())
            .map(GlobalTransform::translation)
            .unwrap_or_else(|| owner.transform_point(local))
    };
    (
        follow(rope.start_follow, rope.start),
        follow(rope.end_follow, rope.end),
    )
}

/// Corda nova, já assente (o `PreprocessIterations` do Verlet Rope, mais
/// longo: a corda nasce pendurada, não esticada).
fn lay_rope(rope: &VerletRope, start: Vec3, end: Vec3, gravity: Vec3) -> Body {
    let length = rope.effective_length(start.distance(end));
    let end_at = if rope.free_end {
        start + gravity.normalize_or(Vec3::NEG_Y) * length
    } else {
        end
    };
    let mut body = solver::rope(start, end_at, rope.segments.clamp(2, 128) as usize, length);
    let last = body.particles.len() - 1;
    body.particles[last].pinned = !rope.free_end;
    let step = Step {
        gravity: gravity * rope.gravity_scale,
        damping: 4.0,
        stiffness: rope.stiffness,
        iterations: rope.iterations,
        ..Step::default()
    };
    for _ in 0..90 {
        body.step(&step, &[]);
    }
    body
}

fn cloth_pins(pin: ClothPin, cols: usize, rows: usize) -> Vec<usize> {
    let at = |i, j| solver::grid_index(cols, i, j);
    match pin {
        ClothPin::Top => (0..=cols).map(|i| at(i, 0)).collect(),
        ClothPin::TopCorners => vec![at(0, 0), at(cols, 0)],
        ClothPin::Left => (0..=rows).map(|j| at(0, j)).collect(),
        ClothPin::Corners => vec![at(0, 0), at(cols, 0), at(0, rows), at(cols, rows)],
    }
}

fn cleanup(
    mut commands: Commands,
    mut ropes_gone: RemovedComponents<VerletRope>,
    mut cloths_gone: RemovedComponents<VerletCloth>,
    ropes: Query<&RopeSim>,
    cloths: Query<&ClothSim>,
) {
    for entity in ropes_gone.read() {
        if let Ok(sim) = ropes.get(entity) {
            commands.entity(sim.visual).try_despawn();
            commands.entity(entity).try_remove::<RopeSim>();
        }
    }
    for entity in cloths_gone.read() {
        if let Ok(sim) = cloths.get(entity) {
            commands.entity(sim.visual).try_despawn();
            commands.entity(entity).try_remove::<ClothSim>();
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn build_ropes(
    mut commands: Commands,
    settings: Res<VerletSettings>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut cache: ResMut<MaterialCache>,
    ropes: Query<RopeChanged, Or<(Changed<VerletRope>, Without<RopeSim>)>>,
    globals: Query<&GlobalTransform>,
) {
    for (entity, rope, global, old, material) in &ropes {
        if old.is_some_and(|sim| sim.source == *rope) {
            continue;
        }
        if let Some(old) = old {
            commands.entity(old.visual).try_despawn();
        }
        let (start, end) = rope_anchors(rope, global, &globals);
        let body = lay_rope(rope, start, end, settings.gravity);
        let sides = rope.sides.clamp(3, 16) as usize;
        let (repeats, girth) = if rope.uv_tile > 1e-3 {
            (
                body.chain_length() / rope.uv_tile,
                std::f32::consts::TAU * rope.radius / rope.uv_tile,
            )
        } else {
            (1.0, 1.0)
        };
        let mut tube = mesh::rope_mesh_tiled(body.particles.len(), sides, repeats, girth);
        mesh::write_rope(
            &mut tube,
            &body,
            &global.affine().inverse(),
            rope.radius,
            sides,
        );
        let handle = meshes.add(tube);
        let material = material
            .map(|m| m.0.clone())
            .unwrap_or_else(|| cache.get(&mut materials, rope.color, false));
        let visual = commands
            .spawn((
                Name::new("verlet-rope"),
                VerletVisual,
                Mesh3d(handle.clone()),
                MeshMaterial3d(material),
                Transform::IDENTITY,
                local_aabb(&body, &global.affine().inverse(), rope.radius + 0.05),
                ChildOf(entity),
            ))
            .id();
        visible_range(&mut commands, visual, &settings);
        commands.entity(entity).insert(RopeSim {
            body,
            mesh: handle,
            visual,
            accum: 0.0,
            accel: Vec::new(),
            source: rope.clone(),
        });
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn build_cloths(
    mut commands: Commands,
    settings: Res<VerletSettings>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut cache: ResMut<MaterialCache>,
    cloths: Query<ClothChanged, Or<(Changed<VerletCloth>, Without<ClothSim>)>>,
) {
    for (entity, cloth, global, old, material) in &cloths {
        if old.is_some_and(|sim| sim.source == *cloth) {
            continue;
        }
        if let Some(old) = old {
            commands.entity(old.visual).try_despawn();
        }
        let (cols, rows) = (
            cloth.cols.clamp(1, 64) as usize,
            cloth.rows.clamp(1, 64) as usize,
        );
        let rest = solver::cloth_rest(cols, rows, cloth.size.max(Vec2::splat(0.05)));
        let world: Vec<Vec3> = rest.iter().map(|p| global.transform_point(*p)).collect();
        let mut body = solver::cloth(&world, cols, rows, cloth.bunch);
        let pinned = cloth_pins(cloth.pin, cols, rows);
        for &i in &pinned {
            body.particles[i].pinned = true;
        }
        let step = Step {
            gravity: settings.gravity * cloth.gravity_scale,
            damping: 4.0,
            stiffness: cloth.stiffness,
            iterations: cloth.iterations,
            ..Step::default()
        };
        for _ in 0..60 {
            body.step(&step, &[]);
        }
        let tris = solver::grid_triangles(cols, rows);
        let mut grid = mesh::cloth_mesh(cols, rows, &tris);
        mesh::write_cloth(&mut grid, &body, &tris, &global.affine().inverse());
        let handle = meshes.add(grid);
        let material = material
            .map(|m| m.0.clone())
            .unwrap_or_else(|| cache.get(&mut materials, cloth.color, true));
        let visual = commands
            .spawn((
                Name::new("verlet-cloth"),
                VerletVisual,
                Mesh3d(handle.clone()),
                MeshMaterial3d(material),
                Transform::IDENTITY,
                local_aabb(&body, &global.affine().inverse(), cloth.thickness + 0.05),
                ChildOf(entity),
            ))
            .id();
        visible_range(&mut commands, visual, &settings);
        commands.entity(entity).insert(ClothSim {
            body,
            rest,
            pinned,
            tris,
            mesh: handle,
            visual,
            accum: 0.0,
            accel: Vec::new(),
            source: cloth.clone(),
        });
    }
}

/// Distância ao quadrado da câmara activa de maior ordem.
fn eye(cameras: &Query<(&Camera, &GlobalTransform), With<Camera3d>>) -> Option<Vec3> {
    cameras
        .iter()
        .filter(|(camera, _)| camera.is_active)
        .max_by_key(|(camera, _)| camera.order)
        .map(|(_, g)| g.translation())
}

/// Esferas que tocam a caixa `(lo, hi)` alargada por `margin`.
fn near_spheres(all: &[Sphere], (lo, hi): (Vec3, Vec3), margin: f32, out: &mut Vec<Sphere>) {
    out.clear();
    out.extend(all.iter().copied().filter(|s| {
        let reach = s.radius + margin;
        s.center.cmpge(lo - reach).all() && s.center.cmple(hi + reach).all()
    }));
}

/// Quantos sub-passos fixos correm neste frame (e o resto que fica).
fn substeps(accum: &mut f32, dt: f32, settings: &VerletSettings) -> u32 {
    *accum += dt;
    let mut n = 0;
    while *accum >= settings.substep && n < settings.max_substeps {
        *accum -= settings.substep;
        n += 1;
    }
    if n == settings.max_substeps {
        // Atrasado: não acumular dívida (a corda abranda em vez de saltar).
        *accum = accum.min(settings.substep);
    }
    n
}

#[cfg(feature = "terrain")]
type Terrain<'w> = Option<Res<'w, bevy_ext_terrain_runtime::runtime::TerrainRuntime>>;
#[cfg(not(feature = "terrain"))]
type Terrain<'w> = Option<Res<'w, VerletGround>>;

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn simulate(
    time: Res<Time>,
    settings: Res<VerletSettings>,
    wind: Res<VerletWind>,
    ground_plane: Res<VerletGround>,
    terrain: Terrain,
    cameras: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
    colliders: Query<(&GlobalTransform, &VerletCollider)>,
    globals: Query<&GlobalTransform>,
    mut ropes: Query<(&VerletRope, &GlobalTransform, &mut RopeSim), Without<ClothSim>>,
    mut cloths: Query<(&VerletCloth, &GlobalTransform, &mut ClothSim), Without<RopeSim>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut boxes: Query<&mut Aabb, With<VerletVisual>>,
    mut scratch: Local<(Vec<Sphere>, Vec<Sphere>)>,
) {
    if !settings.enabled {
        return;
    }
    let dt = time.delta_secs();
    if dt <= 0.0 || dt > settings.skip_delta {
        return;
    }
    let t = time.elapsed_secs();
    let eye = eye(&cameras);
    let max_sq = settings.max_distance * settings.max_distance;
    let awake = |p: Vec3| eye.is_none_or(|e| e.distance_squared(p) <= max_sq);

    let plane = ground_plane.height;
    #[cfg(feature = "terrain")]
    let terrain = terrain.as_deref();
    #[cfg(feature = "terrain")]
    let ground_fn = move |x: f32, z: f32| match terrain {
        Some(t) if t.in_field(x, z) => Some(t.sample(x, z)),
        _ => plane,
    };
    #[cfg(not(feature = "terrain"))]
    let ground_fn = {
        let _ = terrain;
        move |_: f32, _: f32| plane
    };
    let ground: &dyn Fn(f32, f32) -> Option<f32> = &ground_fn;

    let (all, near) = &mut *scratch;
    all.clear();
    all.extend(colliders.iter().map(|(g, c)| Sphere {
        center: g.transform_point(c.offset),
        radius: c.radius * g.scale().max_element(),
    }));

    for (rope, global, mut sim) in &mut ropes {
        let (start, end) = rope_anchors(rope, global, &globals);
        if !awake(start) {
            sim.accum = 0.0;
            continue;
        }
        let sim = &mut *sim;
        // Teletransporte (troca de cena, respawn): voltar a assentar.
        if sim.body.particles[0].pos.distance_squared(start) > 100.0 {
            sim.body = lay_rope(rope, start, end, settings.gravity);
        }
        let n = substeps(&mut sim.accum, dt, &settings);
        if n == 0 {
            continue;
        }
        let last = sim.body.particles.len() - 1;
        if rope.collide {
            near_spheres(all, sim.body.bounds(), rope.radius + 0.5, near);
        } else {
            near.clear();
        }
        let step = Step {
            dt: settings.substep,
            gravity: settings.gravity * rope.gravity_scale,
            damping: rope.damping,
            stiffness: rope.stiffness,
            iterations: rope.iterations,
            thickness: rope.radius,
            friction: 0.6,
            spheres: near,
            ground: rope.collide.then_some(ground),
        };
        let wind_here = wind.at(t, start);
        for k in 1..=n {
            // As pontas presas andam em linha até à posição deste frame.
            let f = k as f32 / n as f32;
            let p0 = sim.body.particles[0].pos;
            sim.body.particles[0].pos = p0.lerp(start, f);
            if !rope.free_end {
                let pn = sim.body.particles[last].pos;
                sim.body.particles[last].pos = pn.lerp(end, f);
            }
            solver::drag_accel(
                &sim.body,
                wind_here,
                step.dt,
                rope.wind_scale,
                &mut sim.accel,
            );
            let accel = std::mem::take(&mut sim.accel);
            sim.body.step(&step, &accel);
            sim.accel = accel;
        }
        if let Some(mut mesh) = meshes.get_mut(&sim.mesh) {
            let to_local: Affine3A = global.affine().inverse();
            mesh::write_rope(
                &mut mesh,
                &sim.body,
                &to_local,
                rope.radius,
                rope.sides.clamp(3, 16) as usize,
            );
            if let Ok(mut aabb) = boxes.get_mut(sim.visual) {
                *aabb = local_aabb(&sim.body, &to_local, rope.radius + 0.05);
            }
        }
    }

    for (cloth, global, mut sim) in &mut cloths {
        let anchor = global.translation();
        if !awake(anchor) {
            sim.accum = 0.0;
            continue;
        }
        let sim = &mut *sim;
        let pins: Vec<(usize, Vec3)> = sim
            .pinned
            .iter()
            .map(|&i| (i, global.transform_point(sim.rest[i])))
            .collect();
        if pins
            .first()
            .is_some_and(|(i, p)| sim.body.particles[*i].pos.distance_squared(*p) > 100.0)
        {
            for (i, p) in sim.rest.iter().enumerate() {
                sim.body.particles[i].pos = global.transform_point(*p);
                sim.body.particles[i].prev = sim.body.particles[i].pos;
            }
        }
        let n = substeps(&mut sim.accum, dt, &settings);
        if n == 0 {
            continue;
        }
        if cloth.collide {
            near_spheres(all, sim.body.bounds(), cloth.thickness + 0.5, near);
        } else {
            near.clear();
        }
        let step = Step {
            dt: settings.substep,
            gravity: settings.gravity * cloth.gravity_scale,
            damping: cloth.damping,
            stiffness: cloth.stiffness,
            iterations: cloth.iterations,
            thickness: cloth.thickness,
            friction: 0.8,
            spheres: near,
            ground: cloth.collide.then_some(ground),
        };
        let wind_here = wind.at(t, anchor);
        for k in 1..=n {
            let f = k as f32 / n as f32;
            for (i, p) in &pins {
                let from = sim.body.particles[*i].pos;
                sim.body.particles[*i].pos = from.lerp(*p, f);
            }
            solver::aero_accel(
                &sim.body,
                &sim.tris,
                wind_here,
                step.dt,
                cloth.wind_scale,
                &mut sim.accel,
            );
            let accel = std::mem::take(&mut sim.accel);
            sim.body.step(&step, &accel);
            sim.accel = accel;
        }
        if let Some(mut mesh) = meshes.get_mut(&sim.mesh) {
            let to_local: Affine3A = global.affine().inverse();
            mesh::write_cloth(&mut mesh, &sim.body, &sim.tris, &to_local);
            if let Ok(mut aabb) = boxes.get_mut(sim.visual) {
                *aabb = local_aabb(&sim.body, &to_local, cloth.thickness + 0.05);
            }
        }
    }
}

/// A caixa do corpo no espaço da malha (a do dono), com folga.
fn local_aabb(body: &Body, to_local: &Affine3A, pad: f32) -> Aabb {
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for particle in &body.particles {
        let p = to_local.transform_point3(particle.pos);
        lo = lo.min(p);
        hi = hi.max(p);
    }
    if lo.x > hi.x {
        return Aabb::from_min_max(Vec3::ZERO, Vec3::ZERO);
    }
    Aabb::from_min_max(lo - Vec3::splat(pad), hi + Vec3::splat(pad))
}

fn visible_range(commands: &mut Commands, visual: Entity, settings: &VerletSettings) {
    if settings.visible_distance > 0.0 {
        commands
            .entity(visual)
            // By the mesh AABB (`local_aabb`): a fence rope lives in its
            // fence's frame, whose origin can be the world origin kilometres
            // away, so the translation alone hid ropes next to the camera.
            .insert(VisibilityRange {
                use_aabb: true,
                ..VisibilityRange::abrupt(0.0, settings.visible_distance)
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::time::TimeUpdateStrategy;
    use std::time::Duration;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f32(
                1.0 / 60.0,
            )))
            .insert_resource(VerletGround { height: Some(0.0) })
            .add_plugins(VerletPlugin);
        app
    }

    #[test]
    fn a_rope_hangs_follows_its_owner_and_dies_with_it() {
        let mut app = app();
        let owner = app
            .world_mut()
            .spawn((
                Transform::from_xyz(0.0, 3.0, 0.0),
                VerletRope {
                    end: Vec3::new(2.0, 0.0, 0.0),
                    slack: 1.2,
                    ..default()
                },
            ))
            .id();
        for _ in 0..120 {
            app.update();
        }
        let sim = app
            .world()
            .get::<RopeSim>(owner)
            .expect("a corda montou-se");
        let middle = sim.body.particles[sim.body.particles.len() / 2].pos;
        assert!(middle.y < 2.6, "a corda não desceu: {middle}");
        let visual = sim.visual;
        assert!(app.world().get::<Mesh3d>(visual).is_some());

        // Mover o dono: as pontas seguem.
        app.world_mut()
            .get_mut::<Transform>(owner)
            .unwrap()
            .translation
            .x = 1.0;
        for _ in 0..30 {
            app.update();
        }
        let sim = app.world().get::<RopeSim>(owner).unwrap();
        assert!((sim.body.particles[0].pos - Vec3::new(1.0, 3.0, 0.0)).length() < 1e-3);

        app.world_mut().entity_mut(owner).remove::<VerletRope>();
        app.update();
        app.update();
        assert!(
            app.world().get_entity(visual).is_err(),
            "a malha ficou órfã"
        );
    }

    #[test]
    fn a_banner_flies_in_the_wind() {
        let mut app = app();
        let owner = app
            .world_mut()
            .spawn((Transform::from_xyz(0.0, 4.0, 0.0), VerletCloth::default()))
            .id();
        for _ in 0..60 {
            app.update();
        }
        let calm = {
            let sim = app.world().get::<ClothSim>(owner).unwrap();
            sim.body.particles.last().unwrap().pos
        };
        app.insert_resource(VerletWind {
            direction: Vec3::Z,
            speed: 9.0,
            gust: 0.0,
        });
        for _ in 0..300 {
            app.update();
        }
        let sim = app.world().get::<ClothSim>(owner).unwrap();
        let blown = sim.body.particles.last().unwrap().pos;
        assert!(blown.z > calm.z + 0.2, "calmo {calm}, com vento {blown}");
    }

    #[test]
    fn a_collider_pushes_the_rope_aside() {
        let mut app = app();
        let owner = app
            .world_mut()
            .spawn((
                Transform::from_xyz(-1.0, 1.0, 0.0),
                VerletRope {
                    end: Vec3::new(2.0, 0.0, 0.0),
                    slack: 1.02,
                    ..default()
                },
            ))
            .id();
        app.world_mut().spawn((
            Transform::from_xyz(0.0, 0.0, 0.0),
            VerletCollider {
                radius: 0.4,
                offset: Vec3::new(0.0, 1.0, 0.0),
            },
        ));
        for _ in 0..120 {
            app.update();
        }
        let sim = app.world().get::<RopeSim>(owner).unwrap();
        for p in &sim.body.particles {
            assert!(
                p.pos.distance(Vec3::new(0.0, 1.0, 0.0)) > 0.4,
                "dentro do colisor: {}",
                p.pos
            );
        }
    }
}
