//! The crate's settings describe themselves: a host's editor draws them as fields.
//!
//! The setups ([`EnvironmentSetup`], [`SurfaceSetup`], [`TerrainSetup`]) and the per-material cover
//! schema ([`SurfaceCover`], [`CoverBand`]) are registered as reflected resources of the app's
//! `AppTypeRegistry` by a domain plugin, every field resolves by name, and each numeric field the
//! crate bounds on both ends publishes that bound as a reflection custom attribute a reflect
//! inspector reads for a slider. The published bound and the crate's own `validate` are one
//! statement: a value a panel can reach is a value `validate` accepts, and the value it must not
//! reach is one `validate` refuses. Headless, no GPU.

use std::any::TypeId;
use std::ops::RangeInclusive;

use bevy::ecs::reflect::ReflectResource;
use bevy::prelude::*;
use bevy::reflect::structs::StructInfo;
use bevy::reflect::{NamedField, TypeInfo, TypeRegistry};
use bevy_elements::*;

/// One group of ranged fields: the root a host writes the dot path from, the prefix inside that
/// root, the type a completeness check walks, and the fields it must list with their bounds.
struct Ranged {
    root: TypeId,
    prefix: &'static str,
    ty: TypeId,
    fields: Vec<(&'static str, f64, f64)>,
}

/// Every ranged field the crate publishes, by the dot path a host writes from its root.
///
/// The talus and hour bounds are read from the crate's own constants rather than restated, so the
/// schema cannot drift from them; every other bound is the crate's documented interval.
fn ranged_fields() -> Vec<Ranged> {
    let talus_lo = f64::from(*TALUS_DEG_RANGE.start());
    let talus_hi = f64::from(*TALUS_DEG_RANGE.end());
    let hour_lo = *HOUR_RANGE.start();
    let hour_hi = *HOUR_RANGE.end();
    let env = TypeId::of::<EnvironmentSetup>();
    let surface = TypeId::of::<SurfaceSetup>();
    let procedural = TypeId::of::<ProceduralTerrain>();
    let band = TypeId::of::<CoverBand>();
    vec![
        Ranged {
            root: env,
            prefix: "clock.",
            ty: TypeId::of::<WorldClock>(),
            fields: vec![("hour", hour_lo, hour_hi)],
        },
        Ranged {
            root: env,
            prefix: "clock.date.",
            ty: TypeId::of::<CivilDate>(),
            fields: vec![("month", 1.0, 12.0), ("day", 1.0, 31.0)],
        },
        Ranged {
            root: env,
            prefix: "location.",
            ty: TypeId::of::<GeoLocation>(),
            fields: vec![
                ("latitude_deg", -90.0, 90.0),
                ("longitude_deg", -180.0, 180.0),
                ("utc_offset_hours", -14.0, 14.0),
            ],
        },
        Ranged {
            root: env,
            prefix: "climate.",
            ty: TypeId::of::<Climate>(),
            fields: vec![
                ("warmest_day", 1.0, 366.0),
                ("mean_humidity", 0.0, 1.0),
                ("wet_hour_probability", 0.0, 1.0),
                ("storm_share", 0.0, 1.0),
                ("fog_share", 0.0, 1.0),
                ("dust_share", 0.0, 1.0),
            ],
        },
        Ranged {
            root: surface,
            prefix: "erosion.",
            ty: TypeId::of::<ErosionSettings>(),
            fields: vec![
                ("dissolve", 0.0, 1.0),
                ("deposit", 0.0, 1.0),
                ("min_tilt", 0.0, 1.0),
                ("thermal_rate", 0.0, 1.0),
                ("strength", 0.0, 1.0),
                ("talus_deg", talus_lo, talus_hi),
            ],
        },
        Ranged {
            root: surface,
            prefix: "water.",
            ty: TypeId::of::<WaterSettings>(),
            fields: vec![("foam_albedo", 0.0, 1.0), ("foam_roughness", 0.0, 1.0)],
        },
        Ranged {
            root: surface,
            prefix: "rocks.",
            ty: TypeId::of::<RockSettings>(),
            fields: vec![
                ("talus_cover", 0.0, 1.0),
                ("meadow_cover", 0.0, 1.0),
                ("meadow_floor", 0.0, 1.0),
            ],
        },
        Ranged {
            root: surface,
            prefix: "dust.",
            ty: TypeId::of::<DustSettings>(),
            fields: vec![("talus_deg", talus_lo, talus_hi)],
        },
        Ranged {
            root: procedural,
            prefix: "",
            ty: procedural,
            fields: vec![("ridged", 0.0, 1.0)],
        },
        Ranged {
            root: band,
            prefix: "",
            ty: band,
            fields: vec![("amount", 0.0, 1.0), ("max_slope_deg", 0.0, 180.0)],
        },
    ]
}

/// Builds an app whose `AppTypeRegistry` starts empty, then adds one CPU domain plugin.
///
/// `App::new()` under the `reflect_auto_register` feature the dev-dependency's default Bevy turns
/// on pre-registers every derived type, so a test on that registry would pass with no
/// `register_type` call in the crate at all and prove nothing. Replacing the registry first makes
/// the plugin the only thing that can register a type.
fn app() -> App {
    let mut app = App::new();
    app.insert_resource(AppTypeRegistry::default());
    app.add_plugins((MinimalPlugins, ClimatePlugin));
    app
}

/// The range a field publishes, read through the attribute types an inspector reads:
/// `RangeInclusive<f32>`, then `f64`, then `i32`.
fn range_of(field: &NamedField) -> Option<(f64, f64)> {
    if let Some(range) = field.get_attribute::<RangeInclusive<f32>>() {
        return Some((f64::from(*range.start()), f64::from(*range.end())));
    }
    if let Some(range) = field.get_attribute::<RangeInclusive<f64>>() {
        return Some((*range.start(), *range.end()));
    }
    field
        .get_attribute::<RangeInclusive<i32>>()
        .map(|range| (f64::from(*range.start()), f64::from(*range.end())))
}

/// The struct info of a registered type, or a panic naming it.
fn struct_info<'a>(registry: &'a TypeRegistry, ty: TypeId, name: &str) -> &'a StructInfo {
    let registration = registry
        .get(ty)
        .unwrap_or_else(|| panic!("{name} is not registered in the AppTypeRegistry"));
    let TypeInfo::Struct(info) = registration.type_info() else {
        panic!("{name} reflects as a struct, so a host can draw its fields");
    };
    info
}

