# Noetic

Open-source editor and runtime, written in Rust + Bevy, for game animals that feel alive: they have needs and personalities, perceive the world with limited senses, react to danger, live in groups, mark territory, fight and follow a day/night routine.

Behavior is built and tested in a 2D editor, exported to a `.noetic.ron` file and loaded by the game through the `noetic` crate.

> Status: milestones M10 (Growth), M11 (Humans) and M12 (Factions) are built on top of the v1 release
> (M9): animals age through life stages, learn from their frights and activities, unlock
> abilities, inherit instincts and teach one another, and a built-in human knows those it
> has met, meets strangers with caution, talks and trades with friends and is shaken by
> killing; humans who trust one another grow into factions that split, merge, ally and
> go to war. The editor shows a species' brain as a graph to edit (connect blocks, set chances, reactions, activities and their steps) and a World map
> to test it in (time controls, test player, food, terrain editing), each animal's page
> (personality against its species, presets, quirks, what it learned) with a reaction test that
> runs the real brain on isolated copies, with undo, saves the project as it goes, and exports
> or imports the `.noetic.ron`. A Bevy game adds `NoeticPlugin`, loads
> that file and its animals graze, drink, rest and flee from the player. They see less at
> night and into tall grass, hear footsteps and noises, smell with the wind, grow used to a
> player who keeps still and fear more where they took fright before. Pain frightens them, a
> hurt animal limps and heals with time, and one with no health left dies; they leave scent
> marks around their shelter, and calm down faster by their own safe ones. Four species are
> built in: the rabbit, alone, which thumps to warn the others; the deer, a herd that follows
> its leader, raises its tail in alarm and flees together; the bird, a flock that flies, perches
> in the trees, sings in the morning and evening, and chirps to every species before it takes
> off; and the boar, a band that roots for food, wallows in mud, charges or flees when
> threatened, and fights its own kind. Each animal's personality and quirks sway what it
> chooses to do. The editor can connect to a running game built with the `debug` feature and
> watch its animals live, and a game can write its own reactions, conditions, senses and
> curves in Rust.

## Using it in a game

```rust
use bevy::prelude::*;
use noetic::prelude::*;

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, NoeticPlugin))
        .add_systems(Startup, spawn)
        .run();
}

fn spawn(mut commands: Commands, assets: Res<AssetServer>) {
    commands.spawn((Food { radius: 6.0 }, Transform::from_xyz(10.0, 0.0, 0.0)));
    commands.spawn((NoeticPlayer::default(), Transform::default()));
    commands.spawn(NoeticAgent {
        species: assets.load("rabbit.noetic.ron"),
        ..default()
    });
}
```

Noetic only thinks: every fixed step it writes a `MoveIntent` (target, gait, speed) on each
animal, and the game moves the `Transform` with its own navigation. Insert `MoveFailed` when
the target cannot be reached. Mark the places animals look for with `Food`, `WaterSource`,
`Burrow`, `Bush`, `Tree`, `Mud`, `Cover` and, for humans, `Home`. The ground is the XZ plane; a 2D game inserts
`NoeticConfig { ground: Ground::Xy, ..default() }` before the plugin.

### Watching a game from the editor

Build the game with Noetic's `debug` feature (never in a release build):

```toml
[features]
debug = ["noetic/debug"]
```

The game then answers on `127.0.0.1:15702`, only to read: **Connect to game** in the editor's
top bar lists its animals in the Details panel and shows what the one you pick needs, fears and
does, and the Brain graph outlines the block it runs. The actions the game registered appear in
the Brain library under **From the game**. Try it with
`cargo run -p noetic --example rabbit_in_game --features debug`, which registers a `dash`.

### Written in Rust

A species file can name four things the game writes in Rust and registers under that name:

| In the species file | Trait | Registered with |
|---|---|---|
| `do: Custom("dash")` in the reaction graph | `NoeticAction`: how long it lasts, where the body goes | `register_noetic_action` |
| `choose: (..., when: {"hunt": "prey_near"})` | `NoeticCondition`: whether the option may be chosen now | `register_noetic_condition` |
| `sensors: ["tremor"]` | `NoeticSensor`: a danger the animal notices, where and how strongly | `register_noetic_sensor` |
| `curve: Custom("bell")` on an activity | `UtilityCurve`: the urge for a need of 0–1 | `register_noetic_curve` |

Noetic still decides when a reaction starts and what follows it.

