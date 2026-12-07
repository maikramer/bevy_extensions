//! MOD-038 Species files (FIO-01, FIO-02): the Export dialog (DLG-02) shows the
//! `.noetic.ron` of a species, copies it to the clipboard or saves it where the user
//! picks; the Import dialog (DLG-03) reads one from a file or the clipboard into the
//! project, as an edit Ctrl+Z takes back.
use bevy::clipboard::{Clipboard, ClipboardRead};
use bevy::feathers::theme::{ThemeBackgroundColor, ThemeBorderColor};
use bevy::feathers::tokens;
use bevy::prelude::*;
use bevy::ui_widgets::Activate;
use noetic::noetic_core::io::{ImportError, ReadError, export_species, file_name, read_species};
use noetic::noetic_core::model::Species;

use crate::i18n::tr;
use crate::project::{Command, EditorCommand, Project, save_whole, unique_name};
use crate::shell::{CloseDialog, DialogRequest, DialogRoot, ToastRequest};
use crate::sim_host::SimHost;
use crate::theme::{DIALOG_Z, Tooltip, UiItem, button, readout, text_dim, tool_button};

// ==== Config =================================================================

/// The width of a dialog, the space inside it and between its parts, and its line.
const DIALOG_W_PX: f32 = 560.0;
const PAD_PX: f32 = 16.0;
const GAP_PX: f32 = 10.0;
const LINE_PX: f32 = 1.0;
/// How tall the preview of a file may grow before it is cut.
const PREVIEW_H_PX: f32 = 360.0;
/// How dark the window behind a dialog goes.
const BACKDROP: Color = Color::srgba(0.0, 0.0, 0.0, 0.5);

// ==== Plugin =================================================================

/// Builds the file dialogs the editor asks for.
pub(super) fn plugin(app: &mut App) {
    app.add_systems(Update, open_dialogs)
        .add_observer(export_on_click)
        .add_observer(import_on_click);
}

// ==== Components =============================================================

/// The species file the Export dialog shows: its file name and its text.
#[derive(Component, Debug, Clone, PartialEq, Eq, Default)]
struct ExportedFile {
    name: String,
    text: String,
}

/// The text the Import dialog is about to read, once a file or the clipboard gave
/// it.
#[derive(Component, Debug, Clone, PartialEq, Eq, Default)]
struct ImportDraft(Option<String>);

/// DLG-03 The line of the Import dialog that says what was read, or why it cannot be.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ImportStatus;

/// What a button of the Import dialog does.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ImportAction {
    /// DLG-03-01 Reads a file the user picks.
    #[default]
    OpenFile,
    /// DLG-03-02 Reads the clipboard.
    Paste,
    /// DLG-03-03 Reads the text into the project.
    Import,
}

/// What a button of the Export dialog does.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ExportAction {
    /// DLG-02-03 Copies the file to the clipboard.
    #[default]
    Copy,
    /// DLG-02-04 Saves the file where the user picks.
    Save,
}

// ==== Systems ================================================================

/// API-APP-003, API-IO-001 Opens the dialog asked for, in place of any dialog shown:
/// Export with the species written as its file, ready to copy or save, or Import.
fn open_dialogs(
    mut commands: Commands,
    mut requests: MessageReader<DialogRequest>,
    project: Res<Project>,
    shown: Query<Entity, With<DialogRoot>>,
    mut toasts: MessageWriter<ToastRequest>,
) {
    for request in requests.read() {
        let name = match request {
            DialogRequest::Export(name) => name,
            DialogRequest::Import => {
                for dialog in &shown {
                    commands.entity(dialog).despawn();
                }
                commands
                    .spawn_scene(import_dialog())
                    .insert(ImportDraft::default());
                continue;
            }
            // remote debug opens its own dialog
            DialogRequest::Connect => continue,
        };
        let Some(species) = project.species.get(name) else {
            continue;
        };
        let text = match export_species(species) {
            Ok(text) => text,
            Err(error) => {
                error!("the species {name} does not export: {error}");
                toasts.write(ToastRequest {
                    words: tr("MSG-026")
                        .replace("{file}", &file_name(name))
                        .replace("{reason}", &error.to_string()),
                    undo: None,
                });
                continue;
            }
        };
        for dialog in &shown {
            commands.entity(dialog).despawn();
        }
        let file = ExportedFile {
            name: file_name(name),
            text,
        };
        commands
            .spawn_scene(export_dialog(file.name.clone(), file.text.clone()))
            .insert(file);
    }
}

