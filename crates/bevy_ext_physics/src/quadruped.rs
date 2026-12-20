//! IK das quatro patas: os quadrúpedes assentam as patas na encosta.
//!
//! O mesmo caminho dos pés dos bípedes ([`crate::ik`]): um `TwoBoneIk` do
//! `bevy_skeleton_modifiers` (o `TwoBoneIK3D` do Godot 4.7) por pata, com o
//! alvo escrito aqui depois da animação e antes da pilha de modificadores.
//! O animal anda com o corpo assente no chão do centro; numa encosta as
//! patas de cima enterravam-se e as de baixo flutuavam. Por pata, o alvo
//! desce/sobe a diferença entre o chão debaixo dela e o chão do centro — só
//! na fase de apoio (a pata no ar continua a do clip).
//!
//! Ossos (os nomes dos rigs da fauna gerada): traseiras `*UpLeg`/`thigh_*`,
//! dianteiras `*Arm`/`upperarm_*` (nunca `ForeArm`/`lowerarm`); a cadeia é
//! osso → primeiro filho → primeiro neto (`UpLeg → Leg → HindFoot`,
//! `Arm → ForeArm → FrontFoot`, `thigh → calf → foot`).
//!
//! Quem conduz o jogo põe [`QuadrupedIk`] na entidade do animal e escreve o
//! `weight` (0 com o rig congelado, a saltar ou a morrer).

use bevy::prelude::*;
use bevy_skeleton_modifiers::{BoneRest, ModifierCommon, TwoBoneIk};

use crate::ik::{current_global, walk_bones};

/// Um quadrúpede cujas patas assentam no chão.
#[derive(Component, Debug, Clone, Copy)]
pub struct QuadrupedIk {
    /// Raiz da subárvore de ossos (a entidade da cena, ou o `AnimationPlayer`).
    pub root: Entity,
    /// Peso do IK (0 = a pose do clip passa limpa).
    pub weight: f32,
}

impl QuadrupedIk {
    pub fn new(root: Entity) -> Self {
        Self { root, weight: 1.0 }
    }
}

/// Uma pata ligada.
#[derive(Clone, Copy, Debug)]
pub struct QuadrupedLeg {
    pub owner: Entity,
    pub target: Entity,
    /// (coxa, canela, pé).
    pub bones: (Entity, Entity, Entity),
    /// Altura do pé acima do chão do centro na pose de ligação (m, mundo).
    pub rest_sole: f32,
}

/// As patas ligadas (2 a 4: um rig a que falte uma pata ainda assenta as outras).
#[derive(Component, Clone, Debug)]
pub struct QuadrupedIkRig {
    pub root: Entity,
    pub legs: Vec<QuadrupedLeg>,
}

/// Marca a entidade alvo de uma pata (o driver só escreve nestas).
#[derive(Component)]
pub struct QuadrupedTarget;

/// Distância à câmara a partir da qual o IK das patas desliga.
pub const QUADRUPED_IK_MAX_DISTANCE: f32 = 35.0;
/// A maior correção vertical de uma pata, em fração do comprimento da perna.
const MAX_LIFT_FRACTION: f32 = 0.45;

fn normalized(name: &str) -> String {
    name.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
        .collect()
}

/// Lado do osso: `Some(false)` esquerda, `Some(true)` direita.
fn side(name: &str) -> Option<bool> {
    let n = normalized(name);
    if n.contains("left") || n.ends_with("_l") || n.ends_with(".l") {
        Some(false)
    } else if n.contains("right") || n.ends_with("_r") || n.ends_with(".r") {
        Some(true)
    } else {
        None
    }
}

