//! MOD-042 Remote debug (FR-605): the Connect to game dialog (DLG-04) connects to a
//! game built with noetic's `debug` feature, and while connected the Details panel
//! lists the game's animals and shows the one picked, asked for every 250 ms over BRP
//! (PRC-25). The editor only reads the game (SEC-01).
use std::time::Duration;

use bevy::feathers::theme::{ThemeBackgroundColor, ThemeBorderColor};
use bevy::feathers::tokens;
use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task, block_on, poll_once};
use bevy::text::{EditableText, TextEdit};
use bevy::time::common_conditions::on_real_timer;
use bevy::ui_widgets::Activate;
use noetic::debug::{
    AGENT_STATE_METHOD, AGENTS_METHOD, AgentReport, AgentStateParams, AgentSummary, Doing,
    EXTENSIONS_METHOD,
};
use noetic::noetic_core::ext::ExtNames;
use noetic::noetic_core::model::Need;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::app::EditorSet;
use crate::game::ConnectedGame;
use crate::i18n::tr;
use crate::shell::{
    CloseDialog, ConnectGame, DetailsBody, DialogRequest, DialogRoot, ToastRequest,
};
use crate::theme::{
    ButtonVariant, DIALOG_Z, Tooltip, UiItem, button, highlight, named_button, readout, text_dim,
    text_field, tool_button,
};

// ==== Config =================================================================

/// The address a game built with the `debug` feature answers on (IF-02).
const DEFAULT_ADDR: &str = "127.0.0.1:15702";
/// How often the editor asks the game again while connected (API-NET-002).
const POLL: Duration = Duration::from_millis(250);
/// How long one request may take before it counts as a miss.
const TIMEOUT: Duration = Duration::from_secs(1);
/// How many requests in a row may fail before the editor drops the game.
const MISSES_TO_DROP: u32 = 3;
/// The BRP method that lists what a game answers to.
const DISCOVER_METHOD: &str = "rpc.discover";
/// The longest address the field takes.
const ADDR_MAX_CHARS: usize = 64;
/// The top of a need's scale.
const NEED_MAX: f32 = 100.0;
/// The width of the dialog, the space inside it and between its parts, and its line.
const DIALOG_W_PX: f32 = 420.0;
const PAD_PX: f32 = 16.0;
const GAP_PX: f32 = 10.0;
const LINE_PX: f32 = 1.0;
/// How dark the window behind the dialog goes.
const BACKDROP: Color = Color::srgba(0.0, 0.0, 0.0, 0.5);
/// The needs the live view shows, as the inspector does.
const SHOWN_NEEDS: [(Need, &str); 4] = [
    (Need::Hunger, "DLG-04-03.hunger"),
    (Need::Thirst, "DLG-04-03.thirst"),
    (Need::Fatigue, "DLG-04-03.fatigue"),
    (Need::Safety, "DLG-04-03.safety"),
];

// ==== Plugin =================================================================

/// Opens the Connect to game dialog, talks to the game, and shows what it answers in
/// the Details panel; the overlays run in every area, so remote debug does too.
pub(super) fn plugin(app: &mut App) {
    app.init_resource::<RemoteClient>()
        // the Details panel is spawned in Startup, so it is there to fill in PostStartup
        .add_systems(PostStartup, spawn_live_view)
        .add_systems(
            Update,
            (
                open_connect_dialog,
                fill_address_field,
                remote_poll_system.run_if(on_real_timer(POLL)),
                receive_answers,
                show_connection,
                (fill_live_view, share_game).run_if(resource_changed::<RemoteClient>),
            )
                .chain()
                .in_set(EditorSet::Overlay),
        )
        .add_observer(connect_on_click)
        .add_observer(pick_agent_on_click);
}

// ==== State ==================================================================

/// STA-03 Whether the editor is talking to a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RemoteState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
}

// ==== Components =============================================================

/// DLG-04-01 The address field of the dialog.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct AddressField;

/// DLG-04-02 The Connect button of the dialog, which disconnects while connected.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ConnectButton;

/// The line of the dialog that says how the connection goes.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ConnectStatus;

/// The live view in the Details panel, shown while connected.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct LiveRoot;

/// DLG-04-03 A button of the live view: the animal of the game with this id.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq, Default)]
struct RemoteAgent(u32);

// ==== Resources ==============================================================

