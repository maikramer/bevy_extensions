//! Loading `.noetic.ron` species as Bevy assets, so a game loads them like any other
//! file and hot reload swaps them while the game runs (PRC-23).
use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, LoadContext};
use bevy::prelude::*;
use bevy::reflect::TypePath;
use noetic_core::io::{ReadError, read_species};
use noetic_core::model::Species;
use thiserror::Error;

// ==== Plugin =================================================================

/// Registers the species asset and its loader.
pub(crate) fn plugin(app: &mut App) {
    app.init_asset::<NoeticSpecies>()
        .init_asset_loader::<SpeciesLoader>();
}

// ==== Assets =================================================================

/// One species, read from its `.noetic.ron` file.
#[derive(Asset, TypePath, Debug, Clone, PartialEq)]
pub struct NoeticSpecies(pub Species);

/// API-RT-002 Reads `.noetic.ron` files into `NoeticSpecies`: parses, migrates and
/// validates them (API-IO-002…004), logs every warning, and fails the asset with the
/// reason when the file cannot be used, so the species stays idle instead of crashing
/// the game (NFR-12).
#[derive(Debug, Default, TypePath)]
pub struct SpeciesLoader;

/// Why a species file could not be loaded.
#[derive(Debug, Error)]
pub enum SpeciesLoadError {
    #[error("could not read the file: {0}")]
    Io(#[from] std::io::Error),
    #[error("the file is not UTF-8 text: {0}")]
    Utf8(#[from] std::string::FromUtf8Error),
    #[error(transparent)]
    Read(#[from] ReadError),
}

impl AssetLoader for SpeciesLoader {
    type Asset = NoeticSpecies;
    type Settings = ();
    type Error = SpeciesLoadError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &(),
        load_context: &mut LoadContext<'_>,
    ) -> Result<NoeticSpecies, SpeciesLoadError> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let (species, warnings) = read_species(&String::from_utf8(bytes)?)?;
        for warning in warnings {
            warn!("{}: {warning:?}", load_context.path());
        }
        Ok(NoeticSpecies(species))
    }

    fn extensions(&self) -> &[&str] {
        &["noetic.ron"]
    }
}