/// API-IO-006, API-IO-007 A button of the Export dialog was clicked: the file goes
/// to the clipboard, or to where the user picks in the Save dialog of the system.
fn export_on_click(
    activate: On<Activate>,
    actions: Query<&ExportAction>,
    files: Query<&ExportedFile>,
    mut clipboard: ResMut<Clipboard>,
    mut toasts: MessageWriter<ToastRequest>,
) {
    let (Ok(action), Some(file)) = (actions.get(activate.entity), files.iter().next()) else {
        return;
    };
    let words = match action {
        ExportAction::Copy => match clipboard.set_text(file.text.clone()) {
            Ok(()) => tr("MSG-017").to_string(),
            Err(error) => {
                warn!("the clipboard took nothing: {error:?}");
                tr("MSG-028").to_string()
            }
        },
        ExportAction::Save => {
            // ponytail: the Save dialog of the system blocks the editor while it is
            // open; rfd's AsyncFileDialog if a frozen frame ever matters
            let picked = rfd::FileDialog::new()
                .set_file_name(&file.name)
                .add_filter(tr("DLG-02.filter"), &["ron"])
                .save_file();
            let Some(path) = picked else {
                return;
            };
            match save_whole(&path, &file.text) {
                Ok(()) => tr("DLG-02.saved").replace("{file}", &path.display().to_string()),
                Err(error) => tr("MSG-026")
                    .replace("{file}", &path.display().to_string())
                    .replace("{reason}", &error.to_string()),
            }
        }
    };
    toasts.write(ToastRequest { words, undo: None });
}

/// API-IO-005 A button of the Import dialog was clicked: a file or the clipboard
/// gives the text to read, or the text is read into the project and the dialog
/// closes; what cannot be read is said in the dialog (MSG-013, MSG-025).
#[expect(
    clippy::too_many_arguments,
    reason = "a Bevy system names every resource it reads as a parameter"
)]
fn import_on_click(
    activate: On<Activate>,
    mut commands: Commands,
    actions: Query<&ImportAction>,
    mut drafts: Query<(Entity, &mut ImportDraft)>,
    mut status: Query<&mut Text, With<ImportStatus>>,
    mut clipboard: ResMut<Clipboard>,
    project: Res<Project>,
    mut history: MessageWriter<EditorCommand>,
) {
    let (Ok(action), Some((dialog, mut draft))) =
        (actions.get(activate.entity), drafts.iter_mut().next())
    else {
        return;
    };
    let said = match action {
        ImportAction::OpenFile => {
            let picked = rfd::FileDialog::new()
                .add_filter(tr("DLG-02.filter"), &["ron"])
                .pick_file();
            let Some(path) = picked else {
                return;
            };
            let file = path.display().to_string();
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    draft.0 = Some(text);
                    tr("DLG-03.loaded").replace("{file}", &file)
                }
                Err(error) => tr("DLG-03.unreadable")
                    .replace("{file}", &file)
                    .replace("{reason}", &error.to_string()),
            }
        }
        ImportAction::Paste => match clipboard.fetch_text() {
            ClipboardRead::Ready(Ok(text)) => {
                draft.0 = Some(text);
                tr("DLG-03.pasted").to_string()
            }
            _ => tr("MSG-028").to_string(),
        },
        ImportAction::Import => {
            let Some(text) = draft.0.as_deref() else {
                set_status(&mut status, tr("DLG-03.nothing").to_string());
                return;
            };
            match prepare_import(text, project.species.keys()) {
                Ok((species, fixed)) => {
                    history.write(EditorCommand::Do(Box::new(ImportSpecies {
                        species,
                        fixed,
                    })));
                    commands.entity(dialog).despawn();
                    return;
                }
                Err(error) => refusal_words(&error),
            }
        }
    };
    set_status(&mut status, said);
}