/// RES-10 The connection to a game: its state and address, what the game answered
/// last, the animal picked, the request on its way and how many failed in a row.
#[derive(Resource, Debug, Default)]
struct RemoteClient {
    state: RemoteState,
    addr: String,
    agents: Vec<AgentSummary>,
    picked: Option<u32>,
    report: Option<AgentReport>,
    extensions: ExtNames,
    task: Option<Task<Result<Answer, RemoteError>>>,
    misses: u32,
}

/// What a request to the game came back with.
#[derive(Debug, Clone, PartialEq)]
enum Answer {
    /// The game answers the Noetic methods, and registered these extensions.
    Hello(ExtNames),
    /// The animals of the game, and the report of the one picked.
    Live {
        agents: Vec<AgentSummary>,
        report: Option<AgentReport>,
    },
}

// ==== Errors =================================================================

/// ERR-07 Why a request to the game failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
enum RemoteError {
    #[error("the address is not host:port: {0}")]
    BadAddress(String),
    #[error("no game answered: {0}")]
    Unreachable(String),
    #[error("the game answered something else: {0}")]
    Protocol(String),
    #[error("the game took too long to answer")]
    Timeout,
}

impl From<ureq::Error> for RemoteError {
    fn from(error: ureq::Error) -> Self {
        match error {
            ureq::Error::Timeout(_) => RemoteError::Timeout,
            ureq::Error::Json(error) => RemoteError::Protocol(error.to_string()),
            other => RemoteError::Unreachable(other.to_string()),
        }
    }
}

// ==== Wire ===================================================================

/// A JSON-RPC 2.0 request, as BRP takes it.
#[derive(Debug, Serialize)]
struct Request<'a, P> {
    jsonrpc: &'static str,
    id: u32,
    method: &'a str,
    params: Option<P>,
}

/// A JSON-RPC 2.0 answer: its result, or the error the game gave.
#[derive(Debug, Deserialize)]
struct Reply<T> {
    result: Option<T>,
    error: Option<ReplyError>,
}

/// The error of a JSON-RPC answer.
#[derive(Debug, Deserialize)]
struct ReplyError {
    message: String,
}

/// What `rpc.discover` lists: the methods the game answers.
#[derive(Debug, Deserialize)]
struct Discovery {
    methods: Vec<MethodInfo>,
}

/// One method `rpc.discover` lists.
#[derive(Debug, Deserialize)]
struct MethodInfo {
    name: String,
}

// ==== Systems ================================================================

/// API-APP-003 Opens the Connect to game dialog when it is asked for, in place of
/// any dialog shown.
fn open_connect_dialog(
    mut commands: Commands,
    mut requests: MessageReader<DialogRequest>,
    client: Res<RemoteClient>,
    shown: Query<Entity, With<DialogRoot>>,
) {
    if !requests.read().any(|r| *r == DialogRequest::Connect) {
        return;
    }
    for dialog in &shown {
        commands.entity(dialog).despawn();
    }
    commands.spawn_scene(connect_dialog(status_words(&client), connect_key(&client)));
}

/// Shows the address last used, or the default one, in the field as it opens.
fn fill_address_field(
    client: Res<RemoteClient>,
    mut inputs: Query<(&mut EditableText, &ChildOf), Added<EditableText>>,
    fields: Query<(), With<AddressField>>,
) {
    for (mut text, parent) in &mut inputs {
        if fields.contains(parent.parent()) {
            let addr = if client.addr.is_empty() {
                DEFAULT_ADDR
            } else {
                &client.addr
            };
            text.editor.set_text(addr);
            text.queue_edit(TextEdit::TextEnd(false));
        }
    }
}

/// API-NET-001, API-NET-003 The Connect button was clicked: while connected or
/// connecting it lets the game go, otherwise it connects to the address typed.
fn connect_on_click(
    activate: On<Activate>,
    buttons: Query<(), With<ConnectButton>>,
    inputs: Query<(&EditableText, &ChildOf)>,
    fields: Query<(), With<AddressField>>,
    mut status: Query<&mut Text, With<ConnectStatus>>,
    mut client: ResMut<RemoteClient>,
) {
    if !buttons.contains(activate.entity) {
        return;
    }
    if client.state == RemoteState::Disconnected {
        let typed = inputs
            .iter()
            .find(|(_, parent)| fields.contains(parent.parent()))
            .map_or(DEFAULT_ADDR.to_string(), |(text, _)| {
                text.value().to_string()
            });
        if let Err(error) = remote_connect(&mut client, &typed) {
            warn!("remote debug: {error}");
        }
    } else {
        remote_disconnect(&mut client);
    }
    for mut line in &mut status {
        line.0 = status_words(&client);
    }
}

