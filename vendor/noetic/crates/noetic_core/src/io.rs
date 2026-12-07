//! Reading and writing `.noetic.ron` species files (FMT-01): parse, migrate an older
//! schema, validate, and export.
use ron::Options;
use ron::extensions::Extensions;
use ron::ser::PrettyConfig;
use serde::Deserialize;
use thiserror::Error;

use crate::model::{CURRENT_SCHEMA, Species};
use migrate::migrate;
use validate::{ValidateError, Warning, validate_species};

pub mod migrate;
pub mod validate;

// ==== Config =================================================================

/// The largest species file read, in bytes (API-IO-002).
const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
/// What every species file ends its name with.
pub const FILE_EXTENSION: &str = ".noetic.ron";

// ==== Errors =================================================================

/// ERR-01 Why a species file could not be read; the editor shows MSG-013 or MSG-025,
/// a game logs it and leaves the species idle (NFR-12).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ImportError {
    #[error("the file is {0} bytes, more than the 2 MB a species file may have")]
    TooLarge(usize),
    #[error("line {line}, column {col}: {msg}")]
    Parse {
        line: usize,
        col: usize,
        msg: String,
    },
    #[error(transparent)]
    Migrate(#[from] MigrateError),
}

/// ERR-02 Why a species could not be written; RON writes every field of a species,
/// so this should not happen.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("the species could not be written: {0}")]
pub struct ExportError(String);

/// TYP-22 Why a species file could not be used, whatever step refused it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReadError {
    #[error(transparent)]
    Import(#[from] ImportError),
    #[error(transparent)]
    Validate(#[from] ValidateError),
}

/// ERR-03 Why a file of an older or newer schema could not be brought to this one.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MigrateError {
    #[error("schema_version {0} is newer than this version of Noetic reads ({CURRENT_SCHEMA})")]
    Unsupported(u32),
}

// ==== Systems ================================================================

/// API-IO-002 Reads a species from the text of its file: refuses one over 2 MB, reads
/// its `schema_version` (none counts as 0), migrates an older schema (API-IO-004) and
/// rejects unknown fields, naming the line and column of what is wrong. Validation is
/// a step of its own (API-IO-003).
pub fn parse_species(text: &str) -> Result<Species, ImportError> {
    if text.len() > MAX_FILE_BYTES {
        return Err(ImportError::TooLarge(text.len()));
    }
    let header: Header = options().from_str(text).map_err(parse_error)?;
    match header.schema_version {
        CURRENT_SCHEMA => options().from_str(text).map_err(parse_error),
        older if older < CURRENT_SCHEMA => migrate(text, older),
        newer => Err(MigrateError::Unsupported(newer).into()),
    }
}

/// API-IO-002 then API-IO-003, as a game and the editor read every file: parses the
/// species, migrating an older schema, and validates it, returning the warnings of
/// what was fixed.
pub fn read_species(text: &str) -> Result<(Species, Vec<Warning>), ReadError> {
    let mut species = parse_species(text)?;
    let warnings = validate_species(&mut species)?;
    Ok((species, warnings))
}

/// API-IO-001 Writes a species as the text of its `.noetic.ron` file, at the current
/// schema; `parse_species` reads it back the same.
pub fn export_species(species: &Species) -> Result<String, ExportError> {
    let species = Species {
        schema_version: CURRENT_SCHEMA,
        ..species.clone()
    };
    // ron ends lines with CRLF on Windows by default, and a file must be the same
    // wherever it was exported
    let pretty = PrettyConfig::new()
        .struct_names(true)
        .new_line("\n".to_string());
    options()
        .to_string_pretty(&species, pretty)
        .map_err(|error| ExportError(error.to_string()))
}

/// The name of the file a species exports to: its name in snake case, then
/// `.noetic.ron`.
pub fn file_name(species: &str) -> String {
    let mut name = String::new();
    for word in species
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if !name.is_empty() {
            name.push('_');
        }
        name.push_str(&word.to_lowercase());
    }
    if name.is_empty() {
        name.push_str("species");
    }
    name + FILE_EXTENSION
}

// ==== Helpers ================================================================

/// Only the schema version of a file, read before the rest to know how to read it;
/// every other field is skipped.
#[derive(Deserialize)]
#[serde(rename = "NoeticSpecies")]
struct Header {
    #[serde(default)]
    schema_version: u32,
}

/// RON as the species files write it: an `anim: "hop"` needs no `Some(...)` around it.
pub(crate) fn options() -> Options {
    Options::default().with_default_extension(Extensions::IMPLICIT_SOME)
}

/// A RON error as the editor shows it, with its line and column.
pub(crate) fn parse_error(error: ron::error::SpannedError) -> ImportError {
    ImportError::Parse {
        line: error.span.start.line,
        col: error.span.start.col,
        msg: error.code.to_string(),
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Activity, Need, Step, StepKind};

    /// A species with one activity whose step has an animation, so the round trip
    /// covers an `Option`.
    fn grazer() -> Species {
        let mut species = Species::diurnal(10.0);
        species.species = "Grey Rabbit".to_string();
        let step = Step {
            do_: StepKind::Eat,
            secs: (2.0, 4.0),
            anim: Some("graze".to_string()),
            ability: None,
        };
        let graze = Activity {
            need: Need::Hunger,
            curve: Default::default(),
            weight: 1.0,
            steps: vec![step],
        };
        species.activities.insert("graze".to_string(), graze);
        species
    }

    // ---- parse_species and export_species -----------------------------------

    /// UT-027 A species exported and parsed back is the same species.
    #[test]
    fn an_exported_species_reads_back_the_same() {
        let species = grazer();
        let text = export_species(&species).map_err(|e| e.to_string());
        assert_eq!(text.map(|t| parse_species(&t)), Ok(Ok(species)));
    }

    /// UT-028 Text that is not a species file gives a parse error with its line and
    /// column.
    #[test]
    fn text_that_is_not_ron_names_where_it_breaks() {
        let Err(ImportError::Parse { line, col, .. }) = parse_species("hello") else {
            panic!("\"hello\" is not a species");
        };
        assert!(line >= 1 && col >= 1, "line {line}, column {col}");
    }

    /// UT-089 An unknown field is refused, and so is a schema newer than this build.
    #[test]
    fn unknown_fields_and_future_schemas_are_refused() {
        let Ok(text) = export_species(&grazer()) else {
            panic!("the species exports");
        };
        let unknown = text.replacen("routine:", "wings: 2,\n    routine:", 1);
        assert!(matches!(
            parse_species(&unknown),
            Err(ImportError::Parse { .. })
        ));
        let future = text.replacen(
            "schema_version: 1",
            &format!("schema_version: {}", CURRENT_SCHEMA + 1),
            1,
        );
        assert_eq!(
            parse_species(&future),
            Err(MigrateError::Unsupported(CURRENT_SCHEMA + 1).into())
        );
    }

    /// UT-090 A file is named after its species in snake case.
    #[test]
    fn a_file_is_named_in_snake_case() {
        assert_eq!(file_name("Grey Rabbit"), "grey_rabbit.noetic.ron");
        assert_eq!(file_name("  "), "species.noetic.ron");
    }
}
