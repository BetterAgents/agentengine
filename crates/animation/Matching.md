# Walking, turning and stopping from recordings

A state with `match` has no clip of its own. It looks through a set of recordings for the frame that fits the pose of
the figure and its wished path best, plays on from there and looks again. Nobody draws transitions between clips.
`agentengine add animation/walks` brings such a set of five minutes and a graph for it.

## Is it for your figure?

1. **Yes, for a human body with recordings at the speeds that the game uses.** Walking straight ahead, setting
   off, half a turn, walking backwards and sideways, corners and the way to a goal then look better than with clips that
   are mixed. The arms can swing less.
2. **Not for a stocky figure with a few clips.** With nine clips of a character that is not built like a person, the
   steps got no better, and the feet stood askew (see Limits). Use [an ordinary graph](Moving.md).
3. **Not beyond the recorded speeds.** At 3 m/s with recordings up to 1.9 m/s a figure makes short, hurried steps.
   Record a run, or play a clip for it, as below.
4. **Turning on the spot is more abrupt.** At its sharpest the movement of the bones changed 2.4 times as suddenly as in
   the ordinary graph (136 against 57 mm per tick³).
5. **Cut the pose with spread arms at both ends.** Many recordings begin and end with it to measure the body, and a
   figure can come to rest in it. Look at the first and the last seconds of each file, and use `cut`.