/// API-NET-002 Asks the game for its animals, and for the report of the one picked,
/// while connected and no request is on its way.
fn remote_poll_system(mut client: ResMut<RemoteClient>) {
    if client.state != RemoteState::Connected || client.task.is_some() {
        return;
    }
    let url = url_of(&client.addr);
    let picked = client.picked;
    client.task = Some(IoTaskPool::get().spawn(async move { poll(&url, picked) }));
}

/// API-NET-001, API-NET-002 Takes the answer of the request on its way once it is
/// back: the connection opens, the live view takes what the game said, or a miss is
/// counted, and the game is dropped after three (MSG-014).
fn receive_answers(
    mut client: ResMut<RemoteClient>,
    mut status: Query<&mut Text, With<ConnectStatus>>,
    mut toasts: MessageWriter<ToastRequest>,
) {
    let Some(task) = client.task.as_mut() else {
        return;
    };
    let Some(answer) = block_on(poll_once(task)) else {
        return;
    };
    client.task = None;
    let before = client.state;
    if let Err(error) = &answer {
        warn!("remote debug at {}: {error}", client.addr);
    }
    take_answer(&mut client, answer);
    if client.state != before {
        for mut line in &mut status {
            line.0 = status_words(&client);
        }
        let toast = match client.state {
            RemoteState::Connected => Some(tr("DLG-04.connected").replace("{addr}", &client.addr)),
            RemoteState::Disconnected if before == RemoteState::Connected => {
                Some(tr("DLG-04.lost").replace("{addr}", &client.addr))
            }
            _ => None,
        };
        if let Some(words) = toast {
            toasts.write(ToastRequest { words, undo: None });
        }
    }
}

/// SCR-01-10 Lights the Connect to game button while connected, and the Connect
/// button of the dialog says whether it connects or disconnects.
fn show_connection(
    client: Res<RemoteClient>,
    mut top: Query<&mut ButtonVariant, With<ConnectGame>>,
    dialog: Query<&Children, With<ConnectButton>>,
    mut captions: Query<&mut Text>,
) {
    if !client.is_changed() {
        return;
    }
    for mut variant in &mut top {
        *variant = highlight(client.state == RemoteState::Connected);
    }
    for children in &dialog {
        for &child in children {
            if let Ok(mut caption) = captions.get_mut(child) {
                caption.0 = tr(connect_key(&client)).to_string();
            }
        }
    }
}

/// Spawns the live view, hidden, in the Details panel.
fn spawn_live_view(mut commands: Commands, details: Single<Entity, With<DetailsBody>>) {
    commands.spawn((
        LiveRoot,
        Node {
            display: Display::None,
            flex_direction: FlexDirection::Column,
            row_gap: px(GAP_PX),
            ..default()
        },
        ChildOf(*details),
    ));
}

/// PRC-25 Fills the live view again with what the game said last: the address, one
/// button per animal, and the state of the one picked.
fn fill_live_view(
    mut commands: Commands,
    client: Res<RemoteClient>,
    root: Single<(Entity, &mut Node), With<LiveRoot>>,
) {
    let (root, mut node) = root.into_inner();
    let connected = client.state == RemoteState::Connected;
    node.display = if connected {
        Display::Flex
    } else {
        Display::None
    };
    // ponytail: rebuilt whole at every answer, four times a second; a diff of the
    // rows if a game with hundreds of animals makes it slow
    commands.entity(root).despawn_children();
    if !connected {
        return;
    }
    let title = tr("DLG-04-03.label").replace("{addr}", &client.addr);
    commands.spawn((Text::new(title), ChildOf(root)));
    if client.agents.is_empty() {
        let words = tr("DLG-04-03.none").to_string();
        commands.spawn((Text::new(words), ChildOf(root)));
    }
    for agent in &client.agents {
        commands
            .spawn_scene(agent_button(agent_words(agent)))
            .insert((RemoteAgent(agent.id), ChildOf(root)));
    }
    for line in report_lines(client.report.as_ref()) {
        commands.spawn((Text::new(line), ChildOf(root)));
    }
}

/// RES-15 Tells the rest of the editor what the game registered and what the animal
/// picked is doing, or that no game is connected.
fn share_game(client: Res<RemoteClient>, mut game: ResMut<ConnectedGame>) {
    let shared = shared_game(&client);
    if *game != shared {
        *game = shared;
    }
}

