# Walking, turning and stopping from recordings

A state with `match` has no clip of its own. It looks through a set of recordings for the frame that fits the pose of
the figure and its wished path best, plays on from there and looks again. Nobody draws transitions between clips.

## What to write

```toml
# assets/motions/walks.toml                   Then `agentengine motions walks` writes walks.motion beside it.
from = ["walks/*.bvh", "person.glb#walk"]     # Recordings, or clips of a model.
mirror = true                                 # Each one also with left and right exchanged.
feel = 0.5                                    # 0 to 1, see below.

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

## What the search does

- Every six ticks, at another tick for each figure, and at once when the wish changes. It compares where the feet are,
  how feet and hips move, and where the path leads in a second. It is exact: the same choice on every computer.
- A step plays for at least a second. Before that only a frame replaces it that ends its second closer to the wish: by
  more than a tenth of the longer of the two steps, and by at least 1 cm. A radian of turning counts as a metre. So a
  hand that trembles on the stick cannot restart a step again and again.
- A new wish need not wait while the figure stands, and a wish to stop may end any step at once. A stop takes a recorded
  pause or a step that slows down. If the set has neither, it takes what goes on least.
- The old pose fades out with a half-life of 0.1 s. `feel` is how much better another frame must be than going on with
  the present one: 0 answers soonest, 1 changes least. It does not change the rule of the second.

## Limits

- A figure does only what is in the set. The report of `agentengine motions` shows the speeds in each direction, and
  `--` marks what is missing. A wish for 3 m/s with recordings up to 1.6 m/s gives 1.6 m/s at most.
- **A small correction can wait up to a second**, if it is below a tenth of the step, about 6 degrees. If a figure must
  follow a line exactly, use `lead = "game"`: then the game moves the entity and the recording only the bones.
- **Slow wishes can leave a figure standing for seconds**, mostly backwards below 0.7 m/s: to the search, standing is
  then closer than the slowest recorded step. Record or make slower steps, or do not ask for less than the report shows.
- Record at least one walk straight ahead, one stop and some seconds of standing. Clips need more than 32 frames at 30
  Hz, and the last 32 are never chosen. More than two seconds a clip is better.
- With clips of hardly more than 32 frames, a wish that jumps from side to side by more than 0.1 m/s every few ticks
  can still hold a turn back. Longer clips do not have this.
- At most 60 minutes a set. A missing set stops no figure: `player/animator/problem` says what is wrong.