```rust
struct Dash;

impl NoeticAction for Dash {
    fn secs(&self, _agent: &Agent, _view: &dyn WorldView) -> f32 {
        2.0
    }

    fn goal(&self, agent: &Agent, view: &dyn WorldView) -> Option<Vec2> {
        view.nearest(FeatureKind::Bush, agent.pos, 30.0)
    }
}

app.register_noetic_action("dash", Dash);
```

In the editor, which has no game code, a custom reaction only waits half a second, a condition
always holds, a sensor notices nothing and a custom curve is linear.

### Growing and learning

A species file may list life stages and how its animals learn:

```ron
stages: [
    LifeStage(name: "young", until_h: 720.0, speed: 0.7, senses: 0.8, needs: 1.2,
        activities: ["graze", "drink", "rest"]),
    LifeStage(name: "adult", until_h: 26280.0),
    LifeStage(name: "old", speed: 0.8),
],
learning: LearningSpec(rate: 0.05, max_shift: 0.5, forget_per_h: 0.01, abilities: {
    "dodge": Ability(unlock: Frights(3), trains_into: ["feint"], train_reps: 10),
}),
```

Each animal leans toward the reactions and activities that kept it unhurt, within the
species' bounds, and forgets what it stops using. An ability stays locked until the animal
meets its condition; using it enough unlocks what it trains into. Animals learn by watching
others of their species nearby. A game spawns a young animal with `NoeticParents` to give it
its parents' abilities as instincts, and saves what an animal learned through
`NoeticLearning`. The editor's Individuals page shows each animal's learning, and can reset
or lock it.

### Humans

`human.noetic.ron` is a social species: besides an animal's needs it needs company and
resources (abstract: gathered, built, traded) and feels distress. Each human keeps trust
and hostility for every other it has met, at most 50, and for the player. It watches a
calm stranger before talking to it, keeps watching an upset one, and fights or flees one
that fights. Killing shakes it by how weak its resolve is, less each time as its aggression
numbs it. A game tells Noetic what the player did to a human and reads back its reputation:

```rust
// called from the game's own system when the player strikes `human`
fn report_hit(acts: &mut MessageWriter<NoeticPlayerAct>, human: Entity) {
    acts.write(NoeticPlayerAct { target: human, act: PlayerAct::Hurt });
}
// reputation: brain.agent.as_ref().map(|a| a.social.player.hostility)
```

Humans who trust one another form factions, led by the member the others trust most. A
member that stops trusting its leader leaves, factions whose leaders trust each other merge,
and two factions are allies, neutral or hostile by what their members think of each other.
Members defend one another, meet a hostile faction as foes and learn mostly from their own.
Members of a faction heed one another's shouts, share food with friends, teach on purpose
and mark their homes with signs, and the signs of a hostile faction make its foes uneasy.
A faction that lasts two game days takes up a way of life from what its members lived
through: the human's file lists cannibals (starving and killing: they attack outsiders, eat
their kills and are not shaken by it), raiders, savages (they trust no one), traders and
neutrals, tried in that order and looked at again every day; a species file can list its
own. The game reads the factions in `WorldViewCache` and can force a stance:

```rust
fn declare_war(mut view: ResMut<WorldViewCache>, a: u32, b: u32) {
    view.0.factions.force(a, b, Some(Stance::Hostile));
}
```

In the editor, the details of a species' root block edit its life stages, how it learns,
whether it is social and its ways of life; an activity's or a reaction's details set what
unlocks it. The reaction test can run a human with its whole faction, and the World map
draws each faction around its leader with lines for allies and foes. A project saved before
the human gets it when it opens.

## The editor

Each release attaches the editor for Linux, Windows and macOS to its
[GitHub release](https://github.com/Heryk13/noetic/releases); it is not on crates.io.

## Development

- `just check`: formatting, clippy and every test
- `just fix`: apply clippy fixes and format the code
- `just test`: the tests only
- `cargo run -p noetic --example rabbit_in_game`: the rabbit in a meadow, with a player you
  walk with WASD or the arrow keys
- `cargo run -p noetic_editor`: the editor, on the built-in rabbit
- `cargo run -p noetic_editor --features dev`: the editor with its dev tools;
  `NOETIC_AREA=world` or `individuals` opens it on that area and `NOETIC_SCREENSHOT=<file.png>` saves a
  picture of the window and quits

## Documentation

Everything is in [docs/](docs/README.md): vision, requirements definition, basic design, external design, internal design, detailed design and the clickable prototype.

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