/// DLG-04-03 An animal of the game was clicked: the live view follows it.
fn pick_agent_on_click(
    activate: On<Activate>,
    agents: Query<&RemoteAgent>,
    mut client: ResMut<RemoteClient>,
) {
    if let Ok(RemoteAgent(id)) = agents.get(activate.entity) {
        client.picked = Some(*id);
        client.report = None;
    }
}

// ==== Helpers ================================================================

/// API-NET-001 Checks `addr` is host:port and starts asking the game at it whether
/// it answers the Noetic methods; the answer arrives in `receive_answers`.
fn remote_connect(client: &mut RemoteClient, addr: &str) -> Result<(), RemoteError> {
    let addr = check_addr(addr)?;
    let url = url_of(&addr);
    client.addr = addr;
    client.state = RemoteState::Connecting;
    client.misses = 0;
    client.task = Some(IoTaskPool::get().spawn(async move { hello(&url) }));
    Ok(())
}

/// API-NET-003 Lets the game go: the request on its way is dropped, which cancels
/// it, and the live view empties.
fn remote_disconnect(client: &mut RemoteClient) {
    client.task = None;
    client.state = RemoteState::Disconnected;
    client.agents.clear();
    client.report = None;
    client.extensions = ExtNames::default();
    client.misses = 0;
}

/// What the rest of the editor sees of the game: nothing unless connected, then its
/// extensions and the species and doing of the animal picked.
fn shared_game(client: &RemoteClient) -> ConnectedGame {
    if client.state != RemoteState::Connected {
        return ConnectedGame::default();
    }
    let species = client
        .picked
        .and_then(|id| client.agents.iter().find(|agent| agent.id == id))
        .map(|agent| agent.species.clone());
    let doing = client.report.as_ref().map(|report| report.doing.clone());
    ConnectedGame {
        extensions: client.extensions.clone(),
        followed: species.zip(doing),
    }
}

/// What an answer does to the connection: the hello opens it, a live answer fills
/// it, and a failure closes a connection still opening or counts a miss, the third in
/// a row closing it.
fn take_answer(client: &mut RemoteClient, answer: Result<Answer, RemoteError>) {
    match (client.state, answer) {
        (RemoteState::Connecting, Ok(Answer::Hello(extensions))) => {
            client.state = RemoteState::Connected;
            client.extensions = extensions;
        }
        (RemoteState::Connected, Ok(Answer::Live { agents, report })) => {
            client.misses = 0;
            if client.picked.is_none() {
                client.picked = agents.first().map(|a| a.id);
            }
            client.agents = agents;
            client.report = report;
        }
        (RemoteState::Connecting, Err(_)) => remote_disconnect(client),
        (RemoteState::Connected, Err(_)) => {
            client.misses += 1;
            if client.misses >= MISSES_TO_DROP {
                remote_disconnect(client);
            }
        }
        // an answer to a connection let go meanwhile
        _ => {}
    }
}

/// The address trimmed, when it is a host and a port.
fn check_addr(addr: &str) -> Result<String, RemoteError> {
    let addr = addr.trim();
    match addr.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && port.parse::<u16>().is_ok() => {
            Ok(addr.to_string())
        }
        _ => Err(RemoteError::BadAddress(addr.to_string())),
    }
}

/// The URL BRP answers on at `addr`.
fn url_of(addr: &str) -> String {
    format!("http://{addr}/")
}

/// What the dialog's status line says of the connection.
fn status_words(client: &RemoteClient) -> String {
    let key = match client.state {
        RemoteState::Connected => "DLG-04.connected",
        RemoteState::Connecting => "DLG-04.connecting",
        RemoteState::Disconnected if client.addr.is_empty() => "DLG-04.idle",
        RemoteState::Disconnected => "MSG-014",
    };
    tr(key).replace("{addr}", &client.addr)
}

/// The words key of the dialog's Connect button.
fn connect_key(client: &RemoteClient) -> &'static str {
    match client.state {
        RemoteState::Disconnected => "DLG-04-02.label",
        _ => "DLG-04-02.disconnect",
    }
}

/// An animal of the game as its button reads: its name, or its species and id, and
/// what it is doing.
fn agent_words(agent: &AgentSummary) -> String {
    let name = agent
        .name
        .clone()
        .unwrap_or_else(|| format!("{} {}", agent.species, agent.id));
    format!("{name} · {}", doing_words(&agent.doing))
}