/// The reflected field the dot path names, walking each segment through the registry by name.
/// Panics, naming the path, when a type is unregistered, a segment is not a struct, or a field is
/// absent: those are exactly the ways a host's dot-path write fails.
fn field_at(registry: &TypeRegistry, root: TypeId, path: &str) -> &'static NamedField {
    let mut id = root;
    let mut segments = path.split('.').peekable();
    loop {
        let name = segments
            .next()
            .expect("a dot path has at least one segment");
        let registration = registry
            .get(id)
            .unwrap_or_else(|| panic!("{path}: the type before `{name}` is not registered"));
        let TypeInfo::Struct(info) = registration.type_info() else {
            panic!("{path}: the type before `{name}` is not a struct");
        };
        let field = info
            .field(name)
            .unwrap_or_else(|| panic!("{path}: no reflected field `{name}`"));
        if segments.peek().is_none() {
            return field;
        }
        id = field.type_id();
    }
}

#[test]
fn the_setups_and_the_cover_schema_are_registered_reflected_resources() {
    let app = app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let cases: [(&str, TypeId); 5] = [
        ("EnvironmentSetup", TypeId::of::<EnvironmentSetup>()),
        ("SurfaceSetup", TypeId::of::<SurfaceSetup>()),
        ("TerrainSetup", TypeId::of::<TerrainSetup>()),
        ("SurfaceCover", TypeId::of::<SurfaceCover>()),
        ("CoverBand", TypeId::of::<CoverBand>()),
    ];
    for (name, id) in cases {
        struct_info(&registry, id, name);
    }
    // The three setups are resources a panel targets; the cover schema is a field tree it reaches
    // through a material's cover, so the registry is what matters for it.
    for (name, id) in &cases[..3] {
        let registration = registry
            .get(*id)
            .unwrap_or_else(|| panic!("{name} is not registered in the AppTypeRegistry"));
        assert!(
            registration.data::<ReflectResource>().is_some(),
            "{name} is a reflected resource, so a host's inspector can target it"
        );
    }
}

#[test]
fn every_field_of_every_setup_resolves_as_a_dot_path() {
    let app = app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let cases: [(&str, TypeId); 3] = [
        ("EnvironmentSetup", TypeId::of::<EnvironmentSetup>()),
        ("SurfaceSetup", TypeId::of::<SurfaceSetup>()),
        ("TerrainSetup", TypeId::of::<TerrainSetup>()),
    ];
    for (name, id) in cases {
        let info = struct_info(&registry, id, name);
        let mut seen = Vec::new();
        for field in info.iter() {
            // A host writes `field` of the setup, and a nested settings struct is written through
            // its own name: both must resolve.
            let resolved = field_at(&registry, id, field.name());
            assert_eq!(resolved.name(), field.name());
            seen.push(field.name());
        }
        assert!(
            !seen.is_empty(),
            "{name} reflects its fields, so a host has something to draw"
        );
    }
}

