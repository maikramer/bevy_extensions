//! Seasonal leaf fall and interception of snow by individual crowns.
use bevy::prelude::*;
use bevy_flora::{CanopySurface, FloraSeason, PooledTree, ProceduralTree};

/// Annual phase from 0 (early spring) to 1 (the following spring).
#[derive(Resource, Default, PartialEq)]
pub struct FloraCalendar(pub f32);

/// Convert a calendar phase into foliage colour, deciduous leaf loss and regrowth.
pub fn sync_season(calendar: Res<FloraCalendar>, mut season: ResMut<FloraSeason>) {
    let snow = season.snow;
    let mut next = FloraSeason::of_year(calendar.0);
    next.snow = snow;
    season.set_if_neq(next);
}

/// Integrate interception and thaw. Quantize only when writing a renderer instance.
pub fn canopy_load(previous: f32, surface_cover: f32, seconds: f32) -> f32 {
    let prev = if previous.is_finite() {
        previous.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let target = if surface_cover.is_finite() {
        surface_cover.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dt = if seconds.is_finite() {
        seconds.max(0.0)
    } else {
        0.0
    };
    let response = if target > prev { 4.0 } else { 14.0 };
    target + (prev - target) * (-dt / response).exp()
}

/// Runs at twice per second. The game supplies its local snowpack sampler in world
/// coordinates; distant alpine trees can therefore stay snowy above a green valley.
pub fn sample_canopies<S: Resource>(
    sample: fn(&S, Vec3) -> f32,
) -> impl FnMut(
    Commands,
    Res<Time<Real>>,
    Option<Res<S>>,
    Query<
        (Entity, &GlobalTransform, Option<&mut CanopySurface>),
        Or<(With<PooledTree>, With<ProceduralTree>)>,
    >,
    Local<f64>,
) {
    move |mut commands, time, pack, mut trees, mut last| {
        let now = time.elapsed_secs_f64();
        let first_tick = *last == 0.0;
        let raw_dt = (now - *last) as f32;
        if !first_tick && raw_dt < 0.5 {
            return;
        }
        *last = now;
        let dt = if first_tick {
            raw_dt.clamp(0.5, 60.0)
        } else {
            raw_dt.clamp(0.0, 10.0)
        };
        for (entity, pose, existing) in &mut trees {
            let target = pack
                .as_deref()
                .map_or(0.0, |p| sample(p, pose.translation()))
                .clamp(0.0, 1.0);
            if let Some(mut surface) = existing {
                let cover = canopy_load(surface.snow, target, dt);
                if cover < 0.0005 && target == 0.0 && !surface.has_shed_cones() {
                    commands.entity(entity).remove::<CanopySurface>();
                } else if (cover - surface.snow).abs() > 0.0001 {
                    surface.snow = cover;
                }
            } else if target > 0.0 {
                commands.entity(entity).insert({
                    let mut surface = CanopySurface::default();
                    surface.snow = canopy_load(0.0, target, dt);
                    surface
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evergreen_and_deciduous_crowns_respond_to_the_same_calendar_and_snowpack() {
        assert_eq!(FloraSeason::of_year(0.94).leaf_fall, 1.);
        assert!(canopy_load(0., 1., 10.) > canopy_load(1., 0., 10.));
        assert_eq!(canopy_load(0.5, 0.2, 0.), 0.5);
    }
}