/// What an animal is doing, in words.
fn doing_words(doing: &Doing) -> String {
    match doing {
        Doing::Choosing => tr("DLG-04-03.choosing").to_string(),
        Doing::Activity { name, step } => tr("DLG-04-03.activity")
            .replace("{activity}", name)
            .replace("{n}", &(step + 1).to_string()),
        Doing::Reacting { node } => tr("DLG-04-03.reacting").replace("{node}", node),
        Doing::Dead => tr("DLG-04-03.dead").to_string(),
    }
}

/// The lines the live view shows of the animal picked: health, fear, the needs, and
/// what it remembers, each value out of 100.
fn report_lines(report: Option<&AgentReport>) -> Vec<String> {
    let Some(report) = report else {
        return Vec::new();
    };
    let value = |key: &str, v: f32| tr(key).replace("{v}", &format!("{v:.0}"));
    let mut lines = vec![
        doing_words(&report.doing),
        value("DLG-04-03.health", report.health),
        value("DLG-04-03.fear", report.fear),
    ];
    for (need, key) in SHOWN_NEEDS {
        let v = report.needs.get(&need).copied().unwrap_or_default();
        lines.push(value(key, v.clamp(0.0, NEED_MAX)));
    }
    lines.push(
        tr("DLG-04-03.memory")
            .replace("{v}", &format!("{:.0}", report.habituation * NEED_MAX))
            .replace("{n}", &report.scare_spots.to_string()),
    );
    lines
}

// ---- requests ---------------------------------------------------------------

/// Asks the game at `url` what it answers, checks the Noetic methods are there, and
/// asks for the extensions it registered.
fn hello(url: &str) -> Result<Answer, RemoteError> {
    let found: Discovery = call(url, DISCOVER_METHOD, None::<()>)?;
    let has = |method: &str| found.methods.iter().any(|m| m.name == method);
    if !(has(AGENTS_METHOD) && has(AGENT_STATE_METHOD)) {
        return Err(RemoteError::Protocol(tr("DLG-04.no_noetic").to_string()));
    }
    // a game built with Noetic 0.0.3 lists no extensions, and is still watched
    if has(EXTENSIONS_METHOD) {
        Ok(Answer::Hello(call(url, EXTENSIONS_METHOD, None::<()>)?))
    } else {
        Ok(Answer::Hello(ExtNames::default()))
    }
}

/// Asks the game at `url` for its animals, and for the report of `picked`.
fn poll(url: &str, picked: Option<u32>) -> Result<Answer, RemoteError> {
    let agents: Vec<AgentSummary> = call(url, AGENTS_METHOD, None::<()>)?;
    // an animal gone since it was picked gives no report, and the list still shows
    let report = match picked {
        Some(id) if agents.iter().any(|a| a.id == id) => Some(call(
            url,
            AGENT_STATE_METHOD,
            Some(AgentStateParams { id }),
        )?),
        _ => None,
    };
    Ok(Answer::Live { agents, report })
}

/// Sends one BRP request and reads its result as `T`; it blocks, so it runs in a
/// task of the IO pool.
fn call<T: DeserializeOwned, P: Serialize>(
    url: &str,
    method: &str,
    params: Option<P>,
) -> Result<T, RemoteError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .build()
        .into();
    let request = Request {
        jsonrpc: "2.0",
        id: 1,
        method,
        params,
    };
    let reply: Reply<T> = agent
        .post(url)
        .send_json(&request)?
        .body_mut()
        .read_json()?;
    match (reply.result, reply.error) {
        (Some(result), _) => Ok(result),
        (None, Some(error)) => Err(RemoteError::Protocol(error.message)),
        (None, None) => Err(RemoteError::Protocol(method.to_string())),
    }
}

// ---- scenes -----------------------------------------------------------------

/// DLG-04 The Connect to game dialog over a dimmed window: the address, the status
/// line, and the button that connects or disconnects.
fn connect_dialog(status: String, connect: &'static str) -> impl Scene {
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
                    @text_dim("DLG-04.title")
                    Node { flex_grow: 1.0 }
                    --
                    @tool_button("DLG-02.close")
                    #btnCloseConnect
                    UiItem("DLG-02-05")
                    Tooltip
                    CloseDialog
                ]
                --
                @text_dim("DLG-04-01.label")
                --
                @text_field(ADDR_MAX_CHARS)
                #txtAddress
                UiItem("DLG-04-01")
                AddressField
                --
                @readout()
                ConnectStatus
                Text(status)
                --
                Node { justify_content: JustifyContent::End }
                Children [
                    @button(connect, true)
                    #btnConnect
                    UiItem("DLG-04-02")
                    Tooltip
                    ConnectButton
                ]
            ]
        ]
    }
}

