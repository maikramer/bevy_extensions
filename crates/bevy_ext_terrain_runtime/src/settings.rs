//! Configurações vivas de streaming e âncora do observador do terreno.
//!
//! Porta os contratos `#63` (`ViewerPosition` sincronizado desde o spawn, mesmo
//! com menus abertos) e `#65` (`SettingsPlugin` — distância de render e opções
//! de streaming ajustáveis em runtime com clamps seguros) de
//! `voxel-framework 0.13.2`.

use bevy::prelude::*;

use crate::spec::TerrainSpec;

/// Limites seguros (m) para `render_distance_override` em runtime.
pub const MIN_RENDER_DISTANCE_M: f32 = 64.0;
pub const MAX_RENDER_DISTANCE_M: f32 = 2048.0;

/// Configurações vivas de streaming do terreno, ajustáveis em runtime sem
/// reconstruir o [`crate::runtime::TerrainRuntime`].
///
/// Alterar qualquer campo dispara automaticamente uma nova seleção de colunas
/// no [`crate::plugin::TerrainPlugin`].
#[derive(Resource, Debug, Clone, PartialEq, Reflect)]
#[reflect(Resource)]
pub struct TerrainStreamingSettings {
    /// Sobreposição viva de `render-distance` (m). `None` usa `TerrainSpec`.
    /// Clamped em `[MIN_RENDER_DISTANCE_M, MAX_RENDER_DISTANCE_M]`.
    pub render_distance_override: Option<f32>,
    /// Executa o meshing Transvoxel, cores de falésia e bake do collider Avian
    /// em `AsyncComputeTaskPool` (default `true`, desligável via
    /// `VAEL_TERRAIN_ASYNC=0` para A/B ou testes determinísticos síncronos).
    pub async_meshing: bool,
    /// Guarda opcional (contrato `#66` de `voxel-framework 0.13.2`) que impede
    /// o jogador de avançar horizontalmente para colunas ainda sem collider.
    pub wait_for_chunks: bool,
    /// Sobreposição viva do refinamento `VOXEL_REFINE` perto de mods 3D.
    /// `None` segue o env `VAEL_VOXEL_REFINE=1`.
    pub refine_mods: Option<bool>,
}

impl Default for TerrainStreamingSettings {
    fn default() -> Self {
        Self {
            render_distance_override: None,
            async_meshing: env_async_enabled(),
            wait_for_chunks: env_wait_for_chunks_enabled(),
            refine_mods: None,
        }
    }
}

impl TerrainStreamingSettings {
    /// Raio de render efetivo (m), aplicando override clamped quando presente.
    pub fn effective_render_distance(&self, spec: &TerrainSpec) -> f32 {
        match self.render_distance_override {
            Some(distance) if distance.is_finite() && distance > 0.0 => {
                distance.clamp(MIN_RENDER_DISTANCE_M, MAX_RENDER_DISTANCE_M)
            }
            _ => spec.effective_render_distance(),
        }
    }

    /// Define a distância de render viva, aplicando os limites seguros.
    pub fn set_render_distance(&mut self, meters: f32) {
        if meters.is_finite() && meters > 0.0 {
            self.render_distance_override =
                Some(meters.clamp(MIN_RENDER_DISTANCE_M, MAX_RENDER_DISTANCE_M));
        }
    }

    /// Remove o override e volta ao `render-distance` do mundo.
    pub fn clear_render_distance_override(&mut self) {
        self.render_distance_override = None;
    }
}

/// Posição de ancoragem do streaming de colunas (contrato `#63`).
///
/// Atualizada todos os frames por [`sync_terrain_viewer_anchor`] — inclusive
/// durante menus ou com o cursor solto — a partir da câmara de janela ativa
/// (ou câmara de editor) e do jogador. Um jogo pode sobrescrevê-la
/// explicitamente após o sync quando quiser ancorar noutra posição.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Reflect)]
#[reflect(Resource)]
pub struct TerrainViewerAnchor {
    pub camera_xz: Option<Vec2>,
    /// Direção horizontal normalizada para onde a câmara olha (XZ), usada para
    /// priorizar colunas dentro do cone de visão além da banda de colisão.
    pub camera_forward_xz: Option<Vec2>,
    pub player_xz: Option<Vec2>,
}