// ==== Commands ===============================================================

/// API-IO-005 An undoable import: the species read, under a name of its own, and how
/// many of its values were fixed on the way in.
struct ImportSpecies {
    species: Species,
    fixed: usize,
}

impl Command for ImportSpecies {
    fn apply(&mut self, world: &mut World) {
        let name = self.species.species.clone();
        world
            .resource_mut::<Project>()
            .species
            .insert(name.clone(), self.species.clone());
        world
            .resource_mut::<SimHost>()
            .world
            .species
            .insert(name, self.species.clone());
    }

    fn undo(&mut self, world: &mut World) {
        let name = &self.species.species;
        world.resource_mut::<Project>().species.remove(name);
        world.resource_mut::<SimHost>().world.species.remove(name);
    }

    fn toast(&self) -> Option<String> {
        let mut words = tr("MSG-012")
            .replace("{item}", &self.species.species)
            .replace("{n}", &self.species.activities.len().to_string());
        if self.fixed > 0 {
            words.push(' ');
            words.push_str(&tr("MSG-031").replace("{n}", &self.fixed.to_string()));
        }
        Some(words)
    }
}

// ==== Helpers ================================================================

/// API-IO-005 steps 1 and 2 The species in `text`, read and checked, under a name
/// none of `taken` has, and how many of its values were fixed on the way in.
fn prepare_import<'a>(
    text: &str,
    taken: impl IntoIterator<Item = &'a String> + Clone,
) -> Result<(Species, usize), ReadError> {
    let (mut species, warnings) = read_species(text)?;
    species.species = unique_name(&species.species, taken);
    Ok((species, warnings.len()))
}

/// MSG-013, MSG-025 Why a text is not a species this editor reads.
fn refusal_words(error: &ReadError) -> String {
    let key = match error {
        ReadError::Import(ImportError::Migrate(_)) => "MSG-025",
        _ => "MSG-013",
    };
    tr(key).replace("{reason}", &error.to_string())
}

/// Writes `words` on the status line of the Import dialog.
fn set_status(status: &mut Query<&mut Text, With<ImportStatus>>, words: String) {
    for mut line in status.iter_mut() {
        line.0.clone_from(&words);
    }
}

// ---- scenes -----------------------------------------------------------------

/// DLG-02 The Export dialog over a dimmed window: the file name, its text, and the
/// Copy and Save buttons.
fn export_dialog(name: String, text: String) -> impl Scene {
    bsn! {
        DialogRoot
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
        }
        BackgroundColor(BACKDROP)
        GlobalZIndex(DIALOG_Z)
        Children [
            Node {
                width: px(DIALOG_W_PX),
                flex_direction: FlexDirection::Column,
                row_gap: px(GAP_PX),
                padding: UiRect::all(px(PAD_PX)),
                border: UiRect::all(px(LINE_PX)),
            }
            ThemeBackgroundColor(tokens::DIALOG_BG)
            ThemeBorderColor(tokens::DIALOG_BORDER)
            Children [
                Node { align_items: AlignItems::Center }
                Children [
                    @text_dim("DLG-02.title")
                    Node { flex_grow: 1.0 }
                    --
                    @tool_button("DLG-02.close")
                    #btnCloseExport
                    UiItem("DLG-02-05")
                    Tooltip
                    CloseDialog
                ]
                --
                @readout()
                #lblFileName
                UiItem("DLG-02-01")
                Text(name)
                --
                Node {
                    max_height: px(PREVIEW_H_PX),
                    overflow: Overflow::clip(),
                    padding: UiRect::all(px(GAP_PX)),
                }
                ThemeBackgroundColor(tokens::TEXT_INPUT_BG)
                Children [
                    @readout()
                    #txtRonPreview
                    UiItem("DLG-02-02")
                    Text(text)
                ]
                --
                Node {
                    column_gap: px(GAP_PX),
                    justify_content: JustifyContent::End,
                }
                Children [
                    @button("DLG-02-04.label", false)
                    #btnSaveRon
                    UiItem("DLG-02-04")
                    Tooltip
                    ExportAction::Save
                    --
                    @button("DLG-02-03.label", true)
                    #btnCopyRon
                    UiItem("DLG-02-03")
                    Tooltip
                    ExportAction::Copy
                ]
            ]
        ]
    }
}

