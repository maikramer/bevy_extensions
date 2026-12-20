//! O plugin: lê as pontes do mundo e gera a geometria.
//!
//! Uma ponte é uma entidade com [`BridgeSpec`]. Em cada frame o plugin olha as
//! que nasceram ou mudaram (ou todas, quando as definições mudam), compara com
//! o que as gerou da última vez ([`BridgeBuilt`]) e põe na fila as que ficaram
//! diferentes. A fila gera até `BridgeSettings::batch` pontes por frame: os
//! filhos antigos saem, os novos entram com uma malha por material e, com a
//! feature `physics`, a entidade ganha o colisor — caixas que seguem a curva
//! do tabuleiro (onde se pisa) e os guardas.
//!
//! O chão e os materiais são os das cercas: [`bevy_ext_fence::FenceGroundProvider`]
//! (o jogo põe aqui o terreno; sem ele as pontas ficam à cota autorada) e o
//! cache de `FenceMaterials` (o mesmo conjunto de texturas é o mesmo material).
//! As definições chegam por [`BridgeStyleSet`] e [`BridgeSettingsValue`] — o
//! jogo copia-as dos recursos da cena (`SceneSetting`).

use std::collections::{HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

use bevy::ecs::entity::Entities;
use bevy::math::EulerRot;
use bevy::prelude::*;
use bevy_ext_fence::layout::{FenceFrame, Slot};
use bevy_ext_fence::material::FenceMaterials;
use bevy_ext_fence::mesh;
use bevy_ext_gltf::textures::WorldTiledTextures;
use bevy_ext_scene::BridgeSpec;

use crate::layout::{self, BridgeLayout};
use crate::specs::{BridgeKind, BridgeSettings, BridgeStyle, find, resolve};

/// As predefinições do mundo, por ordem de edição.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct BridgeStyleSet(pub Vec<BridgeStyle>);

/// As definições globais; `None` até o host as dar (ficam as por omissão).
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct BridgeSettingsValue(pub Option<BridgeSettings>);

/// A entidade já tem a malha; o número é o que a gerou.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct BridgeBuilt(pub u64);

/// Filho gerado de uma ponte (vai com ela ao refazer).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct BridgePart;

/// Marca o colisor que o plugin pôs (para o tirar sem tocar nos outros).
#[cfg(feature = "physics")]
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct BridgeCollider;

/// Marca o corpo fixo que o plugin pôs com o colisor.
#[cfg(feature = "physics")]
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct BridgeBody;

/// Que colisor a ponte leva (`bridge-collider`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ColliderMode {
    /// O tabuleiro e os guardas: ninguém cai para lá das cordas.
    #[default]
    Rails,
    /// Só onde se pisa — dá para cair da ponte.
    Deck,
    /// Nenhum.
    None,
}

impl ColliderMode {
    #[cfg(feature = "physics")]
    fn parse(text: Option<&str>) -> Self {
        match text.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("deck" | "tabuleiro" | "tabler" | "floor") => Self::Deck,
            Some("none" | "off" | "0" | "false" | "sem") => Self::None,
            _ => Self::Rails,
        }
    }
}

/// Espessura do colisor do tabuleiro (m): o herói não atravessa por túnel.
pub const DECK_THICKNESS: f32 = 0.4;
/// Espessura do colisor dos guardas (m).
pub const RAIL_THICKNESS: f32 = 0.14;
/// Comprimento máximo de cada caixa do tabuleiro (m): mais caixas, mais
/// perto da curva — as pontas tocam-se, sem degraus.
const DECK_STEP: f32 = 1.5;

#[derive(Resource, Default)]
struct BridgeQueue {
    pending: VecDeque<Entity>,
    queued: HashSet<Entity>,
}

impl BridgeQueue {
    fn push(&mut self, entity: Entity) {
        if self.queued.insert(entity) {
            self.pending.push_back(entity);
        }
    }

    fn pop(&mut self, entities: &Entities) -> Option<Entity> {
        loop {
            let entity = self.pending.pop_front()?;
            self.queued.remove(&entity);
            if entities.contains(entity) {
                return Some(entity);
            }
        }
    }
}

/// Gera as pontes do mundo a partir de [`BridgeSpec`].
pub struct BridgePlugin;