impl TerrainViewerAnchor {
    /// Âncora efetiva de streaming de LOD: câmara ativa se existir, senão herói.
    pub fn eye_xz(&self) -> Option<Vec2> {
        self.camera_xz.or(self.player_xz)
    }
}

/// Mantém [`TerrainViewerAnchor`] sincronizado desde o primeiro frame (mesmo
/// com menus abertos ou spawn longe da origem — contrato `#63`).
#[allow(clippy::type_complexity)]
pub fn sync_terrain_viewer_anchor(
    mut anchor: ResMut<TerrainViewerAnchor>,
    editor: Query<&GlobalTransform, With<crate::host::EditorCamera>>,
    cameras: Query<
        (
            &GlobalTransform,
            Option<&bevy::camera::Camera>,
            Option<&bevy::camera::RenderTarget>,
        ),
        With<Camera3d>,
    >,
    players: Query<(&GlobalTransform, Option<&Transform>), With<bevy_ext_core::Player>>,
) {
    let active_cam = editor.iter().next().or_else(|| {
        cameras
            .iter()
            .find(|(_, cam, target)| bevy_ext_core::camera::is_window_camera(*cam, *target))
            .map(|(transform, _, _)| transform)
    });
    let camera_xz = active_cam.map(|t| {
        let p = t.translation();
        Vec2::new(p.x, p.z)
    });
    let camera_forward_xz = active_cam.and_then(|t| {
        let f = t.forward();
        Vec2::new(f.x, f.z).try_normalize()
    });
    // Fallback para `Transform` no frame 0 (antes da primeira propagação de
    // `GlobalTransform` em testes ou spawn imediato).
    let player_xz = players.iter().next().map(|(global, local)| {
        let p = global.translation();
        if p == Vec3::ZERO
            && let Some(local) = local
            && local.translation != Vec3::ZERO
        {
            Vec2::new(local.translation.x, local.translation.z)
        } else {
            Vec2::new(p.x, p.z)
        }
    });
    if anchor.camera_xz != camera_xz {
        anchor.camera_xz = camera_xz;
    }
    if anchor.camera_forward_xz != camera_forward_xz {
        anchor.camera_forward_xz = camera_forward_xz;
    }
    if anchor.player_xz != player_xz {
        anchor.player_xz = player_xz;
    }
}

fn env_async_enabled() -> bool {
    !bevy_ext_core::envs::var_lossy("TERRAIN_ASYNC")
        .is_some_and(|v| matches!(v.as_str(), "0" | "false" | "off"))
}

fn env_wait_for_chunks_enabled() -> bool {
    bevy_ext_core::envs::var_lossy("WAIT_FOR_CHUNKS")
        .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "on"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_distance_override_clamps_to_safe_bounds() {
        let spec = TerrainSpec {
            render_distance: Some(500.0),
            ..TerrainSpec::default()
        };
        let mut settings = TerrainStreamingSettings::default();
        assert_eq!(settings.effective_render_distance(&spec), 500.0);

        settings.set_render_distance(10.0);
        assert_eq!(
            settings.effective_render_distance(&spec),
            MIN_RENDER_DISTANCE_M
        );

        settings.set_render_distance(99_999.0);
        assert_eq!(
            settings.effective_render_distance(&spec),
            MAX_RENDER_DISTANCE_M
        );

        settings.clear_render_distance_override();
        assert_eq!(settings.effective_render_distance(&spec), 500.0);
    }

    #[test]
    fn viewer_anchor_falls_back_to_player_when_camera_missing() {
        let anchor = TerrainViewerAnchor {
            camera_xz: None,
            camera_forward_xz: None,
            player_xz: Some(Vec2::new(120.0, -40.0)),
        };
        assert_eq!(anchor.eye_xz(), Some(Vec2::new(120.0, -40.0)));
    }
}
