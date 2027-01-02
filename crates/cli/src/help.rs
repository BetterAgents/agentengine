//! What `help` prints. It has to be enough: whoever reads it has no other page.

/// Everything on one screen.
pub const ALL: &str = "\
agentengine: build, run, inspect and test a game. Call it in its folder. All about a command or step: help NAME
A round is one call: agentengine restart \"until player/on_floor; send jump; step 20; state player; shot\"
  new NAME [--start NAME]      a bare game, a whole game from kits start, or --multiplayer. Add --flat for 2D
  new NAME --style naturalistic  a coastal walk, or --start grove for forest. See help new for quality profiles
  ask WORDS                    one short answer from code, pieces, recipes, pages and commands. Try ask Step sound
  kits [WORDS]                 find pieces before you build. kits NAME for details, kits --sheet for pictures
  add NAME ..                  copy pieces into the game with what they need; without a NAME bring them up to date
  recipes [WORDS]              how games do it, with lines to copy: ten things, door key, or in words of Unity
  run [SCRIPT]                 build, start without a window, held at its first tick; replaces the old one
  restart [SCRIPT]             build again, go on from here and compare the last 5 s. --no-effect skips this
  do SCRIPT | FILE | -         steps separated by ; or lines, up to the first that fails. --sheet: all shots in one
  try SCRIPT [--diff PATH]     the same, tell what changed that matters (--all: everything), put all back
  sweep KEY=VALUES SCRIPT      try each value in a copy. --measure PATH,.. for a table, --find for a threshold
  check [--types]              compiler errors, mistakes in scenes, data and models; --model FILE: all about one
  cook --far                   build the game's cache of distant map geometry without opening a window
  echo --at X,Y,Z, voice --from A.wav   how a place sounds and why; what a bad line does to speech. mod: make mods
  motions [NAME], mouths [FILE ..]   prepare the search tables of motion sets, mouths for recorded speech
  promises                     last automatic checks after a build. Set them up with `help promises`
  test [NAME]                  tests of cargo, tests/*.play (scripts) and tests/*.replay (recordings)
  record FILE SCRIPT           save commands and hashes. replay FILE checks them. record --again accepts changes
  compare A B [--out PNG]      two recordings, pictures or saves: where they differ
  critic [SCRIPT | FILE]       before you call it finished: play it and tell what players would criticise, with
                               places and fixes. Then `motion` for what moves, playtest, and `tune` with a person
  net test SCRIPT              run a room in memory, inspect each peer and check the host replay. describe net
  playtest [--time 30s]        bots play the game: crashes, traps, dead ends, what nobody comes to, how hard it is
  watch [--scene NAME]         a bot plays once and tells what happened, with pictures; --games 8 how often it wins
  notes [N] [--wait]           what the player has said in the window, and the way to that moment. --done TEXT
  wait                         blocks until a call that was not done yet has ended, and prints its answer
  list, log, quit [--all]      what runs here; what happened and was printed; end it
  rounds [--since 2h]          where your time and your mistakes went: calls, seconds, text and errors by command
  turn [--long] -- COMMAND     share processors with other builds. Use --quiet for measurements
  worktree NAME, doctor, mcp, hook   reuse a build in git, check this computer, serve MCP, errors after an edit
Steps, alone as commands or in a SCRIPT:
  step [N] [--watch PATH,..] [--every K] [--diff [PATH]]     let ticks pass (60 a second, or step 2.5s)
  until PATH [OP VALUE] [--unless ..] [--max N]     step until it is so. OP: == != < <= > >= in gone there
  state [PATH ..] [--depth N] [--full]     values; * within one key; --full with those at their default
  set PATH VALUE                     change the state itself (a recording is then no proof any more)
  send jump | send move x=1 y=0 | send {move: {x: 1}} [--for N]     give a command; it counts in the next step
  expect PATH [OP VALUE] [--within X]     fail unless every match is so. let NAME PATH; ... $NAME keeps a value
  repeat N { STEPS }, if PATH [OP VALUE] { STEPS } [else { STEPS }], while PATH [OP VALUE] [--max N] { STEPS }
  shot [FILE] [--view NAME | --eye X,Y,Z --target X,Y,Z] [--size WxH] [--overlay NAME,..] [--full]
       [--around PATH | --crop X,Y,W,H] [--zoom N] [--fine N]  a part, large. --frame NAME finds a good place
  passes [FILE] ..                   what a picture is made of, normals, light, overdraw, and what is wrong with it
  sheet VIEW,VIEW | A.png B.png ..   views, orbit: four sides, pictures that exist; effect:, prefab:NAME alone
  film { STEPS } [FILE] [--around PATH | --whole] [--frames N | --every K | --at TICK,..]     play them: one strip
  film --last 10s [--clip]           of pictures of what moves, or of what just happened, whoever played; a video
  motion { STEPS } [--plot] [--check]     measure what no picture shows: trembling, sliding feet, late answers
  trace { STEPS } | --ticks 90..150  why does this key do nothing: what came of each, step by step
  why ENTITY                         why does this not move: what holds it, what could push it, how much of each
  press KEY [--for N], hold KEY, release KEY, axis NAME VALUE, click X Y, type TEXT, input ..     as a player does
  ui [WIDGET], act WIDGET ACTION [VALUE]     the widgets as text; use one
  inspect [--view NAME] [--at X,Y]   what is visible in the picture, as data; what is at one of its pixels
  describe [NAME [PART]]             commands and state, a component, a type of the code; describe Step sound
  scenes, scene NAME, scenarios, scenario NAME, controls, reload, call VERB [name=x ..] of the game itself
  save [NAME], load [NAME], back 5s     keep the whole state, go back to it, or by 5 seconds
  bot 10s [--skill NAME]             a bot plays on from here and tells what happened: film { bot 10s }
  tune [PATH]                        a panel with sliders in the window, for a person who tries out values
  texts [--lift]                     missing and unused translations, or lift UI strings from Rust
  tune --lift FILE:LINE NAME:TYPE        move a Rust number to a live table (help tune)
  tune PATH VALUE, --save, --changes     the same without a hand; it writes files, and `set` does not
  player [PATH VALUE]                volume, keys and progress of the player, which are in no saved game
  record start|stop [FILE], hash, stats, log [--since TICK] [--level warn], pause, resume, wait 0.5s

Everywhere: --json, --all or --lines N, --timeout S (default 100), -C FOLDER, --game NAME|PID or AGENTENGINE_GAME
A PATH is world/player/health or distance(player, door). JSON may lack its quotes. Numbers have 7 digits.
A game ends by itself 15 minutes after the last call (--keep 2h), and never because a call ended.
Exit codes: 0 good, 1 the answer is no (refused, failed, different), 2 wrong usage, 3 no game runs,
  4 the game crashed, ended or is stuck, 5 it does not compile, 6 not done yet, and nothing is wrong: wait";

/// Details, by the name of a command or a step.
const DETAILS: &[(&str, &str)] = &[
    ("new", "\
new NAME [--flat | --space] [--start START | --multiplayer] [--style NAME] [--quality TIER]
         [--engine FROM] [--no-build]
  Makes the folder NAME with a game in two (--flat) or three dimensions, its AGENTS.md and a first test.
  --multiplayer   co-op with predicted movement and a room menu (--start beacons or --start beacons-flat)
  --start START   begin with a finished small game of some kind: `agentengine kits start` lists them
  --style NAME    choose a compatible start by its art direction. Try `agentengine new coast --style naturalistic`
  --quality TIER  economy, balanced (default) or high on a start with profiles. Edit the selected prefab later.
                  The answer names the files and the first route for `critic --route`.
  --engine FROM   where the engine comes from. Without it: the one in this repository, or else the one that
                  this program was built from.
                  PATH            a folder with the engine
                  git             the public repository at the commit of this program
                  submodule       the same as a git submodule in NAME/engine (submodule=URL for another)
                   URL[#COMMIT]    another repository
  The first game on a computer compiles the engine: 1 to 3 minutes, and up to 10 when others work there too. It
  begins at once in the background, unless --no-build says no, and `run` waits for the rest. The next games begin
  with a copy of that, also for `cargo run` typed by hand, and only compile themselves. `doctor` says where it is.
  AGENTENGINE_CACHE=FOLDER puts them elsewhere, AGENTENGINE_CACHE=off keeps none."),
    ("kits", "\
kits [WORDS]              the best that fit the words, one line each; without words the names of all. The name of a
                          group is all of it, and --all shows whatever fits
kits NAME                 what it is, how to use it, the path of its picture. --all: its files, costs and needs
kits --sheet [WORDS | NAMES] [FILE.png]     the pictures of these pieces in one
  Finished pieces that belong to the engine of this game, so they fit it and nothing is downloaded. A NAME is
  character/knight, or knight if no other piece is called so."),
    ("recipes", "\
recipes [WORDS]           those that answer the words, best first, and the best one whole if it is clearly ahead.
                          Ask as you like: `recipes how does an enemy patrol`, `recipes NavMeshAgent`.
                          Without words the names of all
recipes ten things        the lines that almost every game needs, in one example. `ten-things-in-space` in 3D
recipes NAME              one: the question, the lines for the scene and the code with their places, and how to
                          see that it works. The lines fit a new game as `new` makes it
recipes unity --all       a table: how Unity, Godot and Unreal say it, how it is said here, and the recipe
recipes thinking          what differs from them in how one thinks: state, step, commands, ui, playback
  They belong to the engine of this game, so they fit it. All of them are built and played by a test."),
    ("add", "\
add NAME .. [--force]     copy pieces into this game, and what they need
add                       bring all pieces of the game up to date with its engine
  --preview               show the writes and local changes kept, without installing
  --patch NAME            preview and save .x/kits/NAME.patch. Apply from the game folder with
                          git apply -p2 .x/kits/NAME.patch and undo with git apply -p2 --reverse .x/kits/NAME.patch
  Files go to assets/.., shaders/.. and src/kit/NAME.rs. The answer says how to use the piece, and names what is left to do
  by hand. From then on all of it belongs to the game: change what you want. A file that the game has changed, or
  had before, is left alone and named; --force takes the new one for the pieces that are named, and keeps the old
  one in .x/kits. To take a piece out, delete its files and call `add`. kits.toml lists the pieces, and CREDITS.md
  who made the files of others."),
    ("run", "\
run [SCRIPT] [OPTIONS]
  Builds the game, starts it in the background, waits until it answers and plays the SCRIPT. A game of the
  same program that this tool started before is ended once the new one answers. Compiler errors are short
  and end with the fix that rustc suggests; the old game then goes on.
  --window          with a window, not held (--hold holds it). It ends 2 h after the last call
  --scene NAME, --seed N, --state FILE (from `save`), --speed X    how the game starts
  --player FILE     settings, keys and progress of a player, and what comes to it. Without a window everybody is
                    new without it, and what was won in one run is forgotten in the next
  --no-gpu          for many games at once: the graphics card stays closed, and `shot` is refused as all that needs
                    a picture. `inspect` tells what would be in it. All else is the same, bit for bit, but
                    the file of a saved game has no picture beside it
  --keep 2h         when a forgotten game ends: 90s, 15m, 2h or forever
  --beside          leave the old game running next to the new one. Only `quit` ends this one, and no later `run`
  -p PACKAGE, --bin NAME, --example NAME, --release, --features A,B    what cargo builds
  The first build of a game compiles the engine. A call says after 12 s how far it is and ends with exit code 6.
  All of it goes on, script too, and `agentengine wait` brings the answer. So does any call that takes longer than
  its --timeout (100 s). After an edit there is nothing to wait for: the same call brings the answer.
  While the game runs, saving source files starts a quiet build after 200 ms. AGENTENGINE_EAGER=off disables it.
  The next matching build waits for it. Cargo checks the files again and reports any errors.
  The output of the game is in .x/log, and `log` shows its end.
  On macOS, .x/bin keeps copies. New standard games use a private --help flag to start once without callbacks.
  There a game with the feature `shared` (see `doctor`) has the engine in a library while developing.
  AGENTENGINE_SHARED=off builds one program as before.
  A copy has the identifier of the game with `.development`, so macOS keeps its compiled shaders for later builds.
  A program in `target`, also with `cargo run`, has none, and may compile them all before the first picture.
  So may the first two starts after an edit of a shader, and the first of a game whose path has another length.
  A game with the feature `voice` has none either, because nobody has tried the microphone with one yet."),
    ("restart", "\
restart [SCRIPT] [--no-effect | --effect]
  For a change in the code without losing the situation: builds, saves the state of the running game,
  starts the new program with the options of `run` and this state, then ends the old one. When the build,
  the start or the loading fails, the old game goes on as it was. New fields get their defaults.
  If you are recording, use `record stop` before restarting.
  Plays up to the last 5 s on the new build and tells the first different tick and up to eight changed values
  at the end. A `set`, `load` or changed scene files can prevent comparison. No recording is accepted.
  --no-effect skips comparison. --effect waits longer for it. If playback takes too long, `replay --effect FILE`
  checks those same ticks. The three latest such inputs stay in .x/effect."),
    ("do", "\
do SCRIPT | do FILE | do -  [--sheet [FILE.png]]
  Runs steps in the running game: `do \"send jump; step 20; state player\"`. A file or stdin (-) has one
  step in each line; # starts a comment. A mistake in any step is found before the first one runs. The
  first step that fails ends the script and says which steps have not run.
  Brackets and quotes keep `;` and spaces together. Without `do`, one step is a command of its own.
  --sheet puts all pictures that `shot` takes in the script into one, each with its tick."),
    ("try", "\
try SCRIPT [--diff PATH]
  Saves the state, runs the script, and goes back to the state before, also after a failed step. A script
  that only sends, sets and steps is followed by what it has changed; --diff PATH asks for a part. Changes
  too small to matter and what the engine notes for itself are named in the last line; --all shows them."),
    ("sweep", "\
sweep KEY=VALUES [KEY=VALUES] SCRIPT [--measure PATH,..] [--jobs N] [--many]
sweep KEY=LOW..HIGH SCRIPT --find \"PATH OP VALUE\" --within X [--measure PATH,..] [--jobs N] [--many]
  In a game from `new --flat`, with the player on the ground, compare heights after 15 ticks.
  sweep player/player/jump=2..4/0.25 \"send jump --for 15\" --measure world/player/transform2/position/y
  sweep player/player/jump=2..4 \"send jump --for 15\" --find \"world/player/transform2/position/y > 5\" --within 0.01
  Saves the running game once. A fresh copy of that build starts there for each value, without a window or
  the player's file. A key is a path for `set` or, when the state has no such path, for `tune PATH VALUE`.
  Give a list like wind=low,high or a range like tune.toml/speed=2..4/0.5 including 4. Two keys try every
  pair. More than 64 runs need --many. --jobs limits how many run at once.
  SCRIPT works as in `do`, also from a file or stdin (-). Each row gives the final tick and the state paths
  in --measure. An error ends that row only. The command exits with 1 if any row failed.
  --find tests one condition as in `expect` after the script, for one numeric range. It tries five points
  including both ends. If the answer changes once, it halves the gap between pass and fail until it is at
  most --within X in units of the key. Give a positive X or use the range step as X. It reports the smallest
  passing value tried. With no pass, more than one change or a failed run, it gives the table and exits 1.
  Whole bounds and a whole X keep trials at integers if at least five fit. This search assumes a single
  change. A narrow stretch between samples can be missed.
  Pictures come in one sheet under .x/shots. Other outputs, including saves and recordings, go away with the
  copy. Use relative names without .. and built-in steps. File-writing raw calls and `tune --save` are refused.
  Copies use their own assets and TOML files. Custom game code that writes to fixed paths can still write there.
  Over MCP use `play` with `script`, `sweep` (a list of KEY=VALUES), `measure` (paths), `find` and `within`."),
    ("check", "\
check [--types | --model FILE [--graph NAME]]
  Compiles everything including tests and shows errors and warnings, parses every .toml file, then starts
  the game for a moment and lets it read its scenes and tables: all mistakes at once. It does not touch the
  running game. --types leaves out the start of the game. What it compiles, `run` and `test` need not compile.
  A model that a scene shows a hundred times too large or on its back, or whose picture has no UVs, is told too.
  --model FILE  only one model, also a .glb that is not in the game yet. Ask before you use it: size, where it
                looks, its origin, triangles near and far, draws, pictures and memory, mistakes with fixes.
                --graph NAME adds the limbs with which it falls: mass, length and limits."),
    ("cook", "\
cook --far [-p PACKAGE] [--bin NAME | --example NAME] [--release] [--features A,B]
  Builds the game and runs it once without a window to cache distant geometry in the project.
  Reports maps, cells, groups and bytes. Use --json for the counts as one object."),
    ("voice", "\
voice --from A.wav [--game B.wav] [--loss PERCENT] [--jitter MS] [--seed N] [--out HEARD.wav]
voice --test
      [-p PACKAGE] [--bin NAME | --example NAME] [--release] [--features A,B]
  Sends the speech in A.wav, at most a minute, the way of a live room: cleaned, encoded, in packets, through the
  buffer and the mixer. It takes simulated time and needs no microphone, no loudspeaker and no second player.
  --loss 10     so many of 100 packets never arrive. --jitter 40: each comes 0 to 40 ms later than it could
  --game B.wav  plays in the room of the speaker, and its echo gets into the microphone. How much of it is left
                is measured while the speaker is silent
  --out FILE    writes what the listener hears. Another --seed loses other packets
  Prints the delay from mouth to ear (add the way of a packet and the devices), the packets, how far the sound is
  from the original in dB (less is better, and the same line without faults for comparison), echo and clipping.
  A lost packet is repaired from the next one, or filled with what the decoder makes up, also after the last word.
  --test opens the microphone, and nothing else here does. After a tone it records three seconds, plays them and
  forgets them. It prints the device, level and noise. macOS asks first, in the name of the terminal it runs in.
  It runs only while you wait for it, and ends with code 1 if it heard only zeros or could not play.
  The game needs the feature \"voice\" of agentengine-game: --features agentengine-game/voice builds it with it."),
    ("mod", "\
mod new NAME [--code]     begin a mod for this game in mods/NAME, with a small file that changes something
mod api [NAME]            what this game lets the code of a mod do. With NAME: write it into mods/NAME/src/api.rs
mod list                  which mods there are, which are on and in which order, and what their files do
mod check NAME [SCRIPT | FILE] [--scene NAME] [--ticks 600]    play the game with it, and tell what it does
mod test NAME [as check]  run the tests of its crate, and then check it for 200 ticks
mod pack NAME [--out FOLDER]    make the one file that players get: .x/mods/NAME.mod
      [--program FILE | -p PACKAGE] [--bin NAME | --example NAME] [--release] [--features A,B]
  A mod is a folder with a mod.toml and files that go over those of the game: scenes, prefabs, tables, pictures,
  models, sounds, fonts and the look of surfaces. A file has the path that it has below assets in the game and
  replaces that one. NAME.add.toml only changes what it names. The game has to allow mods first, and shows a page
  on which the player switches them on. The guide for all of it is docs/Mods.md of the engine.
  All ask the game itself. In its folder they build it first. --program names the program of an installed game (or
  its .app), and then mods/NAME is in the present folder. check and test need the folder of the game.
  new gives the first thing in the start scene that has a color another one, so that the mod can be seen at once.
  check plays without a window, once with the mod and once without it, and tells only the faults that come with
  the mod, each with its file and fix. On are NAME and the mods in its `after`. It also tells what each file does,
  which ones change nothing or are named nowhere, and which surfaces have no room in the game. Exit code 0 only if
  nothing is wrong and it has seen that: the mod changes the game, which was played to the end, and each scene and
  prefab of the mod was in it. Otherwise it says what it does not know. --scene begins in another scene.
  Code: new --code makes a crate instead, that builds and passes its test. api tells each value that the game lets
  a mod read or write, its commands, prefabs and questions, and with NAME makes a function of each.
  check, test and pack build the code of NAME and put the module beside mod.toml. Cargo runs what a crate brings
  for its build, such as a build.rs, outside of the sandbox: only for a mod that you trust.
  check runs the code of the folders in mods of this game, never that of a pack. A SCRIPT, a FILE with one or a
  FILE.replay plays the game meanwhile. In the middle it saves, loads that into a new game and compares the two: a
  value that the code forgot to `keep` makes a difference. It tells acts, fuel, memory, the log and what of [code]
  was not used. Code that has done nothing is not called good. new, api, list and pack run no code of a mod.
  list is about the player of a window of `cargo run`, and with --program about the one of the installed game. It
  has exit code 1 for a broken mod that is on, and not for one that is off.
  pack makes the same bytes each time, and refuses a mod that is not for this game. It names the files in it, and
  says where players put it. A game for players takes no folder, only such a file."),
    ("echo", "\
echo --at X,Y,Z [--bake NAME] [--scene NAME] [--seed N] [--ticks N] [-p PACKAGE] [--bin NAME | --example NAME]
  Builds the game, starts it without a window, and sends rays from that point of the world. Tells its size, the
  seconds in which each band falls by 60 dB, how open it is, where the tail and the first echoes come from, and
  what a player there hears now and why: the scene, a room, the response that a room names, or nothing.
  --bake NAME   25 times as many rays, and the echo as assets/echo/NAME.echo. It replaces an old bake of that name,
                never a recording NAME.wav. After --bake hall a room plays it: room = { response = \"hall\" }
  --ticks N     at least N steps, not one. A map also gets those that its cells need to arrive, up to 600. A cell
                that is still not there is told under `missing`, and nothing is baked
  A decay of 0 s means that nothing comes back in that band after the first echoes. describe hearing, room"),
    ("critic", "\
critic [SCRIPT | FILE] [--ticks N] [--sheet FILE.png] [--check] [--scene NAME] [--seed N] [--release]
  Judges the game as somebody would who plays it for the first time. Without a script the game plays itself for
  900 ticks (--ticks) with keys and clicks that lead somewhere, and keeps what it did in .x/critic/alone.play: name
  that file to judge the same run again. Where the game takes several players (`input.join`), a second one comes in
  halfway, or before a lobby closes. FILE is such a script or a .replay recording. A script of your own that shows
  the fights, the menus and the end sees more. It plays in games of its own, several at once, and never touches the
  one that runs, but begins in the scene that this is in. It looks for:
    art        boxes, the mannequin and files of a new game, plain ground, no icon, no title
    text       too small, too faint before what is really behind it, cut off, over other text or outside; also in
               a small, a wide and a 4:3 window, and in a language with longer words
    sound      jumps, blows, steps, pick-ups, keys and buttons that are silent; no music
    animation  figures that slide in their rest pose, clips and states that never play, no answer to a blow
    motion, camera, keys     what `motion` finds, a camera inside a thing, a player who is hidden, dead keys
    picture    nothing moves for long, too dark, burnt out, surfaces that flicker
               Notes name weak lamps, dry water crossings and skies with an extra contact pass.
               Use `call appearance` in the running game for settings and TOML overrides.
    world      what floats, sinks, or can be walked through
    speed      ticks and pictures that take too long, and why. `--release` measures it as players have it
    menu       no title, no pause, a world that goes on behind the pause, settings that are forgotten
  BAD is what hurts the game and is at least likely, a note is small or can be meant so. Each says how sure it is
  and from what, the file with its line, the tick, the place in the picture and a fix, with a finished piece
  (`kits`) where one fits. What is meant so is answered once, in assets/critic.toml, and then listed with your reason:
    meant = [{ fault = \"stiff\", of = \"roller\", because = \"it is a drum and rolls\" }]
  `of` is the entity, widget, action or file that it names; leave it out for a fault of the whole game. The picture
  (.x/critic/critic.png) has the marks of all. The questions at the end are for you: look at the picture and
  answer them. --check fails when something is BAD, --json has all. In a test of cargo:
  `play.critic(|play| ..)?.check()?`, see `describe Critique`. It cannot tell whether a game is fun.
critic --look [SCRIPT | FILE] [--from STILL.png] [--sheet FILE.png] [--check] [--scene NAME]
  Whether it looks as you want it: measures one picture against assets/lookdev.toml, which has least and most for
  brightness, what is only black or white, light against shadow, colors by name, and how much the player stands
  out. Each FAIL has the number, the limit and what to change. A new `sky.exposure` or `sky.ambient` was tried
  before it is told. The picture (.x/critic/look.png) has your stills beside the game: judge it by eye. It
  plays SCRIPT, or the `script` of that file, and begins where that says, or in --scene. --from writes a first file
  from a picture that looks right, with the script and the scene. Without --scene that is the one of the game that
  runs. `describe lookdev` has all fields. In a test: `play.lookdev()?.check()?`.
critic --route NAME|FILE [--out DIR] [--against DIR [--compare-art]] [--check] [--release]
  Repeat the views of routes/NAME.toml or FILE with the same seed, controls and cameras in a separate game.
  Each [[view]] has a name and can play a script and follow subjects. See docs/Routes.md in the engine.
  Keep pictures and manifest.jsonl in a fresh directory (--out, otherwise under .x/critic), compare matching
  views with the earlier directory (--against). Use --check to fail the command on failed checks and --release
  for timings. When changing art, --compare-art still reports changed state hashes but lets them pass.
  Check gameplay separately. Inputs, tick, camera and exposure have to match either way.
  Set `sky.auto_exposure = false` before recording either side of a comparison."),
    ("promises", "\
promises
  Show the last checks for this build. To keep what a player asked for, name the checks in tests/promises.toml:
    'can reach the ledge' = 'tests/ledge.play'
    'first level' = { scene = 'one', win = '40s..60s' }
    'evening light' = 'assets/lookdev.toml'
    'clear path' = 'routes/path.toml'
  Use any of these. Write the .play as for `test`, with input and `expect`. It can start with --scene and --seed.
  Leave out pictures, waits, custom calls and saves. `playtest --keep tests/win.play` can give you the inputs.
  A win range uses `watch --games 5 --skill average` with seeds 1 to 5. At least three must win. The median
  winning time must be in range. Each game gets twice the upper limit. Set the rules in Game::playtest.
  Look and routes use `critic --look --check` and `critic --route NAME --check`. They need a graphics card.
  Routes check their own expectations. For a picture comparison with a baseline use `critic --route` by hand.
  After run, restart, build or a build on save, spare processors check the game in private. A failure that repeats
  appears once in your next answer (--json keeps it on stderr). `promises` also shows unstable or unfinished
  checks. After edits, a restart labels any unread break from the last build. Restart after changing data.
  AGENTENGINE_PROMISES=off disables checks, on allows them even on battery. See .x/promises in each game.
  Start in the game folder (or use -C) with the main binary (default-run or the first [[bin]]). Skip examples."),
    ("test", "\
test [NAME] [--jobs N]
  Runs `cargo test`, every tests/**/*.play and every tests/**/*.replay, the last two each in a game of its
  own, several at once. NAME runs only what contains it, and shows all that the tests print. A .play file is a
  script with `expect`. Without the line `start` it begins where a player does, such as at the title:
      start --scene arena --seed 5     # optional first line: options of `run`
      let before = player/health
      until player/hit
      expect player/health < $before
  A .replay file comes from `record FILE SCRIPT` and fails when a hash differs."),
    ("record", "\
record FILE SCRIPT [--won] [--replace] [--scene NAME]
                                   play a script in the running game and keep it as a recording. It goes on from
                                   where the game is, or begins anew in a scene. A script with a line `start ..`
                                   gets a new game with these options
record --again [FILE ..]           play the commands of recordings again, in the game as it is now
record start [FILE] | record stop [FILE]     the same as steps
  A recording holds the first state, every command and a hash of the state after the ticks. Written to
  tests/NAME.replay it becomes a test. What `set`, `load` or `scenario` change is no command, so a
  recording across them is only true up to there, and the answer says so.
  When the game says in `Game::playtest` whether it is won or lost, `record` and `test` tell how each recording
  ends: `won at tick 812`, `LOST at tick 300`. --won writes only a game that is won at its end, for a test that a
  level can be won. What was won once has to be won always: `test` fails when it is not, and --again refuses it.
  A test of cargo writes the same file from its own keys: `play.record_win(\"tests/way.replay\")?`.
  --again is for a change that is wanted: it takes the present behaviour as the right one, for all recordings
  in tests/ or for those that are named. It tells what each has at its end that it had not before, so read
  that before you keep it. The old files go to .x/recordings. A recording that began in a new game begins
  again from the scene files of now, any other from the state that it holds."),
    ("inspect", "\
inspect [--view NAME | --frame NAME ..] [--at X,Y]
  What a picture of `shot` would show, without looking at it. `rect` is x, y, width and height in pixels from the
  upper left corner, `share` the part of the picture that is this, `seen` the part of the thing that nothing
  covers (all of it if there is no number), and `distance` is from the camera. Then the texts, and the names of
  what is behind something or outside. --at tells only what is at this pixel, the nearest first.
  Then `sounds`, the loudest first and those that are not heard last: `silent` says why. `db` is what the volume,
  the distance, the way with its walls and the settings do to each, `via` the door it comes through, `muffled` how
  much wall is between, `late` the seconds it takes. `echo` is what answers here. docs/Sound.md explains all."),
    ("replay", "\
replay FILE
  Builds the game, plays the recording in it and compares the hashes: exit code 0 when all agree, or 1 and
  the first tick that differs. So it tells whether a change of the code changed the behaviour. When they do not
  agree, the game plays it twice more: if these two part, something outside of the state decides, and the tick, the
  system and the values are told.
replay --effect FILE
  Show the comparison from `restart`. A difference is news and the exit code is 0. The recording stays as it is."),
    ("compare", "\
compare A B [--out FILE.png]
  Two recordings: the first tick whose hashes differ. Two PNG pictures: how many pixels differ, by how much
  and where; --out writes a picture with them in red. Two saves: every value that differs."),
    ("log", "\
log [--since TICK] [--level debug|info|warn|error]
  Sounds are events of the level debug, and only shown with it.
  The events of the game and the last lines that it printed, or without a running game why the last one
  ended. --since leaves out what is older, and the output."),
    ("quit", "\
quit [--all]
  Ends the game as a player would, also as the last step of a script. One that is stuck is ended by force, but
  only if this tool started it."),
    ("mcp", "\
mcp [--setup]
  A server for the Model Context Protocol on stdin and stdout, for the game in this folder. `new` writes the
  files with which agents start it by themselves: .mcp.json for Claude Code, .cursor/mcp.json for Cursor and
  .codex/config.toml for Codex, which reads it only in a folder that it trusts. They may ask once.
  --setup   add the server and edit hooks to this folder, keeping other settings. See `help hook`.
            A server that has moved is named again"),
    ("hook", "\
hook [codex | claude | cursor]
  After an edit, wait up to a second for the running game's build on save. Print only current compiler errors.
  Silent on success, timeout or uncertain inputs. Always exits 0. The client name selects its JSON format.
  `new` and `mcp --setup` add project hooks in .codex/hooks.json (or existing hooks in .codex/config.toml),
  .claude/settings.json and .cursor/hooks.json. Clients may need approval. AGENTENGINE_EAGER=off disables it."),
    ("step", "\
step [N] [--watch PATH,..] [--every K] [--diff [PATH]]
  Computes N ticks (one without a number) as fast as it can and holds the world after them.
  A duration also works, rounded to the nearest tick. For example, step 2.5s advances 150 ticks.
  --watch PATH   a table of the values over time, about 20 looks or one every K ticks. Looks that find the
                 same are one row, `3-60`, and values that never change stand below in one line.
  --diff [PATH]  what has changed: `path: old -> new`, + for a new part and - for one that is gone. What is
                 too small to matter, and the notes of the engine, are named in the last line. --all or a
                 PATH to one value shows them"),
    ("until", "\
until PATH [OP VALUE] [--unless PATH [OP VALUE]] [--max N] [--watch PATH,..] [--every K]
  Steps until the value at PATH fits, at most N ticks (3600), and fails if it never does. Without OP the
  value has to be true. A command that was just sent counts first: `send jump; until on_floor` is the floor
  after the jump. With a * one match is enough. `gone` waits until nothing is there any more, or null, and
  `there` until something is. --unless ends it at once when something else comes first, such as `until page == won
  --unless page == lost`: that is a failure, and the game stands at that tick to be looked at.
  In a shell without quotes: eq ne lt le gt ge."),
    ("state", "\
state [PATH ..] [--depth N] [--full]
  `path = value`, one line for each part of what is long. * stands for any characters within one key:
  `state \"enemy*/health\"`. --depth 1 shows only the next level, with {12} for a part that has 12 parts.
  Without a path it is an outline of the whole state. Settings of the engine's components that have their
  default are counted, not shown; --full (or --defaults) shows them, and so does a path to one of them.
  Position, velocity and what else moves by itself is always shown."),
    ("set", "\
set PATH VALUE
  VALUE is JSON or plain text. An object changes only the fields that it names. The answer is the value as
  the state has it now."),
    ("send", "\
send COMMAND [--for N]
  Queues a command as if the player had given it. The next step takes it. `send jump` is \"jump\",
  `send jump 1.5` is {\"jump\": 1.5}, `send move x=1 y=0` is {\"move\": {\"x\": 1, \"y\": 0}}; or write the JSON.
  --for N sends it before each of N ticks and computes them, such as for a stick that is held.
  `describe` lists the commands of the game."),
    ("expect", "\
expect PATH [OP VALUE] [--within X]
  Fails unless there is a match and every match fits. OP as in `until`. VALUE is never a path: `let NAME PATH`
  keeps the other one for `expect PATH == $NAME`. --within X allows a number, or each
  number of a list, to be X away: `expect player/position == [0, 1, 0] --within 0.01`."),
    ("let", "\
let NAME PATH
  Keeps one value of the state. In the values of later steps of the same script $NAME stands for it. A script
  that has it stands in single quotes, because a shell takes $NAME for its own between double ones."),
    ("repeat", "repeat N { STEPS }\n  `repeat 5 { send jump; until player/on_floor }`. The steps in it can be on lines of their own."),
    ("if", "\
if PATH [OP VALUE] { STEPS } [else { STEPS }] | while PATH [OP VALUE] [--max N] { STEPS }
  Steps that depend on the state. OP as in `until`, and with a * one match is enough. `else if` goes on, and
  `else` stands on the line of the `}`. `while` looks before each round, and fails when it still goes on after
  N of them (1000). What was there before in the script and is gone now fits nothing; `gone` and `there` ask
  for that.
    while boss/health > 0 --max 200 {
      if distance(player, boss) < 3 { press strike } else { hold forward }
      step 10
    }
  distance(A, B) stands for a path in every step that reads one, `--watch` too. A and B are names of entities,
  paths to a position, or [x, y, z]; with a * it is the nearest one: `state distance(player, enemy*)`. It goes
  from position to position, not from skin to skin. In a shell it needs quotes.
  A rule of the game belongs in its code, and a plan to play it in `Game::playtest`."),
    ("shot", "\
shot [FILE] [--view V] [--eye X,Y,Z --target X,Y,Z] [--size WxH] [--overlay NAME,..]
     [--around PATH | --crop X,Y,W,H] [--zoom N] [--fine N | --settled N] [--pass NAME,..] [--full]
shot --frame NAME [--size close|medium|full|wide] [--thirds left|right] [--lens 35]
  Draws the present state and prints the path of the PNG, .x/shots/t<TICK>.png without a FILE. `shot before` is
  .x/shots/before.png, and a FILE with an ending or a folder is what it says, also for `film` and `sheet`. A view
  is a place to look from: `front`, `iso`, `top`, `all`, the name of an entity, `plan` for the rooms around the
  player from above without their ceilings (`plan:door` around another), or in a flat game a part of it,
  --view '{\"center\": [40, 8], \"height\": 20}', which shows a level well with `--size 1600x400`. An overlay
  draws on top what is else invisible, such as `physics` or `names`. `--view top --overlay sound` has the way of
  each sound to the ear (`--view map` in a game with a map). In the player's own view only its labels help, because
  each way ends in the eye.
  `--view map` shows the grid from above with anchors, doors and cell states. Use `--overlay cells3`
  for the same marks over another view. See `describe map`.
  A part of the picture is drawn anew as large as it is useful, or N times, and not blown up: `--around hero` is
  an entity with all that hangs on it, `--crop 400,200,320,180` a rectangle in the pixels of the whole picture, as
  `inspect` gives them in `rect`. Such a part has hardly any `occlusion`: judge that with `--size 2560x1440`.
  Behind the path is the size, and about how many tokens it costs to look at it.
  The file is always whole. In one script a note tells when two pictures look the same. In an MCP session,
  a repeated view comes as a note or just the changed part with its top left in pixels. `--full` or `full` in
  `picture` asks for the whole picture again. More than four pictures in one answer still come as a sheet.
  `--pass normal,lighting` shows what the picture is made of, and tells what is wrong with it: `help passes`.
  --fine 16 is for one picture to show, not to work with: the mean of 16 pictures of the same moment, up to 64,
  each a part of a pixel beside the others, so that no edge has steps. It takes 16 times as long, and goes well
  with `--size 3840x2160`. Only for games in space, and not with `--pass` or in a `sheet`.
  --settled 16 reconstructs one 3D instant with a fresh history. Choose 1 to 64 samples. Set render_height
  below the display height and use a single shot without --fine or --pass. The interface stays at display size.
  --frame finds a place from which a camera sees an entity well, with all that hangs on it, as it stands now: the
  front of it first, where nothing hides it and no wall is in the way. It prints the `camera` and `transform` of
  that place, for an entity of a scene; they give the same picture. A person is shown `close` with head and
  shoulders, `medium` from the waist, `full` as a whole (without --size) and `wide` in the surroundings. A thing
  without a head is always whole and only gets smaller. --thirds puts it on that third of the picture, and it looks
  into the rest. --lens is in millimetres (`describe camera`); without it they are 85, 50, 35 and 24, or less where
  there is no room. With --size 1920x1080 as a second one the picture has that shape, and the place is for it.
  `film` and `inspect` know --frame too. A film finds the place at its start, and stays there."),
    ("passes", "\
passes [FILE] [--view V] [--around PATH | --crop X,Y,W,H] [--size WxH]     all ten on one sheet
shot [FILE] --pass NAME ..     sheet VIEW,.. --pass NAME,NAME     only these
  What a picture is made of, and first in words what is wrong with it: the entity, its share, the fix. On a sheet
  each has the shape of `--size`, and is not larger.
    beauty       the picture itself
    albedo       colors without light. Told: darker than coal or brighter than snow
    normal       where surfaces face: +X red, +Y green, +Z blue. Told: a mesh that is inside out
    roughness    black is a mirror, white chalk. Told: everything alike
    metallic     white is metal
    lighting     all light that arrives, as on white. Told: a lamp that shines through a wall
    occlusion    how much of the light from everywhere arrives
    depth        near is white. Told: two surfaces in one plane, which flicker
    overdraw     how often a pixel is drawn. Told: 8 layers and more on a tenth of the picture
    wireframe    the triangles that are drawn
  Glass is in them as in the picture; what is told is about solid things. Particles, the sky, the lens and the
  interface are not in them. A shader of the game is, if it ends in `lit()` or `surface_exit` and does not change
  that color; if not, the answer names it. A flat game has only `beauty`. The first call compiles for a moment; a
  game that nobody asks pays nothing."),
    ("film", "\
film { STEPS } [FILE] [--around PATH | --whole] [--frames 12 | --every K | --at TICK,..] [--view V] [--overlay ..]
     [--clip [FILE.mp4]]     alone: agentengine film \"send attack; step 40\"
film --last 10s [FILE] ..     what has already happened
  What happens while the steps are played, as one strip of pictures, each with its tick and the time since the
  start: a blow, a jump, an effect, a door, a menu. One `shot` misses it. The moments are those with the most
  change between them; what shows nothing new is left out.
  It shows large what moves, or whom a moving camera follows. A clock or a health bar does not count.
    --around PATH      this entity, with all that hangs on it. --whole: all of the picture
    --frames N         so many pictures at most. --every K: one each K ticks. --at 1362,+8: these ticks, +8 is
                       8 after the start
    --clip             also a video of all of it, 60 pictures a second in at most 1280x720, without sound. A Mac
                       makes it by itself, another system needs `ffmpeg`. It is for a person, the strip for you
  --view, --eye with --target, --frame and --overlay are those of `shot`. The game goes on where the steps end.
  --last shows the last seconds of the running game without touching it, and tells what was pressed: a person who
  plays in the window says \"look at what just happened\". The game remembers at least 30 seconds, a very large one
  too. `--last 600` is in ticks. If somebody has changed the game meanwhile, the answer says when. A window stands
  still while the pictures are made, for some seconds.
  To film the same again, `back 5s` and play once more. `motion` measures what no picture shows.
  A game that was not made with `agentengine new` may not film itself. Then its pictures are at even distances and
  show all of it, a video has 30 a second, and there is no --last."),
    ("back", "\
back TIME
  Brings the running game back to where it was: `back 5s`, or `back 300` in ticks. It goes on from there, and what
  came after is gone; `save` before keeps it. For a state of your own choice there are `save` and `load`."),
    ("bot", "\
bot TIME [--skill beginner|average|good] [--seed N]
  A bot plays the running game on for so long, `bot 10s` or `bot 600` in ticks, and tells what happened. What a
  player would do says `Game::playtest`. As a step of a script it leads to a real fight, or shows one:
    film { bot 10s } --around hero
    while distance(player, boss) > 6 { bot 1s }; shot; repeat 5 { bot 2s; shot }
  It ends early when the game is won or lost. The same seed (1) in the same state plays the same, and another one
  another game. The next `bot` goes on with what it has learned. The keys are free after it.
  `watch` tells a whole game from its start, `playtest` looks for what is broken."),
    ("sheet", "\
sheet VIEW,VIEW,.. [FILE | --out FILE] [--around PATH | --crop X,Y,W,H] [--overlay NAME,..] [--pass NAME,..]
sheet A.png B.png .. [--out FILE]     as a command: pictures that exist, each with its name, without a game
  A pattern in quotes takes all that fit, such as those that a test has written with `play.shot(\"shots/a.png\")`:
  `agentengine sheet \"shots/*.png\"`. A name is looked for here and in .x/shots.
  Several views side by side in one picture, each with its name. `game+30` is 30 ticks later. `orbit` is the scene
  from four sides, and `orbit:hero` or `orbit --around hero` an entity. `--around` cuts it out of each other view.
  Without the game around them, which stays as it is:
    effect:NAME      an effect in 8 moments of its life; effect:NAME+30 is only the one after 30 ticks
    prefab:NAME      a prefab, and model:NAME a model from both sides
    material:NAME    a file of assets/materials on a ball, a box, a floor and a wall
  All are views of `shot` too. `describe assets` lists the names."),
    ("motion", "\
motion { STEPS } [--plot [FILE]] [--check] [--rate 144] [--every-frame]
motion --why ENTITY [--at TICK] { STEPS }
  Alone, agentengine motion \"hold right; step 90\"
  Single pictures hide a stutter. This plays the steps and looks at every picture that screens of 60 and of 144
  (--rate) pictures a second would show, also between two ticks. Use it after a change of the camera, of how
  something moves, or of an animation. Walk, turn and jump in the steps, at least a second each. They play in the
  game that runs and go on from where it is (`critic` starts games of its own). It tells, with
  the entity, the tick, the size, the reason and what to do (BAD, a note, or ok):
    camera     it trembles, leaps without a `step.cut`, or depends on how many pictures are drawn
    figures    what trembles, leaps, or turns at once
    feet       how far a foot slides while it stands, in each state of the animator; soles in or above the ground
    jump       its height, times and curve; whether it floats; how soon after the key it leaves the ground
    answer     ticks from a key, a stick or a command to the first change that can be seen
    pictures   which ones would come late at 60 and at 120 a second, and whether the step, the scene or the
               graphics card took the time. `run --release` first shows it as players have it
  Usually this samples draws and retries slow frames. --every-frame draws once at the end of each tick after an
  opening warmup. It keeps hitches and needs GPU timers. The median, p95, p99 and peak sum the tick, composing,
  recording and GPU work for each frame. They exclude the window, display wait and extra movement checks between
  ticks. The count at 120 remains an estimate. In --json look for pictures.consecutive_ms.
  Pixels are those of the size of the game. A shaking that fades, cuts and stairs are no faults. --plot draws the
  curves into a PNG, --json has all numbers, and with --check it fails when something is bad, late pictures aside:
  a line for tests/NAME.play. In a test of cargo: `play.motion(|play| ..)?.check()?`, see `describe Motion`.
  --why is for a figure whose graph has `match`: what it wanted at its last search in these steps, or up to
  --at, the best frame and the one it played with the cost of feet, hips, path and heading, and why it was taken or
  not. `shot --overlay matching` draws the wish green and the way of the frame yellow."),
    ("trace", "\
trace { STEPS }                alone: agentengine trace \"press jump; step 30\"
trace --ticks 120..180         the same for ticks that have passed already, also when a person has played them
trace --last 5s
  For an input that does nothing, or something else than it should; for a thing that does not move: `why ENTITY`.
  For each key, stick, click and command it tells its way in a few lines, up to where that ends:
    space, tick 31: free -> jump -> asked for -> command jump
      refused: cooldown, 12 ticks left
  Taken by which widget, or free. The actions that have the key. Whether the game has asked for it in that tick.
  The commands that came of it. The first parts of the state that are others because of it, what it has touched and
  what was heard, and what is left of it at the end. Then the verdict, and what else explains it:
    eaten by PATH                 the interface has used it; `ui` shows what is open
    PATH is disabled              a click on a widget that cannot be used
    no action has this key        with the keys that there are
    the game never asked for ..   `Game::controls` has not come to it: a pause, an `if` before it, a misspelt name
    it was down already           a press is only the moment in which a key goes down
    .. is within the dead zone    a stick that was moved too little
    asked for it, sent no command     look in `Game::controls`
    refused: ..                   the game says why, with `step.refuse(\"jump\", \"cooldown, 12 ticks left\")`
    command sent, nothing changed     look in `Game::step`. Perhaps the same works some ticks later
    works after N ticks           1 is the tick that has seen it, which is as soon as possible
  What moves by itself is not in it: the same ticks are computed twice aside, with the input and without it, and
  `A -> B` is what differs. It follows each input for 60 to 120 ticks, also beyond the end of the steps. The game
  itself only plays the steps.
  An action pressed by its name goes past the interface, and it says so when a page would take the key of a player.
  Only the last 24 inputs are looked at. --json has everything. In a test of cargo: `play.trace(|play| ..)?`, see
  `describe Trace`."),
    ("why", "\
why ENTITY                     by its name, or its path in the state: why crate-1, why world/player
  For a thing that does not move, or not when it is pushed. It tells what it is now, with the values that decide:
    place        whether it has a `transform` at all. Code that asks for it leaves out what has none
    body         its mass, whether it sleeps, is locked or held by a joint
    stands on    friction x weight, which a push has to be more than, and the strongest `push` of a character
    touches      what is at its side, and how high above its lowest point: the lip of a ramp, a seam
    walks        what a character or a walker wants, on what it stands and why it is stuck
    stopped by   the wall before a character, how high that is and what it can climb
  Each line with -> is a reason and what to change, the likeliest first. Ask in the moment in which it should move:
    do \"hold right; step 30; why crate-1\"
  It knows the physics and the walkers of the engine. What the code of the game does not do is in no value: look with
  `step 60 --watch PATH` and in `trace`."),
    ("net", "\
net test [--players 2] [--seed N] [--scene NAME] [--rtt-ms N] [--jitter-ms N] [--loss P] [--duplicate P] SCRIPT
net replay FILE.net
describe net
  One game process, no sockets. The host is 1. Give 2 to 8 players. A script is text, a file or - for stdin.
  agentengine net test --rtt-ms 100 \"peer 2 hold right; step 60; peer 2 release right; step 30; net check\"
  Delay is split equally unless --up-ms or --down-ms overrides a direction. P is between 0 and 1.
  step N, back N                         advance all peers, or rebuild up to an earlier tick
  peer N hold KEY | release KEY | press KEY | axis NAME VALUE
  peer N state [PATH] | shot FILE.png | expect PATH == VALUE | until PATH >= VALUE [--max N]
  peer N predict on|off | link --rtt-ms 50 --loss 0.01 | leave
  peer N speak [off] | hears M [--not] [--max N]    a generated voice, and who heard it in the last 200 ms
  join [link options]                    add a fresh guest with the original settings or the ones given
  net stats | peer N stats               input, traffic, queues, corrections and presentation
  net check | record FILE.replay         verify the host recording, or save it
  peer N trace FILE.net                  save one guest from the start. --trace FILE.net selects peer 2.
  Files must be new. A test can spend 36,000 ticks, including rewinds. A trace holds up to 8 MiB of frames.
  Use a development build with Multiplayer and net::run. Only a shot needs graphics."),
    ("playtest", "\
playtest [--time 30s] [--scene NAME] [--seed N] [--jobs N] [--check]
         [--won \"page == Won\"] [--lost RULE] [--deaths PATH] [--score PATH] [--progress PATH] [--limit 2m]
         [--games N] [--compare KEY=10,14 | --values] [--keep tests/win.replay]
  Bots play the game without a window, many times faster than a person. They need nothing from it: they press what
  it listens to, click its buttons, go back to a moment that promises something new, and go on from there. It tells
    findings      crashes, errors, ticks that never end or are slow, places and menus without a way out, falls
                  without an end, a game that cannot be won, commands without an effect, a state that grows
                  forever, runs that are not deterministic. Each with a script, .x/playtest/1-crash.play, as
                  short as possible: `agentengine run` it and look
    seen          what they never came to: things, scenes, pages, commands
    played        games of a beginner, an average and a good player: how often won, how long, deaths, score
    map           .x/playtest/map.png: where they were, where they died, where the findings are
    best game     .x/playtest/best.play: won, or who came farthest. `agentengine run` it and look
  With --scene NAME all files are in .x/playtest/NAME, so several scenes can be tried at the same time.
  What counts as won comes from `Game::playtest` (see `describe playtest`), from the options, a PATH of the state
  with OP and VALUE as for `until`, or is guessed from names. There a game can also tell a bot what to do.
  --games     only how hard it is: up to N games of each skill, which get most of the time. No looking for mistakes
  --compare   the same games with other values of a table of the game, such as tune.toml:foe/harm=10,14 (without
              the file if there is only one) or grades/hard.toml:harm=.., and whether it is more than luck
  --values    which numbers of the tables matter most for how hard it is
  --keep      write the best game that was won as a test: a recording, or a script with a name such as win.play
  --limit     game time after which a game is not won any more
  --jobs      bots at the same time. Without it half of the processor, so that others can work
  --no-pictures   or --no-gpu: no picture behind the map and none of a finding, so the graphics card stays closed
  --check     fail when there is a finding, for a script of your own before a release"),
    ("watch", "\
watch [--scene NAME] [--skill good|average|beginner] [--seed N] [--set PATH=VALUE] [--limit 5m]
      [--games N] [--time 30s] [--state FILE] [--won RULE] [--lost RULE] [--no-pictures]
  A bot plays one game, in seconds, and tells it line by line: who is hurt, falls or is beaten, what is taken,
  doors, waves, pages, what `step.log` says, no way on for some seconds, and the numbers of `Game::playtest`.
  Each line has its tick, the place, and which numbers have changed. Then
    play it again   .x/watch/SCENE-SKILL-SEED.play, a script for `run`. Beside it lies the same as a .replay.
                    With --state or --set that is in the name too
    worth a look    the ticks of deaths, hard hits, the end and the like, all in one picture
  The same seed is the same game again. What to do and what counts the game says in `Game::playtest`, see
  `describe playtest`: `bot.tell(\"the boss is awake\")` is a line of its own. Without a plan the bot looks
  around first.
  --games N   no diary, but how N such games end, for each scene, skill and value: `--scene crypt,halls
              --skill all --set choice/hero=mage,knight`. With where they die, and the seeds that are worth a diary
  --set       the state at the first tick, as with the step `set`
  --time      how long the bots may think: 30s for one game, and for --games what they need, 10m at most
  --limit     the longest game, in game time
  --no-pictures   or --no-gpu: only the ticks of what is worth a look, so the graphics card stays closed
  `playtest` looks for mistakes instead, and its `--compare` tells whether a value makes a difference."),
    ("press", "\
press KEY [--for N] | hold KEY | release KEY | axis NAME [VALUE] | click X Y [--button right] | type TEXT
input key NAME down|up | input button NAME down|up | input pointer X Y | input motion X Y | input wheel X Y |
input text TEXT
  What a player does. `press` holds the key for N ticks (1) and `click` for one, and these ticks pass here:
  `press jump; step 20` is 21 ticks. In a test of cargo `play.press(\"jump\")` lets none pass, only the `step`
  after it does. So write no script from a test by hand: `play.record(\"tests/way.replay\")?` keeps what was
  played. KEY is an action of the game or a key or button: `press jump`, `hold shift`, `press pad south`.
  Of several people before one picture, `press 'player 2 jump'`, `axis 'player 2 right' 1` and
  `press 'player 2 pad south'` are the second one. `release 'player 2'` is the battery of their gamepad that
  dies, and `hold 'player 2'` brings it back. `press 'new pad south'` is another gamepad that wants to come in, and
  `act 'player 2 pause/resume' click` is a click of player 2, who cannot use the page of another player.
  `axis right 1` moves an axis until another VALUE from -1 to 1, or none, comes. What is held stays so in
  `until` and after `load`, and `restart` lets go. `input motion 40 0` moves the mouse 40 points to the right,
  which turns the camera of a `rig` in a game that has captured it. `controls` lists what this game uses,
  `describe keys` all names.
  Commands (`send`) are more exact; use these to test the input itself."),
    ("act", "\
ui [WIDGET] | act WIDGET ACTION [VALUE]
  `ui` shows the widgets as text with their paths, `ui menu` only those in `menu`.
  `act menu/start click`, `act settings/volume set 0.5`."),
    ("doctor", "doctor\n  Check this computer and the tools and build folders available to games."),
    ("help", "help [NAME]\n  List commands and steps, or show one in detail. Try `agentengine help run`."),
    ("ask", "\
ask WORDS [--bytes N] | ask --page FILE.md[#section]
  Search the source, including during a build. Try `ask Step sound`, `ask double jump`, `ask Unity Physics.Raycast`,
  `ask 'how do I draw a health bar?'` or `ask --page crates/render/Tone.md`. The first command reads more.
  At most 1200 bytes of text (minimum 128), also limited by --lines. --all repeats the full best answer.
  In a game, AGENTENGINE_SESSION, CODEX_THREAD_ID or CLAUDE_CODE_SESSION_ID lets repeats cost just a pointer.
  Only answer fingerprints stay in .x/ask for the next 12 hours. --json always gives the full best answer."),
    ("describe", "describe [NAME [PART]] [--all]\n  The commands and the state in a line for each part. NAME asks for a component, or for a type of the code, such
  as Step, Frame, World or Physics. `describe Step sound` tells every word about one part, `--all` about each. A
  word that is no type, such as `jump`, finds the parts with that name. While no game runs, as during the first
  build, it answers from the source of the engine, the pieces and the game. Also pages: `describe code` (rarer
  calls, as a program), `scenes`, `map`, `surfaces`, `assets`, `sheets`, `effects`, `keys`, `dials` and `playtest`."),
    ("save", "\
save [NAME] | load [NAME]
  The whole state in .x/saves/NAME.state (`quick` without a name), or in a file when NAME is a path."),
    ("texts", "\
texts                         report missing and unused keys in assets/texts/*.toml
  Reads literal keys of text, format, plural and render calls in src and $key in line calls, sequences and dialogues.
  $key starts with a letter or _, then letters, digits, _-. A literal dollar is $$. Optional speaker.NAME
  is used when that speaker appears. The search sees Rust expressions in format! and similar macros.
  A computed key or one inside custom macro syntax may look unused. This command removes nothing.
texts --lift [--bin NAME]     start localization (i18n) with an English table and a reversible source edit
  In src/state.rs or src/main.rs, move literal widget labels in Game::ui and plain text in Game::draw
  to assets/texts/en.toml. Keep widget paths and any Game::language. The table must be new.
  Includes same-file methods on the game taking &mut Ui or &mut Frame. Reports lines left by hand,
  including format!, rich text, units, table headers and tab, radial and dropdown options.
  Lists Ui and Frame helpers in other src files for review without changing them.
  The game builds before and after the change.
  Add other languages beside en and register their tables in TEXTS. See agentengine recipes localised-texts."),
    ("tune", "\
tune --lift src/state.rs:97 gravity:f32 [--unit m/s²]      move a Rust number to lifted.toml (standalone)
  Add :COLUMN if several numbers share a line. Repeat --lift for equal values. Use a private const or
  one literal (with its Rust suffix for types other than i32 and f64). The command builds and gives Git undo.
  With several programs select --bin NAME. Run or restart once. Then `tune lifted.toml/gravity 36` or edit the file. See docs/Tuning.md.
tune [PATH]                opens a panel with sliders over the game, at an entity, a file or a value
tune PATH VALUE [--every | --only]     changes a value at once. Nothing is in a file yet
tune PATH --every | --only             whom it is for, if several entities get it from the same place
tune --list [PATH]         what can be changed, with limits and comments; without a PATH the dials and the files
tune --save [--every | --only]         writes each value to where it comes from, and tells file and line
tune --changes             what was changed, by a person too, and what is not saved. It also answers after the game
                           has ended (--json: as data, also in .x/tune/changes.json)
tune --undo [PATH], --redo, --compare (as before, and back), --forget (all), --close
  A PATH is hero/health/most, tune.toml/jump, effects/dust.toml/emitters/puff/rate, or a prefab for all of it.
  As a command, `tune` is for a person: a game without a window goes on in one, and it starts one if none runs.
  In a script it only opens the panel, and `ui tune` and `act tune/...` use it like any page.
  In the window F1 opens it, or both sticks of a gamepad. F2 gives it the keys, F4 shows how it was before.
  To ask a person: write the few values worth trying out into dials.toml, call `tune`, and read `tune --changes`:
      ask = \"Does the jump feel right?\"
      [[dial]]
      name = \"Jump height\"
      path = \"hero/jumper/height\"
      min = 1
      max = 6
  Values that only the code has are named with their line and how it would read. docs/Tuning.md has the rest."),
    ("notes", "\
notes [--all]              what the player has said and nobody has answered; --all also what is done
notes N [SCRIPT]           what they said and point at, with values and the line of the file that each comes from, the
                           files of picture and keys. Then a game without a window goes to that moment and plays
                           SCRIPT. It replaces the one that you sent to a note before; --beside keeps both
notes N --again [SCRIPT]   the seconds before it once more: the same input, with what you have repaired since
notes --wait               until there is a new one, or the player has tried a repair and says what they think.
                           Ends after --timeout (100 s) with exit code 6, or when the window is gone with 3. Every
                           other command tells of it at the end of its answer too
notes N --done \"TEXT\"     it is repaired: say what you have changed. It builds first if the player has a window, which
                           then offers them that moment again. A second time adds to it, and the last one counts
notes add \"TEXT\" [--at X,Y]     keep one of the running game yourself, such as what was said in a chat
  The player opens the card in the window with F7, or with Select and Start of a gamepad. The game stands still, a
  click points at a thing, and the words may be few. `settings.note_key = \"f6\"` takes another key and \"\" none; a game
  that uses the key keeps it. Programs for players do not have it.
  .x/notes/N has picture.png with a ring where they point, hands.txt with each key and stick of the last seconds,
  now.state, before.state from up to 5 s earlier, last.replay and note.json with all that is known."),
    ("player", "\
player [PATH VALUE]
  What belongs to the player and not to the state: `player preferences/music 0.5`, `player keys/jump [\"j\"]`,
  `player kept/level 3`, and null for what it was. The game finds what is kept when it starts, so `scenario
  start` comes after. In a window it is written into .x/saves/player.profile.json; without one it is forgotten
  at the end, unless the game runs with --player FILE. `describe profile` tells how a game uses it."),
    ("motions", "\
motions [NAME]
  Builds the game, and writes the search table assets/motions/NAME.motion for assets/motions/NAME.toml, or one for
  each such file. Do it after a change of the file or of the animations in its `from`, and commit the table."),
    ("mouths", "\
mouths [FILE | FOLDER ..] [--text \"WORDS\"] [--language NAME] [--sheet [FILE.png]]
  Writes NAME.mouth.toml beside each recording (.wav, .ogg or .qoa), so that a mouth follows what is said. Without
  a FILE it takes all in assets/sounds that have their words in a .txt beside them. --text gives the words of one
  file, --sheet draws the fit over the time. A file that was edited by hand is kept. --licenses shows the
  licenses of what it uses. See `agentengine recipes speak`."),
    ("reload", "reload\n  Reads shaders, tables and scenes again. What has a mistake keeps its old contents, and the mistake is told."),
    ("stats", "\
stats [PICTURES] [--size WxH]
  How long the last ticks took, and each pass of a picture, in ms. It draws 8 pictures of this moment, or as many
  as you say, and tells the median and the worst: one alone is slower, as the card has rested. `stats 0` draws none
  and tells of the last one, as it does for a game in a window. `whole` is the time on the graphics card. Measure
  a build with `run --release`."),
    ("wait", "\
wait                      as a command: blocks until the call that was not done yet has ended, however long that
                          takes, and prints its whole answer, with its exit code. Let it run in the background, and
                          do something else. Nobody needs a loop. --timeout S says how far it is after that time
wait 0.5s                 as a step: lets real time pass, for a game that runs in a window
  run, restart, sweep, check, cook, echo, mod, test, critic, playtest, replay, worktree and `record --again` can
  return code 6 during a first build or on a busy computer. The command goes on. Ctrl-C ends it."),
    ("rounds", "\
rounds [--since TIME]     sum up the calls in this game since the last pause of 30 minutes, or since 2h ago
  How much of the time passed in calls and how much between them, where calls side by side count once. For each
  command: calls, their time added up, text that came back, errors. Then the kinds of errors and the five
  slowest calls above a second. --all tells all commands and errors, --json is for a program. Code 6, not done yet, is no error.
  Each call leaves a line in .x/rounds.jsonl: when, how long, the command, its exit code, the size of the answer
  and the kind of error. Nothing that was typed or that the game says is in it. It never leaves this computer, and
  holds the last few thousand calls in at most half a megabyte. A call that is killed leaves a line if it did
  long work, such as a build, and else none.
  AGENTENGINE_ROUNDS=off adds nothing more. Delete .x/rounds.jsonl and .x/rounds.old.jsonl to begin anew."),
    ("turn", "\
turn [--long | --spare] -- COMMAND ..       share processors and pass the command's exit code on
turn --quiet [--for 3m] [--strict] -- COMMAND ..    measure alone, then report other work and the clock
turn [--json]                   who holds each gate lock, who runs and who waits for whom
  Many builds at once slow each other down. In a turn all of them together have as many jobs and test threads as
  there are processors, and what is short stays fast. All commands of this program do so by themselves. Use it for
  cargo typed by hand: `agentengine turn -- cargo test -p NAME`.
  --long    for what takes minutes, such as `cargo test --workspace` or clippy. Two of them run at a time, in the
            order in which they came, and who waits says for whom. A process that is killed is not waited for
  --spare   for what nobody waits for. It gets the processors that all others leave
  --quiet   takes a place in the long line. Once first it holds back new jobs, even short and spare ones, and
            gives running jobs two minutes to finish. If any still run it names them and gives up
  --for     how long to keep quiet once alone, at most 10m. Without this option the limit is 3m, or 1m once
            other jobs have waited over 10m in total today (UTC). Then other jobs can start even if the
            command runs on. A turn inside a quiet turn shares it
  --strict  exit with 75 if other programs use more than half a processor on average, where known
  AGENTENGINE_WHO adds a label. AGENTENGINE_TURNS=off leaves the line, AGENTENGINE_TURNS=FOLDER makes another.
  Below 15 GB free a short turn warns and --long refuses. AGENTENGINE_FREE_GB=5 changes the limit to 5 GB.
  Set it to 0 to skip this check. The gate has its own limits."),
    ("worktree", "\
worktree NAME [--branch B]      a git worktree in ../NAME, on the branch B or NAME. If there is none, also
                                not at `origin`, it begins at the commit of here. A NAME with a / is a path
worktree                        all of them with the size of build and scratch, what is merged or not committed, and
                                the command that cleans each finished one
worktree --clean NAME           remove target of a finished worktree, and what its games make again in .x. Give a path
                                for an ambiguous name, and `.` for the one you stand in, at the end of your work
worktree --remove NAME [--delete-saves]
                                remove ../NAME, or else the only one that is called so. The branch stays
  The new worktree gets its own build folders. On APFS and Linux with reflinks, copies share space until they
  change. On Linux without reflinks, a plain copy of at most 20 GB can start if it leaves at least 15 GiB free.
  Submodules are filled from here, and files that cargo reads and git ignores come along: Cargo.lock,
  .cargo and rust-toolchain. Work that is not committed stays here.
  A file that says the same as here is as old as here, and all others are new. So what cargo would build again
  here, such as an edit that was taken back, it builds again there. What holds the path of this folder is left out
  and built again too: code that reads CARGO_MANIFEST_DIR, and build scripts that write a path. The answer names
  it.
  Before it makes anything it waits for a build that runs here. Until a program is built again there, the lines of
  its backtrace come from the objects of this folder. Where copying is unavailable the new worktree starts empty
  of builds.
  --clean needs a merged branch, a clean worktree, no job and no program of it that runs, and no build activity for
  24 hours. Only the one you stand in need not rest. It checks local git history, including whole changes that landed
  in a squash, so `git fetch origin main` first. It leaves sources and the branch alone.
  In the .x of each game it removes what commands and games make again, such as cooked files, pictures and reports.
  Saved games, crashes, recordings that were replaced, a playtest that found a crash, pictures that somebody named and
  all that it does not know stay there, and it names them.
  Clones, trial games, logs and pictures belong in target/scratch: git ignores it, and both --clean and --remove take
  it along. They refuse while a repository in it, or in target/tmp of the tests, has work that is not committed or on
  no remote.
  --remove refuses while there is work that would be lost: files that are not committed, commits that are on no
  branch, and in submodules commits that are on no remote and in no other worktree. It says which. It also refuses for
  what --clean would leave in the .x of a game, such as saved games, and names it. With --delete-saves that goes too.
  What git ignores elsewhere goes with the folder."),
    ("call", "\
call VERB [name=value ..] | call VERB {name: value}
  Any verb of the socket or of the game itself, with its arguments.
call map [all=true | cell=0_-1]
  Inspect live, scheduled and retained cells, their anchors, waits and cost. See `describe map`.
call effect file=last.replay
  Write up to the last 5 s as a recording, with a hash at every tick. Stop any recording and name an unused file.
call pace count=60 size=[1280,720] detail=true
  Advance and draw one picture per tick. With detail, clock gives elapsed time for each step, draw
  and wait in ms, including work outside the named passes. There is no presentation to a window here.
call footing pieces=[\"rock-*\"] ground=[\"bank\"] tolerance=0.002
  Check disconnected parts of still meshes against the visible ground, without a GPU. Reports
  vertex gaps in metres and missing ground separately. See agentengine recipes footing.
call bank_tint pieces=[\"rock-*\"] ground=[\"bank\"] center=[0,14] size=[6,4] reach=0.16
  Bake ambient cover under still pieces to .x/maps/tint-bank.png. Inspect it before copying
  into assets for terrain_look.mesh_tint. Optional stain from 0 to 1 darkens the ground pigment.
call probes samples=[[0,1.5,0],[2,1.5,0]] budget=128
  Suggest light probe grids along a walk. Give up to 256 eye or body positions in world metres. Reports
  coverage, cost and scene text. Add ms_per_probe from a measured bake to estimate the time. Makes no edits."),
];

/// The same page serves for words that belong together.
const ALIASES: &[(&str, &str)] = &[
    ("click", "press"),
    ("type", "press"),
    ("input", "press"),
    ("while", "if"),
    ("distance", "if"),
    ("ui", "act"),
    ("hold", "press"),
    ("release", "press"),
    ("axis", "press"),
    ("load", "save"),
    ("controls", "press"),
];

pub fn about(name: &str) -> Option<&'static str> {
    let name = ALIASES.iter().find(|(alias, _)| *alias == name).map_or(name, |(_, name)| name);
    DETAILS.iter().find(|(known, _)| *known == name).map(|(_, text)| *text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_knows_every_step_and_command() {
        for step in crate::step::NAMES {
            assert!(ALL.contains(step), "{step}");
        }
        for name in crate::COMMANDS {
            assert!(ALL.contains(name), "{name}");
        }
    }

    /// `mouths` ran, and `help mouths` said that there is no such command.
    #[test]
    fn it_knows_every_command_that_is_run() {
        let main = include_str!("main.rs");
        let run = main.split_once("fn execute(").and_then(|(_, rest)| rest.split_once("\n}\n")).unwrap().0;
        let arms = run.lines().filter_map(|line| line.strip_prefix("        \"")?.split_once(" =>"));
        let names = arms.flat_map(|(names, _)| names.split(" if ").next().unwrap().split(" | "));
        let names: Vec<&str> = names.map(|name| name.trim_matches('"')).collect();
        assert!(names.contains(&"mouths"), "{names:?}");
        // `build` is for the tool itself.
        for name in names.into_iter().filter(|name| !name.starts_with('-') && !["version", "build"].contains(name)) {
            assert!(crate::COMMANDS.contains(&name) || crate::step::NAMES.contains(&name), "{name}");
        }
    }
}