impl Plugin for BridgePlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<crate::specs::BridgeSettingsPlugin>() {
            app.add_plugins(crate::specs::BridgeSettingsPlugin);
        }
        // O sampler repetido das texturas do pool tem um dono; sem o registo
        // o material carrega na mesma, só repete mal.
        if !app.is_plugin_added::<bevy_ext_gltf::textures::TexturesPlugin>() {
            app.add_plugins(bevy_ext_gltf::textures::TexturesPlugin);
        }
        app.init_resource::<bevy_ext_fence::FenceGroundProvider>()
            .init_resource::<FenceMaterials>()
            .init_resource::<BridgeStyleSet>()
            .init_resource::<BridgeSettingsValue>()
            .init_resource::<BridgeQueue>()
            .add_systems(Update, (collect_bridges, build_bridges, forget_bridges).chain());
    }
}

fn settings_of(settings: &BridgeSettingsValue) -> BridgeSettings {
    settings.0.clone().unwrap_or_default()
}

/// A moldura de uma entidade: posição, yaw e escala uniforme.
pub fn frame_of(global: &GlobalTransform) -> FenceFrame {
    let (scale, rotation, origin) = global.to_scale_rotation_translation();
    FenceFrame {
        origin,
        yaw: rotation.to_euler(EulerRot::YXZ).0,
        scale: scale.x.abs().max(1e-3),
    }
}

/// A semente da variação: o nome da ponte (estável entre sessões) ou, sem
/// nome, a própria linha.
pub fn seed_key(name: Option<&Name>, spec: &BridgeSpec) -> u64 {
    let mut hasher = DefaultHasher::new();
    match name.map(|name| name.as_str()).filter(|name| !name.is_empty()) {
        Some(name) => name.hash(&mut hasher),
        None => spec.points.hash(&mut hasher),
    }
    hasher.finish()
}

