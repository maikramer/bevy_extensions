//! Olha para uma ponte sem GPU: resume o layout por papel de peça e, com
//! `--obj <ficheiro>`, escreve as malhas em Wavefront OBJ (um grupo por material).
//!
//! ```bash
//! cargo run -p bevy_ext_footbridge --example inspect -- "0 2 0; 14 2 0" rope_plank points --obj /tmp/ponte.obj
//! ```
//!
//! Argumentos por ordem: os pontos, a predefinição e o `follow` (`points`, ou
//! `terrain` — sem terreno, deixa as pontas à cota zero).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use bevy::math::Vec3;
use bevy_ext_fence::layout::Role;
use bevy_ext_footbridge::{BridgeSpec, ColliderMode, FenceFrame, collider_pieces, layout, resolve, specs};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let obj = args.iter().position(|arg| arg == "--obj").map(|index| args[index + 1].clone());
    let positional: Vec<&str> = args
        .iter()
        .enumerate()
        .filter(|(index, arg)| arg.as_str() != "--obj" && !(*index > 0 && args[*index - 1] == "--obj"))
        .map(|(_, arg)| arg.as_str())
        .collect();
    let points = positional.first().copied().unwrap_or("0 0 14 0");
    let style = positional.get(1).copied().unwrap_or("rope_plank");
    let follow = positional.get(2).copied().unwrap_or("points");

    let spec = BridgeSpec {
        points: points.to_string(),
        follow: Some(follow.to_string()),
        ..Default::default()
    };
    let Some(preset) = specs::find(&[], style) else {
        eprintln!("predefinição desconhecida: {style}");
        std::process::exit(2);
    };
    let style = resolve(&spec, preset);
    let bridge = layout::layout(&spec, &style, &FenceFrame::default(), &|_, _| None, 7).expect("layout");

    let planks = bridge.pieces.beams.iter().filter(|beam| beam.role == Role::Deck).count();
    println!("{} ({:?}): {} vão(s), {planks} tábuas", style.key, style.kind, bridge.spans.len());

    let mut bounds: BTreeMap<String, [Vec3; 2]> = BTreeMap::new();
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for beam in &bridge.pieces.beams {
        let role = format!("{:?}", beam.role);
        *count.entry(role.clone()).or_default() += 1;
        let entry = bounds.entry(role).or_insert([Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)]);
        for point in [beam.from, beam.to] {
            entry[0] = entry[0].min(point);
            entry[1] = entry[1].max(point);
        }
    }
    for (role, [low, high]) in &bounds {
        println!(
            "{role:<10} {:>3} peças   x {:>7.2}..{:<7.2} y {:>6.2}..{:<6.2} z {:>6.2}..{:<6.2}",
            count[role], low.x, high.x, low.y, high.y, low.z, high.z
        );
    }

    let mut low = f32::MAX;
    let mut high = f32::MIN;
    for point in bridge.pieces.tubes.iter().flat_map(|tube| tube.path.iter()) {
        low = low.min(point.y);
        high = high.max(point.y);
    }
    println!("tubos      {:>3} peças   y {low:.2}..{high:.2}", bridge.pieces.tubes.len());
    println!(
        "colisor    {:>3} caixas",
        collider_pieces(&bridge, &style, ColliderMode::default()).len()
    );

    if let Some(path) = obj {
        let mut text = String::from("# bevy_ext_footbridge — um grupo por material\n");
        let mut base = 1;
        for (slot, mesh) in bevy_ext_fence::mesh::build_with(&bridge.pieces, &style.surface()) {
            writeln!(text, "o {slot:?}").expect("string");
            for position in &mesh.positions {
                writeln!(text, "v {:.4} {:.4} {:.4}", position.x, position.y, position.z).expect("string");
            }
            for triangle in mesh.indices.chunks_exact(3) {
                writeln!(text, "f {} {} {}", triangle[0] + base, triangle[1] + base, triangle[2] + base).expect("string");
            }
            base += mesh.positions.len() as u32;
        }
        std::fs::write(&path, text).expect("escrever o obj");
        println!("obj        {path}");
    }
}