/// O osso de cima de uma pata: `Some(true)` traseira, `Some(false)` dianteira.
pub fn leg_root_kind(name: &str) -> Option<bool> {
    let n = normalized(name);
    if n.contains("upleg") || n.contains("thigh") {
        return Some(true);
    }
    let lower_arm = n.contains("forearm") || n.contains("lowerarm");
    if !lower_arm
        && (n.contains("upperarm")
            || n.ends_with("arm")
            || n.contains("arm_")
            || n.contains("arm."))
    {
        return Some(false);
    }
    None
}

fn first_named_child(
    entity: Entity,
    children: &Query<&Children>,
    names: &Query<&Name>,
) -> Option<Entity> {
    children
        .get(entity)
        .ok()?
        .iter()
        .find(|c| names.contains(*c))
}

/// As patas de um rig: (traseira?, lado, coxa, canela, pé).
fn find_legs(
    root: Entity,
    children: &Query<&Children>,
    names: &Query<&Name>,
) -> Vec<(bool, bool, Entity, Entity, Entity)> {
    let mut bones = Vec::new();
    walk_bones(root, children, names, &mut bones);
    let mut out: Vec<(bool, bool, Entity, Entity, Entity)> = Vec::new();
    for (upper, name) in &bones {
        let (Some(hind), Some(right)) = (leg_root_kind(name), side(name)) else {
            continue;
        };
        if out.iter().any(|l| l.0 == hind && l.1 == right) {
            continue;
        }
        let Some(middle) = first_named_child(*upper, children, names) else {
            continue;
        };
        let Some(foot) = first_named_child(middle, children, names) else {
            continue;
        };
        out.push((hind, right, *upper, middle, foot));
    }
    out
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(crate) fn quadruped_bind_system(
    mut commands: Commands,
    pending: Query<(Entity, &QuadrupedIk), Without<QuadrupedIkRig>>,
    bound: Query<(Entity, &QuadrupedIk, &QuadrupedIkRig)>,
    locals: Query<&Transform>,
    globals: Query<&GlobalTransform>,
    names: Query<&Name>,
    children: Query<&Children>,
    mut frame: Local<u32>,
) {
    *frame = frame.wrapping_add(1);
    // Subárvore trocada (tier de LOD) ou raiz mudada: soltar e voltar a ligar.
    for (entity, ik, rig) in &bound {
        let dead = rig.root != ik.root
            || rig.legs.iter().any(|leg| {
                !locals.contains(leg.target)
                    || !locals.contains(leg.bones.0)
                    || !locals.contains(leg.bones.2)
            });
        if dead {
            for leg in &rig.legs {
                commands.entity(leg.owner).try_despawn();
                commands.entity(leg.target).try_despawn();
            }
            commands.entity(entity).try_remove::<QuadrupedIkRig>();
        }
    }
    if !(*frame).is_multiple_of(15) {
        return;
    }
    for (entity, ik) in &pending {
        let found = find_legs(ik.root, &children, &names);
        if found.len() < 2 {
            continue; // cena ainda a carregar, ou rig sem patas
        }
        let base_y = globals
            .get(entity)
            .map(|g| g.translation().y)
            .unwrap_or(0.0);
        let mut legs = Vec::with_capacity(found.len());
        for (index, (hind, right, upper, middle, foot)) in found.into_iter().enumerate() {
            let target = commands
                .spawn((
                    Name::new(format!(
                        "vael-paw-target-{}{}",
                        if hind { "hind" } else { "front" },
                        if right { "R" } else { "L" }
                    )),
                    QuadrupedTarget,
                    ChildOf(ik.root),
                    Transform::default(),
                ))
                .id();
            let owner = commands
                .spawn((
                    Name::new(format!("vael-paw-ik-{index}")),
                    TwoBoneIk::new(upper, middle, foot, target),
                    ModifierCommon {
                        active: false,
                        influence: 0.0,
                        order: 0,
                    },
                    // Só para o snapshot do debug encontrar o dono.
                    Transform::default(),
                    ChildOf(entity),
                ))
                .id();
            for bone in [upper, middle, foot] {
                if let Ok(local) = locals.get(bone) {
                    commands.entity(bone).insert(BoneRest(*local));
                }
            }
            let rest_sole = globals
                .get(foot)
                .map(|g| g.translation().y - base_y)
                .unwrap_or(0.0);
            legs.push(QuadrupedLeg {
                owner,
                target,
                bones: (upper, middle, foot),
                rest_sole,
            });
        }
        commands.entity(entity).insert(QuadrupedIkRig {
            root: ik.root,
            legs,
        });
    }
}

/// Alvos das patas (ver o módulo). Corre depois da animação e antes da
/// pilha de modificadores, como o [`crate::ik`] dos bípedes.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn quadruped_target_system(
    rigs: Query<(Entity, &QuadrupedIk, &QuadrupedIkRig)>,
    mut commons: Query<&mut ModifierCommon, With<TwoBoneIk>>,
    mut targets: Query<&mut Transform, With<QuadrupedTarget>>,
    locals: Query<(&Transform, Option<&ChildOf>), Without<QuadrupedTarget>>,
    globals: Query<&GlobalTransform>,
    terrain: Option<Res<bevy_ext_terrain_runtime::runtime::TerrainRuntime>>,
    cameras: Query<(&Camera, &GlobalTransform), With<Camera3d>>,
) {
    let eye = cameras
        .iter()
        .filter(|(camera, _)| camera.is_active)
        .max_by_key(|(camera, _)| camera.order)
        .map(|(_, global)| global.translation());
    let deactivate = |commons: &mut Query<&mut ModifierCommon, With<TwoBoneIk>>, owner: Entity| {
        if commons.get(owner).is_ok_and(|c| c.active)
            && let Ok(mut c) = commons.get_mut(owner)
        {
            c.active = false;
        }
    };
    let Some(terrain) = terrain.as_deref() else {
        for (_, _, rig) in &rigs {
            for leg in &rig.legs {
                deactivate(&mut commons, leg.owner);
            }
        }
        return;
    };
    for (entity, ik, rig) in &rigs {
        let Some(body) = current_global(entity, &locals, &globals) else {
            continue;
        };
        let centre = body.translation();
        let far = eye.is_some_and(|eye| {
            centre.distance_squared(eye) > QUADRUPED_IK_MAX_DISTANCE * QUADRUPED_IK_MAX_DISTANCE
        });
        let weight = ik.weight.clamp(0.0, 1.0);
        if weight <= 0.0 || far || !terrain.in_field(centre.x, centre.z) {
            for leg in &rig.legs {
                deactivate(&mut commons, leg.owner);
            }
            continue;
        }
        let ground_centre = terrain.sample(centre.x, centre.z);
        let Some(root_global) = current_global(rig.root, &locals, &globals) else {
            continue;
        };
        let to_root = root_global.affine().inverse();
        for leg in &rig.legs {
            let (Some(hip), Some(knee), Some(foot)) = (
                current_global(leg.bones.0, &locals, &globals),
                current_global(leg.bones.1, &locals, &globals),
                current_global(leg.bones.2, &locals, &globals),
            ) else {
                deactivate(&mut commons, leg.owner);
                continue;
            };
            let (hip_p, knee_p, foot_p) =
                (hip.translation(), knee.translation(), foot.translation());
            let leg_len = knee_p.distance(hip_p) + foot_p.distance(knee_p);
            let ground_here = if terrain.in_field(foot_p.x, foot_p.z) {
                terrain.sample(foot_p.x, foot_p.z)
            } else {
                ground_centre
            };
            let max_lift = leg_len * MAX_LIFT_FRACTION;
            let delta = (ground_here - ground_centre).clamp(-max_lift, max_lift);
            // Fase de apoio: a pata perto da altura de repouso (relativa ao
            // chão do centro) está no chão; levantada, é balanço.
            let sole = foot_p.y - ground_centre;
            let lift = (sole - leg.rest_sole - 0.02).max(0.0);
            let stance = (1.0 - lift / (0.25 * leg_len).max(0.04)).clamp(0.0, 1.0);
            let dy = delta * stance;
            if dy.abs() < 1e-3 {
                deactivate(&mut commons, leg.owner);
                continue;
            }
            let mut goal = Vec3::new(foot_p.x, foot_p.y + dy, foot_p.z);
            // Nunca esticar a perna a direito (o joelho tranca e treme).
            let reach = goal - hip_p;
            let soft = leg_len * 0.985;
            if reach.length() > soft && reach.length() > 1e-4 {
                goal = hip_p + reach * (soft / reach.length());
            }
            let local = to_root.transform_point3(goal);
            if let Ok(mut tf) = targets.get_mut(leg.target)
                && tf.translation != local
            {
                tf.translation = local;
            }
            if let Ok(mut common) = commons.get_mut(leg.owner)
                && (!common.active || (common.influence - weight).abs() > 1e-3)
            {
                common.active = true;
                common.influence = weight;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leg_roots_by_name() {
        for hind in ["LeftUpLeg", "RightUpLeg", "thigh_l", "thigh_r"] {
            assert_eq!(leg_root_kind(hind), Some(true), "{hind}");
        }
        for front in ["LeftArm", "RightArm", "upperarm_l", "upperarm_r"] {
            assert_eq!(leg_root_kind(front), Some(false), "{front}");
        }
        for not_root in [
            "LeftForeArm",
            "lowerarm_l",
            "LeftLeg",
            "calf_l",
            "Spine",
            "Tail1",
            "LeftHindFoot",
        ] {
            assert_eq!(leg_root_kind(not_root), None, "{not_root}");
        }
        assert_eq!(side("LeftUpLeg"), Some(false));
        assert_eq!(side("upperarm_r"), Some(true));
        assert_eq!(side("Spine"), None);
    }

    #[derive(Resource, Default)]
    struct Found(Vec<(bool, bool, Entity, Entity, Entity)>);

    #[test]
    fn finds_four_legs_on_a_wolf_rig() {
        let mut app = App::new();
        app.init_resource::<Found>();
        let world = app.world_mut();
        let root = world.spawn(Name::new("Armature")).id();
        let hips = world.spawn((Name::new("Hips"), ChildOf(root))).id();
        let spine = world.spawn((Name::new("Spine3"), ChildOf(hips))).id();
        for (upper, mid, foot, parent) in [
            ("LeftUpLeg", "LeftLeg", "LeftHindFoot", hips),
            ("RightUpLeg", "RightLeg", "RightHindFoot", hips),
            ("LeftArm", "LeftForeArm", "LeftFrontFoot", spine),
            ("RightArm", "RightForeArm", "RightFrontFoot", spine),
        ] {
            let a = world.spawn((Name::new(upper), ChildOf(parent))).id();
            let b = world.spawn((Name::new(mid), ChildOf(a))).id();
            let c = world.spawn((Name::new(foot), ChildOf(b))).id();
            world.spawn((Name::new(format!("{foot}Toe")), ChildOf(c)));
        }
        world.spawn((Name::new("Tail1"), ChildOf(hips)));
        app.add_systems(
            Update,
            move |children: Query<&Children>, names: Query<&Name>, mut found: ResMut<Found>| {
                found.0 = find_legs(root, &children, &names);
            },
        );
        app.update();
        let found = &app.world().resource::<Found>().0;
        assert_eq!(found.len(), 4);
        let names: Vec<String> = found
            .iter()
            .map(|l| app.world().get::<Name>(l.4).unwrap().as_str().to_owned())
            .collect();
        for foot in [
            "LeftHindFoot",
            "RightHindFoot",
            "LeftFrontFoot",
            "RightFrontFoot",
        ] {
            assert!(names.iter().any(|n| n == foot), "{foot} em {names:?}");
        }
    }
}