6. **Five minutes of recordings serve 100 figures** in less than 1 ms, also round corners, see
   [the table](#how-many-figures).

## What to write

```toml
# assets/motions/walks.toml                   Then `agentengine motions walks` writes walks.motion beside it.
from = ["walks/*.bvh", "person.glb#walk"]     # Recordings, or clips of a model.
mirror = true                                 # Each one also with left and right exchanged.
feel = 0.5                                    # 0 to 1, see below.
cut = { "walks/turn.bvh" = [1.5, 9.0] }       # Only these seconds, as where one begins with its arms spread.

# in the graph of the figure
[parameters]
side = 0.0                                    # Metres per second to the right of the figure and to its front.
ahead = 0.0
heading = 0.0                                 # Radians it still has to turn, positive to the left.
[states.move]
match = "walks"
lead = "clip"                                 # The recording moves the entity. "game", the default: your code does.
```

Set the parameters in each step, or give wishes to `animate_with(&mut world, &library, seconds, tick, &wishes)`. A
`Wish` has `speed` and `heading`, or a `path` of three places and headings after 1/3, 2/3 and 1 second. All of it is
in the space of the figure, so work it out again as the figure turns. Transitions, layers, aim, feet and saves work as
for other states. `pace` can name other parameters: `["side", "ahead"]`, or one for the speed to the front.

**In a game, a figure on a `Character` needs none of this.** Its wish is where the character walks and how far its
`Turns` still have to go. Along a wall it is the way that is left, and with a `Walker` the corner that comes within a
second. The parameters then do not count.

### Walk from recordings, run with a clip

```toml
[parameters]
speed = 0.0
[states.move]                                 # Up to the fastest recording.
match = "walks"
[states.run]                                  # Beyond it an ordinary clip.
blend = "speed"
pace = "speed"
clips = { run = 3.4 }
[[transitions]]
from = "move"
to = "run"
when = "speed > 2.2"
fade = 0.2
[[transitions]]
from = "run"
to = "move"
when = "speed < 2"
fade = 0.2
```

The most abrupt places are from the run to a stop and from standing to the run: 354 and 314 mm per tick³ in our trial,
against 197 at the sharpest place of the ordinary graph. Look at these two in a film before you keep it.

## Who moves the figure

- `lead = "game"`: the character starts, turns and stops as with any other graph, and the figure is always where it is.
  A step plays between half and twice as fast as recorded, to go as far as the character. Give the figure
  `feet.stay = true`: a foot then stays where it is for as long as the recording has it down, and the hips come down a
  little to reach it. If that is too far, the foot takes a step.
- `lead = "clip"`: steps play as recorded, and the character goes as fast as they do and stops at walls. It starts and
  turns as slowly as whoever was recorded, and pushes no crates. In a corner the figure can step on the spot.

## What the search does

- Every six ticks, at another tick for each figure, and at once when the wish changes. That of a character has changed
  when it leads elsewhere by more than a tenth, by 5 cm or by 0.1 rad in a second. It compares where the feet are,
  how feet and hips move, and where the path leads in a second. It is exact: the same choice on every computer.
- With `lead = "game"` it compares each frame as fast as it would be played, with the path that it then takes. A
  tenth quicker or slower is almost free, twice or half its speed costs half a squared spread, and four times or a
  quarter 20. It is the same at every speed, and `--why` counts it for the path. A step is as fast as the quickest
  third of its second, so a run that comes to a stop is still a run.
- A step plays for a second of its recording, or half of that if it is slowed down so much. Before that only a frame
  replaces it that ends its second closer to the wish: by more than a tenth of the longer of the two steps, and by at
  least 1 cm, both as recorded. A radian of turning counts as a metre. So a hand that trembles on the stick cannot
  restart a step again and again.
- A new wish need not wait while the figure stands. If the best frame would leave it standing, it takes the nearest one
  that misses the wished second by less than half. Where there is none it looks again every six ticks.
- Below 0.05 m/s and 0.1 rad a wish is a stop. So **a standing figure leaves up to 6 degrees unturned**. A stop may end
  any step at once. It takes a recorded pause or a step that slows down, or else what goes on least.
- The old pose fades out with a half-life of 0.1 s. `feel` is how much better another frame must be than going on with
  the present one: 0 answers soonest, 1 changes least. It does not change the rule of the second.

## Why does it do that?

`agentengine motion --why player --at 90 "hold w; step 120"` tells of the last search up to tick 90: the wish, the best
frame and what it costs in the feet, hips, path and heading, the frame that was played, and whether `feel` or the rule
of the second kept the old one. `library.why(&world, entity, wish, false, tick)` is the same in code.
`shot --overlay matching` draws the wish in green and the way of the frame, with its clip and second, in yellow.

If a character asks for a second for what the recordings do not have, the log says so once for each direction: "figure
`hero`: it is asked to go 9.0 m/s forward, and the recordings of `walks` go up to 3.9 m/s". It names the ways out too.

## How many figures

Each figure looks for a frame ten times a second and keeps no list of its own. This is the time of `animate` for 100
figures that get a new speed and direction every two seconds, and how many of them stay below 1 ms in 95 of 100 ticks.
It was measured on one core of an Apple M5 Pro, with parts of six sets. What is mirrored counts twice in the minutes.

| recordings | frames | 100 figures, middle | 95 of 100 ticks | figures below 1 ms |
|---|---|---|---|---|
| 1 to 2 minutes | 2,000 to 4,000 | 0.12 to 0.21 ms | 0.17 to 0.27 ms | 400 |
| 4 to 5 minutes | 7,200 to 9,200 | 0.12 to 0.36 ms | 0.22 to 0.50 ms | 200 to 400 |
| the same, a corner every 5 m | 7,500 to 9,200 | 0.48 to 0.71 ms | 0.63 to 0.92 ms | 100 |
| 8 to 10 minutes | 14,500 to 17,700 | 0.19 to 0.60 ms | 0.33 to 0.88 ms | 100 to 300 |
| 16 to 17 minutes | 28,900 to 30,700 | 0.39 to 0.72 ms | 0.61 to 1.05 ms | 90 to 170 |
| 24 to 32 minutes | 43,300 to 57,800 | 0.55 to 0.90 ms | 0.88 to 1.28 ms | 70 to 110 |

The row with corners is for bodies that follow a way with `lead = "game"` and turn by 90 degrees at each corner. They
look more often there, and a path with a corner takes longer to compare: with a corner every 2 m 100 of them take 1.0 to
1.6 ms, and 1.3 to 1.9 ms in 95 of 100 ticks. With `lead = "clip"` it is at most 0.2 ms.

`agentengine motions` prints the upper end for your set, worked out from its frames for figures without corners.
Single ticks can take longer: up to 0.7 ms with 5 minutes, 1.2 ms with corners, and 1.7 ms with 32 minutes.

## Limits

- A figure does only what is in the set. The report of `agentengine motions` shows the speeds in each direction, and
  `--` marks what is missing. With `lead = "clip"` a wish for 3 m/s with recordings up to 1.6 m/s gives 1.6 m/s at most.
- **On a body with other proportions the feet can stand askew, with the toes or the heels in the air.** A foot is turned
  until the line from its ankle to its toes slopes as in the recording. That line falls by 27 degrees on the mannequin
  when it stands. A foot that stands flat there is askew by as much as the slope of yours differs. This is so for every
  figure with borrowed clips, matched or not. No command reports it: look at a picture of the standing figure from the
  side. After steps to the side a foot can also hang up to 6 cm high for moments.
- **A foot skids a little while its heel lands.** Only a foot that lies flat is held. In the tenth of a second before
  that it goes on by 0.5 to 2 cm at 1 to 1.4 m/s and by 1 to 3 cm at 1.8 m/s. Up to 1 cm of it is the round heel that
  rolls. At a slow walk at an angle the toes of the other foot swing close above the ground, as if they slid.
- **In a room a guest chooses the frames itself**, by how it sees the figure go and turn. The graph needs no parameter
  for it. So a foot can be at another point of the step than on the host, and a wish that a game gives with
  `animate_with` does not reach the guest.
- **A small correction can wait up to a second**, if it is below a tenth of the step, about 6 degrees. With
  `lead = "clip"` it stays for good if the set has no gentle bend: one figure walked 10 degrees beside its way until
  the end. Record long curves, or use `lead = "game"`, where a figure follows its line exactly.
- **A wish much slower than every recording leaves a figure standing**: with `lead = "clip"` below about four fifths of
  the slowest walk, with `lead = "game"` below about two fifths. The report says for both from which speed one that
  stands sets off in each direction, and `--` where it never does. Record slower steps, or ask for no less than that.
- Record at least one walk straight ahead, one stop and some seconds of standing. **With no pause and no step that slows
  down a figure walks on after a stop.** Clips need more than 32 frames at 30 Hz, and the last 32 are never chosen.
- If the best clips point more than 45 degrees to either side of the wish and have hardly more than 32 frames, a wish
  that jumps from side to side by 0.1 m/s every few ticks can hold a turn back. Record one that goes the asked way.
- At most 60 minutes a set. A missing set stops no figure: `player/animator/problem` says what is wrong.