/// DLG-04-03 The button of one animal of the game in the live view.
fn agent_button(words: String) -> impl Scene {
    bsn! {
        @named_button(words)
        #btnGameAnimal
        UiItem("DLG-04-03")
        Tooltip
    }
}

// ==== Tests ==================================================================

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::theme::testing::assert_controls_explained;

    /// UT-034 The buttons of the dialog and of the live view carry their External
    /// Design item and a tooltip, with their words in the table.
    #[test]
    fn every_remote_control_has_an_item_and_a_tooltip() {
        assert_controls_explained(connect_dialog(String::new(), "DLG-04-02.label"));
        assert_controls_explained(agent_button(String::new()));
    }

    // ---- remote_connect -----------------------------------------------------

    /// UT-033 With no game on the port the request fails, as unreachable or, where
    /// the system retries a refused connection (Windows), as too slow; either way the
    /// connection closes and the dialog says MSG-014 with the address.
    #[test]
    fn no_game_on_the_port_leaves_the_editor_disconnected() {
        // a port that was free a moment ago, so nothing listens on it
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .map(|addr| addr.port())
            .expect("the system lends a free port");
        let addr = format!("127.0.0.1:{port}");
        let answer = hello(&url_of(&addr));
        assert!(
            matches!(
                answer,
                Err(RemoteError::Unreachable(_) | RemoteError::Timeout)
            ),
            "{answer:?}"
        );
        let mut client = RemoteClient {
            state: RemoteState::Connecting,
            addr: addr.clone(),
            ..default()
        };
        take_answer(&mut client, answer);
        assert_eq!(client.state, RemoteState::Disconnected);
        let said = status_words(&client);
        assert!(
            said.starts_with("No game answered") && said.contains(&addr),
            "{said}"
        );
    }

    // ---- check_addr ---------------------------------------------------------

    /// UT-194 An address is a host and a port, trimmed; one without either is
    /// refused.
    #[test]
    fn an_address_needs_a_host_and_a_port() {
        assert_eq!(
            check_addr(" localhost:15702 "),
            Ok("localhost:15702".into())
        );
        for bad in ["", "127.0.0.1", ":15702", "127.0.0.1:99999", "host:port"] {
            assert!(check_addr(bad).is_err(), "{bad}");
        }
    }

    // ---- shared_game --------------------------------------------------------

    /// UT-207 While connected the editor shares the game's extensions and the species
    /// and doing of the animal picked; once disconnected it shares nothing.
    #[test]
    fn the_game_is_shared_only_while_connected() {
        let doing = Doing::Reacting {
            node: "flee".into(),
        };
        let mut report = AgentReport::of(&noetic::noetic_core::agent::Agent::new(
            "deer",
            1,
            default(),
        ));
        report.doing = doing.clone();
        let extensions = ExtNames {
            actions: vec!["dash".into()],
            ..default()
        };
        let mut client = RemoteClient {
            state: RemoteState::Connected,
            agents: vec![AgentSummary {
                id: 4,
                name: None,
                species: "deer".into(),
                position: [0.0, 0.0],
                doing: doing.clone(),
            }],
            picked: Some(4),
            report: Some(report),
            extensions: extensions.clone(),
            ..default()
        };
        let shared = shared_game(&client);
        assert_eq!(shared.extensions, extensions);
        assert_eq!(shared.followed, Some(("deer".into(), doing)));
        remote_disconnect(&mut client);
        assert_eq!(shared_game(&client), ConnectedGame::default());
    }

    // ---- take_answer --------------------------------------------------------

    /// UT-195 A connected game survives two failed requests and is dropped at the
    /// third, and a good answer between them starts the count again.
    #[test]
    fn three_misses_in_a_row_drop_the_game() {
        let mut client = RemoteClient {
            state: RemoteState::Connected,
            ..default()
        };
        let live = || {
            Ok(Answer::Live {
                agents: Vec::new(),
                report: None,
            })
        };
        for _ in 0..MISSES_TO_DROP - 1 {
            take_answer(&mut client, Err(RemoteError::Timeout));
        }
        take_answer(&mut client, live());
        for _ in 0..MISSES_TO_DROP - 1 {
            take_answer(&mut client, Err(RemoteError::Timeout));
        }
        assert_eq!(client.state, RemoteState::Connected);
        take_answer(&mut client, Err(RemoteError::Timeout));
        assert_eq!(client.state, RemoteState::Disconnected);
    }
}
