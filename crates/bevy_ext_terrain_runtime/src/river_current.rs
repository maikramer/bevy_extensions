//! Optional precomputed currents next to a static heightmap. The key covers
//! the actual wet cross-sections, so an edited reach falls back to its bake.
use bevy::math::{Vec2, Vec3};
use bevy_ext_water::hydro::{FLOW_LANES, RiverSection};
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    path::Path,
};

type Rows = Vec<[[f32; 3]; FLOW_LANES]>;
#[derive(Default)]
pub(crate) struct RiverCurrents {
    rows: BTreeMap<String, Rows>,
    export: bool,
    hits: usize,
}
impl RiverCurrents {
    pub fn open(path: &Path, export: bool) -> Self {
        let mut this = Self {
            export,
            ..Default::default()
        };
        if !export && let Ok(file) = File::open(path) {
            match serde_json::from_reader(ZlibDecoder::new(file).take(32 << 20)) {
                Ok(rows) => this.rows = rows,
                Err(e) => bevy::log::warn!("river current bake {}: {e}", path.display()),
            }
        }
        this
    }
    pub fn resolve(
        &mut self,
        section: &mut RiverSection,
        stations: &[Vec2],
        depths: &[[f32; FLOW_LANES]],
    ) {
        let mut hash = blake3::Hasher::new();
        hash.update(b"river-current-v1");
        for (i, depth) in depths.iter().enumerate() {
            let h = section.hydro[i];
            for x in [
                stations[i].x,
                stations[i].y,
                section.wet_left[i],
                section.wet_right[i],
                h.width,
                h.hyd_depth,
                h.speed,
                h.eddy_left,
                h.eddy_right,
            ]
            .iter()
            .chain(depth)
            {
                hash.update(&x.to_le_bytes());
            }
        }
        let key = hash.finalize().to_hex().to_string();
        if let Some(rows) = self.rows.get(&key)
            && rows.len() == stations.len()
            && rows.iter().flatten().flatten().all(|v| v.is_finite())
        {
            section.current = rows.iter().map(|row| row.map(Vec3::from_array)).collect();
            self.hits += 1;
            return;
        }
        section.bake_current(stations, depths);
        if self.export {
            self.rows.insert(
                key,
                section
                    .current
                    .iter()
                    .map(|r| r.map(|v| v.to_array()))
                    .collect(),
            );
        }
    }
    pub fn finish(&self, path: &Path) -> anyhow::Result<()> {
        if self.export && !self.rows.is_empty() {
            let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
            let mut encoder = ZlibEncoder::new(tmp.as_file_mut(), Compression::default());
            serde_json::to_writer(&mut encoder, &self.rows)?;
            encoder.finish()?.flush()?;
            tmp.persist(path)?;
            bevy::log::info!(
                "baked {} river currents to {}",
                self.rows.len(),
                path.display()
            );
        } else if !self.rows.is_empty() {
            bevy::log::info!("river current bake: {} river profiles loaded", self.hits);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_ext_water::hydro::StationHydro;

    #[test]
    fn saved_current_is_reused_only_for_the_matching_bed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("terrain.river-flow");
        let stations = [Vec2::ZERO, Vec2::X * 3.];
        let mut depths = [[1.; FLOW_LANES]; 2];
        let mut section = RiverSection {
            wet_left: vec![2.; 2],
            wet_right: vec![2.; 2],
            open: vec![0; 2],
            hydro: vec![
                StationHydro {
                    width: 4.,
                    hyd_depth: 1.,
                    speed: 1.,
                    ..Default::default()
                };
                2
            ],
            ..Default::default()
        };
        let mut bake = RiverCurrents::open(&path, true);
        bake.resolve(&mut section, &stations, &depths);
        bake.finish(&path).unwrap();

        let saved = std::mem::take(&mut section.current);
        let mut cache = RiverCurrents::open(&path, false);
        cache.resolve(&mut section, &stations, &depths);
        assert_eq!(cache.hits, 1);
        assert_eq!(section.current, saved);

        depths[1][3] = 0.;
        cache.resolve(&mut section, &stations, &depths);
        assert_eq!(cache.hits, 1);
        assert_eq!(section.current[1][3], Vec3::ZERO);
    }
}