/// DLG-03 The Import dialog over a dimmed window: a file or the clipboard gives the
/// text, the status line says what was read, and Import reads it into the project.
fn import_dialog() -> impl Scene {
    bsn! {
        DialogRoot
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
        }
        BackgroundColor(BACKDROP)
        GlobalZIndex(DIALOG_Z)
        Children [
            Node {
                width: px(DIALOG_W_PX),
                flex_direction: FlexDirection::Column,
                row_gap: px(GAP_PX),
                padding: UiRect::all(px(PAD_PX)),
                border: UiRect::all(px(LINE_PX)),
            }
            ThemeBackgroundColor(tokens::DIALOG_BG)
            ThemeBorderColor(tokens::DIALOG_BORDER)
            Children [
                Node { align_items: AlignItems::Center }
                Children [
                    @text_dim("DLG-03.title")
                    Node { flex_grow: 1.0 }
                    --
                    @tool_button("DLG-02.close")
                    #btnCloseImport
                    UiItem("DLG-02-05")
                    Tooltip
                    CloseDialog
                ]
                --
                Node { column_gap: px(GAP_PX) }
                Children [
                    @button("DLG-03-01.label", false)
                    #filRon
                    UiItem("DLG-03-01")
                    Tooltip
                    ImportAction::OpenFile
                    --
                    @button("DLG-03-02.label", false)
                    #txtRonPaste
                    UiItem("DLG-03-02")
                    Tooltip
                    ImportAction::Paste
                ]
                --
                @readout()
                ImportStatus
                Text({tr("DLG-03.nothing").to_string()})
                --
                Node { justify_content: JustifyContent::End }
                Children [
                    @button("DLG-03-03.label", true)
                    #btnDoImport
                    UiItem("DLG-03-03")
                    Tooltip
                    ImportAction::Import
                ]
            ]
        ]
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::testing::assert_controls_explained;

    /// UT-034 The buttons of the Export dialog carry their External Design item and a
    /// tooltip, with their words in the table.
    #[test]
    fn every_export_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(export_dialog(String::new(), String::new()));
        assert_controls_explained(import_dialog());
    }

    // ---- prepare_import -----------------------------------------------------

    /// UT-143 An exported species reads back under a free name, and a text that is
    /// not a species is refused with the reason.
    #[test]
    fn an_import_takes_a_free_name_and_refuses_what_is_not_a_species() {
        let project = Project::new();
        let Some(rabbit) = project.species.get("rabbit") else {
            panic!("the new project has the rabbit");
        };
        let Ok(text) = export_species(rabbit) else {
            panic!("the rabbit exports");
        };
        let read = prepare_import(&text, project.species.keys());
        assert!(
            read.as_ref()
                .is_ok_and(|(species, fixed)| species.species == "rabbit (2)"
                    && species.activities == rabbit.activities
                    && *fixed == 0),
            "{read:?}"
        );
        let refused = prepare_import("hello", project.species.keys());
        assert!(
            refused
                .as_ref()
                .is_err_and(|error| refusal_words(error).contains("line"))
        );
    }
}
