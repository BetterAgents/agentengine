# Walking, turning and stopping from recordings

A state with `match` has no clip of its own. It looks through a set of recordings for the frame that fits the pose of
the figure and its wished path best, plays on from there and looks again. Nobody draws transitions between clips.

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

## Who moves the figure

- `lead = "game"`: the character starts, turns and stops as with any other graph, and the figure is always where it is.
  A step plays between half and twice as fast as recorded, to go as far as the character. Give the figure
  `feet.stay = true`: a foot then stays where it is for as long as the recording has it down, and the hips come down a
  little to reach it. If that is too far, the foot takes a step.
- `lead = "clip"`: steps play as recorded, and the character goes as fast as they do and stops at walls. It starts and
  turns as slowly as whoever was recorded, and pushes no crates. In a corner the figure can step on the spot.

## What the search does

- Every six ticks, at another tick for each figure, and at once when the wish changes. It compares where the feet are,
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
frame and what it costs in the feet, hips, path and heading, the frame that was played, three others, and whether
`feel` or the rule of the second kept the old one. `library.why(&world, entity, wish, tick)` is the same in code.
`shot --overlay matching` draws the wish in green and the way of the frame, with its clip and second, in yellow.

## Limits

- A figure does only what is in the set. The report of `agentengine motions` shows the speeds in each direction, and
  `--` marks what is missing. A wish for 3 m/s with recordings up to 1.6 m/s gives 1.6 m/s at most.
- **A small correction can wait up to a second**, if it is below a tenth of the step, about 6 degrees. If a figure must
  follow a line exactly, use `lead = "game"`.
- **A wish much slower than every recording leaves a figure standing**: with `lead = "clip"` below about four fifths of
  the slowest walk, with `lead = "game"` below about two fifths. The report says for both from which speed one that
  stands sets off in each direction, and `--` where it never does. Record slower steps, or ask for no less than that.
- Record at least one walk straight ahead, one stop and some seconds of standing. **With no pause and no step that slows
  down a figure walks on after a stop.** Clips need more than 32 frames at 30 Hz, and the last 32 are never chosen.
- If the best clips point more than 45 degrees to either side of the wish and have hardly more than 32 frames, a wish
  that jumps from side to side by 0.1 m/s every few ticks can hold a turn back. Record one that goes the asked way.
- At most 60 minutes a set. A missing set stops no figure: `player/animator/problem` says what is wrong.