/// O que gerou uma ponte: o pedido, a predefinição resolvida, a moldura e as
/// definições globais. Muda um, muda o número — e a ponte volta à fila.
fn fingerprint(spec: &BridgeSpec, style: &BridgeStyle, frame: &FenceFrame, settings: Option<&BridgeSettings>) -> u64 {
    let mut hasher = DefaultHasher::new();
    (format!("{spec:?}"), format!("{style:?}"), format!("{settings:?}")).hash(&mut hasher);
    // O milímetro chega: a ponte não se refaz por um assentamento sub-milimétrico.
    for value in [
        frame.origin.x,
        frame.origin.y,
        frame.origin.z,
        frame.yaw,
        frame.scale,
    ] {
        (value * 1000.0).round().to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

#[allow(clippy::type_complexity)]
fn collect_bridges(
    mut queue: ResMut<BridgeQueue>,
    settings: Res<BridgeSettingsValue>,
    styles: Res<BridgeStyleSet>,
    bridges: Query<(Entity, Ref<BridgeSpec>, Option<&Name>, Option<&GlobalTransform>, Option<&BridgeBuilt>)>,
) {
    let definitions_changed = settings.is_changed() || styles.is_changed();
    let defaults = settings_of(&settings);
    for (entity, spec, name, global, built) in &bridges {
        if !definitions_changed && built.is_some() && !spec.is_changed() {
            continue;
        }
        let Some(global) = global else {
            continue;
        };
        let key = spec.style.as_deref().unwrap_or(&defaults.default_style);
        let Some(style) = find(&styles.0, key) else {
            continue;
        };
        let frame = frame_of(global);
        let fingerprint = fingerprint(&spec, &resolve(&spec, style), &frame, settings.0.as_ref());
        let _ = name;
        if built.is_none_or(|built| built.0 != fingerprint) {
            queue.push(entity);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn build_bridges(
    mut commands: Commands,
    entities: &Entities,
    mut queue: ResMut<BridgeQueue>,
    settings: Res<BridgeSettingsValue>,
    styles: Res<BridgeStyleSet>,
    ground: Res<bevy_ext_fence::FenceGroundProvider>,
    mut materials: ResMut<FenceMaterials>,
    server: Option<Res<AssetServer>>,
    mut tiled: Option<ResMut<WorldTiledTextures>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut standard: ResMut<Assets<StandardMaterial>>,
    bridges: Query<(Entity, &BridgeSpec, Option<&Name>, &GlobalTransform)>,
    parts: Query<(Entity, &ChildOf), With<BridgePart>>,
    dynamic: Option<Res<bevy_ext_fence::DynamicRopes>>,
) {
    let dynamic = dynamic.is_some_and(|d| d.0);
    let defaults = settings_of(&settings);
    for _ in 0..defaults.batch.max(1) {
        let Some(entity) = queue.pop(entities) else {
            return;
        };
        let Ok((entity, spec, name, global)) = bridges.get(entity) else {
            continue;
        };
        let key = spec.style.as_deref().unwrap_or(&defaults.default_style);
        let Some(style) = find(&styles.0, key) else {
            warn!("ponte sem a predefinição `{key}` — falta em world/settings/bridges.bsn");
            continue;
        };
        let style = resolve(spec, style);
        let frame = frame_of(global);
        let provider = ground.0.clone();
        let ground = move |x: f32, z: f32| provider.as_ref().and_then(|ground| ground.height(x, z));
        let bridge = match layout::layout(spec, &style, &frame, &ground, seed_key(name, spec)) {
            Ok(bridge) => bridge,
            Err(error) => {
                warn!("ponte {:?}: {error}", name.map(|name| name.as_str()).unwrap_or("?"));
                continue;
            }
        };

        // Os filhos antigos saem; a entidade fica (é ela que o editor endereça).
        let stale: Vec<Entity> = parts
            .iter()
            .filter(|(_, child)| child.parent() == entity)
            .map(|(part, _)| part)
            .collect();
        for part in stale {
            commands.entity(part).despawn();
        }

        let mut handles: [Option<Handle<StandardMaterial>>; 3] = [None, None, None];
        if let Some(server) = server.as_deref() {
            let mut tiled = tiled.as_mut();
            let primary = materials.wood(&style.material, &defaults.materials_root, server, tiled.as_mut().map(|t| t.reborrow()), &mut standard);
            let secondary = if style.secondary_material.trim().is_empty() {
                primary.clone()
            } else {
                materials.wood(&style.secondary_material, &defaults.materials_root, server, tiled.as_mut().map(|t| t.reborrow()), &mut standard)
            };
            handles = [Some(primary), Some(secondary), None];
        }
        let surface_style = style.surface();
        let drawn = bevy_ext_fence::RopeLines::publish(
            &mut commands,
            entity,
            dynamic,
            &bridge.pieces,
            &handles,
            surface_style.tile_m,
        );
        for (slot, surface) in mesh::build_with(&drawn, &surface_style) {
            let label = match slot {
                Slot::Primary => "madeira",
                Slot::Secondary => "cordas",
                Slot::Iron => "ferragens",
            };
            let mut part = commands.spawn((
                Name::new(format!("ponte · {label}")),
                ChildOf(entity),
                BridgePart,
                Transform::default(),
                Visibility::default(),
                Mesh3d(meshes.add(surface.to_mesh())),
            ));
            if let Some(handle) = &handles[slot as usize] {
                part.insert(MeshMaterial3d(handle.clone()));
            }
        }

        #[cfg(feature = "physics")]
        {
            use avian3d::prelude::{Collider, RigidBody};
            let pieces = collider_pieces(&bridge, &style, ColliderMode::parse(spec.collider.as_deref()));
            let mut target = commands.entity(entity);
            if pieces.is_empty() {
                target.remove::<(Collider, BridgeCollider)>();
                drop_static_body(&mut commands, entity);
            } else {
                // Corpo FIXO com a forma, como as cercas e os sólidos do mundo:
                // um `Collider` sozinho entra na árvore (os raios batem-lhe) mas
                // o herói atravessava-o.
                target.try_insert((
                    RigidBody::Static,
                    BridgeBody,
                    Collider::compound(
                        pieces
                            .into_iter()
                            .map(|(position, rotation, size)| (position, rotation, Collider::cuboid(size.x, size.y, size.z)))
                            .collect(),
                    ),
                    BridgeCollider,
                ));
            }
        }

        let fingerprint = fingerprint(spec, &style, &frame, settings.0.as_ref());
        commands.entity(entity).insert(BridgeBuilt(fingerprint));
    }
}

/// Uma ponte que perdeu o [`BridgeSpec`] (removido no editor) perde a malha e
/// o colisor.
fn forget_bridges(
    mut commands: Commands,
    mut removed: RemovedComponents<BridgeSpec>,
    parts: Query<(Entity, &ChildOf), With<BridgePart>>,
    built: Query<(), With<BridgeBuilt>>,
) {
    let gone: Vec<Entity> = removed.read().collect();
    if gone.is_empty() {
        return;
    }
    for entity in &gone {
        if built.contains(*entity) {
            let mut target = commands.entity(*entity);
            target.remove::<(BridgeBuilt, bevy_ext_fence::RopeLines)>();
            #[cfg(feature = "physics")]
            {
                target.remove::<(avian3d::prelude::Collider, BridgeCollider)>();
                drop_static_body(&mut commands, *entity);
            }
        }
    }
    for (part, child) in &parts {
        if gone.contains(&child.parent()) {
            commands.entity(part).despawn();
        }
    }
}

/// Tira o corpo fixo que o plugin pôs — só o seu ([`BridgeBody`]): um corpo
/// autorado na entidade não é tocado.
#[cfg(feature = "physics")]
fn drop_static_body(commands: &mut Commands, entity: Entity) {
    commands.queue(move |world: &mut World| {
        if world.get_entity(entity).is_ok_and(|target| target.contains::<BridgeBody>()) {
            world
                .entity_mut(entity)
                .remove::<(avian3d::prelude::RigidBody, BridgeBody)>();
        }
    });
}

/// A rotação em Y que leva o eixo X a `direction` (horizontal, unitário).
fn yaw_of(direction: Vec3) -> Quat {
    Quat::from_rotation_y((-direction.z).atan2(direction.x))
}

/// A rotação de uma caixa do tabuleiro: o eixo X segue o cordão (com a
/// inclinação), o Y fica perpendicular a ele no plano do vão e o Z é a
/// lateral. É a guinada do vão seguida da inclinação do cordão — a mesma
/// moldura que as peças do layout usam (`side`, `tangent`, `normal`).
fn deck_rotation(chord: Vec3) -> Quat {
    let flat = Vec3::new(chord.x, 0.0, chord.z).normalize_or(Vec3::X);
    // O arredondamento de `chord / length` pode passar de 1: `asin` daria NaN.
    yaw_of(flat) * Quat::from_rotation_z(chord.y.clamp(-1.0, 1.0).asin())
}

/// As caixas do colisor: posição, rotação e tamanho completo de cada uma.
///
/// O tabuleiro é uma corrente de caixas de até 1,5 m: a face de cima de cada
/// uma passa pelos dois pontos da curva onde começa e acaba, por isso
/// tocam-se sem degraus — o herói anda a curva (pende com as cordas, sobe o
/// arco). Com os guardas ([`ColliderMode::Rails`]) há ainda uma caixa por
/// lado, do tabuleiro ao topo dos moirões.
pub fn collider_pieces(bridge: &BridgeLayout, style: &BridgeStyle, mode: ColliderMode) -> Vec<(Vec3, Quat, Vec3)> {
    let mut out = Vec::new();
    if mode == ColliderMode::None {
        return out;
    }
    let rope = style.kind == BridgeKind::Rope;
    let post_half = style.post.width.max(style.post.depth) * 0.5 * style.corner_scale.max(1.0);
    // De fora a fora: o que se pisa, e onde estão os moirões. Sem moirões
    // (o cais) não há guarda: `rails` dá o tabuleiro nu.
    let moored = style.post_spacing > 0.0;
    let (deck_half, wall_offset, wall_top) = if rope {
        (
            style.width * 0.5 + 0.02,
            style.width * 0.5 + post_half + 0.02,
            style.rail_height.max(0.2),
        )
    } else {
        (
            style.width * 0.5,
            (style.width * 0.5 - style.kerb.width * 0.5).max(0.0),
            style.kerb_height.max(0.0) + style.rail_height.max(0.2),
        )
    };
    for span in &bridge.spans {
        let pieces = ((span.arc / DECK_STEP).ceil() as usize).max(1);
        for piece in 0..pieces {
            let p0 = span.at(span.arc * piece as f32 / pieces as f32);
            let p1 = span.at(span.arc * (piece + 1) as f32 / pieces as f32);
            let chord = p1.at - p0.at;
            let length = chord.length();
            if length < 1e-3 {
                continue;
            }
            let x = chord / length;
            // A normal do cordão: perpendicular a ele no plano do vão, para cima.
            let y = p0.side.cross(x).normalize_or(Vec3::Y);
            let center = (p0.at + p1.at) * 0.5 - y * (DECK_THICKNESS * 0.5);
            out.push((
                center,
                deck_rotation(x),
                Vec3::new(length + 0.02, DECK_THICKNESS, deck_half * 2.0),
            ));
            if mode == ColliderMode::Rails && moored {
                for sign in [-1.0, 1.0] {
                    let (e0, e1) = (p0.at + p0.side * wall_offset * sign, p1.at + p1.side * wall_offset * sign);
                    let mid = (e0 + e1) * 0.5;
                    let flat = Vec3::new(e1.x - e0.x, 0.0, e1.z - e0.z);
                    let run = flat.length();
                    if run < 1e-3 {
                        continue;
                    }
                    let bottom = e0.y.min(e1.y) - 0.05;
                    let top = e0.y.max(e1.y) + wall_top;
                    out.push((
                        Vec3::new(mid.x, (bottom + top) * 0.5, mid.z),
                        yaw_of(flat / run),
                        Vec3::new(run + 0.04, top - bottom, RAIL_THICKNESS),
                    ));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::specs::{beam_plank, rope_plank};

    fn bridge(points: &str, style: &BridgeStyle) -> BridgeLayout {
        let spec = BridgeSpec {
            points: points.into(),
            ..Default::default()
        };
        layout::layout(&spec, &resolve(&spec, style), &FenceFrame::default(), &|_, _| Some(0.0), 1).unwrap()
    }

    #[test]
    fn as_caixas_do_tabuleiro_seguem_a_curva() {
        let style = rope_plank();
        let layout = bridge("0 0 14 0", &style);
        let pieces = collider_pieces(&layout, &style, ColliderMode::Deck);
        // 14 m em caixas de até 1,5 m: dez, sem guardas.
        assert_eq!(pieces.len(), 10);
        let span = &layout.spans[0];
        let mut lowest = f32::MAX;
        for (index, (center, rotation, size)) in pieces.iter().enumerate() {
            assert!((size.x - 1.42).abs() < 0.02, "caixa {index}: {size:?}");
            assert!((size.y - DECK_THICKNESS).abs() < 1e-6);
            // A face de cima passa pelo ponto da curva por baixo do centro.
            let top = center.y + (rotation * Vec3::Y).y * DECK_THICKNESS * 0.5;
            let deck = span.at(center.x);
            assert!((top - deck.at.y).abs() < 0.012, "caixa {index}: {top} vs {}", deck.at.y);
            // E a moldura da caixa é a do tabuleiro: X no cordão (com a
            // inclinação), Y na perpendicular, Z na lateral — como as peças.
            let up = rotation * Vec3::Y;
            assert!((up.length() - 1.0).abs() < 1e-4, "{up:?}");
            assert!((up - deck.normal).length() < 0.01, "{up:?} contra {:?}", deck.normal);
            let along = rotation * Vec3::X;
            assert!((along - deck.tangent).length() < 0.01, "{along:?} contra {:?}", deck.tangent);
            assert!(((rotation * Vec3::Z) - deck.side).length() < 1e-4, "a lateral do vão");
            lowest = lowest.min(top);
        }
        // A caixa do meio está onde o tabuleiro pende.
        assert!(lowest < style.rise * 14.0 + 0.2, "o colisor desce com o tabuleiro: {lowest}");
        // Com guardas: mais duas por caixa (os dois lados), na linha dos
        // moirões — intercaladas: tabuleiro, guarda, guarda.
        let guarded = collider_pieces(&layout, &style, ColliderMode::Rails);
        assert_eq!(guarded.len(), 30);
        let wall_offset = style.width * 0.5 + style.post.width * 0.5 * style.corner_scale + 0.02;
        for (index, piece) in guarded.chunks(3).enumerate() {
            // As caixas do tabuleiro são as mesmas de antes.
            assert_eq!(&piece[0], &pieces[index]);
            for wall in &piece[1..] {
                assert!((wall.0.z.abs() - wall_offset).abs() < 1e-3, "{:?}", wall.0);
                // Do tabuleiro (afundado 5 cm) ao topo dos moirões — mais a
                // inclinação do troço.
                let rise = wall.2.y - (style.rail_height + 0.05);
                assert!((-1e-3..=0.25).contains(&rise), "{:?}", wall.2);
                assert_eq!(wall.2.z, RAIL_THICKNESS);
                assert!((wall.1 * Vec3::Y).y > 0.999, "os guardas são verticais");
            }
        }
        assert!(collider_pieces(&layout, &style, ColliderMode::None).is_empty());
    }

    #[test]
    fn o_cais_nao_tem_guarda_invisivel() {
        let style = crate::specs::jetty_plank();
        let layout = bridge("0 0 14 0", &style);
        // Só onde se pisa: sem caixas de guarda a levantar-se do lamego.
        let deck = collider_pieces(&layout, &style, ColliderMode::Deck);
        assert_eq!(collider_pieces(&layout, &style, ColliderMode::Rails), deck);
        assert_eq!(deck.len(), 10);
        for (_, _, size) in &deck {
            assert!((size.z - style.width).abs() < 1e-4);
        }
    }

    #[test]
    fn o_guarda_das_vigas_conta_o_travessao() {
        let style = beam_plank();
        let layout = bridge("0 0 9 0", &style);
        let pieces = collider_pieces(&layout, &style, ColliderMode::Rails);
        // 9 m (9,1 ao longo do arco) em caixas de até 1,5 m: sete de tabuleiro
        // e catorze de guarda.
        assert_eq!(pieces.len(), 21);
        let (_, _, deck) = &pieces[0];
        assert!((deck.z - style.width).abs() < 1e-4, "pisa-se de travessão a travessão");
        // No arco cada troço sobe: o guarda cobre do mais baixo ao mais alto.
        let (_, _, wall) = &pieces[7];
        let least = style.kerb_height + style.rail_height + 0.05;
        assert!(wall.y >= least - 1e-4 && wall.y <= least + 0.25, "{} contra {least}", wall.y);
    }

    #[test]
    fn o_modo_do_colisor_le_o_texto() {
        assert_eq!(ColliderMode::parse(None), ColliderMode::Rails);
        assert_eq!(ColliderMode::parse(Some(" Deck ")), ColliderMode::Deck);
        assert_eq!(ColliderMode::parse(Some("none")), ColliderMode::None);
        assert_eq!(ColliderMode::parse(Some("desconhecido")), ColliderMode::Rails);
    }

    #[test]
    fn a_moldura_le_o_yaw_e_a_escala() {
        let local = Transform::from_translation(Vec3::new(5.0, 2.0, -3.0))
            .with_rotation(Quat::from_rotation_y(0.7))
            .with_scale(Vec3::splat(2.0));
        let global = GlobalTransform::from(local);
        let frame = frame_of(&global);
        assert_eq!(frame.origin, Vec3::new(5.0, 2.0, -3.0));
        assert!((frame.yaw - 0.7).abs() < 1e-5);
        assert_eq!(frame.scale, 2.0);
    }

    #[test]
    fn a_semente_vem_do_nome_e_e_estavel() {
        let spec = BridgeSpec {
            points: "0 0 7 0".into(),
            ..Default::default()
        };
        let named = Name::new("ponte-das-cordas");
        let other = Name::new("ponte-do-cais");
        assert_eq!(seed_key(Some(&named), &spec), seed_key(Some(&named), &spec));
        assert_ne!(seed_key(Some(&named), &spec), seed_key(Some(&other), &spec));
        assert_eq!(seed_key(Some(&Name::new("")), &spec), seed_key(None, &spec));
    }

    #[test]
    fn o_numero_muda_com_o_que_gera_a_ponte() {
        let spec = BridgeSpec::default();
        let style = rope_plank();
        let frame = FenceFrame::default();
        let base = fingerprint(&spec, &style, &frame, None);
        assert_eq!(base, fingerprint(&spec, &style, &frame, None));
        let moved = FenceFrame {
            origin: Vec3::new(0.0, 0.002, 0.0),
            ..frame
        };
        assert_ne!(base, fingerprint(&spec, &style, &moved, None));
        // Meio milímetro não conta: não se refaz por um assentamento.
        let nudge = FenceFrame {
            origin: Vec3::new(0.0, 0.0004, 0.0),
            ..frame
        };
        assert_eq!(base, fingerprint(&spec, &style, &nudge, None));
        let wider = BridgeSpec {
            width: Some(1.6),
            ..spec.clone()
        };
        assert_ne!(base, fingerprint(&wider, &resolve(&wider, &style), &frame, None));
    }
}