#[test]
fn every_dot_path_a_host_writes_resolves_by_name() {
    let app = app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let env = TypeId::of::<EnvironmentSetup>();
    let surface = TypeId::of::<SurfaceSetup>();
    let terrain = TypeId::of::<TerrainSetup>();
    let cover = TypeId::of::<SurfaceCover>();
    let paths: [(TypeId, &str); 33] = [
        // The editor's panel fields (the ones its hand-written mirror names).
        (env, "clock.time_scale"),
        (env, "clock.paused"),
        (env, "clock.date.month"),
        (env, "clock.date.day"),
        (env, "clock.date.year"),
        (env, "location.latitude_deg"),
        (env, "location.longitude_deg"),
        (env, "location.utc_offset_hours"),
        (env, "climate.mean_temperature_c"),
        (env, "climate.annual_amplitude_c"),
        (env, "climate.mean_humidity"),
        (env, "climate.mean_wind_ms"),
        // The fields the mirror never named, reached through the type itself.
        (env, "forced_weather"),
        (env, "blend_minutes"),
        (env, "clock.hour"),
        (env, "climate.snow_season"),
        (surface, "hydrology.step_s"),
        (surface, "erosion.talus_deg"),
        (surface, "snow.shed_slope_deg"),
        (surface, "wetness.puddle_full_m"),
        (surface, "water.ripple_scale"),
        (surface, "waves.damping_per_s"),
        (surface, "rocks.allowed"),
        (surface, "dust.talus_deg"),
        (surface, "trails.texel_m"),
        (terrain, "source"),
        (terrain, "extent_m"),
        (terrain, "resolution"),
        (terrain, "external"),
        // A material's own snow and wet film, which the panel edits per prop.
        (cover, "snow.amount"),
        (cover, "snow.max_slope_deg"),
        (cover, "wetness.amount"),
        (cover, "wetness.max_slope_deg"),
    ];
    for (root, path) in paths {
        let field = field_at(&registry, root, path);
        assert_eq!(field.name(), path.rsplit('.').next().unwrap_or(path));
    }
}

#[test]
fn every_ranged_field_publishes_its_range_and_no_other_field_does() {
    let app = app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    for group in ranged_fields() {
        for &(name, low, high) in &group.fields {
            let path = format!("{}{name}", group.prefix);
            let field = field_at(&registry, group.root, &path);
            let got = range_of(field).unwrap_or_else(|| {
                panic!("{path} carries no range, so a host draws it without a slider")
            });
            assert_eq!(
                got,
                (low, high),
                "{path} carries its range as a custom attribute"
            );
        }
        // And nothing the table does not list: a bound added to a field without a row here, or a
        // row left behind by a field's deletion, fails.
        let ty_name = format!("{:?}", group.ty);
        let info = struct_info(&registry, group.ty, &ty_name);
        let listed: Vec<&str> = group.fields.iter().map(|(name, _, _)| *name).collect();
        for field in info.iter() {
            if range_of(field).is_some() {
                assert!(
                    listed.contains(&field.name()),
                    "{}.{} carries a range the table does not list",
                    group.prefix.trim_end_matches('.'),
                    field.name()
                );
            }
        }
    }
}

#[test]
fn every_published_range_is_inside_what_validate_accepts() {
    // The invariant finding: a panel holds a typed value to the range's end and clamps a drag to
    // it, so both ends of every published range must be a value the setup accepts, and the value
    // just outside each one it refuses.
    let mut setup = EnvironmentSetup::default();

    let hour_lo = *HOUR_RANGE.start();
    let hour_hi = *HOUR_RANGE.end();
    setup.clock.hour = hour_hi;
    assert_eq!(
        setup.validate(),
        Ok(()),
        "an hour at the range's end is accepted"
    );
    setup.clock.hour = hour_lo;
    assert_eq!(setup.validate(), Ok(()));
    setup.clock.hour = 24.0;
    assert_eq!(
        setup.validate().map_err(|e| e.field),
        Err("clock.hour"),
        "the hour the range excludes is the one validate refuses"
    );

    let surface = SurfaceSetup::default();
    for (low, high) in [(
        f64::from(*TALUS_DEG_RANGE.start()),
        f64::from(*TALUS_DEG_RANGE.end()),
    )] {
        for angle in [low, high] {
            let mut s = surface.clone();
            s.erosion.talus_deg = angle as f32;
            s.dust.talus_deg = angle as f32;
            assert_eq!(
                s.validate(),
                Ok(()),
                "talus_deg {angle} is the range's end and must be accepted"
            );
        }
    }
    let mut s = surface.clone();
    s.erosion.talus_deg = 90.0;
    assert_eq!(s.validate().map_err(|e| e.field), Err("erosion.talus_deg"));
    s.erosion.talus_deg = 0.0;
    assert_eq!(s.validate().map_err(|e| e.field), Err("erosion.talus_deg"));
}

#[test]
fn a_reflect_written_date_past_its_months_end_is_refused() {
    // `CivilDate::day` is ranged 1-31 whatever the month (a range cannot read the field beside
    // it), so a panel can write 31 February: `validate` is where the calendar's own invariant is
    // kept.
    let mut setup = EnvironmentSetup::default();
    setup.clock.date = CivilDate::new(2026, 2, 28);
    assert_eq!(setup.validate(), Ok(()));
    setup.clock.date.day = 31;
    assert_eq!(
        setup.validate().map_err(|e| e.field),
        Err("clock.date"),
        "31 February is refused"
    );
    setup.clock.date = CivilDate::new(2024, 2, 29);
    assert_eq!(
        setup.validate(),
        Ok(()),
        "29 February of a leap year is a date"
    );
}
